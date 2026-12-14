"""Structured prompt loader & host-verified context injector (100% dynamic via ContextHarness).

Design patterns:
  - External diffable prompt templates under `rikugan/prompts/*.md` (fail-fast if missing).
  - Zero hardcoded personal/company catalogs: Active Topic Lock, Entity Boundary Guards, and
    cited-proof deduplication are dynamically derived from the user's `ContextHarness`.
  - Host-verified session state block (`[SESSION STATE]`) + conditional 1-line surgical
    directives injected ONLY when a deterministic predicate holds.
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
import re
from typing import Iterable, Optional

from rikugan.context_harness import ContextHarness
from rikugan.context_harvester import HotContext
from rikugan.session_memory import build_rolling_memory_summary

PROMPTS_DIR = Path(__file__).resolve().parent / "prompts"


@dataclass(frozen=True)
class ActiveProjectLock:
    name: str
    search_hint: str
    fact_guard: str
    is_followup: bool


@dataclass(frozen=True)
class InterviewStage:
    name: str
    values_focus: str
    flow_directive: str
    contribution_bridge: str
    predicted_followups: tuple[str, ...]


_FOLLOWUP_RE = re.compile(
    r"\b(?:could\s+you\s+repeat|did\s+not\s+quite\s+catch|didn'?t\s+quite\s+catch|"
    r"which\s+project|in\s+relation\s+to|from\s+the\s+top|tell\s+(?:me\s+)?a\s+bit\s+about\s+it|"
    r"tell\s+me\s+more|elaborate|pick\s+(?:a|up)\s+project|challenges?|how\s+did\s+you\s+overcome|"
    r"what\s+kind\s+of\s+technolog|what\s+was\s+the\s+use\s+case|was\s+that|repeat\s+that|sorry)\b",
    re.I,
)

_REPEAT_REQUEST_RE = re.compile(
    r"\b(?:could\s+you\s+repeat|repeat\s+that|did\s+not\s+quite\s+catch|didn'?t\s+quite\s+catch|"
    r"didn'?t\s+catch\s+that|say\s+that\s+again|come\s+again|pardon|not\s+a\s+problem,?\s+but)\b",
    re.I,
)

_CONFIRM_ASSIST_RE = re.compile(
    r"\b(?:so\s+you\s+(?:prefer|mean|like|want|worked)|you'?re\s+saying|is\s+that\s+right|"
    r"right\s*\?|correct\s*\?|am\s+i\s+understanding|that\s+way\s+you\s+can)\b",
    re.I,
)

_QA_PROMPT_RE = re.compile(
    r"\b(?:any\s+other\s+questions?|any\s+questions?\s+(?:for\s+me|i\s+can)|"
    r"anything\s+(?:else\s+)?i\s+can\s+(?:tell|answer|help|share)|what\s+questions?\s+do\s+you\s+have)\b",
    re.I,
)

_SYSTEM_DESIGN_RE = re.compile(
    r"\b(?:system\s+design|architect(?:ure)?|design\s+an?\s+(?:agent|system|workflow|service)|"
    r"idempoten(?:t|cy)|timeout|retry|rate\s+limit|scale|latency|voice\s+agent|"
    r"supervis(?:or|ory)|guardrail|pii|refund|escalat(?:e|ion)|lifecycle|regression)\b",
    re.I,
)

_PLAN_BUILD_REVIEW_RE = re.compile(
    r"\b(?:implement|write\s+code|live\s+cod|build\s+phase|review\s+round|refactor|"
    r"debug|edge\s+case|production\s+readiness|what\s+would\s+you\s+(?:cut|improve|harden)|"
    r"what\s+breaks?\s+first|unit\s+test|mock\s+api|pr\s+(?:number\s+)?one)\b",
    re.I,
)

_CUSTOMER_ALIGNMENT_RE = re.compile(
    r"\b(?:customer.?facing|stakeholder|cx\s+(?:owner|team|leader)|client\s+(?:pushback|conflict|communication)|"
    r"non.?technical|forward\s+deployed|strategist|30.?40%|work(?:ing)?\s+with\s+customers|"
    r"disagree(?:ment)?|push\s*back|align(?:ment)?)\b",
    re.I,
)

_WHY_COMPANY_RE = re.compile(
    r"\b(?:why\s+(?:us|this\s+(?:role|team|company)|are\s+you\s+interested|did\s+you\s+apply)|"
    r"looking\s+for\s+(?:in\s+your\s+)?next|what\s+(?:drew|got)\s+you|"
    r"why\s+(?:are\s+you\s+)?leaving|founding\s+team|outcome.?based|reapply)\b",
    re.I,
)

_INTRO_RE = re.compile(
    r"\b(?:tell\s+me\s+about\s+yourself|walk\s+me\s+through\s+your\s+(?:background|experience|resume)|"
    r"introduce\s+yourself|day.?to.?day\s+(?:role|work)|full.?time\s+or\s+freelance)\b",
    re.I,
)

_METRIC_PROOF_RE = re.compile(
    r"\b\d+(?:\.\d+)?\s*(?:%|ms|s|x|×|k|m|gb|mb|tps|qps|rps|hours?|days?|weeks?|months?|/\d+)\b",
    re.I,
)


def detect_interview_stage(
    recent_turns: list[str],
    current_utterance: str,
    active_lock: ActiveProjectLock | None = None,
) -> InterviewStage:
    """Deterministically classify the live interview stage and predicted next follow-ups."""
    q = current_utterance.strip()
    turn_num = sum(1 for t in recent_turns if not t.startswith("Candidate (me):")) + 1

    if is_candidate_qa_prompt(q):
        return InterviewStage(
            name="REVERSE_QA",
            values_focus="High Agency · Customer Obsession · Craftsmanship",
            flow_directive=(
                "Ask a fresh, high-agency question calibrated to the interviewer's role "
                "(team 0-to-1 setup, engineering vs product pairing, first customer priorities, or next-round rubric)."
            ),
            contribution_bridge=(
                "Signal where you want to add value on Day 1 based on the loaded L2 company context "
                "(regression gates, enterprise API reliability, or local market execution)."
            ),
            predicted_followups=(
                "What questions do you have about the upcoming technical rounds or team roadmap?",
                "What timeline or notice period are you working with?",
            ),
        )
    if _SYSTEM_DESIGN_RE.search(q):
        return InterviewStage(
            name="SYSTEM_DESIGN",
            values_focus="Craftsmanship · Trust · Customer Obsession",
            flow_directive=(
                "Follow B->C->D->R: (B) state business outcome & irreversible-action risk, "
                "(C) agree on mock-API final state & escalation handoff with stakeholders, "
                "(D) separate zero-tolerance deterministic guardrails (idempotency, PII, auth) from LLM tone, "
                "(R) verify via full regression suite and repeat consistency checks before rollout."
            ),
            contribution_bridge=(
                "Bridge directly to the target team's production pilots from L2 context: apply clear API state contracts, "
                "idempotency boundaries, and full-set regression checks so deployments stay bounded and auditable."
            ),
            predicted_followups=(
                "What happens if the downstream payment or CRM API times out mid-action?",
                "How do you defend against prompt injection or unauthorized actions?",
                "How do you prove a prompt or model update won't break passing flows?",
            ),
        )
    if _PLAN_BUILD_REVIEW_RE.search(q):
        return InterviewStage(
            name="PLAN_BUILD_REVIEW",
            values_focus="Craftsmanship · Intensity · Trust (Low Ego)",
            flow_directive=(
                "Follow B->C->D->R: (B) clarify customer edge cases & acceptance state first, "
                "(C) keep typed tool contracts readable for cross-functional review, "
                "(D) isolate deterministic guardrails & mock-API tests from the model loop, "
                "(R) candidly name scope trade-offs and PR #1 production hardening."
            ),
            contribution_bridge=(
                "Show how disciplined prototyping paired with deterministic verification lets you own "
                "customer deployments from week-one prototype to production regression suite."
            ),
            predicted_followups=(
                "What breaks first under 10x traffic or flaky external APIs?",
                "What did you consciously cut for scope, and what is your first production hardening PR?",
                "How would you test locale or policy edge cases automatically before release?",
            ),
        )
    if _CUSTOMER_ALIGNMENT_RE.search(q):
        return InterviewStage(
            name="CUSTOMER_ALIGNMENT",
            values_focus="Customer Obsession · Trust · Clarity",
            flow_directive=(
                "Follow B->C->D->R: lead with how direct customer communication removes ambiguity faster; "
                "show how you turn vague expectations into verifiable pass/fail contracts and transparent release diffs."
            ),
            contribution_bridge=(
                "Partner shoulder-to-shoulder with customer stakeholders and internal strategists to turn "
                "business policies into shared acceptance tests and clear release sign-offs."
            ),
            predicted_followups=(
                "Tell me about a time a customer or senior stakeholder pushed back on your approach.",
                "How would you split ownership with a non-technical partner on an enterprise pilot?",
            ),
        )
    if _WHY_COMPANY_RE.search(q):
        return InterviewStage(
            name="WHY_COMPANY",
            values_focus="Customer Obsession · Intensity · Trust",
            flow_directive=(
                "Connect the target company's mission, architecture, or business model (from L2 context) "
                "directly to ONE concrete hands-on proof from the candidate's own profile (L0/L1)."
            ),
            contribution_bridge=(
                "Close with one crisp sentence on how your background directly accelerates the target team's "
                "immediate roadmap."
            ),
            predicted_followups=(
                "What excites you most, and what concerns you most, about joining this team right now?",
                "What specific scope do you want to own in your first 90 days?",
            ),
        )
    if turn_num == 1 or _INTRO_RE.search(q):
        return InterviewStage(
            name="INTRO",
            values_focus="High Agency · Customer Obsession · Trust",
            flow_directive=(
                "Deliver one clean 60-second arc grounded strictly in L0_profile: "
                "who you are, your clearest thread of shipped systems, and why you are excited for this role."
            ),
            contribution_bridge=(
                "Tie your core strengths directly to the target role's founding or production priorities in L2 context."
            ),
            predicted_followups=(
                "Pick one project and walk me through the use case, stakeholder alignment, tech stack, and hardest challenge.",
                "What does your current day-to-day engineering work look like?",
            ),
        )

    proj_name = active_lock.name if active_lock else "this system"
    return InterviewStage(
        name="PROJECT_DEEP_DIVE",
        values_focus="Customer Obsession · Craftsmanship · Trust (B->C->D->R Single-Project Lock)",
        flow_directive=(
            "STAY LOCKED ON ONE PROJECT. Follow strict B->C->D->R order: "
            "(B) business use case & failure cost, (C) customer/stakeholder alignment contract, "
            "(D) root cause & deterministic code vs model depth, (R) verified outcome/limit & next rule."
        ),
        contribution_bridge=(
            f"Apply this exact business-to-verification discipline from {proj_name} directly to "
            "the target team's production workflows and evaluation lifecycle."
        ),
        predicted_followups=(
            f"How did you align with stakeholders on success criteria for {proj_name}?",
            f"What technical trade-off did you make on {proj_name}, and how did you verify nothing else broke?",
            f"If you ran {proj_name} at 10x enterprise scale, what would you harden first?",
        ),
    )


def is_repeat_request(utterance: str) -> bool:
    """Detect when the interviewer did not hear the candidate cleanly and asks to repeat."""
    return bool(_REPEAT_REQUEST_RE.search(utterance.strip()))


def is_confirmation_assist(utterance: str) -> bool:
    """Detect when the interviewer paraphrases/confirms the candidate's point (assist chance)."""
    return bool(_CONFIRM_ASSIST_RE.search(utterance.strip()))


def is_candidate_qa_prompt(utterance: str) -> bool:
    """Detect when the interviewer opens the floor for candidate reverse-questions."""
    return bool(_QA_PROMPT_RE.search(utterance.strip()))


def _match_project(
    text: str,
    harness: Optional[ContextHarness] = None,
) -> tuple[str, str, str] | None:
    if harness is None:
        return None
    entity = harness.match_project(text)
    if entity is None:
        return None
    return entity.name, entity.search_hint, entity.fact_guard


def extract_discussed_projects(
    recent_turns: Iterable[str],
    harness: Optional[ContextHarness] = None,
) -> list[str]:
    """Return chronological unique list of user-context projects mentioned across the session."""
    if harness is None:
        return []
    seen: set[str] = set()
    order: list[str] = []
    for t in recent_turns:
        m = _match_project(t, harness)
        if m is not None and m[0] not in seen:
            seen.add(m[0])
            order.append(m[0])
    return order


def extract_candidate_questions(recent_turns: Iterable[str]) -> list[str]:
    """Track reverse questions the candidate has already asked so Q&A never repeats or runs dry."""
    qs: list[str] = []
    for t in recent_turns:
        if not t.startswith("Candidate (me):"):
            continue
        body = t.split(":", 1)[1].strip()
        if "?" in body or re.search(
            r"\b(?:want\s+to\s+know|hiring\s+process|next\s+step|forward\s+deployed|customer\s+facing|how\s+does|what\s+does)\b",
            body,
            re.I,
        ):
            qs.append(body[:90])
    return qs


def is_followup_or_clarification(utterance: str) -> bool:
    """Detect repeat requests, project-clarification questions, and deep-dive follow-ups."""
    clean = utterance.strip()
    if not clean:
        return False
    if _FOLLOWUP_RE.search(clean) or _REPEAT_REQUEST_RE.search(clean):
        return True
    return len(clean.split()) <= 4


def detect_active_project(
    recent_turns: list[str],
    current_utterance: str,
    harness: Optional[ContextHarness] = None,
) -> ActiveProjectLock | None:
    """Deterministically lock onto the active user-context project so follow-ups NEVER drift."""
    if harness is None or not harness.projects:
        return None
    followup = is_followup_or_clarification(current_utterance)
    explicit = _match_project(current_utterance, harness)
    if explicit is not None:
        return ActiveProjectLock(
            name=explicit[0],
            search_hint=explicit[1],
            fact_guard=explicit[2],
            is_followup=followup,
        )
    if not followup:
        return None
    for turn in reversed(recent_turns[-8:]):
        matched = _match_project(turn, harness)
        if matched is not None:
            return ActiveProjectLock(
                name=matched[0],
                search_hint=matched[1],
                fact_guard=matched[2],
                is_followup=True,
            )
    return None


def load_prompt_template(name: str) -> str:
    """Load an external prompt template from `rikugan/prompts/<name>`. Fails fast if missing."""
    path = PROMPTS_DIR / name
    if not path.is_file():
        raise FileNotFoundError(f"Required Rikugan prompt template missing: {path}")
    return path.read_text(encoding="utf-8").strip()


def extract_cited_proofs(
    recent_turns: Iterable[str],
    harness: Optional[ContextHarness] = None,
) -> list[str]:
    """Deterministically detect which projects and concrete metrics the candidate already spoke aloud."""
    candidate_text = "\n".join(
        t for t in recent_turns if t.startswith("Candidate (me):")
    )
    if not candidate_text:
        return []
    cited: list[str] = []
    if harness is not None:
        for proj in harness.projects:
            if proj.compiled_pattern().search(candidate_text):
                metric_tag = f" ({', '.join(proj.metrics[:2])})" if proj.metrics else ""
                label = f"{proj.name}{metric_tag}"
                if label not in cited:
                    cited.append(label)
    for m in _METRIC_PROOF_RE.findall(candidate_text):
        tok = m.strip()
        if tok and all(tok.lower() not in c.lower() for c in cited):
            cited.append(f"metric:{tok}")
        if len(cited) >= 8:
            break
    return cited


def build_structured_answer_user_message(
    question_en: str,
    *,
    hot_context: HotContext,
    recent_turns: list[str],
    speaker: str,
    force_card: bool,
    recent_openers: list[str] | None = None,
    harness: Optional[ContextHarness] = None,
) -> str:
    """Assemble the host-verified user prompt with structured evidence and conditional directives."""
    turn_num = sum(1 for t in recent_turns if not t.startswith("Candidate (me):")) + 1
    cited = extract_cited_proofs(recent_turns, harness=harness)
    active_lock = detect_active_project(recent_turns, question_en, harness=harness)
    stage = detect_interview_stage(recent_turns, question_en, active_lock=active_lock)
    explicit_in_q = _match_project(question_en, harness) is not None
    repeat_req = is_repeat_request(question_en)
    confirm_assist = is_confirmation_assist(question_en) and not repeat_req
    qa_prompt = is_candidate_qa_prompt(question_en)
    discussed_projects = extract_discussed_projects(recent_turns, harness=harness)
    candidate_qs = extract_candidate_questions(recent_turns)
    lock_suppresses_diversify = bool(
        repeat_req or (active_lock and (active_lock.is_followup or explicit_in_q))
    )

    state_lines = [
        f"- speaker: {speaker}",
        f"- interviewer_turn_index: {turn_num}",
        f"- interview_stage: {stage.name}",
        f"- value_focus: {stage.values_focus}",
        f"- manual_trigger: {'true' if force_card else 'false'}",
    ]
    if active_lock:
        state_lines.append(
            f"- active_topic_lock: {active_lock.name} (followup={'true' if active_lock.is_followup else 'false'})"
        )
    if repeat_req:
        state_lines.append("- mode: REPEAT_RECOVERY (interviewer missed candidate's last sentence)")
    elif confirm_assist:
        state_lines.append("- mode: ASSIST_EXPANSION (interviewer paraphrased candidate's point warmly)")
    elif qa_prompt:
        state_lines.append("- mode: REVERSE_QA_DEPTH (interviewer invited candidate questions)")
    if cited:
        state_lines.append(f"- candidate_already_cited: {', '.join(cited)}")
    if recent_openers:
        state_lines.append(f"- banned_used_prefixes: {', '.join(recent_openers)}")

    directives: list[str] = [
        f"- B->C->D->R FLOW ({stage.name}): {stage.flow_directive}",
        f"- CONTRIBUTION BRIDGE: {stage.contribution_bridge} (Frame strictly as future contribution, never as already-delivered work.)",
        "- NEXT FOLLOW-UP PREDICTION: Always populate `next_q`/`next_q_ko` with the interviewer's most likely immediate follow-up question from this exact turn, and `next_a`/`next_a_ko` with a crisp <=18-word spoken answer.",
    ]
    if repeat_req:
        last_me = [t.split(":", 1)[1].strip() for t in recent_turns[-4:] if t.startswith("Candidate (me):")]
        last_me_str = " ".join(last_me[-2:]) if last_me else "(previous candidate point)"
        anchor_hint = f"Start with '{active_lock.name}' as the anchor" if active_lock else "Start with a clear topic anchor"
        directives.append(
            f"- REPEAT RECOVERY MODE: The interviewer did NOT hear the candidate's last sentence cleanly ({last_me_str[:160]}). "
            f"NEVER switch projects or introduce a brand-new story! {anchor_hint} and rewrite ONLY that exact last point into ONE slow, crystal-clear, <=16-word sentence using simple everyday words."
        )
    if active_lock:
        directives.append(
            f"- ACTIVE TOPIC LOCK ({active_lock.name}): Stay 100% locked on {active_lock.name}! "
            "NEVER jump to an unrelated project on a repeat, clarification, or deep-dive follow-up unless the interviewer explicitly names another project. "
            f"Explicitly name '{active_lock.name}' up front so the interviewer knows which project the notes belong to."
        )
        directives.append(f"- ENTITY BOUNDARY GUARD: {active_lock.fact_guard}")
    if confirm_assist:
        directives.append(
            "- ASSIST EXPANSION DIRECTIVE: Do NOT stop at a dead-end 'Yeah, that's right.' "
            "Confirm warmly in <=5 words AND immediately add ONE concrete 12-word proof showing how you delivered value directly with customers or engineers."
        )
    if qa_prompt:
        asked_note = f"Already asked by candidate: {' | '.join(candidate_qs[-3:])}. " if candidate_qs else ""
        directives.append(
            f"- REVERSE-QA DEPTH DIRECTIVE: {asked_note}Do NOT close early with 'No questions'! "
            "Give a FRESH, high-agency engineering question calibrated to the interviewer's role that has NOT been asked yet."
        )
    if recent_openers:
        banned = ", ".join(f'"{o}"' for o in recent_openers)
        directives.append(
            f"- HARD PREFIX BAN: NEVER start 'yes', 'no', or 'ask' with any previously used opener ({banned}) or 'Got it' / '알겠습니다'. "
            "Start directly with your point or project story (no forced filler prefix) or use a completely fresh phrasing."
        )
    if cited and not lock_suppresses_diversify:
        unused_hint = ""
        if harness is not None and harness.projects:
            unused = [p.name for p in harness.projects if p.name not in discussed_projects][:4]
            if unused:
                unused_hint = f" (e.g., {', '.join(unused)})"
        directives.append(
            f"- DIVERSIFY PROOF: The candidate already cited the proofs above in earlier turns; lead with a FRESH "
            f"verified proof from the loaded context{unused_hint} unless the interviewer directly asks to elaborate."
        )
    if turn_num == 1:
        directives.append(
            "- Opening turn: keep it warm, slow, and crystal-clear (at most 1-2 proper nouns per short sentence so pronunciation never slurs). "
            "Follow the candidate's L0_profile arc cleanly without rushing."
        )

    evidence_blocks: list[str] = []
    if hot_context.chunks:
        used = 0
        for idx, (chunk, score) in enumerate(hot_context.chunks, 1):
            block = f"[EVIDENCE #{idx} · {chunk.source} :: {chunk.section} · score={score:.2f}]\n{chunk.text.strip()}"
            if used + len(block) > 3000 and evidence_blocks:
                break
            evidence_blocks.append(block)
            used += len(block)
    evidence_text = (
        "\n\n".join(evidence_blocks)
        if evidence_blocks
        else "(No extra excerpts matched; rely strictly on [PINNED FACT SHEET].)"
    )

    rolling_memory = build_rolling_memory_summary(
        recent_turns,
        discussed_projects=discussed_projects,
        candidate_questions=candidate_qs,
        verbatim_tail=10,
    )
    history_block = "\n".join(recent_turns[-10:]) if recent_turns else "(Opening turn)"
    sections = [
        "[SESSION STATE (host-verified)]\n" + "\n".join(state_lines),
    ]
    if rolling_memory:
        sections.append(f"[CONVERSATION MEMORY (full session)]\n{rolling_memory}")
    if directives:
        sections.append("[CONDITIONAL DIRECTIVES]\n" + "\n".join(directives))
    if stage.predicted_followups:
        followup_lines = "\n".join(f"- {fq}" for fq in stage.predicted_followups)
        sections.append(f"[PREDICTED NEXT FOLLOW-UP CANDIDATES ({stage.name})]\n{followup_lines}")
    sections.append(f"[HOT CONTEXT EVIDENCE]\n{evidence_text}")
    sections.append(f"[RECENT CONVERSATION (last 10 turns)]\n{history_block}")
    sections.append(f"[CURRENT INTERVIEWER UTTERANCE — {speaker}]\n{question_en.strip()}")
    return "\n\n".join(sections)

"""Two-Tier Real-Time Speak-First English Answer Engine (Instant Fast Opener + Gemini 4 Neon Deep Refinement).

Architecture:
  - External AWS LP + STAR + Conclusion-First prompt (`rikugan/prompts/answer_aws_star.md`).
  - Host-verified session state & anti-repetition directives (`rikugan/prompt_injector.py`).
  - Tier 1 (Instant Real-Time Card, default `gemini-3.6-flash` MINIMAL): commits `say` + `say_ko` + `points` + `ask`
    in ~0.4-1.6s after EOT (sub-second on SPEC-HIT) so the candidate immediately feels real-time responsiveness.
  - Tier 2 (Optional Deep Refinement, default `gemini-4-neon` LOW): runs speculatively in parallel; if it finishes
    before the candidate starts speaking, upgrades the current card in-place without duplicating history.
"""

from __future__ import annotations

import asyncio
from dataclasses import dataclass, field
import json
import re
import time
from typing import Callable, Optional

import httpx

from rikugan.auth import AuthCredential, DEFAULT_ANTHROPIC_BASE_URL, DEFAULT_GEMINI_BASE_URL
from rikugan.context_harness import ContextHarness
from rikugan.context_harvester import HotContext, tokenize
from rikugan.prompt_injector import (
    build_structured_answer_user_message,
    detect_active_project,
    detect_interview_stage,
    extract_candidate_questions,
    is_candidate_qa_prompt,
    is_confirmation_assist,
    is_repeat_request,
    load_prompt_template,
)
from rikugan.protocol import ParsedAnswer, _strip_slop_dashes, parse_speak_first, sanitize_spoken_ko

ANSWER_SYSTEM_BASE = load_prompt_template("answer_aws_star.md")

_CHITCHAT_RE = re.compile(
    r"^(?:okay|ok|sure|yeah|yes|no|right|got it|makes sense|sounds good|thank you|thanks|"
    r"alright|all right|uh-huh|mm-hmm|great|cool|awesome|perfect|one second|hold on)[.!?\s]*$",
    re.IGNORECASE,
)
_QUESTION_CUE_RE = re.compile(
    r"\?|\b(?:how|what|why|when|where|which|can you|could you|tell me|walk me through|"
    r"describe|explain|share|give me an example|have you ever|what was|how did you|"
    r"how would you|talk about|experience with|conflict|challenge|example|balance|prevent|design|prove|seed|leverage)\b",
    re.IGNORECASE,
)


def is_answerable_turn(english_text: str) -> bool:
    s = english_text.strip()
    if len(s.split()) < 4:
        return False
    if _CHITCHAT_RE.match(s):
        return False
    return True


def is_speculative_candidate(partial_en: str) -> bool:
    words = partial_en.strip().split()
    return len(words) >= 6 and bool(_QUESTION_CUE_RE.search(partial_en))


def speculative_matches_final(spec_query: str, final_query: str) -> bool:
    s_toks = set(tokenize(spec_query))
    f_toks = set(tokenize(final_query))
    if not s_toks or not f_toks:
        return False
    tail = final_query[len(spec_query) :].lower()
    if any(pivot in tail for pivot in ("instead", "except", "not ", "never", "without", "actually")):
        return False
    overlap = len(s_toks & f_toks) / len(f_toks)
    return overlap >= 0.72


@dataclass
class AnswerResult:
    parsed: ParsedAnswer
    ttft_ms: float
    total_ms: float
    speculative_hit: bool = False
    cache_read_tokens: int = 0
    cache_creation_tokens: int = 0
    backend: str = ""
    tier: str = "FAST"


@dataclass
class _SpeculativeSlot:
    query_en: str
    fast_task: asyncio.Task[AnswerResult]
    refine_task: Optional[asyncio.Task[AnswerResult]] = None
    callback_box: list[Optional[Callable[[ParsedAnswer, float], None]]] = field(default_factory=lambda: [None])
    latest_parsed: list[Optional[ParsedAnswer]] = field(default_factory=lambda: [None])


class AnswerEngine:
    """Two-tier streaming Speak-First English Answer Engine with Korean subtitle (`say_ko`)."""

    def __init__(
        self,
        *,
        provider: str = "gemini",
        model: str = "gemini-4-neon",
        fast_model: Optional[str] = "gemini-3.6-flash",
        enable_refine: bool = True,
        pinned_fact_sheet: str = "",
        harness: Optional[ContextHarness] = None,
        google_auth: Optional[AuthCredential] = None,
        anthropic_auth: Optional[AuthCredential] = None,
        api_key: str = "",
        base_url: str = DEFAULT_ANTHROPIC_BASE_URL,
    ) -> None:
        self.provider = provider
        self.model = model
        # If primary model is already a fast model (e.g. flash / haiku), don't double-run
        is_reasoning_model = any(k in model.lower() for k in ("neon", "hydrogen", "carbon", "pro", "sonnet"))
        self.fast_model = fast_model if (provider == "gemini" and is_reasoning_model and fast_model and fast_model != model) else model
        self.refine_model = model if (enable_refine and self.fast_model != model and provider == "gemini") else None

        self.pinned_fact_sheet = pinned_fact_sheet
        self.harness = harness
        self.google_auth = google_auth or AuthCredential(
            provider="google",
            mode="none",
            base_url=DEFAULT_GEMINI_BASE_URL,
        )
        self.anthropic_auth = anthropic_auth or AuthCredential(
            provider="anthropic",
            mode="api_key" if api_key else "none",
            secret=api_key,
            base_url=base_url.rstrip("/"),
        )
        self._spec: Optional[_SpeculativeSlot] = None
        self._active_refine_task: Optional[asyncio.Task[AnswerResult]] = None
        self._recent_openers: list[str] = []
        self._client = httpx.AsyncClient(
            http2=True,
            timeout=httpx.Timeout(connect=5.0, read=35.0, write=5.0, pool=5.0),
            limits=httpx.Limits(max_keepalive_connections=8, max_connections=16),
        )

    @property
    def _has_credentials(self) -> bool:
        return self.google_auth.is_valid or self.anthropic_auth.is_valid

    async def close(self) -> None:
        self.cancel_speculative()
        self.cancel_refinement()
        await self._client.aclose()

    def cancel_speculative(self) -> None:
        if self._spec is not None:
            if not self._spec.fast_task.done():
                self._spec.fast_task.cancel()
            if self._spec.refine_task and not self._spec.refine_task.done():
                self._spec.refine_task.cancel()
            self._spec = None

    def cancel_refinement(self) -> None:
        if self._active_refine_task is not None:
            if not self._active_refine_task.done():
                self._active_refine_task.cancel()
            self._active_refine_task = None

    def start_speculative(
        self,
        partial_en: str,
        *,
        hot_context: HotContext,
        recent_turns: list[str],
        speaker: str,
    ) -> None:
        if not self._has_credentials or not is_speculative_candidate(partial_en):
            return
        if self._spec is not None and speculative_matches_final(self._spec.query_en, partial_en):
            return
        self.cancel_speculative()

        cb_box: list[Optional[Callable[[ParsedAnswer, float], None]]] = [None]
        latest_box: list[Optional[ParsedAnswer]] = [None]

        def _spec_partial(parsed: ParsedAnswer, ttft: float) -> None:
            latest_box[0] = parsed
            cb = cb_box[0]
            if cb is not None:
                cb(parsed, ttft)

        fast_task = asyncio.create_task(
            self._stream_once(
                partial_en,
                model_override=self.fast_model,
                tier="FAST",
                hot_context=hot_context,
                recent_turns=recent_turns,
                speaker=speaker,
                force_card=False,
                on_partial=_spec_partial,
            )
        )
        fast_task.add_done_callback(lambda t: None if t.cancelled() else t.exception())

        refine_task: Optional[asyncio.Task[AnswerResult]] = None
        if self.refine_model:
            refine_task = asyncio.create_task(
                self._stream_once(
                    partial_en,
                    model_override=self.refine_model,
                    tier="NEON ★",
                    hot_context=hot_context,
                    recent_turns=recent_turns,
                    speaker=speaker,
                    force_card=False,
                    on_partial=None,
                )
            )
            refine_task.add_done_callback(lambda t: None if t.cancelled() else t.exception())

        self._spec = _SpeculativeSlot(
            query_en=partial_en,
            fast_task=fast_task,
            refine_task=refine_task,
            callback_box=cb_box,
            latest_parsed=latest_box,
        )

    def _record_opener(self, say: str) -> None:
        clean = say.strip()
        if not clean:
            return
        # Track the exact leading discourse marker / first 1-2 words for the entire session so
        # prefixes like "Honestly", "Actually", "You know", "To be fair" are never repeated!
        lower = clean.lower()
        known_markers = (
            "honestly", "actually", "you know", "to be fair", "to be honest",
            "looking back", "fair point", "good question", "got it", "i see",
            "well", "right", "so",
        )
        matched = next((m for m in known_markers if lower.startswith(m)), None)
        token = matched.title() if matched else " ".join(clean.split()[:2]).rstrip(",.!?")
        if token and token.lower() not in {o.lower() for o in self._recent_openers}:
            self._recent_openers.append(token)
            if len(self._recent_openers) > 16:
                self._recent_openers = self._recent_openers[-16:]

    async def commit_answer(
        self,
        final_en: str,
        *,
        hot_context: HotContext,
        recent_turns: list[str],
        speaker: str,
        force_card: bool = False,
        on_partial: Optional[Callable[[ParsedAnswer, float], None]] = None,
        on_refined: Optional[Callable[[AnswerResult], None]] = None,
    ) -> AnswerResult:
        t_commit = time.perf_counter()
        self.cancel_refinement()

        def _attach_refinement(task: asyncio.Task[AnswerResult]) -> None:
            self._active_refine_task = task

            def _done(t: asyncio.Task[AnswerResult]) -> None:
                if t.cancelled() or t.exception() is not None:
                    return
                res = t.result()
                if on_refined and not res.parsed.no_card and res.parsed.say:
                    on_refined(res)

            task.add_done_callback(_done)

        if not force_card and self._spec is not None and speculative_matches_final(self._spec.query_en, final_en):
            slot = self._spec
            self._spec = None
            first_reveal_ms: Optional[float] = None
            try:
                def _forward(parsed: ParsedAnswer, _raw_ttft: float) -> None:
                    nonlocal first_reveal_ms
                    if parsed.no_card or not parsed.say:
                        return
                    if first_reveal_ms is None:
                        first_reveal_ms = (time.perf_counter() - t_commit) * 1000
                    if on_partial:
                        on_partial(parsed, first_reveal_ms)

                slot.callback_box[0] = _forward
                if slot.latest_parsed[0] is not None:
                    _forward(slot.latest_parsed[0], 0.0)

                res = await slot.task if hasattr(slot, "task") else await slot.fast_task
                # Critical guard: never reuse a speculative `no_card` returned on an incomplete
                # mid-sentence partial if the finalized utterance actually asks a question!
                if res.parsed.no_card and _QUESTION_CUE_RE.search(final_en):
                    if slot.refine_task and not slot.refine_task.done():
                        slot.refine_task.cancel()
                    raise ValueError("stale_speculative_no_card")

                total_reveal_ms = (time.perf_counter() - t_commit) * 1000
                if on_partial and not res.parsed.no_card and res.parsed.say:
                    if first_reveal_ms is None:
                        first_reveal_ms = total_reveal_ms
                    on_partial(res.parsed, first_reveal_ms)

                if slot.refine_task and not res.parsed.no_card:
                    _attach_refinement(slot.refine_task)
                elif slot.refine_task and not slot.refine_task.done():
                    slot.refine_task.cancel()
                if not res.parsed.no_card and res.parsed.say:
                    self._record_opener(res.parsed.say)

                return AnswerResult(
                    parsed=res.parsed,
                    ttft_ms=first_reveal_ms if first_reveal_ms is not None else total_reveal_ms,
                    total_ms=total_reveal_ms,
                    speculative_hit=True,
                    cache_read_tokens=res.cache_read_tokens,
                    cache_creation_tokens=res.cache_creation_tokens,
                    backend=res.backend,
                    tier=res.tier,
                )
            except (asyncio.CancelledError, Exception):
                if slot.refine_task and not slot.refine_task.done():
                    slot.refine_task.cancel()

        self.cancel_speculative()

        # Launch Tier 2 Neon refinement in parallel with Tier 1 Fast Opener
        if self.refine_model and on_refined and self._has_credentials:
            ref_task = asyncio.create_task(
                self._stream_once(
                    final_en,
                    model_override=self.refine_model,
                    tier="NEON ★",
                    hot_context=hot_context,
                    recent_turns=recent_turns,
                    speaker=speaker,
                    force_card=force_card,
                    on_partial=None,
                )
            )
            _attach_refinement(ref_task)

        fast_res = await self._stream_once(
            final_en,
            model_override=self.fast_model,
            tier="FAST" if self.refine_model else ("NEON ★" if "neon" in self.fast_model else "LIVE"),
            hot_context=hot_context,
            recent_turns=recent_turns,
            speaker=speaker,
            force_card=force_card,
            on_partial=on_partial,
        )
        if fast_res.parsed.no_card:
            self.cancel_refinement()
        elif fast_res.parsed.say:
            self._record_opener(fast_res.parsed.say)
        return fast_res

    async def _stream_once(
        self,
        question_en: str,
        *,
        model_override: str,
        tier: str,
        hot_context: HotContext,
        recent_turns: list[str],
        speaker: str,
        force_card: bool,
        on_partial: Optional[Callable[[ParsedAnswer, float], None]],
    ) -> AnswerResult:
        if not self._has_credentials:
            raise RuntimeError(
                "No live Google or Anthropic credentials configured — run `rikugan auth status` or `rikugan auth login google`."
            )

        user_msg = build_structured_answer_user_message(
            question_en,
            hot_context=hot_context,
            recent_turns=recent_turns,
            speaker=speaker,
            force_card=force_card,
            recent_openers=self._recent_openers,
            harness=self.harness,
        )

        if self.provider == "gemini" and self.google_auth.is_valid:
            try:
                # For fast Tier-1 cards, run 5-way parallel fan-out:
                #   QUICK opener (~0.6-0.9s) || YES || NO || ASK || NEXT_Q (~1.4s total wall time!)
                if tier in ("FAST", "LIVE") and "flash" in model_override.lower():
                    return await self._parallel_fanout_gemini(
                        question_en,
                        user_msg=user_msg,
                        hot_context=hot_context,
                        recent_turns=recent_turns,
                        speaker=speaker,
                        model=model_override,
                        tier="3-SET ⚡",
                        on_partial=on_partial,
                    )
                res = await self._stream_gemini(user_msg, model=model_override, tier=tier, on_partial=on_partial)
                if not res.parsed.no_card and not res.parsed.stage:
                    lock = detect_active_project(recent_turns, question_en, harness=self.harness)
                    st = detect_interview_stage(recent_turns, question_en, active_lock=lock)
                    res.parsed.stage = st.name
                    if not res.parsed.next_q and st.predicted_followups:
                        res.parsed.next_q = st.predicted_followups[0]
                return res
            except Exception:
                if self.anthropic_auth.is_valid:
                    return await self._stream_anthropic(user_msg, model="claude-haiku-5-5", tier="FALLBACK", on_partial=on_partial)
                raise

        if self.anthropic_auth.is_valid:
            return await self._stream_anthropic(user_msg, model=model_override, tier=tier, on_partial=on_partial)

        return await self._stream_gemini(user_msg, model=model_override, tier=tier, on_partial=on_partial)

    async def _parallel_fanout_gemini(
        self,
        question_en: str,
        *,
        user_msg: str,
        hot_context: HotContext,
        recent_turns: list[str],
        speaker: str,
        model: str,
        tier: str,
        on_partial: Optional[Callable[[ParsedAnswer, float], None]],
    ) -> AnswerResult:
        """4-way concurrent Gemini fan-out: instant QUICK opener (~0.6-0.9s) + parallel YES || NO || ASK (~1.4s wall)."""
        t0 = time.perf_counter()
        url = f"{self.google_auth.base_url}/models/{model}:generateContent"
        headers = self.google_auth.google_headers()
        thinking_cfg = {"thinkingLevel": "MINIMAL"} if "lite" in model.lower() else {"thinkingBudget": 0}

        banned_str = ", ".join(self._recent_openers[-8:]) if self._recent_openers else "Got it, Honestly"
        recent_block = "\n".join(recent_turns[-10:]) if recent_turns else "(Opening turn)"
        active_lock = detect_active_project(recent_turns, question_en, harness=self.harness)
        stage = detect_interview_stage(recent_turns, question_en, active_lock=active_lock)
        interviewer_label = speaker.strip() if speaker and speaker.strip() else "the interviewer"
        repeat_req = is_repeat_request(question_en)
        confirm_assist = is_confirmation_assist(question_en) and not repeat_req
        qa_prompt = is_candidate_qa_prompt(question_en)
        mode_blocks: list[str] = [
            f"[INTERVIEW STAGE: {stage.name} | VALUES: {stage.values_focus}]\n"
            f"Flow: {stage.flow_directive}\n"
            f"Contribution Bridge: {stage.contribution_bridge}"
        ]
        if stage.predicted_followups:
            mode_blocks.append(
                "[LIKELY NEXT FOLLOW-UP CANDIDATES]\n"
                + "\n".join(f"- {fq}" for fq in stage.predicted_followups)
            )
        if repeat_req:
            mode_blocks.append(
                "[REPEAT RECOVERY — DO NOT SWITCH PROJECTS]\n"
                "The interviewer missed the candidate's last sentence! Restate ONLY what the candidate was just trying to say in ONE slow, ultra-clear <=15-word sentence with simple everyday words."
            )
        if active_lock:
            mode_blocks.append(
                f"[ACTIVE TOPIC LOCK — DO NOT DRIFT]\n"
                f"Active project: {active_lock.name}\n"
                f"Boundary: {active_lock.fact_guard}\n"
                f"Rule: Stay 100% locked on {active_lock.name} and name it up front; NEVER jump to an unrelated project unless the interviewer explicitly names another project."
            )
        if confirm_assist:
            mode_blocks.append(
                "[ASSIST EXPANSION]\n"
                "The interviewer warmly paraphrased your point! Confirm in <=5 words and attach ONE crisp 12-word concrete customer/project proof instead of a dead-end 'Yeah, that's right.'"
            )
        if qa_prompt:
            asked = extract_candidate_questions(recent_turns)
            asked_str = f" Already asked: {' | '.join(asked[-3:])}." if asked else ""
            mode_blocks.append(
                f"[REVERSE-QA DEPTH]\n"
                f"Offer a FRESH, unasked engineering question calibrated to the interviewer's role and loaded company context.{asked_str}"
            )
        lock_block = ("\n\n".join(mode_blocks) + "\n\n") if mode_blocks else ""
        short_ctx = (
            f"{lock_block}"
            f"[HOT EVIDENCE]\n{hot_context.format_for_prompt(1000)}\n\n"
            f"[RECENT (last 10 turns)]\n{recent_block}\n\n"
            f"[BANNED OPENERS]\n{banned_str}\n\n"
            f"[CURRENT {speaker} UTTERANCE]\n{question_en.strip()}"
        )
        full_sys_facts = f"[PINNED FACT SHEET]\n{self.pinned_fact_sheet}"

        voice_rules = (
            "SPOKEN VOICE (WARM, BREATHABLE, ANTI-SLUR COLLEAGUE — EASY TO SPEAK CLEARLY ON ZOOM):\n"
            "- Sound like a smart, warm, grounded future teammate chatting naturally on Zoom — polite, flexible, low-ego, and easy to trust.\n"
            "- BREATHABLE PACE & ANTI-SLUR RULE: Keep every sentence <=15 words with natural comma pauses; pack AT MOST 1-2 proper nouns per sentence so pronunciation never slurs aloud. Prefer crisp everyday words ('main blocker', 'hard check in code', 'blocks bad outputs', 'builds trust') over tongue-twisters.\n"
            "- NEVER use stiff corporate/essay phrasing ('aligns with my core ambition', 'deterministic framework', 'facilitate', 'empirical', 'utilize', 'ensure compliance', 'suboptimal').\n"
            "- DO use natural warm everyday English with contractions ('I'd', 'I've', 'that's', 'we'd') and flexible human bridges ('That's a really fair question', 'To be totally transparent', 'depending on what the team needs', 'ran into', 'stepped back', 'ended up').\n"
            "- STRICT: NO em-dashes or en-dashes, NO 'Got it', NO banned openers; ground EVERY fact strictly in the Fact Sheet or Hot Evidence; NEVER invent numbers.\n"
            "- CROSS-PROJECT ENTITY BOUNDARY: NEVER blend facts, stacks, or metrics across different projects! If [ACTIVE TOPIC LOCK] is present, stay 100% on that project.\n"
            "- STRICT KOREAN SCRIPT: In ko/quick_ko fields output ONLY natural Korean (해요체) + necessary English tech terms. NEVER mix unrelated foreign words.\n"
        )
        quick_sys = (
            f"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.\n"
            f"{voice_rules}"
            "Write ONE warm, natural, flexible opening line (<=14 words) that buys 2 seconds gracefully like a likable senior teammate thinking aloud.\n"
            'Output compact JSON ONLY: {"quick":"<1 warm natural spoken English opener <=14 words>","quick_ko":"<자연스럽고 부드러운 한 줄 한국어 뜻 (해요체)>"}'
        )
        yes_sys = (
            f"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.\n"
            f"{voice_rules}"
            "Generate the strongest AFFIRMATIVE spoken answer strictly following B->C->D->R + Contribution Bridge: "
            "(B) business stakes -> (C) customer/stakeholder alignment -> (D) concrete technical depth/guardrail -> (R) verified outcome & how this helps the target team in L2 context. "
            "Keep locked on ONE project if [ACTIVE TOPIC LOCK] is present.\n"
            f"{full_sys_facts}\n"
            'Output compact JSON ONLY: {"text":"<1-2 warm, natural spoken English sentences <=26 words>","ko":"<자연스럽고 부드러운 한국어 뜻 (해요체)>","points":["<B->C or D->R concrete proof <=13 words>","<target-team contribution angle or verified metric <=13 words>"],"recommended":"yes|no|ask"}'
        )
        no_sys = (
            f"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.\n"
            f"{voice_rules}"
            "Generate a DISTINCT, warm, candid, low-ego boundary, honest trade-off, or gentle flexible pushback ON THE SAME TOPIC — NEVER repeat the positive pitch and NEVER sound defensive or rigid! Use warm human phrasing like 'To be totally transparent, ...', 'The real trade-off there is...', 'I'd gently push back there, just because...'.\n"
            f"{full_sys_facts}\n"
            'Output compact JSON ONLY: {"text":"<1-2 warm candid low-ego spoken English sentences <=24 words>","ko":"<자연스럽고 부드러운 한국어 뜻 (해요체)>"}'
        )
        ask_sys = (
            f"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.\n"
            f"{voice_rules}"
            "Ask ONE warm, sharp, role-calibrated clarifying or probing question back that shows ownership and customer obsession.\n"
            'Output compact JSON ONLY: {"text":"<1 warm natural spoken English question <=15 words>","ko":"<자연스럽고 부드러운 한국어 뜻 (해요체)>"}'
        )
        next_sys = (
            f"You are a real-time interview strategist coaching the candidate from [PINNED FACT SHEET] live with {interviewer_label}.\n"
            f"{voice_rules}"
            "Predict the SINGLE most likely immediate follow-up question the interviewer will ask right after this turn "
            "(grounded in the active project, interview stage, and loaded company rubric), "
            "AND draft ONE crisp <=18-word B->C->D->R spoken English answer grounded strictly in [PINNED FACT SHEET].\n"
            f"{full_sys_facts}\n"
            'Output compact JSON ONLY: {"next_q":"<most likely next interviewer follow-up <=16 words>","next_q_ko":"<예상 꼬리질문 한국어>","next_a":"<1 crisp spoken English answer <=18 words>","next_a_ko":"<예상 답변 한국어 뜻 (해요체)>"}'
        )

        async def _call_json(sys_prompt: str, content_msg: str, max_tok: int) -> dict:
            payload = {
                "systemInstruction": {"parts": [{"text": sys_prompt}]},
                "contents": [{"role": "user", "parts": [{"text": content_msg}]}],
                "generationConfig": {
                    "temperature": 0.25,
                    "maxOutputTokens": max_tok,
                    "responseMimeType": "application/json",
                    "thinkingConfig": thinking_cfg,
                },
            }
            resp = await self._client.post(url, headers=headers, json=payload)
            resp.raise_for_status()
            data = resp.json()
            txt = "".join(
                p.get("text", "")
                for c in data.get("candidates", [])
                for p in c.get("content", {}).get("parts", [])
                if not p.get("thought")
            ).strip()
            try:
                return json.loads(txt)
            except json.JSONDecodeError:
                # Fallback salvage via partial JSON parser
                p = parse_speak_first(txt)
                return {
                    "quick": p.quick or p.say,
                    "quick_ko": p.quick_ko or p.say_ko,
                    "text": p.yes or p.say or p.no or p.ask,
                    "ko": p.yes_ko or p.say_ko or p.no_ko or p.ask_ko,
                    "points": p.points,
                    "recommended": p.recommended,
                }

        quick_task = asyncio.create_task(_call_json(quick_sys, short_ctx, 120))
        yes_task = asyncio.create_task(_call_json(yes_sys, user_msg, 300))
        no_task = asyncio.create_task(_call_json(no_sys, user_msg, 240))
        ask_task = asyncio.create_task(_call_json(ask_sys, short_ctx, 150))
        next_task = asyncio.create_task(_call_json(next_sys, short_ctx, 240))

        ttft_ms: Optional[float] = None
        quick_en = ""
        quick_ko = ""
        try:
            q_obj = await quick_task
            quick_en = _strip_slop_dashes(str(q_obj.get("quick") or q_obj.get("text") or ""))
            quick_ko = sanitize_spoken_ko(str(q_obj.get("quick_ko") or q_obj.get("ko") or ""))
            if quick_en:
                ttft_ms = (time.perf_counter() - t0) * 1000
                if on_partial:
                    on_partial(
                        ParsedAnswer(
                            say=quick_en,
                            say_ko=quick_ko,
                            quick=quick_en,
                            quick_ko=quick_ko,
                            recommended="yes",
                        ),
                        ttft_ms,
                    )
        except Exception:
            pass

        yes_obj, no_obj, ask_obj, next_obj = await asyncio.gather(
            yes_task, no_task, ask_task, next_task, return_exceptions=True
        )
        y = yes_obj if isinstance(yes_obj, dict) else {}
        n = no_obj if isinstance(no_obj, dict) else {}
        a = ask_obj if isinstance(ask_obj, dict) else {}
        nx = next_obj if isinstance(next_obj, dict) else {}

        yes_en = _strip_slop_dashes(str(y.get("text") or ""))
        yes_ko = sanitize_spoken_ko(str(y.get("ko") or ""))
        no_en = _strip_slop_dashes(str(n.get("text") or ""))
        no_ko = sanitize_spoken_ko(str(n.get("ko") or ""))
        ask_en = _strip_slop_dashes(str(a.get("text") or ""))
        ask_ko = sanitize_spoken_ko(str(a.get("ko") or ""))
        next_q = _strip_slop_dashes(str(nx.get("next_q") or "")) or (stage.predicted_followups[0] if stage.predicted_followups else "")
        next_q_ko = sanitize_spoken_ko(str(nx.get("next_q_ko") or ""))
        next_a = _strip_slop_dashes(str(nx.get("next_a") or ""))
        next_a_ko = sanitize_spoken_ko(str(nx.get("next_a_ko") or ""))
        pts = [_strip_slop_dashes(str(pt)) for pt in (y.get("points") or []) if str(pt).strip()][:3]
        rec = str(y.get("recommended") or "yes").strip().lower()
        if rec not in ("yes", "no", "ask"):
            rec = "yes"

        stance_map = {"yes": (yes_en, yes_ko), "no": (no_en, no_ko), "ask": (ask_en, ask_ko)}
        if qa_prompt and ask_en and not yes_en:
            rec = "ask"
        primary_en, primary_ko = stance_map.get(rec, ("", ""))
        if not primary_en:
            for cand_en, cand_ko in ((yes_en, yes_ko), (ask_en, ask_ko), (no_en, no_ko), (quick_en, quick_ko)):
                if cand_en:
                    primary_en, primary_ko = cand_en, cand_ko
                    break

        total_ms = (time.perf_counter() - t0) * 1000
        final_parsed = ParsedAnswer(
            say=primary_en,
            say_ko=primary_ko,
            quick=quick_en,
            quick_ko=quick_ko,
            recommended=rec,
            yes=yes_en,
            yes_ko=yes_ko,
            no=no_en,
            no_ko=no_ko,
            ask=ask_en,
            ask_ko=ask_ko,
            stage=stage.name,
            next_q=next_q,
            next_q_ko=next_q_ko,
            next_a=next_a,
            next_a_ko=next_a_ko,
            points=pts,
            no_card=False,
        )
        return AnswerResult(
            parsed=final_parsed,
            ttft_ms=ttft_ms if ttft_ms is not None else total_ms,
            total_ms=total_ms,
            speculative_hit=False,
            backend=f"gemini:{model}:5x-parallel",
            tier=tier,
        )

    async def _stream_gemini(
        self,
        user_msg: str,
        *,
        model: str,
        tier: str,
        on_partial: Optional[Callable[[ParsedAnswer, float], None]],
    ) -> AnswerResult:
        t0 = time.perf_counter()
        ttft_ms: Optional[float] = None
        acc: list[str] = []
        cache_read = 0

        url = f"{self.google_auth.base_url}/models/{model}:streamGenerateContent?alt=sse"
        system_full = f"{ANSWER_SYSTEM_BASE}\n\n[PINNED FACT SHEET]\n{self.pinned_fact_sheet}"

        gen_cfg: dict = {"maxOutputTokens": 1800, "temperature": 0.2}
        model_l = model.lower()
        if any(k in model_l for k in ("neon", "hydrogen", "carbon", "gemini-4")):
            gen_cfg["thinkingConfig"] = {"thinkingLevel": "LOW"}
        elif "lite" in model_l:
            gen_cfg["thinkingConfig"] = {"thinkingLevel": "MINIMAL"}
        elif "flash" in model_l:
            gen_cfg["thinkingConfig"] = {"thinkingBudget": 0}

        payload = {
            "systemInstruction": {"parts": [{"text": system_full}]},
            "contents": [{"role": "user", "parts": [{"text": user_msg}]}],
            "generationConfig": gen_cfg,
        }
        headers = self.google_auth.google_headers()

        async with self._client.stream("POST", url, headers=headers, json=payload) as resp:
            resp.raise_for_status()
            async for line in resp.aiter_lines():
                if not line.startswith("data: "):
                    continue
                raw = line[6:].strip()
                if not raw or raw == "[DONE]":
                    continue
                try:
                    ev = json.loads(raw)
                except json.JSONDecodeError:
                    continue
                usage = ev.get("usageMetadata")
                if usage:
                    cache_read = int(usage.get("cachedContentTokenCount", 0) or 0)
                for cand in ev.get("candidates", []):
                    for part in cand.get("content", {}).get("parts", []):
                        if part.get("thought"):
                            continue
                        chunk = part.get("text", "")
                        if chunk:
                            acc.append(chunk)
                            parsed = parse_speak_first("".join(acc))
                            if parsed.no_card:
                                continue
                            if parsed.say:
                                if ttft_ms is None:
                                    ttft_ms = (time.perf_counter() - t0) * 1000
                                if on_partial:
                                    on_partial(parsed, ttft_ms)

        total_ms = (time.perf_counter() - t0) * 1000
        final_parsed = parse_speak_first("".join(acc))
        return AnswerResult(
            parsed=final_parsed,
            ttft_ms=ttft_ms if ttft_ms is not None else total_ms,
            total_ms=total_ms,
            speculative_hit=False,
            cache_read_tokens=cache_read,
            backend=f"gemini:{model}",
            tier=tier,
        )

    async def _stream_anthropic(
        self,
        user_msg: str,
        *,
        model: str,
        tier: str,
        on_partial: Optional[Callable[[ParsedAnswer, float], None]],
    ) -> AnswerResult:
        t0 = time.perf_counter()
        ttft_ms: Optional[float] = None
        acc: list[str] = []
        cache_read = 0
        cache_create = 0

        payload = {
            "model": model,
            "max_tokens": 560,
            "stream": True,
            "thinking": {"type": "disabled"},
            "system": [
                {"type": "text", "text": ANSWER_SYSTEM_BASE},
                {
                    "type": "text",
                    "text": f"[PINNED FACT SHEET]\n{self.pinned_fact_sheet}",
                    "cache_control": {"type": "ephemeral"},
                },
            ],
            "messages": [{"role": "user", "content": user_msg}],
        }
        headers = self.anthropic_auth.anthropic_headers()

        async with self._client.stream(
            "POST", f"{self.anthropic_auth.base_url}/messages", headers=headers, json=payload
        ) as resp:
            resp.raise_for_status()
            async for line in resp.aiter_lines():
                if not line.startswith("data: "):
                    continue
                raw = line[6:].strip()
                if not raw or raw == "[DONE]":
                    continue
                try:
                    ev = json.loads(raw)
                except json.JSONDecodeError:
                    continue
                etype = ev.get("type")
                if etype == "message_start":
                    usage = ev.get("message", {}).get("usage", {})
                    cache_read = int(usage.get("cache_read_input_tokens", 0) or 0)
                    cache_create = int(usage.get("cache_creation_input_tokens", 0) or 0)
                elif etype == "content_block_delta":
                    delta = ev.get("delta", {})
                    if delta.get("type") == "text_delta":
                        chunk = delta.get("text", "")
                        if chunk:
                            acc.append(chunk)
                            parsed = parse_speak_first("".join(acc))
                            if parsed.no_card:
                                continue
                            if parsed.say:
                                if ttft_ms is None:
                                    ttft_ms = (time.perf_counter() - t0) * 1000
                                if on_partial:
                                    on_partial(parsed, ttft_ms)

        total_ms = (time.perf_counter() - t0) * 1000
        final_parsed = parse_speak_first("".join(acc))
        return AnswerResult(
            parsed=final_parsed,
            ttft_ms=ttft_ms if ttft_ms is not None else total_ms,
            total_ms=total_ms,
            speculative_hit=False,
            cache_read_tokens=cache_read,
            cache_creation_tokens=cache_create,
            backend=f"anthropic:{model}",
            tier=tier,
        )

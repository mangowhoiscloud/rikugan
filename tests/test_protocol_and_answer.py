from rikugan.answer_engine import is_answerable_turn, is_speculative_candidate, speculative_matches_final
from rikugan.asr_engine import parse_kixlab_realtime_event
from rikugan.protocol import parse_partial_card_json, parse_speak_first


def test_parse_partial_card_json_incremental_and_no_card():
    # Incomplete mid-stream JSON: say should be populated before closing quote/brace
    partial = '{"say":"On Eco2, I cut p99 latency from 480ms to 120ms'
    p1 = parse_partial_card_json(partial)
    assert p1.no_card is False
    assert p1.say == "On Eco2, I cut p99 latency from 480ms to 120ms"
    assert p1.points == []

    # Complete JSON card with points and ask
    full = '{"say":"On Eco2, I resolved Kafka backpressure.","points":["Cut p99 480ms to 120ms","Handled VU1000"],"ask":"Are you using PgBouncer?"}'
    p2 = parse_speak_first(full)
    assert p2.no_card is False
    assert p2.say == "On Eco2, I resolved Kafka backpressure."
    assert p2.points == ["Cut p99 480ms to 120ms", "Handled VU1000"]
    assert p2.ask == "Are you using PgBouncer?"

    # Smooth no_card bailout on incomplete monologue
    skip = parse_speak_first('{"no_card": true}')
    assert skip.no_card is True
    assert skip.say == ""


def test_parse_speak_first_streaming_format():
    raw = """SAY: I resolved Kafka backpressure on Eco2 by adding bounded async queues and PgBouncer pooling.
POINTS:
- Cut p99 latency from 480ms to 120ms at VU1000
- Eliminated PostgreSQL connection pool exhaustion under burst load
ASK: Are you running high-fanout consumers on a shared Postgres cluster?"""
    parsed = parse_speak_first(raw)
    assert "Eco2" in parsed.say
    assert len(parsed.points) == 2
    assert "480ms to 120ms" in parsed.points[0]
    assert parsed.ask.endswith("?")


def test_speculative_matching_and_pivot_rejection():
    spec = "Tell me about a time you handled Kafka consumer backpressure"
    final_same = "Tell me about a time you handled Kafka consumer backpressure in production?"
    final_pivot = "Tell me about a time you handled Kafka consumer backpressure, actually never mind, tell me about frontend CSS instead?"
    assert is_speculative_candidate(spec)
    assert speculative_matches_final(spec, final_same)
    assert not speculative_matches_final(spec, final_pivot)


def test_chitchat_filter():
    assert not is_answerable_turn("Okay, sounds good.")
    assert not is_answerable_turn("Yeah.")
    assert is_answerable_turn("Can you explain how you reduced latency in that service?")


def test_kixlab_realtime_event_contract():
    assert parse_kixlab_realtime_event({"type": "session.input_transcript.delta", "delta": "How did you"}) == ("How did you", None)
    assert parse_kixlab_realtime_event({"type": "session.output_transcript.delta", "delta": "어떻게"}) == (None, "어떻게")
    assert parse_kixlab_realtime_event({"type": "session.created"}) == (None, None)


def test_parse_three_branch_yes_no_ask_streaming_and_recommended():
    # Partial stream: yes is populated mid-stream before closing brace
    partial = '{"recommended":"no","yes":"We can ship a lightweight check in week one'
    p1 = parse_speak_first(partial)
    assert p1.recommended == "no"
    assert p1.yes == "We can ship a lightweight check in week one"
    # Even while "no" hasn't streamed yet, backward-compatible `say` falls back to `yes`
    assert p1.say == "We can ship a lightweight check in week one"

    # Full 3-branch JSON with em-dash slop stripping and recommended="no"
    full = (
        '{"recommended":"no",'
        '"yes":"Yes, we can ship a quick smoke check first.",'
        '"yes_ko":"네, 먼저 가벼운 스모크 체크로 빠르게 배포할 수 있습니다.",'
        '"no":"I would push back on skipping evals — one prompt tweak broke 25 tasks on tau-2-bench.",'
        '"no_ko":"평가를 생략하는 건 반대합니다, 프롬프트 수정 하나로 25개가 깨졌거든요.",'
        '"ask":"What failure cost matters most for this Korean pilot?",'
        '"ask_ko":"이번 한국 파일럿에서 가장 치명적인 실패 비용은 무엇인가요?",'
        '"points":["GEODE tau-2-bench: 22 fixed, 25 broken","Rejected change before release"]}'
    )
    p2 = parse_speak_first(full)
    assert p2.no_card is False
    assert p2.recommended == "no"
    assert "—" not in p2.no
    assert p2.say == p2.no
    assert p2.say_ko == p2.no_ko
    assert p2.yes == "Yes, we can ship a quick smoke check first."
    assert p2.ask == "What failure cost matters most for this Korean pilot?"
    assert p2.ask_ko == "이번 한국 파일럿에서 가장 치명적인 실패 비용은 무엇인가요?"
    assert len(p2.points) == 2


def test_active_topic_lock_prevents_drift_dynamically_from_harness(tmp_path):
    from rikugan.context_harvester import ContextHarvester, HotContext
    from rikugan.prompt_injector import (
        build_structured_answer_user_message,
        detect_active_project,
    )

    # Zero hardcoded projects: harness dynamically indexes whatever projects exist in the user's folder
    resume = tmp_path / "00-resume.md"
    resume.write_text(
        "# Candidate Resume\n\n"
        "### Atlas — Multi-Region Translation Pipeline\n"
        "Built deterministic glossary hard-veto gate and fixed temp-path worker collisions across 200 stalled drafts.\n\n"
        "### GEODE — Autonomous Execution Agent Harness\n"
        "Built full-suite regression gate across 228 benchmark tasks rejecting edits with hidden regressions.\n\n"
        "### StreamWatch — Live Stream Observability\n"
        "Built HTTP probe monitoring and 5-minute MTTD alerts for media streams.\n",
        encoding="utf-8",
    )
    harvester = ContextHarvester.from_paths([tmp_path])
    harness = harvester.harness

    recent = [
        "Elena Chen: I see you have listed Atlas and GEODE.",
        "Candidate (me): Atlas is our multi-region translation pipeline.",
        "Candidate (me): I added a deterministic glossary gate and fixed temp-path worker collisions.",
    ]

    for followup in (
        "Sorry, could you repeat that? I did not quite catch you.",
        "Which project are you talking about for this?",
        "Okay, maybe let's take it from the top, what challenges did you face?",
    ):
        lock = detect_active_project(recent, followup, harness=harness)
        assert lock is not None
        assert lock.name == "Atlas"
        assert lock.is_followup is True

        msg = build_structured_answer_user_message(
            followup,
            hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
            recent_turns=recent,
            speaker="Elena Chen",
            force_card=True,
            harness=harness,
        )
        assert "active_topic_lock: Atlas" in msg
        assert "ACTIVE TOPIC LOCK (Atlas)" in msg
        assert "ENTITY BOUNDARY GUARD:" in msg
        assert "DIVERSIFY PROOF:" not in msg

    # Explicit pivot by interviewer cleanly switches the lock
    pivot_lock = detect_active_project(recent, "Now tell me about your GEODE regression work.", harness=harness)
    assert pivot_lock is not None
    assert pivot_lock.name == "GEODE"

    # ContextHarvester stays anchored on Atlas chunks via active_topic_hint even on empty-topic repeat query
    lock = detect_active_project(recent, "Sorry, could you repeat that?", harness=harness)
    assert lock is not None
    hot = harvester.harvest("Sorry, could you repeat that?", recent_turns=recent, top_k=1, active_topic_hint=lock.search_hint)
    assert len(hot.chunks) == 1
    assert "Atlas" in hot.chunks[0][0].section


def test_repeat_recovery_assist_expansion_reverse_qa_and_ko_sanitizer(tmp_path):
    from rikugan.context_harvester import ContextHarvester, HotContext
    from rikugan.prompt_injector import (
        build_structured_answer_user_message,
        is_candidate_qa_prompt,
        is_confirmation_assist,
        is_repeat_request,
    )
    from rikugan.protocol import sanitize_spoken_ko
    from rikugan.session_memory import SessionMemoryStore

    (tmp_path / "resume.md").write_text(
        "### Atlas — Translation Pipeline\nBuilt deterministic glossary hard-veto gate for enterprise localization.\n",
        encoding="utf-8",
    )
    harvester = ContextHarvester.from_paths([tmp_path])

    # 1. Foreign slip & XML tag sanitizer
    assert "wirklich" not in sanitize_spoken_ko("오늘 시간 내주셔서 wirklich 감사해요 <en>test</en>")
    assert "정말 감사해요" in sanitize_spoken_ko("오늘 시간 내주셔서 wirklich 감사해요")
    assert "<en>" not in sanitize_spoken_ko("<en>hello</en> 안녕하세요")

    # 2. SessionMemoryStore persistence & speaker isolation
    store = SessionMemoryStore(path=tmp_path / "mem.json")
    turns = [
        "Elena Chen · Horizon AI: Hi there, walk me through your background.",
        "Candidate (me): I built Atlas with a glossary hard-veto gate.",
        "Elena Chen · Horizon AI: Tell me about customer facing work.",
        "Candidate (me): Customer experience is the bottleneck for enterprise agents.",
        "Candidate (me): I want to know about the hiring process of Horizon AI.",
    ]
    store.save("Elena Chen · Horizon AI", turns)
    assert store.load_if_recent("Elena Chen · Horizon AI") == turns
    assert store.load_if_recent("Other Recruiter") == []

    # 3. Repeat Recovery Mode
    assert is_repeat_request("Sorry, could you repeat that? Not a problem, but...")
    msg_rep = build_structured_answer_user_message(
        "Sorry, could you repeat that? Not a problem, but...",
        hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
        recent_turns=turns,
        speaker="Elena Chen · Horizon AI",
        force_card=True,
        harness=harvester.harness,
    )
    assert "REPEAT_RECOVERY" in msg_rep
    assert "REPEAT RECOVERY MODE:" in msg_rep
    assert "ACTIVE TOPIC LOCK (Atlas)" in msg_rep

    # 4. Assist Expansion Directive
    assert is_confirmation_assist("Got it, so you prefer directly with the customer, right?")
    msg_assist = build_structured_answer_user_message(
        "Got it, so you prefer directly with the customer, right?",
        hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
        recent_turns=turns,
        speaker="Elena Chen · Horizon AI",
        force_card=True,
        harness=harvester.harness,
    )
    assert "ASSIST_EXPANSION" in msg_assist
    assert "ASSIST EXPANSION DIRECTIVE:" in msg_assist

    # 5. Reverse-QA Depth Directive with full-history question tracking
    assert is_candidate_qa_prompt("All right. Any other questions I can help to answer?")
    long_turns = [f"Elena Chen · Horizon AI: Earlier question number {i} about systems" for i in range(12)] + turns
    msg_qa = build_structured_answer_user_message(
        "All right. Any other questions I can help to answer?",
        hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
        recent_turns=long_turns,
        speaker="Elena Chen · Horizon AI",
        force_card=True,
        harness=harvester.harness,
    )
    assert "REVERSE_QA_DEPTH" in msg_qa
    assert "hiring process" in msg_qa
    assert "[CONVERSATION MEMORY (full session)]" in msg_qa
    assert "earlier_interviewer_topics:" in msg_qa


def test_stage_detection_contribution_bridge_and_next_q_parsing(tmp_path):
    from rikugan.context_harvester import ContextHarvester, HotContext
    from rikugan.prompt_injector import (
        build_structured_answer_user_message,
        detect_active_project,
        detect_interview_stage,
    )

    (tmp_path / "resume.md").write_text(
        "### Atlas — Translation Pipeline\nBuilt deterministic glossary hard-veto gate and UI controls.\n",
        encoding="utf-8",
    )
    harvester = ContextHarvester.from_paths([tmp_path])

    # 1. Partial & complete JSON parsing of next_q / next_a / stage with sanitization
    raw = (
        '{"recommended":"yes",'
        '"yes":"On Atlas, I turned banned-word rules into a hard code gate.",'
        '"yes_ko":"Atlas에서 금지어 규칙을 코드의 하드 게이트로 만들었어요.",'
        '"no":"To be upfront, prompt tuning alone still let banned words slip.",'
        '"no_ko":"솔직히 프롬프트 튜닝만으로는 금지어가 여전히 빠져나갔어요.",'
        '"ask":"How do your pilots separate policy checks from tone?",'
        '"ask_ko":"파일럿에서는 정책 검사와 톤을 어떻게 분리하시나요?",'
        '"points":["Client lead aligned via Next.js UI","Deterministic policy gate before LLM"],'
        '"stage":"PROJECT_DEEP_DIVE",'
        '"next_q":"Why add a hard gate in code — instead of tuning the judge?",'
        '"next_q_ko":"왜 judge를 튜닝하지 않고 코드 게이트를 넣었나요?",'
        '"next_a":"Policy rules cannot compete with tone inside a weighted average.",'
        '"next_a_ko":"정책 규칙은 가중 평균 안에서 톤과 경쟁하면 안 돼요."}'
    )
    parsed = parse_speak_first(raw)
    assert parsed.stage == "PROJECT_DEEP_DIVE"
    assert "—" not in parsed.next_q
    assert "hard gate in code" in parsed.next_q
    assert parsed.next_a.startswith("Policy rules")
    assert parsed.next_a_ko.endswith("안 돼요.")

    # 2. Deterministic stage classification across all interview rounds
    turns = [
        "Interviewer: Hi, walk me through your background.",
        "Candidate (me): I built Atlas with a glossary hard-veto gate.",
    ]
    st_sd = detect_interview_stage(turns, "How would you design a customer refund agent that handles payment API timeouts and prompt injection?")
    assert st_sd.name == "SYSTEM_DESIGN"
    assert "idempotency" in st_sd.flow_directive.lower()
    assert any("times out" in q.lower() for q in st_sd.predicted_followups)

    st_pbr = detect_interview_stage(turns, "In this review round, what breaks first in production and what would you harden?")
    assert st_pbr.name == "PLAN_BUILD_REVIEW"
    assert any("10x" in q.lower() or "harden" in q.lower() for q in st_pbr.predicted_followups)

    st_cust = detect_interview_stage(turns, "This role is 30 to 40 percent customer-facing. How do you handle stakeholder pushback?")
    assert st_cust.name == "CUSTOMER_ALIGNMENT"
    assert "stakeholders" in st_cust.contribution_bridge.lower()

    st_why = detect_interview_stage(turns, "Why this role, and what drew you to our founding team?")
    assert st_why.name == "WHY_COMPANY"

    # 3. Project deep dive inherits active project lock + dynamic project-specific follow-ups
    lock = detect_active_project(turns, "Tell me more about the challenges you faced there.", harness=harvester.harness)
    assert lock is not None and lock.name == "Atlas"
    msg = build_structured_answer_user_message(
        "Tell me more about the challenges you faced there.",
        hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
        recent_turns=turns,
        speaker="Engineering Lead",
        force_card=False,
        harness=harvester.harness,
    )
    assert "interview_stage: PROJECT_DEEP_DIVE" in msg
    assert "B->C->D->R FLOW (PROJECT_DEEP_DIVE):" in msg
    assert "CONTRIBUTION BRIDGE:" in msg
    assert "[PREDICTED NEXT FOLLOW-UP CANDIDATES (PROJECT_DEEP_DIVE)]" in msg
    assert "Atlas" in msg


def test_practice_and_context_cli_parser_and_hud_stage_next_qa_payload():
    from rikugan.cli import _PRACTICE_ROUNDS, _build_parser
    from rikugan.protocol import HUDUpdate

    parser = _build_parser()
    args = parser.parse_args(["practice", "--round", "system-design", "--context", "tests/fixtures", "--hud"])
    assert args.command == "practice"
    assert args.round == "system-design"
    assert args.hud is True
    assert set(_PRACTICE_ROUNDS.keys()) == {"intro", "system-design", "plan-build", "conversational"}

    cargs = parser.parse_args(["context", "classify", "--context", "tests/fixtures", "--json"])
    assert cargs.command == "context"
    assert cargs.context_cmd == "classify"
    assert cargs.json is True

    upd = HUDUpdate(
        interviewStage="SYSTEM_DESIGN",
        answerNextQ="What if payment API times out?",
        answerNextQKo="결제 API가 타임아웃 나면요?",
        answerNextA="Use deterministic idempotency keys and query status before retrying.",
        answerNextAKo="결정적 멱등성 키를 쓰고 재시도 전 상태를 조회합니다.",
    )
    payload = upd.to_payload()
    assert payload["interviewStage"] == "SYSTEM_DESIGN"
    assert payload["answerNextQ"] == "What if payment API times out?"
    assert payload["answerNextA"].startswith("Use deterministic idempotency keys")

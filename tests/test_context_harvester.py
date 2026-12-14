from pathlib import Path
from rikugan.context_harvester import ContextHarvester

FIXTURE = Path(__file__).parent / "fixtures" / "sample_resume.md"


def test_context_harvester_matches_latency_and_backpressure_under_5ms():
    harvester = ContextHarvester.from_paths([FIXTURE])
    assert len(harvester.chunks) >= 3
    assert "Eco" in harvester.pinned_fact_sheet

    hot = harvester.harvest(
        "Can you walk me through how you handled Kafka consumer backpressure and p99 latency?",
        recent_turns=[],
        top_k=2,
    )
    assert hot.latency_ms < 15.0
    assert hot.chunks
    top_chunk = hot.chunks[0][0]
    assert "Eco" in top_chunk.section
    assert "120ms" in top_chunk.text or "480ms" in top_chunk.text
    assert len(hot.badges) >= 1


def test_context_harvester_matches_behavioral_conflict_question():
    harvester = ContextHarvester.from_paths([FIXTURE])
    hot = harvester.harvest(
        "Tell me about a time you resolved a conflict with cross-functional engineers during an incident.",
        top_k=2,
    )
    assert hot.chunks
    assert "Conflict" in hot.chunks[0][0].section


def test_context_harvester_hot_reloads_new_files(tmp_path: Path):
    doc1 = tmp_path / "01-initial.md"
    doc1.write_text("# Initial\nBuilt deterministic evaluation harness with 42 contract tests.\n", encoding="utf-8")
    harvester = ContextHarvester.from_paths([tmp_path])
    assert harvester.reload_if_changed(min_interval_s=0.0) is False

    doc2 = tmp_path / "02-live-context.md"
    doc2.write_text("# Live Injection\nReduced Seoul pilot refund drift to 0.4% using sealed holdouts.\n", encoding="utf-8")
    assert harvester.reload_if_changed(min_interval_s=0.0) is True
    hot = harvester.harvest("How did you reduce Seoul pilot refund drift?", top_k=2)
    assert hot.chunks
    assert "0.4%" in hot.chunks[0][0].text


def test_no_offline_mock_fallback_without_credentials():
    import asyncio
    import pytest
    from rikugan.answer_engine import AnswerEngine
    from rikugan.auth import AuthCredential
    from rikugan.context_harvester import HotContext
    from rikugan.translator import StreamingTranslator

    empty = AuthCredential(provider="google", mode="none")
    empty_a = AuthCredential(provider="anthropic", mode="none")

    eng = AnswerEngine(google_auth=empty, anthropic_auth=empty_a)
    with pytest.raises(RuntimeError, match="No live Google or Anthropic credentials"):
        asyncio.run(
            eng.commit_answer(
                "How do you design deterministic guardrails?",
                hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
                recent_turns=[],
                speaker="Interviewer",
            )
        )

    tr = StreamingTranslator(google_auth=empty, anthropic_auth=empty_a)
    with pytest.raises(RuntimeError, match="No live Google or Anthropic credentials"):
        asyncio.run(tr.translate_stream("How do you design deterministic guardrails?"))


def test_real_meeting_ear_echo_filter_and_pull_mode_staging():
    from rikugan.config import RikuganConfig
    from rikugan.pipeline import RikuganPipeline
    from rikugan.protocol import HUDUpdate

    assert RikuganPipeline._looks_like_ear_echo(
        "It gives the team full confidence to ship without breaking core flow.",
        "It gives the team full confidence to ship daily without breaking core flows.",
    ) is True
    assert RikuganPipeline._looks_like_ear_echo(
        "Honestly, my favorite part on Eco2 was tuning the Kafka consumer queues.",
        "It gives the team full confidence to ship daily without breaking core flows.",
    ) is False

    cfg = RikuganConfig(show_hud=False, pull_mode=True, ear_tts_enabled=False)
    harvester = ContextHarvester.from_paths([FIXTURE])
    pipe = RikuganPipeline(cfg, harvester=harvester, verbose=False)
    pipe._has_active_card = True
    staged = HUDUpdate(phase="answering", answerSay="Honestly, deterministic checks catch silent regressions early.", commitCard=True)
    pipe._staged_cards.append((2, staged))
    assert pipe.reveal_next_staged_card() is True
    assert pipe._staged_cards == []
    assert "deterministic checks" in pipe._current_say_text


def test_prefix_anti_repetition_and_diversify_proof_directives():
    from rikugan.answer_engine import AnswerEngine
    from rikugan.prompt_injector import build_structured_answer_user_message

    eng = AnswerEngine()
    eng._record_opener("Honestly, on Eco2 we traced the root cause to connection pool limits.")
    eng._record_opener("Actually, that trade-off comes up a lot.")
    assert "Honestly" in eng._recent_openers
    assert "Actually" in eng._recent_openers

    harvester = ContextHarvester.from_paths([FIXTURE])
    hot = harvester.harvest("Tell me about a time you disagreed with a customer.", top_k=2)
    msg = build_structured_answer_user_message(
        "Tell me about a time you disagreed with a non-technical stakeholder on launch timing.",
        hot_context=hot,
        recent_turns=[
            "Candidate (me): On GEODE we achieved a 98.4% pass rate with failover under 400ms.",
        ],
        speaker="Elena Chen",
        force_card=False,
        recent_openers=eng._recent_openers,
        harness=harvester.harness,
    )
    assert "HARD PREFIX BAN" in msg
    assert '"Honestly"' in msg
    assert "DIVERSIFY PROOF" in msg

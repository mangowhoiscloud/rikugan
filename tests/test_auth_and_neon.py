"""Unit tests for open-source-safe AuthCredential resolution and Gemini 4 Neon AnswerEngine config."""

from __future__ import annotations

import json
from pathlib import Path

from rikugan.answer_engine import AnswerEngine, is_speculative_candidate
from rikugan.auth import AuthCredential, resolve_google_auth


def test_google_auth_env_precedence(monkeypatch, tmp_path: Path) -> None:
    kr = tmp_path / "keyring.json"
    kr.write_text(json.dumps({"providers": {"gemini": {"apiKey": "kr-key"}}}), encoding="utf-8")
    monkeypatch.setenv("GEMINI_API_KEY", "env-key")
    cred = resolve_google_auth(keyring_file=kr)
    assert cred.is_valid
    assert cred.mode == "api_key"
    assert cred.source == "env:GEMINI_API_KEY"
    assert cred.google_headers()["x-goog-api-key"] == "env-key"


def test_google_auth_keyring_fallback(monkeypatch, tmp_path: Path) -> None:
    monkeypatch.delenv("GEMINI_API_KEY", raising=False)
    monkeypatch.delenv("GOOGLE_API_KEY", raising=False)
    monkeypatch.setattr("rikugan.auth.read_keychain_secret", lambda _p: "")
    kr = tmp_path / "keyring.json"
    kr.write_text(json.dumps({"providers": {"gemini": {"apiKey": "kr-only"}}}), encoding="utf-8")
    cred = resolve_google_auth(keyring_file=kr)
    assert cred.is_valid
    assert cred.source == "keyring-file"
    assert cred.secret == "kr-only"


def test_auth_bearer_headers_never_leak_secret_in_summary() -> None:
    cred = AuthCredential(
        provider="google",
        mode="bearer",
        secret="ya29.super-secret-token",
        base_url="https://generativelanguage.googleapis.com/v1beta",
        source="google-oauth:gcloud-adc",
        account="user@example.com",
        extra_headers={"x-goog-user-project": "demo-proj"},
    )
    hdrs = cred.google_headers()
    assert hdrs["Authorization"] == "Bearer ya29.super-secret-token"
    assert hdrs["x-goog-user-project"] == "demo-proj"
    summary_json = json.dumps(cred.redacted_summary())
    assert "super-secret-token" not in summary_json
    assert "user@example.com" in summary_json


def test_gemini_neon_default_answer_engine_and_early_speculative() -> None:
    eng = AnswerEngine(pinned_fact_sheet="Fact sheet")
    assert eng.provider == "gemini"
    assert eng.model == "gemini-4-neon"
    assert eng.fast_model == "gemini-3.6-flash"
    assert eng.refine_model == "gemini-4-neon"
    assert is_speculative_candidate("How did you prevent runner bugs?")


def test_prompt_injector_deduplicates_already_cited_proofs_and_parses_say_ko() -> None:
    from pathlib import Path
    from rikugan.context_harvester import ContextHarvester, HotContext
    from rikugan.prompt_injector import build_structured_answer_user_message, extract_cited_proofs
    from rikugan.protocol import parse_partial_card_json

    harvester = ContextHarvester.from_paths([Path(__file__).parent / "fixtures" / "sample_resume.md"])
    turns = [
        "Elena Chen: Tell me about your agent reliability work.",
        "Candidate (me): On GEODE we achieved a 98.4% pass rate with automatic failover under 400ms.",
    ]
    cited = extract_cited_proofs(turns, harness=harvester.harness)
    assert any("GEODE" in c for c in cited)
    msg = build_structured_answer_user_message(
        "How do you handle guardrails?",
        hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
        recent_turns=turns,
        speaker="Elena Chen",
        force_card=False,
        harness=harvester.harness,
    )
    assert "[CONDITIONAL DIRECTIVES]" in msg
    assert "FRESH" in msg

    parsed = parse_partial_card_json(
        '{"say":"Great point—I keep deterministic guardrails above LLM judges.","say_ko":"좋은 지적입니다. 결정론적 가드레일을 LLM 판사보다 상위에 둡니다.","points":["Hard code veto gate"],"ask":"How does Horizon layer them?"}'
    )
    assert parsed.say.startswith("Great point")
    assert "가드레일" in parsed.say_ko
    assert parsed.points == ["Hard code veto gate"]


def test_stale_speculative_no_card_falls_back_to_live_final_question() -> None:
    import asyncio
    from rikugan.answer_engine import AnswerResult, _SpeculativeSlot
    from rikugan.context_harvester import HotContext
    from rikugan.protocol import ParsedAnswer

    async def _run() -> AnswerResult:
        eng = AnswerEngine(pinned_fact_sheet="Fact sheet")
        stale = AnswerResult(parsed=ParsedAnswer(no_card=True), ttft_ms=100.0, total_ms=120.0)
        fut: asyncio.Future[AnswerResult] = asyncio.get_running_loop().create_future()
        fut.set_result(stale)
        eng._spec = _SpeculativeSlot(
            query_en="Speaking of reliability, Horizon combines fast high recall checks with deterministic guardrails",
            fast_task=fut,  # type: ignore[arg-type]
        )

        async def _fake_stream(*args, **kwargs):
            return AnswerResult(
                parsed=ParsedAnswer(say="Great question—I layer deterministic gates first.", say_ko="좋은 질문입니다."),
                ttft_ms=250.0,
                total_ms=400.0,
                backend="gemini:gemini-3.6-flash",
            )

        eng._stream_once = _fake_stream  # type: ignore[method-assign]
        res = await eng.commit_answer(
            "Speaking of reliability, Horizon combines fast high recall checks with deterministic guardrails. How would you architect that balance?",
            hot_context=HotContext(chunks=[], badges=[], latency_ms=0.1),
            recent_turns=[],
            speaker="Elena Chen",
        )
        await eng.close()
        return res

    res = asyncio.run(_run())
    assert not res.parsed.no_card
    assert "deterministic gates" in res.parsed.say

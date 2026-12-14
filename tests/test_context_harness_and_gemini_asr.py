"""Unit tests for the 4-Layer Context Harness and Gemini Native Audio ASR engine."""

from __future__ import annotations

import io
import json
from pathlib import Path
import wave

import httpx
import numpy as np
import pytest

from rikugan.asr_engine import GeminiAudioASREngine, build_asr_engine, pcm_float32_to_wav_bytes
from rikugan.auth import AuthCredential
from rikugan.context_harness import classify_document_layer
from rikugan.context_harvester import ContextHarvester


def test_context_harness_classifies_4_layers_and_persists_manifest_and_memory(tmp_path: Path) -> None:
    (tmp_path / "00-resume.md").write_text(
        "# Candidate Resume\n\n## Summary\nSystems engineer.\n\n### Hyperion — Distributed Cache\nCut p99 from 240ms to 32ms using Rust and Redis.\n",
        encoding="utf-8",
    )
    (tmp_path / "01-project-nova.md").write_text(
        "### Nova — Streaming Evaluation Engine\nProcessed 10k conversations with 99.2% deterministic check coverage.\n",
        encoding="utf-8",
    )
    (tmp_path / "02-company-guide.md").write_text(
        "# Horizon AI Interview Guide\nCore values: Trust, Craftsmanship. Business model: outcome-based pricing.\n",
        encoding="utf-8",
    )
    (tmp_path / "03-session-debrief.md").write_text(
        "# Session Debrief\nInterviewer asked about idempotency keys and timeout retries.\n",
        encoding="utf-8",
    )

    harvester = ContextHarvester.from_paths([tmp_path])
    h = harvester.harness

    assert h.layer_summaries["L0_profile"] == ["00-resume.md"]
    assert h.layer_summaries["L1_projects"] == ["01-project-nova.md"]
    assert h.layer_summaries["L2_company"] == ["02-company-guide.md"]
    assert h.layer_summaries["L3_memory"] == ["03-session-debrief.md"]

    names = [p.name for p in h.projects]
    assert "Hyperion" in names
    assert "Nova" in names
    assert "Hyperion" in h.vocabulary_hints()
    assert "[LAYERED CONTEXT HARNESS (auto-classified)]" in harvester.pinned_fact_sheet

    # Manifest saved inside `.rikugan-memory/harness_manifest.json`
    manifest = tmp_path / ".rikugan-memory" / "harness_manifest.json"
    assert manifest.is_file()
    data = json.loads(manifest.read_text(encoding="utf-8"))
    assert data["layers"]["L0_profile"] == ["00-resume.md"]

    # L3 memory accumulation persists cleanly
    h.accumulate_memory(
        speaker="Elena Chen",
        stage="SYSTEM_DESIGN",
        question="How do you handle API timeouts?",
        answer="Use deterministic idempotency keys before retrying.",
        project="Hyperion",
        next_q="How long do you retain idempotency keys?",
    )
    mem_file = tmp_path / ".rikugan-memory" / "accumulated_memory.jsonl"
    assert mem_file.is_file()
    entry = json.loads(mem_file.read_text(encoding="utf-8").strip())
    assert entry["project"] == "Hyperion"
    assert entry["stage"] == "SYSTEM_DESIGN"


def test_classify_document_layer_content_fallback() -> None:
    assert classify_document_layer("notes.md", "Education\nTechnical Skills\nWork Experience\n") == "L0_profile"
    assert classify_document_layer("target.md", "Core Values\nHiring Rubric\nInterviewer Playbook\n") == "L2_company"
    assert classify_document_layer("architecture.md", "### Kafka Router\nHandled 50k RPS.\n") == "L1_projects"


def test_pcm_to_wav_and_gemini_audio_asr_mocked_http() -> None:
    # 1. Valid 16kHz mono PCM16 WAV encoding
    samples = np.sin(np.linspace(0, 20 * np.pi, 16000, dtype=np.float32)) * 0.2
    wav_bytes = pcm_float32_to_wav_bytes(samples)
    with wave.open(io.BytesIO(wav_bytes), "rb") as wf:
        assert wf.getnchannels() == 1
        assert wf.getsampwidth() == 2
        assert wf.getframerate() == 16000
        assert wf.getnframes() == 16000

    # 2. Fail-fast without credentials
    empty_auth = AuthCredential(provider="google", mode="none")
    asr_no_auth = build_asr_engine("gemini-audio", "gemini-3.6-flash", google_auth=empty_auth)
    with pytest.raises(RuntimeError, match="No live Google credentials configured for Gemini Audio ASR"):
        asr_no_auth.transcribe(samples)

    # 3. Mocked HTTP verify inline audio payload + vocabulary hints + JSON translation
    seen_payloads: list[dict] = []

    def _handler(request: httpx.Request) -> httpx.Response:
        body = json.loads(request.content.decode("utf-8"))
        seen_payloads.append(body)
        prompt_text = body["contents"][0]["parts"][0]["text"]
        if "JSON ONLY" in prompt_text:
            reply = '{"transcript":"How did you scale Hyperion?","translation":"Hyperion을 어떻게 확장했나요?"}'
        else:
            reply = "How did you scale Hyperion?"
        return httpx.Response(
            200,
            json={"candidates": [{"content": {"parts": [{"text": reply}]}}]},
        )

    auth = AuthCredential(
        provider="google",
        mode="api_key",
        secret="test-key",
        base_url="https://generativelanguage.googleapis.com/v1beta",
    )
    asr = GeminiAudioASREngine(
        model="gemini-3.6-flash",
        language="en",
        google_auth=auth,
        vocabulary_hints=["Hyperion", "PgBouncer"],
    )
    asr._client = httpx.Client(transport=httpx.MockTransport(_handler))

    res = asr.transcribe(samples)
    assert res.text == "How did you scale Hyperion?"
    assert res.backend == "gemini-audio:gemini-3.6-flash"
    assert "Hyperion" in seen_payloads[0]["contents"][0]["parts"][0]["text"]
    assert seen_payloads[0]["contents"][0]["parts"][1]["inlineData"]["mimeType"] == "audio/wav"

    res2 = asr.transcribe_and_translate(samples)
    assert res2.text == "How did you scale Hyperion?"
    assert "Hyperion" in res2.translated_text and "확장" in res2.translated_text
    asr.close()

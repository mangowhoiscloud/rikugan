"""Gemini Native Multimodal Audio ASR & OpenAI Realtime Translation contract.

Replaces local MLX Whisper (which struggled with technical terms, non-native accents, and
proper nouns) with Gemini native audio understanding (`gemini-3.6-flash`, thinkingBudget=0)
guided by auto-extracted vocabulary hints from the user's ContextHarness.
"""

from __future__ import annotations

import base64
from dataclasses import dataclass
import io
import json
import re
import time
from typing import Any, Optional
import wave

import httpx
import numpy as np

from rikugan.auth import AuthCredential, DEFAULT_GEMINI_BASE_URL

# Common silence hallucinations
_HALLUCINATION_RE = re.compile(
    r"^(?:thank you(?: for watching)?|thanks for watching|please subscribe|"
    r"subtitles by|amara\.org|you\.?|bye\.?|okay\.?|\.+|\s*|\[silence\]|\[inaudible\])$",
    re.IGNORECASE,
)


@dataclass
class ASRResult:
    text: str
    decode_ms: float
    backend: str
    translated_text: str = ""


def clean_asr_text(text: str) -> str:
    cleaned = re.sub(r"</?(?:en|ko|transcript|translation)\s*>", "", text or "", flags=re.I)
    cleaned = re.sub(r"\s+", " ", cleaned).strip()
    if not cleaned or _HALLUCINATION_RE.match(cleaned):
        return ""
    return cleaned


def pcm_float32_to_wav_bytes(audio_16k: np.ndarray, sample_rate: int = 16_000) -> bytes:
    """Encode mono float32 [-1.0, 1.0] PCM array into compact 16kHz PCM16 WAV bytes in memory."""
    clipped = np.clip(audio_16k.astype(np.float32), -1.0, 1.0)
    pcm16 = (clipped * 32767.0).astype("<i2")
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(pcm16.tobytes())
    return buf.getvalue()


class BaseASREngine:
    name: str = "base"

    def warmup(self) -> None:
        pass

    def transcribe(self, audio_16k: np.ndarray, *, prompt: str = "") -> ASRResult:
        raise NotImplementedError


class GeminiAudioASREngine(BaseASREngine):
    """Gemini native audio transcription (and optional single-pass translation) via gemini-3.6-flash."""

    name = "gemini-audio"

    def __init__(
        self,
        model: str = "gemini-3.6-flash",
        *,
        language: str = "en",
        google_auth: Optional[AuthCredential] = None,
        vocabulary_hints: Optional[list[str]] = None,
        timeout_s: float = 12.0,
    ) -> None:
        self.model = model
        self.language = language or "en"
        self.google_auth = google_auth or AuthCredential(
            provider="google",
            mode="none",
            base_url=DEFAULT_GEMINI_BASE_URL,
        )
        self.vocabulary_hints = list(vocabulary_hints or [])
        self._client = httpx.Client(
            http2=True,
            timeout=httpx.Timeout(connect=4.0, read=timeout_s, write=5.0, pool=4.0),
        )

    def set_vocabulary_hints(self, hints: list[str]) -> None:
        self.vocabulary_hints = list(hints[:40])

    def close(self) -> None:
        self._client.close()

    def _build_instruction(self, prompt: str = "", *, with_translation: bool = False) -> str:
        vocab_parts = list(self.vocabulary_hints)
        if prompt:
            vocab_parts.append(prompt[:300])
        vocab_clause = (
            f" Domain terms & proper nouns that may appear: {', '.join(vocab_parts[:40])}."
            if vocab_parts
            else ""
        )
        lang_hint = {
            "en": "English",
            "ko": "Korean",
            "auto": "the spoken language (English or Korean)",
        }.get(self.language, self.language)

        if with_translation:
            target = "English" if self.language == "ko" else "natural spoken Korean (해요체)"
            return (
                f"Listen to this {lang_hint} meeting audio clip.{vocab_clause} "
                f"Output compact JSON ONLY with exact keys: "
                f'{{"transcript":"<exact verbatim transcript>","translation":"<{target} translation>"}}. '
                "If the audio is silence, noise, or unintelligible, return {\"transcript\":\"\",\"translation\":\"\"}."
            )
        return (
            f"Transcribe this {lang_hint} meeting audio verbatim.{vocab_clause} "
            "Output ONLY the clean transcript text with proper punctuation and NO commentary or XML tags. "
            "If the audio is silence or non-speech noise, output an empty string."
        )

    def _call_gemini_audio(self, audio_16k: np.ndarray, *, prompt: str = "", with_translation: bool = False) -> tuple[str, float]:
        if not self.google_auth.is_valid:
            raise RuntimeError(
                "No live Google credentials configured for Gemini Audio ASR — run `rikugan auth login google` or set GEMINI_API_KEY."
            )
        t0 = time.perf_counter()
        wav_b64 = base64.b64encode(pcm_float32_to_wav_bytes(audio_16k)).decode("ascii")
        url = f"{self.google_auth.base_url}/models/{self.model}:generateContent"
        thinking_cfg = {"thinkingLevel": "MINIMAL"} if "lite" in self.model.lower() else {"thinkingBudget": 0}
        gen_cfg: dict[str, Any] = {
            "temperature": 0.0,
            "maxOutputTokens": 240 if with_translation else 160,
            "thinkingConfig": thinking_cfg,
        }
        if with_translation:
            gen_cfg["responseMimeType"] = "application/json"

        payload = {
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        {"text": self._build_instruction(prompt, with_translation=with_translation)},
                        {"inlineData": {"mimeType": "audio/wav", "data": wav_b64}},
                    ],
                }
            ],
            "generationConfig": gen_cfg,
        }
        resp = self._client.post(url, headers=self.google_auth.google_headers(), json=payload)
        resp.raise_for_status()
        data = resp.json()
        raw_text = "".join(
            p.get("text", "")
            for c in data.get("candidates", [])
            for p in c.get("content", {}).get("parts", [])
            if not p.get("thought")
        ).strip()
        elapsed_ms = (time.perf_counter() - t0) * 1000
        return raw_text, elapsed_ms

    def transcribe(self, audio_16k: np.ndarray, *, prompt: str = "") -> ASRResult:
        if audio_16k.size < 1600:  # < 100ms
            return ASRResult(text="", decode_ms=0.0, backend=f"{self.name}:{self.model}")
        raw_text, elapsed_ms = self._call_gemini_audio(audio_16k, prompt=prompt, with_translation=False)
        return ASRResult(
            text=clean_asr_text(raw_text),
            decode_ms=elapsed_ms,
            backend=f"{self.name}:{self.model}",
        )

    def transcribe_and_translate(self, audio_16k: np.ndarray, *, prompt: str = "") -> ASRResult:
        """Single-pass Gemini native audio transcription + translation."""
        if audio_16k.size < 1600:
            return ASRResult(text="", decode_ms=0.0, backend=f"{self.name}:{self.model}")
        raw_text, elapsed_ms = self._call_gemini_audio(audio_16k, prompt=prompt, with_translation=True)
        transcript = ""
        translated = ""
        try:
            obj = json.loads(raw_text)
            transcript = clean_asr_text(str(obj.get("transcript") or ""))
            translated = clean_asr_text(str(obj.get("translation") or ""))
        except json.JSONDecodeError:
            transcript = clean_asr_text(raw_text)
        return ASRResult(
            text=transcript,
            translated_text=translated,
            decode_ms=elapsed_ms,
            backend=f"{self.name}:{self.model}",
        )


# --- KIXLAB live-translate contract compatibility (OpenAI Realtime Translation) ---
REALTIME_TRANSLATION_SECRET_URL = "https://api.openai.com/v1/realtime/translations/client_secrets"
DEFAULT_OPENAI_TRANSLATION_MODEL = "gpt-realtime-translate"
DEFAULT_OPENAI_INPUT_MODEL = "gpt-realtime-whisper"


def parse_kixlab_realtime_event(event: dict[str, Any]) -> tuple[Optional[str], Optional[str]]:
    """Parse OpenAI Realtime Translations events observed in KIXLAB live-translate.

    Returns (input_en_delta, output_ko_delta).
    """
    etype = event.get("type")
    delta = event.get("delta")
    if not isinstance(delta, str):
        return None, None
    if etype == "session.input_transcript.delta":
        return delta, None
    if etype == "session.output_transcript.delta":
        return None, delta
    return None, None


async def create_openai_realtime_translation_secret(
    api_key: str,
    *,
    target_language: str = "ko",
    model: str = DEFAULT_OPENAI_TRANSLATION_MODEL,
    input_model: str = DEFAULT_OPENAI_INPUT_MODEL,
    base_url: str = "https://api.openai.com/v1",
) -> dict[str, Any]:
    """Request an ephemeral OpenAI Realtime Translation client secret (same contract as KIXLAB)."""
    if not api_key:
        raise ValueError("OPENAI_API_KEY is required for OpenAI Realtime Translation.")
    url = f"{base_url.rstrip('/')}/realtime/translations/client_secrets"
    body = {
        "session": {
            "model": model,
            "audio": {
                "input": {"transcription": {"model": input_model}},
                "output": {"language": target_language},
            },
        }
    }
    async with httpx.AsyncClient(timeout=15.0) as client:
        resp = await client.post(
            url,
            headers={"Authorization": f"Bearer {api_key}", "Content-Type": "application/json"},
            json=body,
        )
        resp.raise_for_status()
        return resp.json()


def build_asr_engine(
    backend: str = "gemini-audio",
    asr_model: str = "gemini-3.6-flash",
    *,
    language: str = "en",
    google_auth: Optional[AuthCredential] = None,
    vocabulary_hints: Optional[list[str]] = None,
) -> BaseASREngine:
    """Build the configured Gemini native multimodal audio ASR engine."""
    _ = backend  # Always route to Gemini native audio ASR (MLX Whisper removed)
    return GeminiAudioASREngine(
        model=asr_model,
        language=language,
        google_auth=google_auth,
        vocabulary_hints=vocabulary_hints,
    )

"""Ultra-low-latency streaming EN->KO caption translator supporting Gemini 3.6 Flash (thinkingBudget=0, zero tag-echo) + Anthropic fallback."""

from __future__ import annotations

from dataclasses import dataclass
import json
import time
from typing import Callable, Optional

import httpx

from rikugan.auth import AuthCredential, DEFAULT_ANTHROPIC_BASE_URL, DEFAULT_GEMINI_BASE_URL
from rikugan.prompt_injector import load_prompt_template

TRANSLATE_SYSTEM = load_prompt_template("translate_ko.md")
TRANSLATE_KO_TO_EN_SYSTEM = (
    "You are a simultaneous Korean-to-English interpreter for a live software engineering meeting.\n"
    "Translate ONLY the Korean text inside <src>...</src> into natural, crisp spoken English.\n"
    "Output ONLY the English translation. Never echo tags, never explain, never use em-dashes."
)


@dataclass
class TranslationResult:
    korean: str
    ttft_ms: float
    total_ms: float
    backend: str = ""


class StreamingTranslator:
    """Direct HTTP/2 SSE streaming EN->KO interpreter.

    Default backend: Gemini 3.6 Flash (`gemini-3.6-flash`, `thinkingBudget: 0`) via either API key
    or logged-in Google OAuth/ADC Bearer token (~450-820ms, zero `<en>` tag echoing on short turns).
    Optional fallback: Anthropic Messages SSE (`claude-haiku-5-5`, thinking disabled).
    """

    def __init__(
        self,
        *,
        provider: str = "gemini",
        model: str = "gemini-3.6-flash",
        direction: str = "en-ko",  # en-ko (default) | ko-en
        google_auth: Optional[AuthCredential] = None,
        anthropic_auth: Optional[AuthCredential] = None,
        gemini_api_key: str = "",
        gemini_base_url: str = DEFAULT_GEMINI_BASE_URL,
        anthropic_api_key: str = "",
        anthropic_base_url: str = DEFAULT_ANTHROPIC_BASE_URL,
    ) -> None:
        self.provider = provider
        self.model = model
        self.direction = direction
        self.google_auth = google_auth or AuthCredential(
            provider="google",
            mode="api_key" if gemini_api_key else "none",
            secret=gemini_api_key,
            base_url=gemini_base_url.rstrip("/"),
        )
        self.anthropic_auth = anthropic_auth or AuthCredential(
            provider="anthropic",
            mode="api_key" if anthropic_api_key else "none",
            secret=anthropic_api_key,
            base_url=anthropic_base_url.rstrip("/"),
        )
        self._client = httpx.AsyncClient(
            http2=True,
            timeout=httpx.Timeout(connect=5.0, read=15.0, write=5.0, pool=5.0),
            limits=httpx.Limits(max_keepalive_connections=6, max_connections=12),
        )

    async def close(self) -> None:
        await self._client.aclose()

    async def translate_stream(
        self,
        english_text: str,
        *,
        on_delta: Optional[Callable[[str], None]] = None,
    ) -> TranslationResult:
        text = english_text.strip()
        if not text:
            return TranslationResult(korean="", ttft_ms=0.0, total_ms=0.0, backend="noop")

        if self.provider == "gemini" and self.google_auth.is_valid:
            try:
                return await self._translate_gemini(text, on_delta=on_delta)
            except Exception:
                if self.anthropic_auth.is_valid:
                    return await self._translate_anthropic(text, on_delta=on_delta)
                raise

        if self.anthropic_auth.is_valid:
            return await self._translate_anthropic(text, on_delta=on_delta)

        if self.google_auth.is_valid:
            return await self._translate_gemini(text, on_delta=on_delta)

        raise RuntimeError(
            "No live Google or Anthropic credentials configured for translation — run `rikugan auth status`."
        )

    async def _translate_gemini(
        self,
        text: str,
        *,
        on_delta: Optional[Callable[[str], None]] = None,
    ) -> TranslationResult:
        t0 = time.perf_counter()
        ttft_ms: Optional[float] = None
        acc: list[str] = []

        url = f"{self.google_auth.base_url}/models/{self.model}:streamGenerateContent?alt=sse"
        gen_cfg: dict = {"maxOutputTokens": 220, "temperature": 0.1}
        model_l = self.model.lower()
        if "lite" in model_l:
            gen_cfg["thinkingConfig"] = {"thinkingLevel": "MINIMAL"}
        elif "flash" in model_l:
            gen_cfg["thinkingConfig"] = {"thinkingBudget": 0}

        sys_prompt = TRANSLATE_KO_TO_EN_SYSTEM if self.direction == "ko-en" else TRANSLATE_SYSTEM
        user_tagged = f"<src>{text}</src>" if self.direction == "ko-en" else f"<en>{text}</en>"
        payload = {
            "systemInstruction": {"parts": [{"text": sys_prompt}]},
            "contents": [{"role": "user", "parts": [{"text": user_tagged}]}],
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
                for cand in ev.get("candidates", []):
                    for part in cand.get("content", {}).get("parts", []):
                        if part.get("thought"):
                            continue
                        chunk = part.get("text", "")
                        if chunk:
                            if ttft_ms is None:
                                ttft_ms = (time.perf_counter() - t0) * 1000
                            acc.append(chunk)
                            if on_delta:
                                on_delta("".join(acc).strip())

        total_ms = (time.perf_counter() - t0) * 1000
        return TranslationResult(
            korean="".join(acc).strip(),
            ttft_ms=ttft_ms if ttft_ms is not None else total_ms,
            total_ms=total_ms,
            backend=f"gemini:{self.model}",
        )

    async def _translate_anthropic(
        self,
        text: str,
        *,
        on_delta: Optional[Callable[[str], None]] = None,
    ) -> TranslationResult:
        t0 = time.perf_counter()
        ttft_ms: Optional[float] = None
        acc: list[str] = []

        an_model = self.model if self.provider == "anthropic" else "claude-haiku-5-5"
        payload = {
            "model": an_model,
            "max_tokens": 180,
            "stream": True,
            "thinking": {"type": "disabled"},
            "system": TRANSLATE_SYSTEM,
            "messages": [{"role": "user", "content": f"<en>{text}</en>"}],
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
                if ev.get("type") == "content_block_delta":
                    delta = ev.get("delta", {})
                    if delta.get("type") == "text_delta":
                        chunk = delta.get("text", "")
                        if chunk:
                            if ttft_ms is None:
                                ttft_ms = (time.perf_counter() - t0) * 1000
                            acc.append(chunk)
                            if on_delta:
                                on_delta("".join(acc).strip())

        total_ms = (time.perf_counter() - t0) * 1000
        return TranslationResult(
            korean="".join(acc).strip(),
            ttft_ms=ttft_ms if ttft_ms is not None else total_ms,
            total_ms=total_ms,
            backend=f"anthropic:{an_model}",
        )

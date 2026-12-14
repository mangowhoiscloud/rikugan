"""Runtime configuration backed by open-source-safe auth providers (never hardcodes secrets or paths)."""

from __future__ import annotations

from dataclasses import dataclass, field
import os
from pathlib import Path
from typing import Optional

from rikugan.auth import (
    AuthCredential,
    resolve_anthropic_auth,
    resolve_google_auth,
)


def _load_dotenv(path: Path) -> None:
    if not path.is_file():
        return
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        k = k.strip()
        v = v.strip().strip('"').strip("'")
        if k and k not in os.environ and v:
            os.environ[k] = v


@dataclass
class RikuganConfig:
    google_auth: AuthCredential = field(default_factory=lambda: AuthCredential(provider="google"))
    anthropic_auth: AuthCredential = field(default_factory=lambda: AuthCredential(provider="anthropic"))

    # Legacy convenience properties (populated from AuthCredential for backwards compatibility)
    anthropic_api_key: str = ""
    anthropic_base_url: str = "https://api.anthropic.com/v1"
    gemini_api_key: str = ""
    gemini_base_url: str = "https://generativelanguage.googleapis.com/v1beta"

    asr_backend: str = "gemini-audio"  # gemini-audio (native multimodal Gemini ASR)
    asr_language: str = "en"  # en (default for English interviews) | ko | auto
    asr_model: str = "gemini-3.6-flash"

    # Default EN->KO translator: Gemini 3.6 Flash (thinkingBudget=0, ~450-820ms, zero short-turn echo)
    translate_provider: str = "gemini"  # gemini | anthropic
    translate_model: str = "gemini-3.6-flash"

    # Two-Tier Speak-First Answer Engine: Instant Fast Opener (~0.6-1.5s) + Gemini 4 Neon Deep Refinement
    answer_provider: str = "gemini"  # gemini | anthropic
    fast_answer_model: str = "gemini-3.6-flash"
    answer_model: str = "gemini-4-neon"
    enable_refine: bool = True
    enable_speculative: bool = True
    always_answer: bool = False  # Force answer card even on statements/monologues (for live meeting testing)

    relay_url: str = "http://127.0.0.1:9220"
    context_paths: list[Path] = field(default_factory=list)
    show_hud: bool = False
    allow_capture: bool = False  # Default stealth (sharingType=.none); opt-in True ONLY for demo screen recording
    zoom_app_bundle: str = "us.zoom.xos"
    audio_source: str = "both"
    audio_backend: str = "tap"  # tap (Core Audio Process Tap) | sck (ScreenCaptureKit)
    pull_mode: bool = True      # Real-meeting Pin/Pull mode: background pre-warms cards, user reveals on click / Ctrl+Opt+Enter
    ear_tts_enabled: bool = True
    ear_tts_voice: str = "Daniel"
    ear_tts_rate: int = 168
    ear_tts_volume: float = 0.36
    save_dir: Optional[Path] = None

    @classmethod
    def load(
        cls,
        *,
        env_file: Optional[Path] = None,
        keyring_file: Optional[Path] = None,
        google_auth_mode: Optional[str] = None,
        **overrides,
    ) -> "RikuganConfig":
        if env_file:
            _load_dotenv(env_file)
        else:
            _load_dotenv(Path.cwd() / ".env")

        g_auth = resolve_google_auth(keyring_file=keyring_file, auth_mode=google_auth_mode)
        a_auth = resolve_anthropic_auth(keyring_file=keyring_file)

        default_tr_prov = os.getenv(
            "RIKUGAN_TRANSLATE_PROVIDER",
            "gemini" if g_auth.is_valid else ("anthropic" if a_auth.is_valid else "gemini"),
        )
        default_tr_model = os.getenv(
            "RIKUGAN_TRANSLATE_MODEL",
            "gemini-3.6-flash" if default_tr_prov == "gemini" else "claude-haiku-5-5",
        )
        default_ans_prov = os.getenv(
            "RIKUGAN_ANSWER_PROVIDER",
            "gemini" if g_auth.is_valid else ("anthropic" if a_auth.is_valid else "gemini"),
        )
        default_ans_model = os.getenv(
            "RIKUGAN_ANSWER_MODEL",
            "gemini-4-neon" if default_ans_prov == "gemini" else "claude-haiku-5-5",
        )

        cfg = cls(
            google_auth=g_auth,
            anthropic_auth=a_auth,
            anthropic_api_key=a_auth.secret if a_auth.mode == "api_key" else "",
            anthropic_base_url=a_auth.base_url or "https://api.anthropic.com/v1",
            gemini_api_key=g_auth.secret if g_auth.mode == "api_key" else "",
            gemini_base_url=g_auth.base_url or "https://generativelanguage.googleapis.com/v1beta",
            asr_backend=os.getenv("RIKUGAN_ASR_BACKEND", "gemini-audio"),
            asr_model=os.getenv("RIKUGAN_ASR_MODEL", "gemini-3.6-flash"),
            translate_provider=default_tr_prov,
            translate_model=default_tr_model,
            answer_provider=default_ans_prov,
            fast_answer_model=os.getenv("RIKUGAN_FAST_ANSWER_MODEL", "gemini-3.6-flash"),
            answer_model=default_ans_model,
            relay_url=os.getenv("RIKUGAN_RELAY_URL", "http://127.0.0.1:9220"),
        )
        for k, v in overrides.items():
            if v is not None and hasattr(cfg, k):
                setattr(cfg, k, v)
        return cfg

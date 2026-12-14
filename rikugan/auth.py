"""Pluggable, open-source-safe authentication & credential resolution (zero hardcoded paths or secrets).

Resolution order for Google (Gemini):
  1. Explicit environment variable (GEMINI_API_KEY / GOOGLE_API_KEY)
  2. macOS Keychain entry stored by `rikugan auth login google`
  3. Optional user-supplied keyring JSON (`--keyring` or RIKUGAN_KEYRING_PATH)
  4. Logged-in Google OAuth credentials:
     a. Official Gemini CLI OAuth cache (`~/.gemini/oauth_creds.json`, if present)
     b. Logged-in `gcloud` Application Default Credentials (`gcloud auth application-default print-access-token`),
        supporting both Gemini Developer API (when generative-language scope is granted) and Vertex AI
        (when `RIKUGAN_GOOGLE_AUTH=vertex` or `GOOGLE_CLOUD_PROJECT` + `VERTEX_AI=1`).

Never logs, prints, or persists plaintext secrets inside source files.
"""

from __future__ import annotations

from dataclasses import dataclass, field
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
from typing import Optional

DEFAULT_GEMINI_BASE_URL = "https://generativelanguage.googleapis.com/v1beta"
DEFAULT_ANTHROPIC_BASE_URL = "https://api.anthropic.com/v1"
KEYCHAIN_SERVICE_PREFIX = "ai.mangowhois.rikugan"
GEMINI_OAUTH_SCOPES = (
    "https://www.googleapis.com/auth/cloud-platform,"
    "https://www.googleapis.com/auth/generative-language.retriever"
)


@dataclass
class AuthCredential:
    provider: str                       # "google" | "anthropic" | "openai"
    mode: str = "none"                  # "api_key" | "bearer" | "none"
    secret: str = ""
    base_url: str = ""
    source: str = "unconfigured"        # e.g. "env:GEMINI_API_KEY", "keychain", "gcloud-adc", "keyring"
    account: str = ""                   # Non-secret display identity (e.g. logged-in email)
    extra_headers: dict[str, str] = field(default_factory=dict)
    expires_at: float = 0.0
    notes: str = ""

    @property
    def is_valid(self) -> bool:
        return bool(self.secret and self.mode in ("api_key", "bearer"))

    def google_headers(self) -> dict[str, str]:
        headers = {"content-type": "application/json", **self.extra_headers}
        if self.mode == "bearer":
            headers["Authorization"] = f"Bearer {self.secret}"
        elif self.mode == "api_key":
            headers["x-goog-api-key"] = self.secret
        return headers

    def anthropic_headers(self) -> dict[str, str]:
        headers = {
            "anthropic-version": "2023-06-01",
            "content-type": "application/json",
            **self.extra_headers,
        }
        if self.mode == "api_key":
            headers["x-api-key"] = self.secret
        elif self.mode == "bearer":
            headers["Authorization"] = f"Bearer {self.secret}"
        return headers

    def redacted_summary(self) -> dict[str, str]:
        return {
            "provider": self.provider,
            "configured": "yes" if self.is_valid else "no",
            "mode": self.mode,
            "source": self.source,
            "account": self.account or "-",
            "base_url": self.base_url,
            "notes": self.notes,
        }


# ── macOS Keychain helpers (zero plaintext files on disk) ──────────────────────

def _keychain_service(provider: str) -> str:
    return f"{KEYCHAIN_SERVICE_PREFIX}.{provider}"


def read_keychain_secret(provider: str) -> str:
    if sys.platform != "darwin" or not shutil.which("security"):
        return ""
    res = subprocess.run(
        ["security", "find-generic-password", "-s", _keychain_service(provider), "-w"],
        capture_output=True,
        text=True,
    )
    return res.stdout.strip() if res.returncode == 0 else ""


def save_keychain_secret(provider: str, secret: str, account: str = "default") -> bool:
    if sys.platform != "darwin" or not shutil.which("security"):
        return False
    res = subprocess.run(
        [
            "security",
            "add-generic-password",
            "-U",
            "-a",
            account,
            "-s",
            _keychain_service(provider),
            "-w",
            secret.strip(),
        ],
        capture_output=True,
        text=True,
    )
    return res.returncode == 0


def delete_keychain_secret(provider: str) -> bool:
    if sys.platform != "darwin" or not shutil.which("security"):
        return False
    res = subprocess.run(
        ["security", "delete-generic-password", "-s", _keychain_service(provider)],
        capture_output=True,
        text=True,
    )
    return res.returncode == 0


# ── Generic user-supplied JSON keyring reader (never hardcoded) ────────────────

def _read_keyring_entry(keyring_path: Optional[Path], provider_key: str) -> tuple[str, str]:
    if not keyring_path or not keyring_path.is_file():
        return "", ""
    try:
        data = json.loads(keyring_path.read_text(encoding="utf-8"))
        entry = data.get("providers", {}).get(provider_key, {})
        return str(entry.get("apiKey") or "").strip(), str(entry.get("baseUrl") or "").strip()
    except Exception:
        return "", ""


# ── Logged-in Google OAuth / gcloud ADC discovery ──────────────────────────────

def _read_gemini_cli_oauth() -> Optional[AuthCredential]:
    creds_path = Path.home() / ".gemini" / "oauth_creds.json"
    if not creds_path.is_file():
        return None
    try:
        data = json.loads(creds_path.read_text(encoding="utf-8"))
        token = str(data.get("access_token") or "").strip()
        expiry_ms = float(data.get("expiry_date") or 0)
        if not token:
            return None
        if expiry_ms and (expiry_ms / 1000.0) < time.time() + 30:
            return None
        account = ""
        acct_file = Path.home() / ".gemini" / "google_accounts.json"
        if acct_file.is_file():
            acct_data = json.loads(acct_file.read_text(encoding="utf-8"))
            account = str(acct_data.get("active") or "")
        return AuthCredential(
            provider="google",
            mode="bearer",
            secret=token,
            base_url=os.getenv("GEMINI_BASE_URL", DEFAULT_GEMINI_BASE_URL).rstrip("/"),
            source="google-oauth:gemini-cli",
            account=account,
            expires_at=expiry_ms / 1000.0 if expiry_ms else 0.0,
        )
    except Exception:
        return None


def _read_gcloud_adc(*, prefer_vertex: bool = False) -> Optional[AuthCredential]:
    if not shutil.which("gcloud"):
        return None
    tok_res = subprocess.run(
        ["gcloud", "auth", "application-default", "print-access-token"],
        capture_output=True,
        text=True,
        timeout=8,
    )
    if tok_res.returncode != 0 or not tok_res.stdout.strip():
        return None
    token = tok_res.stdout.strip()
    acct = subprocess.run(
        ["gcloud", "config", "get-value", "account"],
        capture_output=True,
        text=True,
        timeout=4,
    ).stdout.strip()
    proj = (
        os.getenv("GOOGLE_CLOUD_PROJECT")
        or subprocess.run(
            ["gcloud", "config", "get-value", "project"],
            capture_output=True,
            text=True,
            timeout=4,
        ).stdout.strip()
    )
    if proj == "(unset)":
        proj = ""

    extra_headers: dict[str, str] = {}
    if prefer_vertex and proj:
        location = os.getenv("GOOGLE_CLOUD_LOCATION", "global")
        base_url = (
            f"https://aiplatform.googleapis.com/v1/projects/{proj}/locations/{location}/publishers/google"
        )
        notes = f"Vertex AI ADC (project={proj})"
    else:
        base_url = os.getenv("GEMINI_BASE_URL", DEFAULT_GEMINI_BASE_URL).rstrip("/")
        if proj:
            extra_headers["x-goog-user-project"] = proj
        notes = (
            "gcloud ADC Bearer token; if HTTP 403 insufficient scopes, run: "
            "`rikugan auth login google --oauth`"
        )

    return AuthCredential(
        provider="google",
        mode="bearer",
        secret=token,
        base_url=base_url,
        source="google-oauth:gcloud-adc",
        account=acct if acct != "(unset)" else "",
        extra_headers=extra_headers,
        expires_at=time.time() + 3000,
        notes=notes,
    )


def resolve_google_auth(
    *,
    keyring_file: Optional[Path] = None,
    auth_mode: Optional[str] = None,
) -> AuthCredential:
    """Resolve Google/Gemini credentials using clean, open-source-safe precedence.

    auth_mode:
      - None / "auto": env -> keychain -> explicit keyring -> gemini-cli OAuth -> gcloud ADC
      - "oauth" / "adc": prefer logged-in Google account (gemini-cli OAuth -> gcloud ADC)
      - "vertex": logged-in gcloud ADC targeting Vertex AI global endpoint
      - "keychain": macOS Keychain only
    """
    mode = (auth_mode or os.getenv("RIKUGAN_GOOGLE_AUTH", "auto")).strip().lower()
    base_url = os.getenv("GEMINI_BASE_URL", DEFAULT_GEMINI_BASE_URL).rstrip("/")

    if mode in ("oauth", "adc", "vertex"):
        if mode != "vertex":
            cli_oauth = _read_gemini_cli_oauth()
            if cli_oauth:
                return cli_oauth
        adc = _read_gcloud_adc(prefer_vertex=(mode == "vertex"))
        if adc:
            return adc
        return AuthCredential(
            provider="google",
            base_url=base_url,
            source=f"missing:{mode}",
            notes="Run `rikugan auth login google --oauth` to sign in with your Google account.",
        )

    if mode == "keychain":
        kc = read_keychain_secret("google")
        if kc:
            return AuthCredential(
                provider="google",
                mode="api_key",
                secret=kc,
                base_url=base_url,
                source="keychain:rikugan.google",
            )
        return AuthCredential(provider="google", base_url=base_url, source="missing:keychain")

    # Standard auto resolution chain
    for env_name in ("GEMINI_API_KEY", "GOOGLE_API_KEY"):
        val = os.getenv(env_name, "").strip()
        if val:
            return AuthCredential(
                provider="google",
                mode="api_key",
                secret=val,
                base_url=base_url,
                source=f"env:{env_name}",
            )

    kc = read_keychain_secret("google")
    if kc:
        return AuthCredential(
            provider="google",
            mode="api_key",
            secret=kc,
            base_url=base_url,
            source="keychain:rikugan.google",
        )

    kr_path = keyring_file or (
        Path(os.environ["RIKUGAN_KEYRING_PATH"]).expanduser()
        if os.getenv("RIKUGAN_KEYRING_PATH")
        else None
    )
    kr_key, kr_url = _read_keyring_entry(kr_path, "gemini")
    if kr_key:
        return AuthCredential(
            provider="google",
            mode="api_key",
            secret=kr_key,
            base_url=(kr_url or base_url).rstrip("/"),
            source="keyring-file",
        )

    cli_oauth = _read_gemini_cli_oauth()
    if cli_oauth:
        return cli_oauth

    adc = _read_gcloud_adc(prefer_vertex=False)
    if adc:
        return adc

    return AuthCredential(
        provider="google",
        base_url=base_url,
        source="unconfigured",
        notes="Set GEMINI_API_KEY, run `rikugan auth login google`, or pass --keyring.",
    )


def resolve_anthropic_auth(*, keyring_file: Optional[Path] = None) -> AuthCredential:
    base_url = os.getenv("ANTHROPIC_BASE_URL", DEFAULT_ANTHROPIC_BASE_URL).rstrip("/")
    env_key = os.getenv("ANTHROPIC_API_KEY", "").strip()
    if env_key:
        return AuthCredential(
            provider="anthropic",
            mode="api_key",
            secret=env_key,
            base_url=base_url,
            source="env:ANTHROPIC_API_KEY",
        )
    kc = read_keychain_secret("anthropic")
    if kc:
        return AuthCredential(
            provider="anthropic",
            mode="api_key",
            secret=kc,
            base_url=base_url,
            source="keychain:rikugan.anthropic",
        )
    kr_path = keyring_file or (
        Path(os.environ["RIKUGAN_KEYRING_PATH"]).expanduser()
        if os.getenv("RIKUGAN_KEYRING_PATH")
        else None
    )
    kr_key, kr_url = _read_keyring_entry(kr_path, "anthropic")
    if kr_key:
        return AuthCredential(
            provider="anthropic",
            mode="api_key",
            secret=kr_key,
            base_url=(kr_url or base_url).rstrip("/"),
            source="keyring-file",
        )
    return AuthCredential(provider="anthropic", base_url=base_url, source="unconfigured")

"""Persistent full-interview session memory & mid-call restart recovery.

Prevents losing conversation context if Rikugan restarts mid-call (e.g. audio reset or
hotfix) and provides a compact rolling memory summary of earlier turns beyond the live
verbatim window so the answer engine stays coherent from minute 1 to minute 60.
"""

from __future__ import annotations

from dataclasses import dataclass, field
import json
from pathlib import Path
import time
from typing import Iterable

DEFAULT_SESSION_MEMORY_PATH = Path("/tmp/rikugan_session_memory.json")


@dataclass
class SessionMemorySnapshot:
    speaker: str = ""
    updated_at: float = 0.0
    turns: list[str] = field(default_factory=list)


class SessionMemoryStore:
    """Lightweight JSON checkpoint for mid-call restart continuity."""

    def __init__(self, path: Path = DEFAULT_SESSION_MEMORY_PATH) -> None:
        self.path = path

    def load_if_recent(self, speaker: str, *, max_age_s: float = 1200.0) -> list[str]:
        """Restore turns if the last checkpoint was for the same speaker within `max_age_s`."""
        if not self.path.is_file():
            return []
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
        except Exception:
            return []
        saved_speaker = str(data.get("speaker") or "").strip().lower()
        target_speaker = speaker.strip().lower()
        updated_at = float(data.get("updated_at") or 0.0)
        if not saved_speaker or saved_speaker != target_speaker:
            return []
        if (time.time() - updated_at) > max_age_s:
            return []
        turns = data.get("turns")
        if not isinstance(turns, list):
            return []
        return [str(t) for t in turns if str(t).strip()][-120:]

    def save(self, speaker: str, turns: Iterable[str]) -> None:
        payload = {
            "speaker": speaker,
            "updated_at": time.time(),
            "turns": [str(t) for t in turns][-120:],
        }
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            tmp = self.path.with_suffix(".tmp")
            tmp.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
            tmp.replace(self.path)
        except Exception:
            pass

    def clear(self) -> None:
        try:
            self.path.unlink(missing_ok=True)
        except Exception:
            pass


def build_rolling_memory_summary(
    turns: list[str],
    *,
    discussed_projects: list[str],
    candidate_questions: list[str],
    verbatim_tail: int = 10,
) -> str:
    """Summarize older interview turns beyond the verbatim window so full history stays visible."""
    parts: list[str] = []
    if discussed_projects:
        parts.append(f"- projects_discussed_chronological: {' -> '.join(discussed_projects)}")
    if candidate_questions:
        parts.append(f"- candidate_questions_already_asked: {' | '.join(candidate_questions[-4:])}")
    older = turns[:-verbatim_tail] if len(turns) > verbatim_tail else []
    if older:
        interviewer_older = [
            t for t in older if not t.startswith("Candidate (me):") and len(t.split()) >= 5
        ][-5:]
        if interviewer_older:
            digest = " ; ".join(t[:110].rstrip() for t in interviewer_older)
            parts.append(f"- earlier_interviewer_topics: {digest}")
    return "\n".join(parts)

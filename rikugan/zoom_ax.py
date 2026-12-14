"""Lightweight Zoom AX Active Speaker tracker."""

from __future__ import annotations

from collections import Counter, deque
import re
import time
from typing import Optional

import httpx

_TILE_RE = re.compile(
    r"^(.*?), (?:Computer audio (?:muted|unmuted)|No audio connected)(?:, Video (?:on|off))?(, active speaker)?"
)


class ZoomSpeakerTracker:
    """Maintains a rolling 30s ring buffer of (monotonic_ts, speaker_name) with -0.9s transition compensation."""

    def __init__(self, relay_url: str = "http://127.0.0.1:9220", default_speaker: str = "Interviewer") -> None:
        self.relay_url = relay_url.rstrip("/")
        self.default_speaker = default_speaker
        self._samples: deque[tuple[float, str]] = deque(maxlen=120)

    def record(self, name: str, ts: Optional[float] = None) -> None:
        if name.strip():
            self._samples.append((ts if ts is not None else time.monotonic(), name.strip()))

    def speaker_for_window(self, start_ts: float, end_ts: float, lag_compensation_s: float = 0.9) -> str:
        lo = start_ts - lag_compensation_s
        hi = end_ts - lag_compensation_s + 0.4
        hits = [name for t, name in self._samples if lo <= t <= hi]
        if not hits:
            return self._samples[-1][1] if self._samples else self.default_speaker
        return Counter(hits).most_common(1)[0][0]

    @staticmethod
    def parse_tile_description(desc: str) -> tuple[Optional[str], bool]:
        m = _TILE_RE.match(desc.strip())
        if not m:
            return None, False
        return m.group(1).strip(), bool(m.group(2))

    async def relay_healthy(self) -> bool:
        try:
            async with httpx.AsyncClient(timeout=1.5) as client:
                r = await client.get(f"{self.relay_url}/health")
                return r.status_code == 200
        except Exception:
            return False

"""Adaptive dual-channel VAD & fast semantic-aware End-of-Turn (EOT) segmenter."""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass
import math
import time
from typing import Callable, Optional

import numpy as np

SAMPLE_RATE = 16_000
FRAME_SAMPLES = 320  # 20 ms
FRAME_MS = 20


@dataclass
class UtteranceSegment:
    source: str          # "remote" | "me"
    turn_id: int
    start_s: float
    end_s: float
    audio: np.ndarray    # 16kHz mono float32
    is_final: bool
    reason: str          # "partial" | "fast_eot" | "pause" | "soft_split" | "eof"
    emitted_monotonic: float


def looks_like_complete_english_turn(text: str) -> bool:
    """Fast heuristic semantic EOT hint: only accelerate on a finished question (`?`).

    Periods (`.`) often terminate sentence #1 of a 2-sentence interviewer setup, so they
    wait for normal_eot_ms instead of cutting mid-question on a short breath.
    """
    s = text.strip()
    if len(s) < 12:
        return False
    if s.endswith("?"):
        words = s.split()
        if len(words) >= 4:
            return True
    return False


class AdaptiveVADSegmenter:
    """20ms-frame adaptive-floor VAD with fast partials and semantic EOT acceleration.

    Compared to meeting-assist's fixed -49 dBFS / 960ms pause:
    - Tracks background noise floor dynamically (handles both Zoom audio & YouTube tracks).
    - Emits partials starting at ~520ms, then every ~480ms so EN->KO captions and Context
      Harvesting run continuously while the speaker is still talking.
    - Commits EOT in 380ms when the latest partial looks syntactically complete (or 620ms
      otherwise), cutting dead air by >500ms before the LLM even starts.
    """

    def __init__(
        self,
        source: str,
        on_segment: Callable[[UtteranceSegment], None],
        on_barge_in: Optional[Callable[[bool], None]] = None,
        *,
        min_threshold_db: float = -44.0,
        fast_eot_ms: int = 680,
        normal_eot_ms: int = 1150,
        soft_split_ms: int = 28000,
        partial_first_ms: int = 560,
        partial_step_ms: int = 600,
    ) -> None:
        self.source = source
        self.on_segment = on_segment
        self.on_barge_in = on_barge_in

        self.min_rms = 10.0 ** (min_threshold_db / 20.0)
        self.noise_floor = self.min_rms * 0.5
        self.fast_eot_frames = max(6, fast_eot_ms // FRAME_MS)
        self.normal_eot_frames = max(self.fast_eot_frames, normal_eot_ms // FRAME_MS)
        self.soft_split_frames = max(100, soft_split_ms // FRAME_MS)
        self.partial_first_frames = max(10, partial_first_ms // FRAME_MS)
        self.partial_step_frames = max(10, partial_step_ms // FRAME_MS)

        self._turn_seq = 0
        self._total_frames = 0
        self._pending = bytearray()
        self._preroll: deque[np.ndarray] = deque(maxlen=10)  # 200ms onset buffer
        self._utterance: list[np.ndarray] = []
        self._voiced_frames = 0
        self._quiet_frames = 0
        self._active = False
        self._latest_partial_text = ""

    def update_partial_hint(self, text: str) -> None:
        """Feed latest English partial back so EOT can accelerate on complete sentences."""
        self._latest_partial_text = text

    def push_float32(self, samples: np.ndarray) -> None:
        if samples.dtype != np.float32:
            samples = samples.astype(np.float32)
        self._pending.extend(samples.tobytes())
        frame_bytes = FRAME_SAMPLES * 4
        usable = (len(self._pending) // frame_bytes) * frame_bytes
        for offset in range(0, usable, frame_bytes):
            frame = np.frombuffer(self._pending[offset : offset + frame_bytes], dtype="<f4").copy()
            self._push_frame(frame)
        del self._pending[:usable]

    def _is_voiced(self, frame: np.ndarray) -> bool:
        rms = float(math.sqrt(float(np.mean(frame * frame)) + 1e-12))
        threshold = max(self.min_rms, self.noise_floor * 2.6)
        voiced = rms >= threshold
        if not voiced:
            # Exponentially track background noise floor only during quiet frames
            self.noise_floor = 0.96 * self.noise_floor + 0.04 * rms
        return voiced

    def _push_frame(self, frame: np.ndarray) -> None:
        voiced = self._is_voiced(frame)
        self._total_frames += 1

        if not self._utterance:
            self._preroll.append(frame)
            if not voiced:
                return
            self._turn_seq += 1
            self._latest_partial_text = ""
            self._utterance.extend(self._preroll)
            self._preroll.clear()
            self._voiced_frames = 1
            self._quiet_frames = 0
            return

        self._utterance.append(frame)
        if voiced:
            self._voiced_frames += 1
            self._quiet_frames = 0
        else:
            self._quiet_frames += 1

        # Barge-in notification once sustained speech (>120ms) begins
        if not self._active and self._voiced_frames >= 6:
            self._active = True
            if self.on_barge_in:
                self.on_barge_in(True)

        # Streaming partial trigger while speaker is talking
        if voiced and (
            self._voiced_frames == self.partial_first_frames
            or (
                self._voiced_frames > self.partial_first_frames
                and (self._voiced_frames - self.partial_first_frames) % self.partial_step_frames == 0
            )
        ):
            self._emit(is_final=False, reason="partial")

        # Fast semantic EOT vs normal silence EOT
        semantic_complete = looks_like_complete_english_turn(self._latest_partial_text)
        eot_limit = self.fast_eot_frames if semantic_complete else self.normal_eot_frames

        if self._quiet_frames >= eot_limit:
            self._finish("fast_eot" if semantic_complete else "pause")
        elif len(self._utterance) >= self.soft_split_frames or (
            len(self._utterance) >= int(self.soft_split_frames * 0.78) and self._quiet_frames >= 7
        ):
            self._finish("soft_split")

    def _emit(self, *, is_final: bool, reason: str) -> None:
        if not self._utterance:
            return
        keep = len(self._utterance)
        if is_final:
            keep = max(1, len(self._utterance) - max(0, self._quiet_frames - 4))
        audio = np.concatenate(self._utterance[:keep])
        start_s = (self._total_frames - len(self._utterance)) * FRAME_SAMPLES / SAMPLE_RATE
        end_s = start_s + len(audio) / SAMPLE_RATE
        self.on_segment(
            UtteranceSegment(
                source=self.source,
                turn_id=self._turn_seq,
                start_s=start_s,
                end_s=end_s,
                audio=audio,
                is_final=is_final,
                reason=reason,
                emitted_monotonic=time.monotonic(),
            )
        )

    def _finish(self, reason: str) -> None:
        if self._voiced_frames >= 8:  # >= 160ms actual speech
            self._emit(is_final=True, reason=reason)
        if reason != "soft_split" and self._active:
            self._active = False
            if self.on_barge_in:
                self.on_barge_in(False)
        self._utterance.clear()
        self._voiced_frames = 0
        self._quiet_frames = 0
        self._latest_partial_text = ""

    def flush(self) -> None:
        if self._utterance:
            self._finish("eof")

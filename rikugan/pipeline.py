"""Real-time streaming orchestrator: Audio/WAV -> VAD -> Gemini Native Audio ASR -> Parallel EN->KO + 4-Layer Context Harness -> 5x-Parallel Spoken Answer."""

from __future__ import annotations

import asyncio
from dataclasses import asdict
from datetime import datetime
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import time
import traceback
from typing import Optional
import wave

import numpy as np

from rikugan.answer_engine import AnswerEngine, is_answerable_turn
from rikugan.asr_engine import BaseASREngine, build_asr_engine
from rikugan.config import RikuganConfig
from rikugan.context_harvester import ContextHarvester, HotContext
from rikugan.prompt_injector import detect_active_project
from rikugan.protocol import HUDUpdate, ParsedAnswer, TurnLatencyRecord
from rikugan.session_memory import SessionMemoryStore
from rikugan.translator import StreamingTranslator
from rikugan.vad_segmenter import AdaptiveVADSegmenter, FRAME_SAMPLES, SAMPLE_RATE, UtteranceSegment
from rikugan.zoom_ax import ZoomSpeakerTracker

REPO_ROOT = Path(__file__).resolve().parent.parent
_HUD_APP_BIN = REPO_ROOT / "native" / ".build" / "RikuganHUD.app" / "Contents" / "MacOS" / "RikuganHUD"
_AUDIO_APP_BIN = REPO_ROOT / "native" / ".build" / "RikuganAudio.app" / "Contents" / "MacOS" / "RikuganAudio"
HUD_BINARY = _HUD_APP_BIN if _HUD_APP_BIN.is_file() else (REPO_ROOT / "native" / ".build" / "RikuganHUD")
AUDIO_BINARY = _AUDIO_APP_BIN if _AUDIO_APP_BIN.is_file() else (REPO_ROOT / "native" / ".build" / "RikuganAudio")
LIVE_FEED_PATH = Path("/tmp/rikugan_live_feed.jsonl")


class HUDBridge:
    """Bidirectional JSONL bridge to the native screen-share-invisible RikuganHUD binary.

    Coalesces high-frequency streaming deltas (~12.5Hz / 80ms) while flushing final commits
    immediately, preventing SwiftUI/WindowServer redraw flicker.
    """

    def __init__(self, enabled: bool = False, min_interval_s: float = 0.08, allow_capture: bool = False) -> None:
        self.enabled = enabled and HUD_BINARY.is_file()
        self.allow_capture = allow_capture
        self._proc: Optional[subprocess.Popen[bytes]] = None
        self.hovered: bool = False
        self._min_interval_s = min_interval_s
        self._last_send_t: float = 0.0
        self._last_payload_str: str = ""

    def start(self) -> None:
        if not self.enabled:
            return
        cmd = [str(HUD_BINARY)]
        if self.allow_capture:
            cmd.append("--allow-capture")
        self._proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=sys.stderr,
        )
        if self._proc.stdout:
            _ = self._proc.stdout.readline()

    async def listen_actions(self, on_action) -> None:
        """Read HUD actions (trigger_answer, hover_enter, hover_leave, quit) without blocking."""
        if not self._proc or not self._proc.stdout:
            return
        loop = asyncio.get_running_loop()
        while self._proc and self._proc.poll() is None:
            line = await loop.run_in_executor(None, self._proc.stdout.readline)
            if not line:
                break
            try:
                msg = json.loads(line.decode("utf-8", errors="replace"))
            except json.JSONDecodeError:
                continue
            action = msg.get("action")
            if action == "hover_enter":
                self.hovered = True
            elif action == "hover_leave":
                self.hovered = False
            elif action and on_action:
                await on_action(action)

    def send(self, update: HUDUpdate, *, force: bool = False) -> None:
        if not self._proc or not self._proc.stdin or self._proc.poll() is not None:
            return
        line = json.dumps(update.to_payload(), ensure_ascii=False) + "\n"
        if line == self._last_payload_str:
            return
        now = time.monotonic()
        if not force and (now - self._last_send_t) < self._min_interval_s:
            return
        self._last_send_t = now
        self._last_payload_str = line
        try:
            self._proc.stdin.write(line.encode("utf-8"))
            self._proc.stdin.flush()
        except (BrokenPipeError, OSError):
            pass

    def close(self) -> None:
        if self._proc:
            try:
                if self._proc.stdin:
                    self._proc.stdin.close()
                self._proc.terminate()
                self._proc.wait(timeout=2)
            except Exception:
                pass
            self._proc = None


class RikuganPipeline:
    def __init__(
        self,
        config: RikuganConfig,
        *,
        harvester: ContextHarvester,
        asr: Optional[BaseASREngine] = None,
        hud: Optional[HUDBridge] = None,
        verbose: bool = True,
    ) -> None:
        self.config = config
        self.harvester = harvester
        self.asr = asr or build_asr_engine(
            config.asr_backend,
            config.asr_model,
            language=config.asr_language,
            google_auth=config.google_auth,
            vocabulary_hints=harvester.harness.vocabulary_hints(),
        )
        self.hud = hud or HUDBridge(enabled=config.show_hud, allow_capture=config.allow_capture)
        tr_dir = "ko-en" if config.asr_language == "ko" else "en-ko"
        self.translator = StreamingTranslator(
            provider=config.translate_provider,
            model=config.translate_model,
            direction=tr_dir,
            google_auth=config.google_auth,
            anthropic_auth=config.anthropic_auth,
        )
        self.answer_engine = AnswerEngine(
            provider=config.answer_provider,
            model=config.answer_model,
            fast_model=config.fast_answer_model,
            enable_refine=config.enable_refine,
            pinned_fact_sheet=harvester.pinned_fact_sheet,
            harness=harvester.harness,
            google_auth=config.google_auth,
            anthropic_auth=config.anthropic_auth,
        )
        self.speaker_tracker = ZoomSpeakerTracker(relay_url=config.relay_url)
        self.verbose = verbose

        self.recent_turns: list[str] = []
        self.records: list[TurnLatencyRecord] = []
        self.session_memory = SessionMemoryStore()
        self._is_live_session: bool = False
        self._barge_in_locked = False
        self._remote_muted = False
        self._has_active_card = False
        self._current_partial_ko = ""
        self._hot_context = HotContext(chunks=[], badges=[], latency_ms=0.0)
        self._last_remote_en = ""
        self._last_remote_speaker = "Interviewer"
        self._speaker_override: Optional[str] = None
        self._partial_translate_task: Optional[asyncio.Task] = None
        self._final_queue: asyncio.Queue[Optional[UtteranceSegment]] = asyncio.Queue()
        self._latest_partial: Optional[UtteranceSegment] = None
        self._partial_event = asyncio.Event()
        self._loop: Optional[asyncio.AbstractEventLoop] = None
        self.quit_event = asyncio.Event()
        self.pull_mode: bool = config.pull_mode
        self._staged_cards: list[tuple[int, HUDUpdate]] = []
        self._current_say_text: str = ""
        self._current_quick_text: str = ""
        self._current_yes_text: str = ""
        self._current_no_text: str = ""
        self._current_ask_text: str = ""
        self._current_next_a_text: str = ""
        self.ear_tts_enabled: bool = config.ear_tts_enabled
        self._ear_tts_task: Optional[asyncio.Task] = None
        self._ear_tts_proc: Optional[asyncio.subprocess.Process] = None
        self._ear_tts_playing: bool = False
        self._last_ear_tts_text: str = ""
        self._last_ear_tts_ended_t: float = 0.0
        self._active_live_proc: Optional[asyncio.subprocess.Process] = None

        self.remote_vad = AdaptiveVADSegmenter(
            "remote",
            on_segment=self._on_segment,
            fast_eot_ms=680,
            normal_eot_ms=1150,
        )
        # Stricter local mic threshold (-32 dBFS) prevents headphone bleed / room hum false triggers
        self.mic_vad = AdaptiveVADSegmenter(
            "me",
            on_segment=self._on_segment,
            on_barge_in=self._on_barge_in,
            min_threshold_db=-32.0,
            fast_eot_ms=520,
            normal_eot_ms=760,
        )

    def _emit_live_feed(self, payload: dict, *, reset: bool = False) -> None:
        """Append structured real-time turn events to /tmp/rikugan_live_feed.jsonl for external live chat copilot mirroring."""
        try:
            payload_out = {"ts": datetime.now().strftime("%H:%M:%S"), **payload}
            mode = "w" if reset else "a"
            with LIVE_FEED_PATH.open(mode, encoding="utf-8") as fh:
                fh.write(json.dumps(payload_out, ensure_ascii=False) + "\n")
                fh.flush()
        except Exception:
            pass

    def _maybe_reload_context(self) -> None:
        if self.harvester.reload_if_changed(min_interval_s=2.0):
            self.answer_engine.pinned_fact_sheet = self.harvester.pinned_fact_sheet
            self.answer_engine.harness = self.harvester.harness
            if hasattr(self.asr, "set_vocabulary_hints"):
                self.asr.set_vocabulary_hints(self.harvester.harness.vocabulary_hints())
            if self.verbose:
                print(
                    f"[Context] Hot-reloaded 4-layer context ({len(self.harvester.chunks)} chunks, {len(self.harvester.harness.projects)} projects)",
                    flush=True,
                )

    def set_candidate_speaking(self, speaking: bool, spoken_text: Optional[str] = None) -> None:
        """Lock HUD & mute remote tap while candidate speaks (live mic or two-way TTS rehearsal)."""
        self._barge_in_locked = speaking
        self._remote_muted = speaking
        if speaking:
            # Never overwrite the card while the candidate is actively speaking aloud!
            self.answer_engine.cancel_refinement()
        if spoken_text and spoken_text.strip():
            clean = spoken_text.strip()
            self.recent_turns.append(f"Candidate (me): {clean}")
        self.hud.send(
            HUDUpdate(
                phase="locked" if speaking else "listening",
                bargeInLocked=speaking,
            ),
            force=True,
        )

    def _on_barge_in(self, speaking: bool) -> None:
        self._barge_in_locked = speaking
        if speaking:
            self.answer_engine.cancel_refinement()
        self.hud.send(HUDUpdate(phase="locked" if speaking else "listening", bargeInLocked=speaking), force=True)

    def _on_segment(self, seg: UtteranceSegment) -> None:
        if not self._loop:
            return
        if seg.is_final:
            self._loop.call_soon_threadsafe(self._final_queue.put_nowait, seg)
        elif seg.source == "remote":
            def _set_partial() -> None:
                self._latest_partial = seg
                self._partial_event.set()
            self._loop.call_soon_threadsafe(_set_partial)

    def stop_ear_prompt(self) -> None:
        if self._ear_tts_proc and self._ear_tts_proc.returncode is None:
            try:
                self._ear_tts_proc.terminate()
            except Exception:
                pass
        self._ear_tts_proc = None
        if self._ear_tts_task and not self._ear_tts_task.done():
            self._ear_tts_task.cancel()
        self._ear_tts_task = None
        if self._ear_tts_playing:
            self._ear_tts_playing = False
            self._last_ear_tts_ended_t = time.monotonic()

    @staticmethod
    def _looks_like_ear_echo(mic_text: str, ear_text: str) -> bool:
        """Detect Bluetooth headphone acoustic bleed of our own Ear-TTS back into the local mic."""
        if not mic_text or not ear_text:
            return False
        m_words = set(re.findall(r"[a-z0-9]{3,}", mic_text.lower()))
        e_words = set(re.findall(r"[a-z0-9]{3,}", ear_text.lower()))
        if not m_words or not e_words:
            return False
        overlap = len(m_words & e_words) / len(m_words)
        return overlap >= 0.55

    def play_ear_prompt(self, english_say: str) -> None:
        """Play English SAY pronunciation privately into user's local audio (NEVER sent to Zoom)."""
        if not self.ear_tts_enabled or not english_say.strip():
            return
        self.stop_ear_prompt()
        clean = (
            english_say.strip()
            .replace("τ²-bench", "tau squared bench")
            .replace("τ²", "tau squared")
            .replace("τ-i18n", "tau i18n")
        )
        self._last_ear_tts_text = clean

        async def _runner() -> None:
            aiff = Path(tempfile.gettempdir()) / f"rikugan_ear_{id(self)}_{time.monotonic_ns()}.aiff"
            try:
                gen = await asyncio.create_subprocess_exec(
                    "say",
                    "-v", self.config.ear_tts_voice,
                    "-r", str(self.config.ear_tts_rate),
                    "-o", str(aiff),
                    clean,
                    stdout=asyncio.subprocess.DEVNULL,
                    stderr=asyncio.subprocess.DEVNULL,
                )
                self._ear_tts_proc = gen
                rc = await gen.wait()
                if rc != 0 or not aiff.is_file():
                    return
                self._ear_tts_playing = True
                play = await asyncio.create_subprocess_exec(
                    "afplay",
                    "-v", f"{self.config.ear_tts_volume:.2f}",
                    str(aiff),
                    stdout=asyncio.subprocess.DEVNULL,
                    stderr=asyncio.subprocess.DEVNULL,
                )
                self._ear_tts_proc = play
                await play.wait()
            except asyncio.CancelledError:
                if self._ear_tts_proc and self._ear_tts_proc.returncode is None:
                    try:
                        self._ear_tts_proc.terminate()
                    except Exception:
                        pass
            finally:
                self._ear_tts_playing = False
                self._last_ear_tts_ended_t = time.monotonic()
                try:
                    aiff.unlink(missing_ok=True)
                except Exception:
                    pass

        self._ear_tts_task = asyncio.create_task(_runner())

    def reveal_next_staged_card(self) -> bool:
        """Instantly reveal the latest background-prepared answer card (0ms) + play Ear-TTS."""
        if not self._staged_cards:
            return False
        # Jump directly to the freshest staged answer so the user never falls behind live dialogue
        _tid, update = self._staged_cards[-1]
        self._staged_cards.clear()
        update.stagedCount = 0
        self._has_active_card = True
        self._current_say_text = update.answerSay or ""
        self._current_quick_text = update.answerQuick or ""
        self._current_yes_text = update.answerYes or update.answerSay or ""
        self._current_no_text = update.answerNo or ""
        self._current_ask_text = update.answerAsk or ""
        self._current_next_a_text = update.answerNextA or ""
        self.hud.send(update, force=True)
        if self._current_say_text:
            self.play_ear_prompt(self._current_say_text)
        if self.verbose:
            print(f"  [HUD] Revealed staged answer on user trigger ({update.tierBadge or 'READY'})", flush=True)
        return True

    async def _on_hud_action(self, action: str) -> None:
        """Handle manual HUD actions (reveal_next, toggle_pull_mode, replay_ear, trigger_answer, toggle_ear_audio, quit)."""
        if action == "quit":
            print("[Rikugan] Quit requested from HUD (✕).", flush=True)
            self.stop_ear_prompt()
            self.quit_event.set()
            if self._active_live_proc and self._active_live_proc.returncode is None:
                try:
                    self._active_live_proc.terminate()
                except Exception:
                    pass
            return
        if action == "toggle_ear_audio":
            self.ear_tts_enabled = not self.ear_tts_enabled
            if not self.ear_tts_enabled:
                self.stop_ear_prompt()
            print(f"[Rikugan] Private Ear-TTS {'ON' if self.ear_tts_enabled else 'OFF'}", flush=True)
            return
        if action == "replay_ear":
            if self._current_say_text:
                was_enabled = self.ear_tts_enabled
                self.ear_tts_enabled = True
                self.play_ear_prompt(self._current_say_text)
                self.ear_tts_enabled = was_enabled
            return
        if action in ("speak_quick", "speak_yes", "speak_no", "speak_ask", "speak_next_a"):
            branch_text = {
                "speak_quick": self._current_quick_text or self._current_say_text,
                "speak_yes": self._current_yes_text or self._current_say_text,
                "speak_no": self._current_no_text,
                "speak_ask": self._current_ask_text,
                "speak_next_a": self._current_next_a_text,
            }.get(action, "")
            if branch_text:
                was_enabled = self.ear_tts_enabled
                self.ear_tts_enabled = True
                self.play_ear_prompt(branch_text)
                self.ear_tts_enabled = was_enabled
            return
        if action == "toggle_pull_mode":
            self.pull_mode = not self.pull_mode
            print(f"[Rikugan] Display mode: {'PIN (수동 확정)' if self.pull_mode else 'AUTO (자동 전환)'}", flush=True)
            if not self.pull_mode and self._staged_cards:
                self.reveal_next_staged_card()
            return
        if action == "reveal_next":
            if self.reveal_next_staged_card():
                return
            action = "trigger_answer"
        if action == "trigger_answer" and self._last_remote_en:
            if self._staged_cards:
                self.reveal_next_staged_card()
                return
            self._maybe_reload_context()
            lock = detect_active_project(self.recent_turns, self._last_remote_en, harness=self.harvester.harness)
            hot = self.harvester.harvest(
                self._last_remote_en,
                self.recent_turns,
                top_k=3,
                active_topic_hint=lock.search_hint if lock else "",
            )
            t0 = time.monotonic()

            res = await self.answer_engine.commit_answer(
                self._last_remote_en,
                hot_context=hot,
                recent_turns=self.recent_turns,
                speaker=self._last_remote_speaker,
                force_card=True,
                on_partial=None,
            )
            if res and not res.parsed.no_card and res.parsed.say:
                self._has_active_card = True
                self._current_say_text = res.parsed.say
                self._current_yes_text = res.parsed.yes or res.parsed.say
                self._current_no_text = res.parsed.no
                self._current_ask_text = res.parsed.ask
                self._current_next_a_text = res.parsed.next_a
                self.hud.send(
                    HUDUpdate(
                        phase="answering",
                        speaker=self._last_remote_speaker,
                        badges=hot.badges,
                        answerSay=res.parsed.say,
                        answerSayKo=res.parsed.say_ko,
                        answerQuick=res.parsed.quick,
                        answerQuickKo=res.parsed.quick_ko,
                        answerRecommended=res.parsed.recommended,
                        answerYes=res.parsed.yes or res.parsed.say,
                        answerYesKo=res.parsed.yes_ko or res.parsed.say_ko,
                        answerNo=res.parsed.no,
                        answerNoKo=res.parsed.no_ko,
                        answerPoints=res.parsed.points,
                        answerAsk=res.parsed.ask,
                        answerAskKo=res.parsed.ask_ko,
                        interviewStage=res.parsed.stage or None,
                        answerNextQ=res.parsed.next_q or None,
                        answerNextQKo=res.parsed.next_q_ko or None,
                        answerNextA=res.parsed.next_a or None,
                        answerNextAKo=res.parsed.next_a_ko or None,
                        commitCard=True,
                        tierBadge=res.tier,
                        stagedCount=0,
                        latencyMs=int((time.monotonic() - t0) * 1000),
                    ),
                    force=True,
                )
                self.play_ear_prompt(res.parsed.say)

    async def _partial_worker(self, stop_event: asyncio.Event) -> None:
        while not stop_event.is_set():
            try:
                await asyncio.wait_for(self._partial_event.wait(), timeout=0.2)
            except asyncio.TimeoutError:
                continue
            self._partial_event.clear()
            seg = self._latest_partial
            self._latest_partial = None
            if seg is None:
                continue

            asr_res = await asyncio.to_thread(self.asr.transcribe, seg.audio)
            if not asr_res.text:
                continue

            self._last_remote_en = asr_res.text
            self.remote_vad.update_partial_hint(asr_res.text)
            self._maybe_reload_context()
            lock = detect_active_project(self.recent_turns, asr_res.text, harness=self.harvester.harness)
            hot = self.harvester.harvest(
                asr_res.text,
                self.recent_turns,
                top_k=3,
                active_topic_hint=lock.search_hint if lock else "",
            )
            self._hot_context = hot
            speaker = self._speaker_override or self.speaker_tracker.speaker_for_window(seg.start_s, seg.end_s)
            self._last_remote_speaker = speaker

            # Smooth-grade zero-churn listening UX:
            # Do NOT rewrite Korean word order every 480ms while the speaker is mid-sentence!
            # Show a calm dimmed live English listening indicator + context badges, and pre-draft
            # silently in the background; commit Korean & English Answer atomically on EOT.
            self.hud.send(
                HUDUpdate(
                    phase="listening",
                    speaker=speaker,
                    captionEn=f"● Listening: {asr_res.text}",
                    badges=hot.badges,
                )
            )

            if self.config.enable_speculative and not self._barge_in_locked and not self.hud.hovered:
                self.answer_engine.start_speculative(
                    asr_res.text,
                    hot_context=hot,
                    recent_turns=self.recent_turns,
                    speaker=speaker,
                )

    async def _final_worker(self) -> None:
        while True:
            seg = await self._final_queue.get()
            if seg is None:
                break
            await self._handle_final(seg)

    async def _handle_final(self, seg: UtteranceSegment) -> None:
        t_eot = seg.emitted_monotonic
        asr_res = await asyncio.to_thread(self.asr.transcribe, seg.audio)
        en_text = asr_res.text
        if not en_text:
            return

        if seg.source == "me":
            # Drop acoustic bleed from our own Ear-TTS (Bluetooth HFP headphone leakage)
            recently_played_ear = self._ear_tts_playing or (time.monotonic() - self._last_ear_tts_ended_t) < 5.5
            if recently_played_ear and self._looks_like_ear_echo(en_text, self._last_ear_tts_text):
                if self.verbose:
                    print(f"[ME echo filtered] {en_text}", flush=True)
                return
            self.recent_turns.append(f"Candidate (me): {en_text}")
            if self._is_live_session:
                self.session_memory.save(self._speaker_override or self._last_remote_speaker, self.recent_turns)
            self._emit_live_feed(
                {
                    "event": "me",
                    "turn_id": seg.turn_id,
                    "speaker": "Candidate (ME)",
                    "en": en_text,
                }
            )
            if self.verbose:
                print(f"[ME {seg.start_s:5.1f}s] {en_text}", flush=True)
            return

        speaker = self._speaker_override or self.speaker_tracker.speaker_for_window(seg.start_s, seg.end_s)
        self._last_remote_en = en_text
        self._last_remote_speaker = speaker
        self._maybe_reload_context()
        lock = detect_active_project(self.recent_turns, en_text, harness=self.harvester.harness)
        hot = self.harvester.harvest(
            en_text,
            self.recent_turns,
            top_k=3,
            active_topic_hint=lock.search_hint if lock else "",
        )
        self._hot_context = hot

        if self._partial_translate_task and not self._partial_translate_task.done():
            self._partial_translate_task.cancel()

        async def _run_translate():
            # Commit finalized Korean translation cleanly in one shot (~350-550ms total)
            # and append to the scrollable conversation transcript feed!
            res = await self.translator.translate_stream(en_text, on_delta=None)
            self._current_partial_ko = ""
            if res.korean:
                self.hud.send(
                    HUDUpdate(
                        phase="drafting" if answerable else "listening",
                        speaker=speaker,
                        captionKo=res.korean,
                        captionEn="",
                        appendTranscript={"role": "remote", "speaker": speaker, "ko": res.korean, "en": en_text},
                        badges=hot.badges,
                    ),
                    force=True,
                )
            return res

        # Always generate answers on remote interviewer turns (never suppress just because local mic had noise)
        answerable = is_answerable_turn(en_text)
        first_answer_ms: Optional[float] = None
        quick_committed_live = False
        this_turn_id = seg.turn_id

        def _on_refined(ref_res) -> None:
            p = ref_res.parsed
            # Smooth Zero-Churn Immutability Rule:
            # ONLY upgrade cards still sitting UNSEEN in `_staged_cards`!
            # NEVER overwrite an active card the candidate's eyes are already reading!
            for idx, (tid, staged) in enumerate(self._staged_cards):
                if tid == this_turn_id:
                    staged.answerSay = p.say
                    staged.answerSayKo = p.say_ko
                    staged.answerRecommended = p.recommended
                    staged.answerYes = p.yes or p.say
                    staged.answerYesKo = p.yes_ko or p.say_ko
                    staged.answerNo = p.no
                    staged.answerNoKo = p.no_ko
                    staged.answerPoints = (
                        p.points[:2] + [f"Next Q: {p.next_q}"]
                        if p.next_q
                        else p.points
                    )
                    staged.answerAsk = p.ask
                    staged.answerAskKo = p.ask_ko
                    staged.interviewStage = p.stage or staged.interviewStage
                    staged.answerNextQ = p.next_q or staged.answerNextQ
                    staged.answerNextQKo = p.next_q_ko or staged.answerNextQKo
                    staged.answerNextA = p.next_a or staged.answerNextA
                    staged.answerNextAKo = p.next_a_ko or staged.answerNextAKo
                    staged.tierBadge = ref_res.tier
                    staged.latencyMs = int((time.monotonic() - t_eot) * 1000)
                    self._staged_cards[idx] = (tid, staged)
                    if self.verbose:
                        print(f"  [NEON ★ STAGED +{staged.latencyMs}ms · rec={p.recommended.upper()}] YES: {p.yes or p.say}", flush=True)
                    return
            # Already displayed on HUD -> strictly immutable, do not mutate mid-read!
            return

        async def _run_answer():
            nonlocal first_answer_ms, quick_committed_live
            if not answerable:
                return None

            def _on_ans(parsed: ParsedAnswer, _ttft: float) -> None:
                nonlocal first_answer_ms, quick_committed_live
                if parsed.no_card or not (parsed.quick or parsed.say):
                    return
                if first_answer_ms is None:
                    first_answer_ms = (time.monotonic() - t_eot) * 1000
                # Stage 1: Push instant QUICK opener immediately (~0.6-0.9s) whenever HUD is ready to display!
                if parsed.quick and not quick_committed_live and (not self.pull_mode or not self._has_active_card):
                    quick_committed_live = True
                    self._has_active_card = True
                    self._current_quick_text = parsed.quick
                    self._current_say_text = parsed.quick
                    self.hud.send(
                        HUDUpdate(
                            phase="answering",
                            speaker=speaker,
                            badges=hot.badges,
                            answerSay=parsed.quick,
                            answerSayKo=parsed.quick_ko,
                            answerQuick=parsed.quick,
                            answerQuickKo=parsed.quick_ko,
                            commitCard=True,
                            tierBadge="⚡ QUICK",
                            stagedCount=0,
                            latencyMs=int(first_answer_ms),
                        ),
                        force=True,
                    )
                    if self.verbose:
                        print(f"  [⚡ QUICK +{int(first_answer_ms)}ms] {parsed.quick}", flush=True)

            force_substantive = self.config.always_answer or len(en_text.split()) >= 6
            return await self.answer_engine.commit_answer(
                en_text,
                hot_context=hot,
                recent_turns=self.recent_turns,
                speaker=speaker,
                force_card=force_substantive,
                on_partial=_on_ans,
                on_refined=_on_refined,
            )

        tr_res, ans_res = await asyncio.gather(_run_translate(), _run_answer())
        if ans_res and not ans_res.parsed.no_card and ans_res.parsed.say:
            card_update = HUDUpdate(
                phase="answering",
                speaker=speaker,
                badges=hot.badges,
                answerSay=ans_res.parsed.say,
                answerSayKo=ans_res.parsed.say_ko,
                answerQuick=ans_res.parsed.quick,
                answerQuickKo=ans_res.parsed.quick_ko,
                answerRecommended=ans_res.parsed.recommended,
                answerYes=ans_res.parsed.yes or ans_res.parsed.say,
                answerYesKo=ans_res.parsed.yes_ko or ans_res.parsed.say_ko,
                answerNo=ans_res.parsed.no,
                answerNoKo=ans_res.parsed.no_ko,
                answerPoints=ans_res.parsed.points,
                answerAsk=ans_res.parsed.ask,
                answerAskKo=ans_res.parsed.ask_ko,
                interviewStage=ans_res.parsed.stage or None,
                answerNextQ=ans_res.parsed.next_q or None,
                answerNextQKo=ans_res.parsed.next_q_ko or None,
                answerNextA=ans_res.parsed.next_a or None,
                answerNextAKo=ans_res.parsed.next_a_ko or None,
                commitCard=not quick_committed_live,
                replaceCard=quick_committed_live,
                tierBadge=ans_res.tier,
                stagedCount=0,
                latencyMs=int(first_answer_ms) if first_answer_ms is not None else int(ans_res.ttft_ms),
            )
            # In real-meeting PIN/Pull mode: first card shows immediately; every subsequent card
            # stages in the background so your eyes & ear audio are NEVER interrupted mid-answer!
            if self.pull_mode and self._has_active_card and not quick_committed_live:
                card_update.commitCard = True
                card_update.replaceCard = False
                self._staged_cards.append((this_turn_id, card_update))
                if len(self._staged_cards) > 6:
                    self._staged_cards.pop(0)
                self.hud.send(
                    HUDUpdate(
                        phase="listening",
                        speaker=speaker,
                        badges=hot.badges,
                        stagedCount=len(self._staged_cards),
                    ),
                    force=True,
                )
                if self.verbose:
                    print(f"  [STAGED #{len(self._staged_cards)}] 다음 답변 준비 완료 — HUD `다음 답변 ▶` 또는 ⌃⌥↵ 클릭 시 즉시 표시", flush=True)
            else:
                self._has_active_card = True
                self._current_say_text = ans_res.parsed.say
                self._current_quick_text = ans_res.parsed.quick
                self._current_yes_text = ans_res.parsed.yes or ans_res.parsed.say
                self._current_no_text = ans_res.parsed.no
                self._current_ask_text = ans_res.parsed.ask
                self._current_next_a_text = ans_res.parsed.next_a
                self.hud.send(card_update, force=True)
                self.play_ear_prompt(ans_res.parsed.say)
        elif answerable:
            self.hud.send(HUDUpdate(phase="listening", speaker=speaker), force=True)
        self.recent_turns.append(f"{speaker}: {en_text}")
        if self._is_live_session:
            self.session_memory.save(self._speaker_override or speaker, self.recent_turns)

        parsed = ans_res.parsed if ans_res else ParsedAnswer()
        rec = TurnLatencyRecord(
            turn_id=seg.turn_id,
            speaker=speaker,
            english_text=en_text,
            korean_caption=tr_res.korean,
            answer_say="" if parsed.no_card else parsed.say,
            answer_say_ko="" if parsed.no_card else parsed.say_ko,
            answer_recommended="yes" if parsed.no_card else parsed.recommended,
            answer_yes="" if parsed.no_card else (parsed.yes or parsed.say),
            answer_yes_ko="" if parsed.no_card else (parsed.yes_ko or parsed.say_ko),
            answer_no="" if parsed.no_card else parsed.no,
            answer_no_ko="" if parsed.no_card else parsed.no_ko,
            answer_points=[] if parsed.no_card else parsed.points,
            answer_ask="" if parsed.no_card else parsed.ask,
            answer_ask_ko="" if parsed.no_card else parsed.ask_ko,
            interview_stage="" if parsed.no_card else parsed.stage,
            predicted_next_q="" if parsed.no_card else parsed.next_q,
            predicted_next_q_ko="" if parsed.no_card else parsed.next_q_ko,
            predicted_next_a="" if parsed.no_card else parsed.next_a,
            predicted_next_a_ko="" if parsed.no_card else parsed.next_a_ko,
            matched_badges=[b.label for b in hot.badges],
            asr_decode_ms=round(asr_res.decode_ms, 1),
            context_harvest_ms=round(hot.latency_ms, 2),
            translate_ttft_ms=round(tr_res.ttft_ms, 1),
            translate_total_ms=round(tr_res.total_ms, 1),
            answer_ttft_ms=round(ans_res.ttft_ms, 1) if ans_res and not parsed.no_card else None,
            answer_total_ms=round(ans_res.total_ms, 1) if ans_res else None,
            eot_to_first_answer_ms=round(first_answer_ms, 1) if first_answer_ms is not None else None,
            speculative_hit=ans_res.speculative_hit if ans_res else False,
            no_card_skipped=parsed.no_card,
            translate_backend=tr_res.backend,
            answer_backend=ans_res.backend if ans_res else "",
            cache_read_tokens=ans_res.cache_read_tokens if ans_res else 0,
            cache_creation_tokens=ans_res.cache_creation_tokens if ans_res else 0,
        )
        self.records.append(rec)
        if not parsed.no_card and rec.answer_say:
            self.harvester.harness.accumulate_memory(
                speaker=rec.speaker,
                stage=rec.interview_stage or "LIVE",
                question=rec.english_text,
                answer=rec.answer_say,
                project=lock.name if lock else "",
                next_q=rec.predicted_next_q,
            )
        self._emit_live_feed(
            {
                "event": "turn",
                "turn_id": rec.turn_id,
                "speaker": rec.speaker,
                "en": rec.english_text,
                "ko": rec.korean_caption,
                "quick": "" if parsed.no_card else parsed.quick,
                "quick_ko": "" if parsed.no_card else parsed.quick_ko,
                "yes": rec.answer_yes,
                "yes_ko": rec.answer_yes_ko,
                "no": rec.answer_no,
                "no_ko": rec.answer_no_ko,
                "ask": rec.answer_ask,
                "ask_ko": rec.answer_ask_ko,
                "stage": rec.interview_stage,
                "next_q": rec.predicted_next_q,
                "next_q_ko": rec.predicted_next_q_ko,
                "next_a": rec.predicted_next_a,
                "next_a_ko": rec.predicted_next_a_ko,
                "recommended": rec.answer_recommended,
                "points": rec.answer_points,
                "badges": rec.matched_badges,
                "no_card": rec.no_card_skipped,
                "latency_ms": rec.eot_to_first_answer_ms,
            }
        )

        if self.verbose:
            tag = "NO-CARD" if rec.no_card_skipped else ("SPEC-HIT" if rec.speculative_hit else "LIVE")
            print(f"\n── Turn #{rec.turn_id} [{seg.start_s:.1f}s–{seg.end_s:.1f}s · {seg.reason}] ──", flush=True)
            print(f"  EN  : {rec.english_text}", flush=True)
            print(f"  KO  : {rec.korean_caption} [{rec.translate_backend} · {rec.translate_ttft_ms}ms]", flush=True)
            print(f"  CTX : {', '.join(rec.matched_badges) or '(pinned sheet)'} ({rec.context_harvest_ms:.2f}ms)", flush=True)
            if rec.no_card_skipped:
                print(f"  CARD: (no_card — monologue/setup, keeping HUD calm) [ASR={rec.asr_decode_ms}ms]", flush=True)
            elif rec.answer_say:
                print(f"  YES{' ★' if rec.answer_recommended == 'yes' else ''}: {rec.answer_yes or rec.answer_say}", flush=True)
                if rec.answer_yes_ko or rec.answer_say_ko:
                    print(f"    뜻 : {rec.answer_yes_ko or rec.answer_say_ko}", flush=True)
                if rec.answer_no:
                    print(f"  NO {' ★' if rec.answer_recommended == 'no' else ''}: {rec.answer_no}", flush=True)
                    if rec.answer_no_ko:
                        print(f"    뜻 : {rec.answer_no_ko}", flush=True)
                if rec.answer_ask:
                    print(f"  ASK{' ★' if rec.answer_recommended == 'ask' else ''}: {rec.answer_ask}", flush=True)
                    if rec.answer_ask_ko:
                        print(f"    뜻 : {rec.answer_ask_ko}", flush=True)
                for pt in rec.answer_points:
                    print(f"    ▸ {pt}", flush=True)
                if rec.predicted_next_q:
                    print(f"  NEXT Q [{rec.interview_stage or 'LIVE'}]: {rec.predicted_next_q}", flush=True)
                    if rec.predicted_next_q_ko:
                        print(f"    뜻 : {rec.predicted_next_q_ko}", flush=True)
                if rec.predicted_next_a:
                    print(f"  NEXT A: {rec.predicted_next_a}", flush=True)
                    if rec.predicted_next_a_ko:
                        print(f"    뜻 : {rec.predicted_next_a_ko}", flush=True)
                print(
                    f"  LAT : ASR={rec.asr_decode_ms}ms | KO_TTFT={rec.translate_ttft_ms}ms | "
                    f"ANS_TTFT={rec.answer_ttft_ms}ms | EOT→1stAns={rec.eot_to_first_answer_ms}ms "
                    f"[{tag} · {rec.answer_backend}]",
                    flush=True,
                )

    async def replay_wav(
        self,
        wav_path: Path,
        *,
        realtime: bool = True,
        max_seconds: Optional[float] = None,
        speed: float = 1.0,
        play_audio: bool = False,
        speaker_label: Optional[str] = None,
        linger_seconds: float = 0.0,
    ) -> list[TurnLatencyRecord]:
        self._loop = asyncio.get_running_loop()
        self._speaker_override = speaker_label
        self._is_live_session = False
        self._emit_live_feed(
            {
                "event": "session_start",
                "speaker": speaker_label or "Zoom Speaker",
                "app": self.config.zoom_app_bundle,
                "translate_model": self.config.translate_model,
            },
            reset=True,
        )
        self.hud.start()
        self.hud.send(
            HUDUpdate(
                phase="listening",
                speaker=speaker_label or "Interviewer",
                audioLabel="REPLAY",
                audioActive=True,
                modelLabel=f"{self.asr.name} · {self.config.translate_model} · {self.config.answer_model}",
            )
        )
        if self.verbose:
            print(
                f"[Rikugan] Warming up ASR ({self.asr.name}) | Translator={self.config.translate_provider}:{self.config.translate_model} | Answer={self.config.answer_model}",
                flush=True,
            )
        await asyncio.to_thread(self.asr.warmup)
        if self.verbose:
            print(f"[Rikugan] Replaying {wav_path.name} (realtime={realtime}, speed={speed}x, play_audio={play_audio})...", flush=True)

        stop_event = asyncio.Event()
        p_task = asyncio.create_task(self._partial_worker(stop_event))
        f_task = asyncio.create_task(self._final_worker())
        hud_task = asyncio.create_task(self.hud.listen_actions(self._on_hud_action)) if self.hud.enabled else None
        audio_proc: Optional[subprocess.Popen[bytes]] = None

        try:
            with wave.open(str(wav_path), "rb") as wf:
                assert wf.getframerate() == SAMPLE_RATE, f"Expected 16kHz WAV, got {wf.getframerate()}"
                assert wf.getnchannels() == 1, f"Expected mono WAV, got {wf.getnchannels()}"
                total_frames = wf.getnframes()
                limit_frames = int(max_seconds * SAMPLE_RATE) if max_seconds else total_frames
                frames_read = 0
                if play_audio and realtime:
                    cmd = ["afplay", "-r", f"{max(0.5, min(2.0, speed)):.2f}", str(wav_path)]
                    audio_proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                t_start = time.monotonic()

                while frames_read < min(total_frames, limit_frames):
                    raw = wf.readframes(FRAME_SAMPLES)
                    if not raw:
                        break
                    pcm = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768.0
                    self.remote_vad.push_float32(pcm)
                    frames_read += len(pcm)
                    if realtime:
                        expected_elapsed = (frames_read / SAMPLE_RATE) / max(0.1, speed)
                        sleep_for = expected_elapsed - (time.monotonic() - t_start)
                        if sleep_for > 0:
                            await asyncio.sleep(sleep_for)
                    else:
                        await asyncio.sleep(0)

            self.remote_vad.flush()
            stop_event.set()
            await self._final_queue.put(None)
            await asyncio.gather(p_task, f_task)
            if linger_seconds > 0 and self.hud.enabled:
                await asyncio.sleep(linger_seconds)
        finally:
            if audio_proc and audio_proc.poll() is None:
                audio_proc.terminate()
                try:
                    audio_proc.wait(timeout=1.5)
                except Exception:
                    audio_proc.kill()
            if hud_task:
                hud_task.cancel()
            await self.translator.close()
            await self.answer_engine.close()
            self.hud.close()
            self._emit_live_feed({"event": "session_end", "turns": len(self.records)})
            self._save_live_session_report()
        return self.records

    async def run_live(self, *, speaker_label: Optional[str] = None) -> None:
        if not AUDIO_BINARY.is_file():
            raise FileNotFoundError(f"Native audio binary missing: {AUDIO_BINARY}. Run native/build.sh first.")

        self._loop = asyncio.get_running_loop()
        self._speaker_override = speaker_label
        self._is_live_session = True
        # Mid-call restart recovery: auto-restore recent turns if restarted within 20m for same speaker
        if not self.recent_turns and speaker_label:
            restored = self.session_memory.load_if_recent(speaker_label, max_age_s=1200.0)
            if restored:
                self.recent_turns.extend(restored)
                if self.verbose:
                    print(f"[Rikugan] Restored {len(restored)} turns from mid-call session memory ({speaker_label})", flush=True)
        self._emit_live_feed(
            {
                "event": "session_start",
                "speaker": speaker_label or "Zoom Speaker",
                "app": self.config.zoom_app_bundle,
                "translate_model": self.config.translate_model,
            },
            reset=True,
        )
        self.hud.start()
        self.hud.send(
            HUDUpdate(
                phase="listening",
                speaker=speaker_label or "Zoom Speaker",
                audioLabel="CONNECTING",
                audioActive=False,
                earAudioEnabled=self.ear_tts_enabled,
                pullMode=self.pull_mode,
                stagedCount=0,
                modelLabel=f"{self.asr.name} · {self.config.translate_model} · {self.config.answer_model}",
            )
        )
        await asyncio.to_thread(self.asr.warmup)

        stop_event = asyncio.Event()
        p_task = asyncio.create_task(self._partial_worker(stop_event))
        f_task = asyncio.create_task(self._final_worker())
        hud_task = asyncio.create_task(self.hud.listen_actions(self._on_hud_action)) if self.hud.enabled else None

        cmd = [
            str(AUDIO_BINARY),
            "--source", self.config.audio_source,
            "--backend", self.config.audio_backend,
            "--app", self.config.zoom_app_bundle,
        ]
        print(f"[Rikugan] Live audio capture starting ({' '.join(cmd)}). Hotkeys: Ctrl+Opt+H/T/M/Enter. Press Ctrl+C to stop.", flush=True)

        current_audio_label = "ZOOM TAP" if self.config.zoom_app_bundle == "us.zoom.xos" else "SYSTEM TAP"
        last_audio_active: Optional[bool] = None
        proc: Optional[asyncio.subprocess.Process] = None
        restarts = 0
        stderr_task: Optional[asyncio.Task] = None
        try:
            # Self-healing audio supervisor: if macOS/Bluetooth/Zoom resets CoreAudio or any
            # transient framing error happens, log full details and respawn RikuganAudio cleanly
            # WITHOUT ever closing RikuganHUD!
            while not self.quit_event.is_set():
                proc = await asyncio.create_subprocess_exec(
                    *cmd,
                    stdout=asyncio.subprocess.PIPE,
                    stderr=asyncio.subprocess.PIPE,
                )
                self._active_live_proc = proc
                assert proc.stdout is not None

                async def _drain_stderr(p: asyncio.subprocess.Process) -> None:
                    if not p.stderr:
                        return
                    while True:
                        line = await p.stderr.readline()
                        if not line:
                            break
                        txt = line.decode("utf-8", errors="replace").rstrip()
                        if txt:
                            print(f"[Audio stderr] {txt}", flush=True)

                stderr_task = asyncio.create_task(_drain_stderr(proc))
                try:
                    while True:
                        header = await proc.stdout.readexactly(5)
                        tag = header[0]
                        (length,) = struct.unpack("<I", header[1:5])
                        if length > 4_000_000:
                            raise ValueError(f"Corrupt audio frame length={length} tag={tag}")
                        payload = await proc.stdout.readexactly(length) if length else b""
                        if tag == 0:
                            if not self._remote_muted and len(payload) % 4 == 0:
                                self.remote_vad.push_float32(np.frombuffer(payload, dtype="<f4"))
                        elif tag == 1:
                            if len(payload) % 4 == 0:
                                self.mic_vad.push_float32(np.frombuffer(payload, dtype="<f4"))
                        elif tag == 6:
                            parts = payload.decode("utf-8", errors="replace").split("|")
                            if len(parts) >= 3:
                                active = parts[2] == "1"
                                if active != last_audio_active:
                                    last_audio_active = active
                                    self.hud.send(HUDUpdate(audioLabel=current_audio_label, audioActive=active))
                        elif tag in (4, 5):
                            msg = payload.decode("utf-8", errors="replace")
                            if self.verbose:
                                print(f"[Audio] {msg}", flush=True)
                            if tag == 5 and (msg.startswith("tap|") or msg.startswith("sck|")):
                                target = msg.split("|")[1] if "|" in msg else "system"
                                current_audio_label = "ZOOM TAP" if "us.zoom.xos" in target else "SYS TAP"
                                self.hud.send(HUDUpdate(audioLabel=current_audio_label, audioActive=False), force=True)
                except asyncio.IncompleteReadError:
                    rc = await proc.wait()
                    if self.quit_event.is_set():
                        break
                    restarts += 1
                    print(f"[Audio] Capture process exited (rc={rc}, restart #{restarts}) — keeping HUD alive & reconnecting...", flush=True)
                    self.hud.send(HUDUpdate(audioLabel="RECONNECT", audioActive=False), force=True)
                    await asyncio.sleep(min(2.0, 0.5 * restarts))
                except Exception as exc:
                    if self.quit_event.is_set():
                        break
                    restarts += 1
                    print(f"[Audio] Unexpected stream error (restart #{restarts}): {exc!r} — keeping HUD alive & reconnecting...", flush=True)
                    traceback.print_exc()
                    if proc.returncode is None:
                        proc.terminate()
                        await proc.wait()
                    self.hud.send(HUDUpdate(audioLabel="RECONNECT", audioActive=False), force=True)
                    await asyncio.sleep(min(2.0, 0.5 * restarts))
                finally:
                    if stderr_task and not stderr_task.done():
                        stderr_task.cancel()
        except (asyncio.CancelledError, KeyboardInterrupt) as exc:
            print(f"[Rikugan] run_live stopped ({type(exc).__name__})", flush=True)
        except Exception as exc:
            print(f"[Rikugan] run_live FATAL: {exc!r}", flush=True)
            traceback.print_exc()
        finally:
            self.stop_ear_prompt()
            if stderr_task and not stderr_task.done():
                stderr_task.cancel()
            if proc and proc.returncode is None:
                proc.terminate()
            self.remote_vad.flush()
            self.mic_vad.flush()
            stop_event.set()
            await self._final_queue.put(None)
            if hud_task:
                hud_task.cancel()
            await asyncio.gather(p_task, f_task, return_exceptions=True)
            await self.translator.close()
            await self.answer_engine.close()
            self.hud.close()
            self._emit_live_feed({"event": "session_end", "turns": len(self.records)})
            self._save_live_session_report()

    def _save_live_session_report(self) -> None:
        if not self.config.save_dir or (not self.records and not self.recent_turns):
            return
        ts = datetime.now().strftime("%Y%m%d-%H%M%S")
        out_dir = Path(self.config.save_dir) / f"live-{ts}"
        out_dir.mkdir(parents=True, exist_ok=True)
        (out_dir / "records.json").write_text(
            json.dumps([asdict(r) for r in self.records], ensure_ascii=False, indent=2),
            encoding="utf-8",
        )
        lines = [
            f"# Rikugan Live Meeting Report ({ts})",
            f"- **Speaker**: `{self._speaker_override or 'Zoom Speaker'}`",
            f"- **Mode**: `{'PIN (수동 확정)' if self.pull_mode else 'AUTO (자동 전환)'}`",
            f"- **Interviewer Turns**: `{len(self.records)}` | **Total Dialogue Entries**: `{len(self.recent_turns)}`",
            "",
            "## Full Conversation Log",
            "",
        ]
        for turn in self.recent_turns:
            lines.append(f"- {turn}")
        if self.records:
            lines.extend(["", "## Generated Answer Cards & Latency", ""])
            for r in self.records:
                lines.append(f"### Turn #{r.turn_id}")
                lines.append(f"- **EN**: {r.english_text}")
                if r.korean_caption:
                    lines.append(f"- **KO**: {r.korean_caption}")
                if r.answer_say:
                    lines.append(f"- **SAY**: {r.answer_say}")
                if r.answer_say_ko:
                    lines.append(f"- **뜻**: {r.answer_say_ko}")
                if r.answer_points:
                    for pt in r.answer_points:
                        lines.append(f"  - {pt}")
                if r.predicted_next_q:
                    lines.append(f"- **NEXT Q ({r.interview_stage or 'LIVE'})**: {r.predicted_next_q}")
                if r.predicted_next_a:
                    lines.append(f"- **NEXT A**: {r.predicted_next_a}")
                lines.append(
                    f"- **Latency**: ASR={r.asr_decode_ms:.0f}ms | KO={r.translate_ttft_ms or 0:.0f}ms | "
                    f"1stAns={r.eot_to_first_answer_ms or 0:.0f}ms [{r.answer_backend}]"
                )
                lines.append("")
        report_path = out_dir / "meeting_report.md"
        report_path.write_text("\n".join(lines), encoding="utf-8")
        print(f"\n[SESSION_REPORT_PATH] {report_path}", flush=True)

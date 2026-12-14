"""Typed protocol contracts, Smooth-inspired incremental partial JSON card parser, and telemetry."""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
import re
from typing import Any, Optional


@dataclass
class ContextBadge:
    id: str
    label: str
    score: float = 0.0


@dataclass
class ParsedAnswer:
    say: str = ""
    say_ko: str = ""
    quick: str = ""
    quick_ko: str = ""
    recommended: str = "yes"  # "yes" | "no" | "ask"
    yes: str = ""
    yes_ko: str = ""
    no: str = ""
    no_ko: str = ""
    points: list[str] = field(default_factory=list)
    ask: str = ""
    ask_ko: str = ""
    stage: str = ""
    next_q: str = ""
    next_q_ko: str = ""
    next_a: str = ""
    next_a_ko: str = ""
    no_card: bool = False
    raw: str = ""


_SECTION_RE = re.compile(r"^(SAY|POINTS|ASK)\s*:\s*(.*)$", re.IGNORECASE)
_UNESCAPE_MAP = {"n": "\n", "r": "\r", "t": "\t", '"': '"', "\\": "\\", "/": "/"}


def _read_json_string(buf: str, start: int) -> tuple[str, bool, int]:
    """Read a possibly incomplete JSON string literal starting at opening quote."""
    n = len(buf)
    i = start + 1
    out: list[str] = []
    while i < n:
        c = buf[i]
        if c == "\\":
            if i + 1 >= n:
                return "".join(out), False, n
            nxt = buf[i + 1]
            if nxt == "u":
                if i + 6 > n:
                    return "".join(out), False, n
                hex_part = buf[i + 2 : i + 6]
                try:
                    out.append(chr(int(hex_part, 16)))
                except ValueError:
                    return "".join(out), False, n
                i += 6
                continue
            out.append(_UNESCAPE_MAP.get(nxt, nxt))
            i += 2
            continue
        if c == '"':
            return "".join(out), True, i + 1
        out.append(c)
        i += 1
    return "".join(out), False, n


def _read_json_string_array(buf: str, start: int) -> tuple[list[str], bool, int]:
    """Read a possibly incomplete JSON array of strings starting at '['."""
    n = len(buf)
    i = start + 1
    items: list[str] = []
    while i < n:
        while i < n and buf[i] in " \t\r\n,":
            i += 1
        if i >= n:
            return items, False, n
        if buf[i] == "]":
            return items, True, i + 1
        if buf[i] == '"':
            val, done, i = _read_json_string(buf, i)
            if val.strip():
                items.append(val.strip())
            if not done:
                return items, False, n
        else:
            break
    return items, False, n


def parse_partial_card_json(buffer: str) -> ParsedAnswer:
    """Incrementally parse streaming partial JSON card (inspired by Smooth 2.0.39 parsePartialCard).

    Supports:
      {"no_card": true}
      {"say": "...", "points": ["...", "..."], "ask": "..."}
    Returns partially populated fields on every streamed character before the JSON closes!
    """
    out = ParsedAnswer(raw=buffer)
    start = buffer.find("{")
    if start < 0:
        return out
    n = len(buffer)
    i = start + 1

    def skip_ws() -> None:
        nonlocal i
        while i < n and buffer[i] in " \t\r\n":
            i += 1

    while i < n:
        skip_ws()
        if i >= n:
            break
        c = buffer[i]
        if c == ",":
            i += 1
            continue
        if c == "}":
            break
        if c != '"':
            break
        key, key_done, i = _read_json_string(buffer, i)
        if not key_done:
            break
        skip_ws()
        if i >= n or buffer[i] != ":":
            break
        i += 1
        skip_ws()
        if i >= n:
            break
        v = buffer[i]
        if v == '"':
            val, val_done, i = _read_json_string(buffer, i)
            if key in ("recommended", "stance", "best"):
                norm = val.strip().lower()
                if norm in ("yes", "no", "ask"):
                    out.recommended = norm
            elif key in ("quick", "opener"):
                out.quick = val.strip()
            elif key in ("quick_ko", "opener_ko"):
                out.quick_ko = val.strip()
            elif key in ("yes", "affirmative"):
                out.yes = val.strip()
            elif key == "yes_ko":
                out.yes_ko = val.strip()
            elif key in ("no", "pushback", "negative"):
                out.no = val.strip()
            elif key == "no_ko":
                out.no_ko = val.strip()
            elif key in ("say", "line"):
                out.say = val.strip()
            elif key in ("say_ko", "translation", "ko"):
                out.say_ko = val.strip()
            elif key in ("ask", "why", "question"):
                out.ask = val.strip()
            elif key == "ask_ko":
                out.ask_ko = val.strip()
            elif key in ("stage", "interview_stage"):
                out.stage = val.strip()
            elif key in ("next_q", "predicted_next_q", "followup_q"):
                out.next_q = val.strip()
            elif key in ("next_q_ko", "predicted_next_q_ko"):
                out.next_q_ko = val.strip()
            elif key in ("next_a", "predicted_next_a", "followup_a"):
                out.next_a = val.strip()
            elif key in ("next_a_ko", "predicted_next_a_ko"):
                out.next_a_ko = val.strip()
            if not val_done:
                break
        elif v == "[":
            arr, arr_done, i = _read_json_string_array(buffer, i)
            if key == "points":
                out.points = arr[:3]
            if not arr_done:
                break
        else:
            j = i
            while j < n and buffer[j] not in ",} \t\r\n":
                j += 1
            lit = buffer[i:j].strip().lower()
            if key == "no_card" and lit == "true":
                out.no_card = True
            if j >= n:
                break
            i = j
    return out


_FOREIGN_KO_SLIP_RE = re.compile(
    r"\b(?:wirklich|veramente|realmente|vraiment|eigentlich|definitivamente)\b",
    re.IGNORECASE,
)
_XML_TAG_LEAK_RE = re.compile(r"</?(?:en|ko|say|yes|no|ask|quick)\s*>", re.IGNORECASE)


def _strip_slop_dashes(text: str) -> str:
    """Remove AI-slop em/en dashes and stray XML tag leaks from spoken HUD copy."""
    if not text:
        return ""
    cleaned = _XML_TAG_LEAK_RE.sub("", text)
    cleaned = re.sub(r"\s*[—–]\s*", ", ", cleaned)
    cleaned = re.sub(r",\s*,", ",", cleaned)
    return cleaned.strip()


def sanitize_spoken_ko(text: str) -> str:
    """Strip AI-slop dashes, stray XML tags, and accidental non-Korean foreign word slips."""
    cleaned = _strip_slop_dashes(text)
    if not cleaned:
        return ""
    cleaned = _FOREIGN_KO_SLIP_RE.sub("정말", cleaned)
    cleaned = re.sub(r"\s{2,}", " ", cleaned)
    return cleaned.strip()


def parse_speak_first(text: str) -> ParsedAnswer:
    """Parse either Smooth-style incremental JSON card or plain SAY/POINTS/ASK text."""
    stripped = text.lstrip()
    if "{" in stripped[:40]:
        parsed = parse_partial_card_json(text)
        parsed.say = _strip_slop_dashes(parsed.say)
        parsed.say_ko = sanitize_spoken_ko(parsed.say_ko)
        parsed.quick = _strip_slop_dashes(parsed.quick)
        parsed.quick_ko = sanitize_spoken_ko(parsed.quick_ko)
        parsed.yes = _strip_slop_dashes(parsed.yes)
        parsed.yes_ko = sanitize_spoken_ko(parsed.yes_ko)
        parsed.no = _strip_slop_dashes(parsed.no)
        parsed.no_ko = sanitize_spoken_ko(parsed.no_ko)
        parsed.points = [_strip_slop_dashes(p) for p in parsed.points]
        parsed.ask = _strip_slop_dashes(parsed.ask)
        parsed.ask_ko = sanitize_spoken_ko(parsed.ask_ko)
        parsed.next_q = _strip_slop_dashes(parsed.next_q)
        parsed.next_q_ko = sanitize_spoken_ko(parsed.next_q_ko)
        parsed.next_a = _strip_slop_dashes(parsed.next_a)
        parsed.next_a_ko = sanitize_spoken_ko(parsed.next_a_ko)
        if parsed.recommended not in ("yes", "no", "ask"):
            parsed.recommended = "yes"
        # Populate backward-compatible say/say_ko from the recommended 3-branch stance
        if not parsed.say and (parsed.yes or parsed.no or parsed.ask or parsed.quick):
            stance_map = {
                "yes": (parsed.yes, parsed.yes_ko),
                "no": (parsed.no, parsed.no_ko),
                "ask": (parsed.ask, parsed.ask_ko),
            }
            chosen_en, chosen_ko = stance_map.get(parsed.recommended, ("", ""))
            if not chosen_en:
                for fallback_en, fallback_ko in (
                    (parsed.yes, parsed.yes_ko),
                    (parsed.no, parsed.no_ko),
                    (parsed.ask, parsed.ask_ko),
                    (parsed.quick, parsed.quick_ko),
                ):
                    if fallback_en:
                        chosen_en, chosen_ko = fallback_en, fallback_ko
                        break
            parsed.say = chosen_en
            parsed.say_ko = chosen_ko
        elif parsed.say and not parsed.yes:
            parsed.yes = parsed.say
            parsed.yes_ko = parsed.say_ko
        return parsed

    say_lines: list[str] = []
    points: list[str] = []
    ask_lines: list[str] = []
    section = "say"

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        m = _SECTION_RE.match(line)
        if m:
            section = m.group(1).lower()
            rest = m.group(2).strip()
            if rest:
                if section == "say":
                    say_lines.append(rest)
                elif section == "points":
                    cleaned = re.sub(r"^[-*•▸]\s*", "", rest).strip()
                    if cleaned:
                        points.append(cleaned)
                elif section == "ask":
                    ask_lines.append(rest)
            continue

        if section == "say":
            if line.startswith(("-", "*", "•", "▸")):
                section = "points"
                points.append(re.sub(r"^[-*•▸]\s*", "", line).strip())
            else:
                say_lines.append(line)
        elif section == "points":
            cleaned = re.sub(r"^[-*•▸]\s*", "", line).strip()
            if cleaned:
                points.append(cleaned)
        elif section == "ask":
            ask_lines.append(re.sub(r"^[-*•▸]\s*", "", line).strip())

    return ParsedAnswer(
        say=" ".join(say_lines).strip(),
        points=points[:3],
        ask=" ".join(ask_lines).strip(),
        no_card=False,
        raw=text,
    )


@dataclass
class HUDUpdate:
    phase: Optional[str] = None
    speaker: Optional[str] = None
    captionKo: Optional[str] = None
    captionEn: Optional[str] = None
    appendTranscript: Optional[dict[str, str]] = None
    badges: Optional[list[ContextBadge]] = None
    answerSay: Optional[str] = None
    answerSayKo: Optional[str] = None
    answerQuick: Optional[str] = None
    answerQuickKo: Optional[str] = None
    answerRecommended: Optional[str] = None
    answerYes: Optional[str] = None
    answerYesKo: Optional[str] = None
    answerNo: Optional[str] = None
    answerNoKo: Optional[str] = None
    answerPoints: Optional[list[str]] = None
    answerAsk: Optional[str] = None
    answerAskKo: Optional[str] = None
    interviewStage: Optional[str] = None
    answerNextQ: Optional[str] = None
    answerNextQKo: Optional[str] = None
    answerNextA: Optional[str] = None
    answerNextAKo: Optional[str] = None
    commitCard: Optional[bool] = None
    replaceCard: Optional[bool] = None
    tierBadge: Optional[str] = None
    speculative: Optional[bool] = None
    bargeInLocked: Optional[bool] = None
    latencyMs: Optional[int] = None
    modelLabel: Optional[str] = None
    audioLabel: Optional[str] = None
    audioActive: Optional[bool] = None
    clickThrough: Optional[bool] = None
    compact: Optional[bool] = None
    translucent: Optional[bool] = None
    hidden: Optional[bool] = None
    snapshotPath: Optional[str] = None
    earAudioEnabled: Optional[bool] = None
    pullMode: Optional[bool] = None
    stagedCount: Optional[int] = None

    def to_payload(self) -> dict[str, Any]:
        out: dict[str, Any] = {}
        for k, v in asdict(self).items():
            if v is not None:
                out[k] = v
        return out


@dataclass
class TurnLatencyRecord:
    turn_id: int
    speaker: str
    english_text: str
    korean_caption: str
    answer_say: str
    answer_say_ko: str = ""
    answer_recommended: str = "yes"
    answer_yes: str = ""
    answer_yes_ko: str = ""
    answer_no: str = ""
    answer_no_ko: str = ""
    answer_points: list[str] = field(default_factory=list)
    answer_ask: str = ""
    answer_ask_ko: str = ""
    interview_stage: str = ""
    predicted_next_q: str = ""
    predicted_next_q_ko: str = ""
    predicted_next_a: str = ""
    predicted_next_a_ko: str = ""
    matched_badges: list[str] = field(default_factory=list)
    asr_decode_ms: float = 0.0
    context_harvest_ms: float = 0.0
    translate_ttft_ms: Optional[float] = None
    translate_total_ms: Optional[float] = None
    answer_ttft_ms: Optional[float] = None
    answer_total_ms: Optional[float] = None
    eot_to_first_answer_ms: Optional[float] = None
    speculative_hit: bool = False
    no_card_skipped: bool = False
    translate_backend: str = ""
    answer_backend: str = ""
    cache_read_tokens: int = 0
    cache_creation_tokens: int = 0

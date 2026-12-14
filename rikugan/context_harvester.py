"""Continuous Context Harvester — sub-5ms in-memory resume & project retrieval while the speaker talks."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field
import math
from pathlib import Path
import hashlib
import re
import shutil
import subprocess
import time
from typing import TYPE_CHECKING, Iterable, Optional

from rikugan.protocol import ContextBadge

if TYPE_CHECKING:
    from rikugan.context_harness import ContextHarness

_TOKEN_RE = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9._+#/-]*|[가-힣]{2,}")
_METRIC_RE = re.compile(
    r"\b\d+(?:\.\d+)?\s*(?:%|ms|s|x|×|k|m|gb|mb|tps|qps|rps|tok/s|hours?|days?|weeks?|months?)\b",
    re.IGNORECASE,
)
_STOPWORDS = frozenset({
    "the", "and", "for", "that", "this", "with", "from", "have", "your", "about",
    "what", "when", "where", "which", "would", "could", "should", "they", "them",
    "were", "been", "being", "into", "over", "just", "like", "know", "really",
    "think", "going", "want", "tell", "some", "more", "than", "then", "also",
    "very", "much", "there", "here", "make", "made", "take", "well", "good",
    "can", "you", "are", "was", "did", "how", "why", "who", "our", "out",
})


def tokenize(text: str) -> list[str]:
    return [
        t.lower()
        for t in _TOKEN_RE.findall(text)
        if len(t) >= 2 and t.lower() not in _STOPWORDS
    ]


@dataclass
class ContextChunk:
    chunk_id: str
    source: str
    section: str
    text: str
    tokens: list[str]
    tf: Counter[str]
    metrics: list[str] = field(default_factory=list)


@dataclass
class HotContext:
    chunks: list[tuple[ContextChunk, float]]
    badges: list[ContextBadge]
    latency_ms: float

    def format_for_prompt(self, max_chars: int = 2400) -> str:
        if not self.chunks:
            return "(No specific document excerpts matched; rely strictly on the Pinned Resume Fact Sheet.)"
        parts: list[str] = []
        used = 0
        for chunk, score in self.chunks:
            block = f"[{chunk.source} :: {chunk.section}] (relevance={score:.2f})\n{chunk.text.strip()}"
            if used + len(block) > max_chars and parts:
                break
            parts.append(block)
            used += len(block)
        return "\n\n".join(parts)


def _read_document(path: Path) -> str:
    suffix = path.suffix.lower()
    if suffix in {".md", ".txt", ".rst", ".json"}:
        return path.read_text(encoding="utf-8", errors="replace")
    if suffix == ".pdf":
        # Fast mtime/size-keyed cache beside the PDF directory so 90+ page technical reports load in <20ms
        try:
            st = path.stat()
            cache_dir = path.parent / ".rikugan-pdf-cache"
            sig = hashlib.sha1(f"{path.name}:{st.st_size}:{int(st.st_mtime)}".encode()).hexdigest()[:16]
            cache_file = cache_dir / f"{path.stem}-{sig}.txt"
            if cache_file.is_file():
                return cache_file.read_text(encoding="utf-8", errors="replace")
        except Exception:
            cache_file = None

        text = ""
        if shutil.which("pdftotext"):
            try:
                res = subprocess.run(
                    ["pdftotext", "-layout", str(path), "-"],
                    capture_output=True,
                    text=True,
                    timeout=20,
                )
                if res.returncode == 0 and res.stdout.strip():
                    text = res.stdout
            except Exception:
                text = ""
        if not text:
            try:
                from pypdf import PdfReader

                reader = PdfReader(str(path))
                text = "\n\n".join((p.extract_text() or "") for p in reader.pages)
            except Exception:
                return ""

        if text and cache_file is not None:
            try:
                cache_file.parent.mkdir(parents=True, exist_ok=True)
                cache_file.write_text(text, encoding="utf-8")
            except Exception:
                pass
        return text
    return ""


def _split_markdown_sections(source: str, content: str, max_chunk_chars: int = 900) -> list[ContextChunk]:
    chunks: list[ContextChunk] = []
    current_section = "Overview"
    buf: list[str] = []
    idx = 0

    def flush() -> None:
        nonlocal idx
        text = "\n".join(buf).strip()
        buf.clear()
        if len(text) < 25:
            return
        # Split overly long sections on paragraph boundaries
        paragraphs = re.split(r"\n{2,}", text)
        acc = ""
        for para in paragraphs:
            if acc and len(acc) + len(para) + 2 > max_chunk_chars:
                toks = tokenize(f"{current_section} {acc}")
                if toks:
                    chunks.append(
                        ContextChunk(
                            chunk_id=f"{source}#{idx}",
                            source=source,
                            section=current_section,
                            text=acc.strip(),
                            tokens=toks,
                            tf=Counter(toks),
                            metrics=_METRIC_RE.findall(acc)[:4],
                        )
                    )
                    idx += 1
                acc = para
            else:
                acc = f"{acc}\n\n{para}".strip() if acc else para
        if acc:
            toks = tokenize(f"{current_section} {acc}")
            if toks:
                chunks.append(
                    ContextChunk(
                        chunk_id=f"{source}#{idx}",
                        source=source,
                        section=current_section,
                        text=acc.strip(),
                        tokens=toks,
                        tf=Counter(toks),
                        metrics=_METRIC_RE.findall(acc)[:4],
                    )
                )
                idx += 1

    for line in content.splitlines():
        heading = re.match(r"^#{1,4}\s+(.+)$", line.strip())
        if heading:
            flush()
            current_section = heading.group(1).strip()[:80]
        else:
            buf.append(line)
    flush()
    return chunks


class ContextHarvester:
    """In-memory BM25 + metric/entity booster designed to run on every 250ms partial ASR tick."""

    def __init__(
        self,
        chunks: list[ContextChunk],
        pinned_fact_sheet: str,
        *,
        source_paths: list[Path] | None = None,
        pinned_max_chars: int = 14000,
        file_signature: tuple[tuple[str, int, int], ...] = (),
        harness: Optional["ContextHarness"] = None,
    ) -> None:
        from rikugan.context_harness import ContextHarness

        self._source_paths: list[Path] = list(source_paths or [])
        self._pinned_max_chars: int = pinned_max_chars
        self._file_signature: tuple[tuple[str, int, int], ...] = file_signature
        self._last_check_t: float = time.monotonic()
        self.harness: ContextHarness = harness or ContextHarness(documents=[], projects=[])
        self._apply_index(chunks, pinned_fact_sheet)

    def _apply_index(self, chunks: list[ContextChunk], pinned_fact_sheet: str) -> None:
        self.chunks = chunks
        self.pinned_fact_sheet = pinned_fact_sheet
        self.avg_len = (
            sum(len(c.tokens) for c in chunks) / max(1, len(chunks))
            if chunks
            else 1.0
        )
        df: Counter[str] = Counter()
        for c in chunks:
            for tok in c.tf:
                df[tok] += 1
        n_docs = max(1, len(chunks))
        self.idf: dict[str, float] = {
            tok: math.log(1.0 + (n_docs - freq + 0.5) / (freq + 0.5))
            for tok, freq in df.items()
        }

    @staticmethod
    def _discover_files(paths: Iterable[Path]) -> list[Path]:
        files: list[Path] = []
        for p in paths:
            p = p.expanduser()
            if p.is_file():
                files.append(p)
            elif p.is_dir():
                for child in sorted(p.rglob("*")):
                    if child.is_file() and child.suffix.lower() in {".md", ".txt", ".pdf"}:
                        rel_parts = child.relative_to(p).parts
                        if not any(part.startswith(".") for part in rel_parts):
                            files.append(child)
        return files[:80]

    @staticmethod
    def _resolve_root_dir(paths: list[Path]) -> Optional[Path]:
        for p in paths:
            ep = p.expanduser()
            if ep.is_dir():
                return ep
        for p in paths:
            ep = p.expanduser()
            if ep.is_file():
                return ep.parent
        return None

    @staticmethod
    def _compute_signature(files: list[Path]) -> tuple[tuple[str, int, int], ...]:
        sig: list[tuple[str, int, int]] = []
        for f in files:
            try:
                st = f.stat()
                sig.append((str(f), st.st_size, st.st_mtime_ns))
            except OSError:
                continue
        return tuple(sig)

    @classmethod
    def _load_files(
        cls,
        files: list[Path],
        pinned_max_chars: int,
        *,
        root_dir: Optional[Path] = None,
    ) -> tuple[list[ContextChunk], str, "ContextHarness"]:
        from rikugan.context_harness import ContextHarness

        all_chunks: list[ContextChunk] = []
        file_records: list[tuple[Path, str, list[ContextChunk]]] = []
        for f in files:
            text = _read_document(f)
            if not text.strip():
                continue
            chunks = _split_markdown_sections(f.name, text)
            all_chunks.extend(chunks)
            file_records.append((f, text, chunks))

        harness = ContextHarness.build(file_records, root_dir=root_dir)
        layer_rank = {"L0_profile": 0, "L2_company": 1, "L1_projects": 2, "L3_memory": 3}
        layer_by_path = {d.path: d.layer for d in harness.documents}
        ordered_records = sorted(
            file_records,
            key=lambda rec: (layer_rank.get(layer_by_path.get(str(rec[0]), "L1_projects"), 2), rec[0].name),
        )

        pinned_parts: list[str] = []
        used = 0
        header = harness.format_harness_header()
        if header and file_records:
            pinned_parts.append(header)
            used += len(header) + 2

        for f, text, _chunks in ordered_records:
            if used >= pinned_max_chars:
                break
            layer = layer_by_path.get(str(f), "L1_projects")
            budget = pinned_max_chars - used
            excerpt = text.strip()[:budget]
            pinned_parts.append(f"### [{layer}] {f.name}\n{excerpt}")
            used += len(excerpt) + len(f.name) + len(layer) + 12

        fact_sheet = "\n\n".join(pinned_parts) if pinned_parts else "(No resume/context files loaded.)"
        return all_chunks, fact_sheet, harness

    @classmethod
    def from_paths(cls, paths: Iterable[Path], pinned_max_chars: int = 14000) -> "ContextHarvester":
        src_paths = [Path(p) for p in paths]
        files = cls._discover_files(src_paths)
        sig = cls._compute_signature(files)
        root_dir = cls._resolve_root_dir(src_paths)
        all_chunks, fact_sheet, harness = cls._load_files(files, pinned_max_chars, root_dir=root_dir)
        return cls(
            all_chunks,
            fact_sheet,
            source_paths=src_paths,
            pinned_max_chars=pinned_max_chars,
            file_signature=sig,
            harness=harness,
        )

    def reload_if_changed(self, *, min_interval_s: float = 2.0) -> bool:
        """Hot-reload live context files whenever documents are added or edited on disk."""
        if not self._source_paths:
            return False
        now = time.monotonic()
        if (now - self._last_check_t) < min_interval_s:
            return False
        self._last_check_t = now
        files = self._discover_files(self._source_paths)
        sig = self._compute_signature(files)
        if sig == self._file_signature:
            return False
        root_dir = self._resolve_root_dir(self._source_paths)
        all_chunks, fact_sheet, harness = self._load_files(files, self._pinned_max_chars, root_dir=root_dir)
        self._file_signature = sig
        self.harness = harness
        self._apply_index(all_chunks, fact_sheet)
        return True

    def harvest(
        self,
        query_en: str,
        recent_turns: list[str] | None = None,
        top_k: int = 3,
        active_topic_hint: str = "",
    ) -> HotContext:
        t0 = time.perf_counter()
        if not self.chunks or not query_en.strip():
            return HotContext(chunks=[], badges=[], latency_ms=(time.perf_counter() - t0) * 1000)

        q_tokens = tokenize(query_en)
        # Weight recent conversation context lightly so follow-ups stay anchored
        ctx_tokens = tokenize(" ".join((recent_turns or [])[-2:]))
        hint_tokens = tokenize(active_topic_hint) if active_topic_hint else []
        if not q_tokens and not ctx_tokens and not hint_tokens:
            return HotContext(chunks=[], badges=[], latency_ms=(time.perf_counter() - t0) * 1000)

        query_weights: dict[str, float] = {}
        for tok in ctx_tokens:
            query_weights[tok] = query_weights.get(tok, 0.0) + 0.35
        if hint_tokens:
            # Stronger boost on short clarification/repeat turns ("Could you repeat?", "Which project?")
            hint_w = 1.4 if len(q_tokens) <= 4 else 0.85
            for tok in hint_tokens:
                query_weights[tok] = query_weights.get(tok, 0.0) + hint_w
        for tok in q_tokens:
            query_weights[tok] = query_weights.get(tok, 0.0) + 1.0

        k1, b = 1.5, 0.75
        scored: list[tuple[ContextChunk, float]] = []
        for chunk in self.chunks:
            doc_len = len(chunk.tokens)
            score = 0.0
            for tok, weight in query_weights.items():
                tf = chunk.tf.get(tok, 0)
                if tf == 0:
                    continue
                idf = self.idf.get(tok, 0.0)
                denom = tf + k1 * (1.0 - b + b * (doc_len / self.avg_len))
                score += weight * idf * (tf * (k1 + 1.0)) / denom
            if score > 0.0:
                # Slight boost for chunks containing concrete measured numbers
                if chunk.metrics:
                    score *= 1.12
                scored.append((chunk, score))

        scored.sort(key=lambda pair: pair[1], reverse=True)
        top = scored[:top_k]

        badges: list[ContextBadge] = []
        for chunk, sc in top:
            metric_hint = f" · {chunk.metrics[0]}" if chunk.metrics else ""
            label = f"{chunk.section[:24]}{metric_hint}"
            badges.append(ContextBadge(id=chunk.chunk_id, label=label, score=round(sc, 2)))

        elapsed_ms = (time.perf_counter() - t0) * 1000
        return HotContext(chunks=top, badges=badges, latency_ms=elapsed_ms)

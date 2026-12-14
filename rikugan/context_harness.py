"""Self-organizing 4-Layer Context Harness for Rikugan (zero hardcoded personal/company data).

Automatically discovers, classifies, indexes, and accumulates any user's local documents into
four structured layers:
  - L0_profile : Pinned identity, resume, executive summary (always pinned in prompt)
  - L1_projects: Auto-extracted project entities, aliases, search hints, and fact boundaries
  - L2_company : Target company, role JD, interviewer notes, values, and playbooks
  - L3_memory  : Accumulated cross-session Q&A, cited proofs, and debriefs (`.rikugan-memory/`)

Users simply drop their own Markdown/TXT/PDF files into any `--context <dir>` folder; Rikugan
builds the project lock catalog, vocabulary hints for Gemini Audio ASR, and rolling memory
automatically without ever baking personal data into source code.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
import json
from pathlib import Path
import re
from typing import Iterable, Optional

from rikugan.context_harvester import ContextChunk

LAYER_ORDER = ("L0_profile", "L1_projects", "L2_company", "L3_memory")

_PROFILE_HINTS_RE = re.compile(
    r"(?:resume|cv|profile|summary|pinned|bio|about[-_]?me|background|00[-_])",
    re.IGNORECASE,
)
_COMPANY_HINTS_RE = re.compile(
    r"(?:company|role|jd|job[-_]?desc|interviewer|recruiter|playbook|guide|values|culture|blog|podcast|framework|research|target|interview)",
    re.IGNORECASE,
)
_MEMORY_HINTS_RE = re.compile(
    r"(?:memory|session|debrief|transcript|retro|history|learned|notes[-_]?log)",
    re.IGNORECASE,
)
_PROJECT_SECTION_SKIP_RE = re.compile(
    r"^(?:overview|summary|education|skills|technical\s+skills|awards?|honors?|contact|"
    r"experience|work\s+experience|projects?|personal\s+projects?|certifications?|"
    r"publications?|languages?|interests?|references?|strict\s+honesty|candidate\s+profile|"
    r"usage\s+rule|table\s+of\s+contents|introduction|conclusion|appendix|"
    r"\d+\.\s*(?:summary|overview|role|company|conclusion|next\s+steps))$",
    re.IGNORECASE,
)
_TECH_TERM_RE = re.compile(
    r"\b(?:[A-Z][a-zA-Z0-9.+/-]{2,}|[a-z]+-[a-z0-9-]+|τ²-bench|tau-2-bench|tau-i18n|k8s|gRPC|GraphQL|Next\.js|TypeScript|Python|Swift|Rust|Kubernetes|LangGraph|PostgreSQL|Redis|Kafka|Envoy|OpenTelemetry|SQLite|OAuth)\b"
)


@dataclass(frozen=True)
class ProjectEntity:
    """Dynamically extracted project card used for Active Topic Lock & Entity Boundary Guard."""

    name: str
    aliases: tuple[str, ...]
    search_hint: str
    fact_guard: str
    source: str
    metrics: tuple[str, ...] = ()

    def compiled_pattern(self) -> re.Pattern[str]:
        terms = [re.escape(self.name)] + [re.escape(a) for a in self.aliases if len(a) >= 3]
        # Deduplicate while preserving longest first
        uniq = sorted(set(terms), key=len, reverse=True)
        return re.compile(r"\b(?:" + "|".join(uniq) + r")\b", re.IGNORECASE)


@dataclass
class ClassifiedDocument:
    path: str
    name: str
    layer: str  # L0_profile | L1_projects | L2_company | L3_memory
    chars: int
    chunk_count: int
    extracted_projects: list[str] = field(default_factory=list)


def classify_document_layer(filename: str, content: str) -> str:
    """Deterministically classify a user document into L0_profile / L1_projects / L2_company / L3_memory."""
    name_l = filename.lower()
    head = content[:600].lower()

    if _MEMORY_HINTS_RE.search(name_l):
        return "L3_memory"
    if _PROFILE_HINTS_RE.search(name_l):
        return "L0_profile"
    if _COMPANY_HINTS_RE.search(name_l):
        return "L2_company"

    # Content-based fallback classification
    profile_score = sum(
        1 for kw in ("education", "technical skills", "work experience", "summary", "curriculum vitae") if kw in head
    )
    company_score = sum(
        1 for kw in ("interviewer", "hiring", "core values", "business model", "rubric", "playbook") if kw in head
    )
    if profile_score >= 2:
        return "L0_profile"
    if company_score >= 2:
        return "L2_company"
    return "L1_projects"


def _clean_project_heading(raw_heading: str) -> str:
    """Normalize a Markdown section heading into a clean canonical project name."""
    s = raw_heading.strip()
    s = re.sub(r"^(?:Card\s*\d+\.?|\d+(?:\.\d+)*\.?|[A-Z]\.)\s*", "", s)
    s = s.replace("`", "").replace("*", "").strip()
    # Split on long explanatory separators ("ProjectX — Distributed Backend" -> "ProjectX")
    primary = re.split(r"\s*(?:—|–|\s-\s|·|\||:)\s*", s, maxsplit=1)[0].strip()
    primary = re.sub(r"\([^)]*\)$", "", primary).strip()
    return primary[:48]


def extract_project_entities(chunks: Iterable[ContextChunk]) -> list[ProjectEntity]:
    """Auto-extract canonical ProjectEntity records from user context chunks (zero hardcoding)."""
    grouped: dict[str, list[ContextChunk]] = {}
    for ch in chunks:
        sec = ch.section.strip()
        if not sec or _PROJECT_SECTION_SKIP_RE.match(sec):
            continue
        # Only extract from profile/project sections, skipping generic Q&A or company guide headings
        if re.match(r"^(?:Q\d+|Round\s*\d+|Level\s*\d+|Layer\s*\d+|Part\s*\d+|Step\s*\d+|Rule\s*\d+)\b", sec, re.I):
            continue
        cname = _clean_project_heading(sec)
        if not cname or len(cname) < 2 or _PROJECT_SECTION_SKIP_RE.match(cname):
            continue
        if len(cname.split()) > 5:
            continue
        grouped.setdefault(cname, []).append(ch)

    entities: list[ProjectEntity] = []
    for name, ch_list in grouped.items():
        combined = " ".join(c.text for c in ch_list[:3])
        if len(combined.strip()) < 40:
            continue
        metrics: list[str] = []
        for c in ch_list:
            for m in c.metrics:
                if m not in metrics:
                    metrics.append(m)
        # Extract distinctive keywords from the project text for BM25 search boosting
        kw_terms = []
        for tok in _TECH_TERM_RE.findall(f"{name} {combined[:500]}"):
            if tok.lower() != name.lower() and tok not in kw_terms:
                kw_terms.append(tok)
            if len(kw_terms) >= 10:
                break
        aliases: list[str] = []
        compact = re.sub(r"[^a-zA-Z0-9가-힣]+", "", name)
        if compact and compact.lower() != name.lower() and len(compact) >= 3:
            aliases.append(compact)
        if "²" in name:
            aliases.append(name.replace("²", "2"))
            aliases.append(name.replace("²", " squared"))
        first_sentence = re.split(r"(?<=[.!?])\s+|\n", combined.strip())[0][:220].strip()
        search_hint = f"{name} {' '.join(kw_terms)} {' '.join(metrics[:4])}".strip()
        fact_guard = (
            f"{name} facts are strictly scoped to its verified excerpts ({first_sentence}). "
            f"Do NOT blend metrics or details from other projects into {name}."
        )
        entities.append(
            ProjectEntity(
                name=name,
                aliases=tuple(aliases[:4]),
                search_hint=search_hint,
                fact_guard=fact_guard,
                source=ch_list[0].source,
                metrics=tuple(metrics[:5]),
            )
        )
    return entities[:24]


class ContextHarness:
    """Layered context manager that classifies, indexes, and accumulates personal context locally."""

    def __init__(
        self,
        *,
        documents: list[ClassifiedDocument],
        projects: list[ProjectEntity],
        memory_dir: Optional[Path] = None,
        layer_summaries: Optional[dict[str, list[str]]] = None,
    ) -> None:
        self.documents = documents
        self.projects = projects
        self.memory_dir = memory_dir
        self.layer_summaries = layer_summaries or {layer: [] for layer in LAYER_ORDER}
        self._compiled_projects: list[tuple[ProjectEntity, re.Pattern[str]]] = [
            (p, p.compiled_pattern()) for p in projects
        ]

    @classmethod
    def build(
        cls,
        file_records: list[tuple[Path, str, list[ContextChunk]]],
        *,
        root_dir: Optional[Path] = None,
    ) -> "ContextHarness":
        docs: list[ClassifiedDocument] = []
        project_chunks: list[ContextChunk] = []
        layer_summaries: dict[str, list[str]] = {layer: [] for layer in LAYER_ORDER}

        for path, text, chunks in file_records:
            layer = classify_document_layer(path.name, text)
            if layer in ("L0_profile", "L1_projects"):
                project_chunks.extend(chunks)
            extracted = [e.name for e in extract_project_entities(chunks)] if layer in ("L0_profile", "L1_projects") else []
            docs.append(
                ClassifiedDocument(
                    path=str(path),
                    name=path.name,
                    layer=layer,
                    chars=len(text),
                    chunk_count=len(chunks),
                    extracted_projects=extracted,
                )
            )
            layer_summaries[layer].append(path.name)

        projects = extract_project_entities(project_chunks)
        memory_dir = (root_dir / ".rikugan-memory") if (root_dir and root_dir.is_dir()) else None
        harness = cls(
            documents=docs,
            projects=projects,
            memory_dir=memory_dir,
            layer_summaries=layer_summaries,
        )
        if memory_dir is not None:
            harness.save_manifest()
        return harness

    def match_project(self, text: str) -> Optional[ProjectEntity]:
        for entity, pat in self._compiled_projects:
            if pat.search(text):
                return entity
        return None

    def vocabulary_hints(self, max_terms: int = 40) -> list[str]:
        """Return project names and technical proper nouns to guide Gemini Audio ASR accuracy."""
        terms: list[str] = []
        for p in self.projects:
            if p.name not in terms:
                terms.append(p.name)
            for tok in p.search_hint.split():
                if len(tok) >= 3 and tok not in terms:
                    terms.append(tok)
                if len(terms) >= max_terms:
                    return terms[:max_terms]
        return terms[:max_terms]

    def format_harness_header(self) -> str:
        """Compact host-verified summary of the user's 4-layer context hierarchy for prompt grounding."""
        lines = ["[LAYERED CONTEXT HARNESS (auto-classified)]"]
        for layer in LAYER_ORDER:
            names = self.layer_summaries.get(layer, [])
            if names:
                lines.append(f"- {layer}: {', '.join(names[:8])}")
        if self.projects:
            proj_names = ", ".join(p.name for p in self.projects[:12])
            lines.append(f"- indexed_projects ({len(self.projects)}): {proj_names}")
        return "\n".join(lines)

    def save_manifest(self) -> Optional[Path]:
        if self.memory_dir is None:
            return None
        try:
            self.memory_dir.mkdir(parents=True, exist_ok=True)
            manifest_path = self.memory_dir / "harness_manifest.json"
            payload = {
                "updated_at": datetime.now(timezone.utc).isoformat(),
                "layers": self.layer_summaries,
                "documents": [asdict(d) for d in self.documents],
                "projects": [asdict(p) for p in self.projects],
                "vocabulary_hints": self.vocabulary_hints(),
            }
            manifest_path.write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8")
            return manifest_path
        except Exception:
            return None

    def accumulate_memory(
        self,
        *,
        speaker: str,
        stage: str,
        question: str,
        answer: str,
        project: str = "",
        next_q: str = "",
    ) -> None:
        """Append structured live Q&A memory to `.rikugan-memory/accumulated_memory.jsonl` for future sessions."""
        if self.memory_dir is None or not question.strip():
            return
        try:
            self.memory_dir.mkdir(parents=True, exist_ok=True)
            entry = {
                "ts": datetime.now(timezone.utc).isoformat(),
                "speaker": speaker,
                "stage": stage,
                "project": project,
                "question": question.strip(),
                "answer": answer.strip(),
                "next_q": next_q.strip(),
            }
            with (self.memory_dir / "accumulated_memory.jsonl").open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(entry, ensure_ascii=False) + "\n")
        except Exception:
            pass

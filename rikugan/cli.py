"""Rikugan (六眼) CLI entrypoint with open-source-safe auth management."""

from __future__ import annotations

import argparse
import asyncio
from dataclasses import asdict
import getpass
import json
from pathlib import Path
import shutil
import subprocess
import sys

from rikugan.auth import (
    GEMINI_OAUTH_SCOPES,
    delete_keychain_secret,
    resolve_anthropic_auth,
    resolve_google_auth,
    save_keychain_secret,
)
from rikugan.config import RikuganConfig
from rikugan.context_harvester import ContextHarvester
from rikugan.pipeline import HUD_BINARY, REPO_ROOT, RikuganPipeline
from rikugan.prompt_injector import detect_active_project, detect_interview_stage
from rikugan.protocol import HUDUpdate


_PRACTICE_ROUNDS: dict[str, list[tuple[str, str]]] = {
    "intro": [
        ("Technical Recruiter", "Could you walk me through your background and what you've been working on recently?"),
        ("Technical Recruiter", "Pick one complex project where you worked directly with a client or stakeholder and walk me through it end to end."),
        ("Technical Recruiter", "What got you excited about joining our founding engineering team?"),
    ],
    "system-design": [
        ("Engineering Lead", "Design a customer-support AI agent for an enterprise handling account authentication and refunds. What breaks first and how do you keep error rates bounded?"),
        ("Engineering Lead", "What if the downstream payment API times out mid-refund and the agent retries?"),
    ],
    "plan-build": [
        ("Staff Agent Engineer", "Before coding our 2-hour prototype, how would you scope the tool schemas, deterministic guardrails, and mock-API tests?"),
        ("Staff Agent Engineer", "In review: what did you cut for time and what is PR number one before production launch?"),
    ],
    "conversational": [
        ("Hiring Manager", "This role is 30 to 40 percent direct customer facing with strategists and CX leaders. Why does that work style fit you?"),
        ("Hiring Manager", "Tell me about a time a change you shipped broke or drifted, and how you handled it."),
    ],
}


async def _run_practice(pipeline: RikuganPipeline, args: argparse.Namespace) -> int:
    if args.question:
        prompts = [(args.speaker, q) for q in args.question]
    elif args.round == "all":
        prompts = [item for r in ("intro", "system-design", "plan-build", "conversational") for item in _PRACTICE_ROUNDS[r]]
    else:
        prompts = _PRACTICE_ROUNDS[args.round]

    if pipeline.hud.enabled:
        pipeline.hud.start()
        pipeline.hud.send(
            HUDUpdate(
                phase="listening",
                speaker=prompts[0][0],
                audioLabel="PRACTICE",
                audioActive=True,
                pullMode=False,
                modelLabel=f"PRACTICE · {pipeline.config.answer_model}",
            ),
            force=True,
        )

    try:
        for idx, (spk, q) in enumerate(prompts, 1):
            lock = detect_active_project(pipeline.recent_turns, q, harness=pipeline.harvester.harness)
            stage_ctx = detect_interview_stage(pipeline.recent_turns, q, active_lock=lock)
            stage = stage_ctx.name
            hot = pipeline.harvester.harvest(
                q,
                pipeline.recent_turns,
                top_k=3,
                active_topic_hint=lock.search_hint if lock else "",
            )
            res = await pipeline.answer_engine.commit_answer(
                q,
                hot_context=hot,
                recent_turns=pipeline.recent_turns,
                speaker=spk,
                force_card=True,
            )
            p = res.parsed
            eff_stage = p.stage or stage
            print(f"\n── Practice #{idx} [{eff_stage} · {spk}] ──", flush=True)
            print(f"  Q     : {q}", flush=True)
            print(f"  YES   : {p.yes or p.say}", flush=True)
            if p.no:
                print(f"  NO    : {p.no}", flush=True)
            if p.ask:
                print(f"  ASK   : {p.ask}", flush=True)
            if p.next_q:
                print(f"  NEXT Q: {p.next_q}", flush=True)
            if p.next_a:
                print(f"  NEXT A: {p.next_a}", flush=True)
            if pipeline.hud.enabled:
                pipeline.hud.send(
                    HUDUpdate(
                        phase="answering",
                        speaker=spk,
                        appendTranscript={"role": "remote", "speaker": spk, "ko": f"[{eff_stage}] {q}", "en": q},
                        badges=hot.badges,
                        answerSay=p.say,
                        answerSayKo=p.say_ko,
                        answerQuick=p.quick,
                        answerQuickKo=p.quick_ko,
                        answerRecommended=p.recommended,
                        answerYes=p.yes or p.say,
                        answerYesKo=p.yes_ko or p.say_ko,
                        answerNo=p.no,
                        answerNoKo=p.no_ko,
                        answerPoints=p.points,
                        answerAsk=p.ask,
                        answerAskKo=p.ask_ko,
                        interviewStage=eff_stage,
                        answerNextQ=p.next_q or None,
                        answerNextQKo=p.next_q_ko or None,
                        answerNextA=p.next_a or None,
                        answerNextAKo=p.next_a_ko or None,
                        commitCard=True,
                        tierBadge=res.tier,
                        latencyMs=int(res.total_ms),
                    ),
                    force=True,
                )
            pipeline.recent_turns.append(f"{spk}: {q}")
            if p.yes or p.say:
                pipeline.recent_turns.append(f"Candidate (me): {p.yes or p.say}")
        if pipeline.hud.enabled and args.linger > 0:
            await asyncio.sleep(args.linger)
    finally:
        await pipeline.translator.close()
        await pipeline.answer_engine.close()
        pipeline.hud.close()
    return 0


def _build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="rikugan",
        description="Rikugan (六眼) — Screen-share-invisible macOS real-time English meeting HUD.",
    )
    sub = p.add_subparsers(dest="command", required=True)

    def add_common(sp: argparse.ArgumentParser) -> None:
        sp.add_argument("--context", action="append", default=[], help="Resume/context file or directory (repeatable)")
        sp.add_argument("--keyring", type=Path, default=None, help="Optional user JSON keyring path (never committed)")
        sp.add_argument(
            "--google-auth",
            choices=("auto", "oauth", "adc", "vertex", "keychain"),
            default=None,
            help="Google auth source: auto (default), oauth/adc (logged-in Google account), vertex, or keychain",
        )
        sp.add_argument("--asr", choices=("gemini-audio",), default=None, help="ASR backend (default: gemini-audio)")
        sp.add_argument("--asr-model", default=None, help="Gemini native audio ASR model (default: gemini-3.6-flash)")
        sp.add_argument("--asr-lang", choices=("en", "ko", "auto"), default=None, help="Spoken input language for ASR (default: en; use ko for Korean meetings)")
        sp.add_argument("--answer-provider", choices=("gemini", "anthropic"), default=None, help="Answer provider (default: gemini)")
        sp.add_argument("--fast-model", default=None, help="Tier-1 instant opener model (default: gemini-3.6-flash)")
        sp.add_argument("--answer-model", default=None, help="Tier-2 deep refinement model (default: gemini-4-neon)")
        sp.add_argument("--no-refine", action="store_true", help="Use fast single-stage answers only (skip Tier-2 Neon refinement)")
        sp.add_argument("--translate-provider", choices=("gemini", "anthropic"), default=None, help="EN->KO translation provider (default: gemini)")
        sp.add_argument("--translate-model", default=None, help="Model for EN->KO captions (default: gemini-3.6-flash)")
        sp.add_argument("--no-speculative", action="store_true", help="Disable speculative pre-drafting")
        sp.add_argument("--hud", action="store_true", help="Show screen-share-invisible native NSPanel HUD")

    run_p = sub.add_parser("run", help="Start live Zoom + Mic streaming session")
    add_common(run_p)
    run_p.add_argument("--source", choices=("both", "system", "mic"), default="both")
    run_p.add_argument("--backend", choices=("tap", "sck"), default="tap", help="System audio capture backend: Core Audio Process Tap (default) or ScreenCaptureKit")
    run_p.add_argument("--app", default="us.zoom.xos", help="Target app bundle ID (default: us.zoom.xos, or 'all' for all system speaker audio)")
    run_p.add_argument("--speaker", default=None, help="Override speaker display label on the HUD")
    run_p.add_argument("--auto-reveal", action="store_true", help="Automatically switch cards on every turn (default: real-meeting PIN/Pull mode)")
    run_p.add_argument("--always-answer", action="store_true", help="Always generate YES/NO/ASK cards even on non-question statements (useful for live testing)")
    run_p.add_argument("--no-ear-tts", action="store_true", help="Disable private ear pronunciation TTS on startup")
    run_p.add_argument("--ear-voice", default="Daniel", help="macOS voice for private ear pronunciation (default: Daniel)")
    run_p.add_argument("--save-dir", type=Path, default=None, help="Directory to auto-save real-meeting transcript & report on quit")
    run_p.add_argument("--allow-capture", action="store_true", help="Allow screen recorders (e.g. OBS) to see the HUD during demo recordings")

    rep_p = sub.add_parser("replay", help="Replay a 16kHz mono WAV file through the live streaming pipeline")
    add_common(rep_p)
    rep_p.add_argument("wav", type=Path, help="Path to 16kHz mono PCM16 WAV file")
    rep_p.add_argument("--max-seconds", type=float, default=None, help="Limit replay duration in seconds")
    rep_p.add_argument("--speed", type=float, default=1.0, help="Replay pacing speed (1.0 = realtime)")
    rep_p.add_argument("--fast", action="store_true", help="Feed frames without real-time sleep (offline benchmark)")
    rep_p.add_argument("--play-audio", action="store_true", help="Play the WAV live via macOS afplay synchronized with the HUD")
    rep_p.add_argument("--speaker", default=None, help="Override speaker display label on the HUD")
    rep_p.add_argument("--linger", type=float, default=0.0, help="Seconds to keep the HUD visible after replay finishes")
    rep_p.add_argument("--out", type=Path, default=None, help="Save structured latency & transcript report JSON")

    prac_p = sub.add_parser("practice", help="Run 4-round interview text/HUD rehearsal (STAGE + YES/NO/ASK + NEXT Q/A)")
    add_common(prac_p)
    prac_p.add_argument(
        "--round",
        choices=("intro", "system-design", "plan-build", "conversational", "all"),
        default="all",
        help="Interview round preset to rehearse (default: all)",
    )
    prac_p.add_argument("--speaker", default="Interviewer", help="Speaker label shown on HUD and prompts")
    prac_p.add_argument("--question", action="append", default=[], help="Custom rehearsal question(s) (repeatable)")
    prac_p.add_argument("--linger", type=float, default=0.0, help="Seconds to keep HUD open after rehearsal finishes")

    ctx_p = sub.add_parser("context", help="Inspect and classify your local 4-layer context folder (L0-L3)")
    ctx_sub = ctx_p.add_subparsers(dest="context_cmd", required=True)
    cls_p = ctx_sub.add_parser("classify", help="Auto-classify documents into L0_profile/L1_projects/L2_company/L3_memory and persist manifest")
    cls_p.add_argument("--context", action="append", required=True, help="Context file or directory (repeatable)")
    cls_p.add_argument("--json", action="store_true", help="Output manifest summary as JSON")

    auth_p = sub.add_parser("auth", help="Manage logged-in Google OAuth / Keychain credentials (zero hardcoded secrets)")
    auth_sub = auth_p.add_subparsers(dest="auth_cmd", required=True)
    st_p = auth_sub.add_parser("status", help="Show active auth sources (secrets redacted)")
    st_p.add_argument("--keyring", type=Path, default=None)
    st_p.add_argument("--google-auth", choices=("auto", "oauth", "adc", "vertex", "keychain"), default=None)

    lg_p = auth_sub.add_parser("login", help="Sign in to Google (OAuth/ADC or Keychain) or Anthropic (Keychain)")
    lg_p.add_argument("provider", choices=("google", "anthropic"))
    lg_p.add_argument("--oauth", action="store_true", help="Run official Google OAuth ADC login with Gemini scopes")
    lg_p.add_argument("--keychain", action="store_true", help="Store API key securely in macOS Keychain")

    lo_p = auth_sub.add_parser("logout", help="Remove stored macOS Keychain credential")
    lo_p.add_argument("provider", choices=("google", "anthropic"))

    sub.add_parser("check-capture", help="Verify screen-share invisibility via ScreenCaptureKit CaptureCheck")
    return p


def _handle_auth(args: argparse.Namespace) -> int:
    if args.auth_cmd == "status":
        g = resolve_google_auth(keyring_file=args.keyring, auth_mode=args.google_auth)
        a = resolve_anthropic_auth(keyring_file=args.keyring)
        print(json.dumps({"google": g.redacted_summary(), "anthropic": a.redacted_summary()}, indent=2, ensure_ascii=False))
        return 0

    if args.auth_cmd == "login":
        if args.provider == "google" and (args.oauth or not args.keychain):
            if not shutil.which("gcloud"):
                print("gcloud CLI not found. Install Google Cloud SDK or run: rikugan auth login google --keychain", file=sys.stderr)
                return 2
            cmd = ["gcloud", "auth", "application-default", "login", f"--scopes={GEMINI_OAUTH_SCOPES}"]
            print("Launching official Google OAuth login with Gemini scopes...")
            return subprocess.run(cmd).returncode
        secret = getpass.getpass(f"Enter {args.provider} API key (saved to macOS Keychain): ").strip()
        if not secret:
            print("Cancelled (empty key).", file=sys.stderr)
            return 1
        ok = save_keychain_secret(args.provider, secret)
        print(f"Saved {args.provider} key to macOS Keychain." if ok else "Failed to write macOS Keychain.", file=sys.stderr if not ok else sys.stdout)
        return 0 if ok else 1

    if args.auth_cmd == "logout":
        ok = delete_keychain_secret(args.provider)
        print(f"Removed {args.provider} key from macOS Keychain." if ok else f"No Keychain entry for {args.provider}.")
        return 0

    return 0


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)

    if args.command == "auth":
        return _handle_auth(args)

    if args.command == "context":
        harvester = ContextHarvester.from_paths([Path(c) for c in args.context])
        h = harvester.harness
        summary = {
            "layers": h.layer_summaries,
            "indexed_projects": [
                {"name": proj.name, "aliases": list(proj.aliases), "source": proj.source, "metrics": list(proj.metrics)}
                for proj in h.projects
            ],
            "vocabulary_hints": h.vocabulary_hints(),
            "manifest_path": str(h.memory_dir / "harness_manifest.json") if h.memory_dir else None,
        }
        if args.json:
            print(json.dumps(summary, ensure_ascii=False, indent=2))
        else:
            print(h.format_harness_header())
            print(f"- asr_vocabulary_hints ({len(summary['vocabulary_hints'])}): {', '.join(summary['vocabulary_hints'][:15])}")
            if summary["manifest_path"]:
                print(f"- manifest_saved: {summary['manifest_path']}")
        return 0

    if args.command == "check-capture":
        checker = REPO_ROOT / "native" / ".build" / "CaptureCheck"
        if not checker.is_file() or not HUD_BINARY.is_file():
            print("Native binaries not built. Run ./native/build.sh first.", file=sys.stderr)
            return 2
        res = subprocess.run([str(checker), str(HUD_BINARY)])
        return res.returncode

    context_paths = [Path(c) for c in args.context]
    cfg = RikuganConfig.load(
        keyring_file=args.keyring,
        google_auth_mode=args.google_auth,
        asr_backend=args.asr,
        asr_model=args.asr_model,
        asr_language=args.asr_lang,
        answer_provider=args.answer_provider,
        fast_answer_model=args.fast_model,
        answer_model=args.answer_model,
        enable_refine=not args.no_refine,
        translate_provider=args.translate_provider,
        translate_model=args.translate_model,
        enable_speculative=not args.no_speculative,
        context_paths=context_paths,
        show_hud=args.hud,
        audio_source=getattr(args, "source", "both"),
        audio_backend=getattr(args, "backend", "tap"),
        zoom_app_bundle=getattr(args, "app", "us.zoom.xos"),
        pull_mode=not getattr(args, "auto_reveal", False),
        always_answer=getattr(args, "always_answer", False),
        ear_tts_enabled=not getattr(args, "no_ear_tts", False),
        ear_tts_voice=getattr(args, "ear_voice", "Daniel"),
        save_dir=getattr(args, "save_dir", None),
        allow_capture=getattr(args, "allow_capture", False),
    )
    harvester = ContextHarvester.from_paths(context_paths)
    pipeline = RikuganPipeline(cfg, harvester=harvester)

    if args.command == "replay":
        records = asyncio.run(
            pipeline.replay_wav(
                args.wav,
                realtime=not args.fast,
                max_seconds=args.max_seconds,
                speed=args.speed,
                play_audio=args.play_audio,
                speaker_label=args.speaker,
                linger_seconds=args.linger,
            )
        )
        if args.out:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(
                json.dumps([asdict(r) for r in records], ensure_ascii=False, indent=2),
                encoding="utf-8",
            )
            print(f"\n[Rikugan] Saved {len(records)} turn records to {args.out}")
        return 0

    if args.command == "practice":
        return asyncio.run(_run_practice(pipeline, args))

    if args.command == "run":
        try:
            asyncio.run(pipeline.run_live(speaker_label=args.speaker))
        except KeyboardInterrupt:
            pass
        return 0

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

use rikugan_core::{
    answer_engine::*, asr_engine::*, auth::*, config::*, context_harness::*, context_harvester::*,
    pipeline::*, prompt_injector::*, protocol::*, session_memory::*, vad_segmenter::*, zoom_ax::*,
};
use serde_json::{Value, json};
use std::{fs, time::Duration};
use tempfile::{TempDir, tempdir};

fn context() -> (TempDir, ContextHarvester) {
    let temp = tempdir().unwrap();
    let root = temp.path();
    for (name, text) in [
        (
            "00-resume.md",
            "## Summary\nEngineering systems with predictable response times.\n### Vector² — Cache\nBounded worker queue and deterministic glossary filters. Reduced p99 from 240ms to 32ms.",
        ),
        (
            "01-project.md",
            "### Trace — Streaming Engine\nProcessed 10k conversations with 99.2% deterministic check coverage.",
        ),
        (
            "02-company-guide.md",
            "### Hiring rubric\nBusiness model and core values for customer pilots.",
        ),
        (
            "03-session-debrief.md",
            "### Session Debrief\nAsked about retries and idempotency keys.",
        ),
    ] {
        fs::write(root.join(name), text).unwrap()
    }
    let h = ContextHarvester::from_paths(&[root.into()]);
    (temp, h)
}
fn fixture() -> (TempDir, ContextHarvester) {
    let temp = tempdir().unwrap();
    let path = temp.path().join("sample_resume.md");
    fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/sample_resume.md"),
        &path,
    )
    .unwrap();
    (temp, ContextHarvester::from_paths(&[path]))
}
#[test]
fn auth_bearer_redacts_summary_and_debug_headers() {
    let mut c = AuthCredential::new("google", "https://localhost/v1?key=hidden").with_secret(
        "bearer",
        "hidden".into(),
        "adc",
    );
    c.account = "operator".into();
    c.extra_headers
        .insert("x-goog-user-project", "demo".parse().unwrap());
    let headers = c.google_headers().unwrap();
    assert_eq!(headers["authorization"], "Bearer hidden");
    assert_eq!(headers["x-goog-user-project"], "demo");
    assert!(!format!("{headers:?}").contains("hidden"));
    let summary = c.redacted_summary();
    assert_eq!(summary["account"], "operator");
    assert!(!summary.to_string().contains("hidden"));
}
#[test]
fn defaults_and_neon_speculation() {
    let c = RikuganConfig::default();
    assert_eq!(c.answer_model, NEON);
    assert_eq!(c.fast_answer_model, FLASH);
    assert_eq!(c.translate_model, FLASH);
    assert_eq!(c.asr_model, FLASH);
    assert!(c.pull_mode && c.ear_tts_enabled && c.enable_refine);
    let engine = AnswerEngine::new(
        rikugan_core::http_client::HttpClient::new().unwrap(),
        c.into(),
    )
    .unwrap();
    assert_eq!(engine.fast_model, FLASH);
    assert_eq!(engine.refine_model.as_deref(), Some(NEON));
    assert!(is_speculative_candidate("How did you prevent runner bugs?"));
}
#[test]
fn env_loader_ignores_empty_and_keeps_first() {
    let f = tempfile::NamedTempFile::new().unwrap();
    fs::write(
        f.path(),
        "# hello\nR_TEST_ALPHA='hello world'\nR_TEST_ALPHA=two\nR_TEST_BLANK=\n",
    )
    .unwrap();
    let env = load_dotenv(f.path());
    assert_eq!(env["R_TEST_ALPHA"], "hello world");
    assert!(!env.contains_key("R_TEST_BLANK"));
}
#[test]
fn partial_and_no_card() {
    let p = parse_partial_card_json(r#"{"say":"Cut p99 to 120ms"#);
    assert_eq!(p.say, "Cut p99 to 120ms");
    assert!(p.points.is_empty() && !p.no_card);
    let p = parse_speak_first(
        r#"{"say":"Resolved backpressure.","points":["480ms to 120ms","Bounded queues"],"ask":"Pooling?"}"#,
    );
    assert_eq!(p.points.len(), 2);
    assert_eq!(p.ask, "Pooling?");
    assert_eq!(p.say, p.yes);
    assert!(parse_speak_first(r#"{"no_card":true}"#).no_card);
}
#[test]
fn partial_unicode_at_every_boundary() {
    let s = r#"{"yes":"한글 \ud83d\ude00 \"hi\"","points":["a","b","c","d"]}"#;
    for (i, _) in s.char_indices() {
        let _ = parse_speak_first(&s[..i]);
    }
    let p = parse_speak_first(s);
    assert_eq!(p.say, "한글 😀 \"hi\"");
    assert_eq!(p.points, ["a", "b", "c"]);
    assert_eq!(
        parse_speak_first(r#"{"points":["one","two"#).points,
        ["one", "two"]
    );
}
#[test]
fn legacy_say_points_ask() {
    let p = parse_speak_first(
        "SAY: I used bounded queues.\nPOINTS:\n- 480ms to 120ms\n* Prevented exhaustion\nASK: How many users?",
    );
    assert!(p.say.contains("queues"));
    assert_eq!(p.points, ["480ms to 120ms", "Prevented exhaustion"]);
    assert!(p.ask.ends_with('?'));
}
#[test]
fn streaming_three_way_recommendation() {
    let partial = parse_speak_first(r#"{"recommended":"no","yes":"Ship in week one"#);
    assert_eq!(partial.recommended, RecommendedBranch::No);
    assert_eq!(partial.say, partial.yes);
    let p = parse_speak_first(
        r#"{"recommended":"no","yes":"Yes.","no":"Stop — tests failed.","no_ko":"멈춰요.","ask":"How?","ask_ko":"어떻게요?","points":["first","second"]}"#,
    );
    assert_eq!(p.say, "Stop, tests failed.");
    assert_eq!(p.say_ko, p.no_ko);
    assert_eq!(p.ask_ko, "어떻게요?");
    assert_eq!(p.points.len(), 2);
}
#[test]
fn parse_stage_next_qa_and_aliases() {
    let p = parse_speak_first(
        r#"{"interview_stage":"PROJECT_DEEP_DIVE","next_q":"Why – now?","next_q_ko":"왜요?","next_a":"Time limits.","next_a_ko":"시간 때문이에요."}"#,
    );
    assert_eq!(p.stage, "PROJECT_DEEP_DIVE");
    assert_eq!(p.next_q, "Why, now?");
    assert_eq!(p.next_q_ko, "왜요?");
    assert_eq!(p.next_a, "Time limits.");
    assert!(p.next_a_ko.ends_with("이에요."));
}
#[test]
fn sanitize_korean() {
    assert_eq!(
        sanitize_spoken_ko("<en>오늘</en>  wirklich 감사해요"),
        "오늘 정말 감사해요"
    );
    assert_eq!(
        sanitize_spoken_ko("<ko>좋아요 –  정말</ko>"),
        "좋아요, 정말"
    );
}
#[test]
fn hud_sparse_fields_and_stage() {
    let h = HudUpdate {
        interview_stage: Some("SYSTEM_DESIGN".into()),
        answer_next_q: Some("Timeout?".into()),
        answer_next_q_ko: Some("시간 초과?".into()),
        answer_next_a: Some("Retry safely.".into()),
        answer_next_a_ko: Some("재시도해요.".into()),
        ..Default::default()
    };
    assert_eq!(
        json!(h),
        json!({"interviewStage":"SYSTEM_DESIGN","answerNextQ":"Timeout?","answerNextQKo":"시간 초과?","answerNextA":"Retry safely.","answerNextAKo":"재시도해요."})
    );
}
#[test]
fn speculative_pivot_rejected() {
    let spec = "Tell me about a time you handled Kafka consumer backpressure";
    assert!(is_speculative_candidate(spec));
    assert!(speculative_matches_final(
        spec,
        &format!("{spec} in production?")
    ));
    assert!(!speculative_matches_final(
        spec,
        &format!("{spec}, actually never mind, discuss CSS instead?")
    ));
}
#[test]
fn chitchat() {
    assert!(!is_answerable_turn("Okay, sounds good."));
    assert!(!is_answerable_turn("Yeah."));
    assert!(is_answerable_turn(
        "Can you explain how you reduced latency?"
    ));
}
#[test]
fn realtime_contract() {
    assert_eq!(
        parse_kixlab_realtime_event(
            &json!({"type":"session.input_transcript.delta","delta":"How"})
        ),
        (Some("How"), None)
    );
    assert_eq!(
        parse_kixlab_realtime_event(
            &json!({"type":"session.output_transcript.delta","delta":"어떻게"})
        ),
        (None, Some("어떻게"))
    );
    assert_eq!(
        parse_kixlab_realtime_event(&json!({"type":"session.created"})),
        (None, None)
    );
}
#[test]
fn harness_layers_entities_manifest_and_memory() {
    let (dir, h) = context();
    let h = &h.harness;
    for layer in LAYER_ORDER {
        assert_eq!(h.layer_summaries[layer].len(), 1)
    }
    assert_eq!(h.projects.len(), 2);
    assert!(h.vocabulary_hints().contains(&"Vector²".to_string()));
    assert_eq!(h.match_project("on Vector2").unwrap().name, "Vector²");
    assert!(
        h.match_project("on Trace")
            .unwrap()
            .metrics
            .contains(&"99.2%".to_string())
    );
    let read = |name: &str| {
        serde_json::from_slice::<Value>(
            &fs::read(dir.path().join(".rikugan-memory").join(name)).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(
        read("harness_manifest.json")["layers"]["L0_profile"][0],
        "00-resume.md"
    );
    h.accumulate_memory("Lead", "SYSTEM_DESIGN", "How?", "Retry.", "Trace", "When?")
        .unwrap();
    let entry = read("accumulated_memory.jsonl");
    assert_eq!(entry["project"], "Trace");
    assert_eq!(entry["stage"], "SYSTEM_DESIGN");
}
#[test]
fn layer_content_fallback() {
    assert_eq!(
        classify_document_layer("notes.md", "Education\nTechnical Skills\nWork Experience"),
        "L0_profile"
    );
    assert_eq!(
        classify_document_layer("notes.md", "Core Values\nHiring Rubric"),
        "L2_company"
    );
    assert_eq!(
        classify_document_layer("architecture.md", "### Router\n50k RPS"),
        "L1_projects"
    );
}
#[test]
fn pin_order() {
    let (_dir, h) = context();
    let s = &h.pinned_fact_sheet;
    assert!(s.starts_with("[LAYERED CONTEXT HARNESS (auto-classified)]"));
    let offsets = ["L0_profile", "L2_company", "L1_projects", "L3_memory"]
        .map(|n| s.find(&format!("### [{n}]")).unwrap());
    assert!(offsets.is_sorted());
}
#[test]
fn latency_and_backpressure() {
    let (_dir, h) = fixture();
    assert!(h.chunks.len() >= 3);
    let hot = h.harvest(
        "Can you walk me through how you handled Kafka consumer backpressure and p99 latency?",
        &[],
        2,
        "",
    );
    assert!(hot.latency_ms < 15.);
    assert!(!hot.badges.is_empty());
    assert!(hot.chunks[0].0.text.contains("120ms"));
    assert!(h.pinned_fact_sheet.contains(&hot.chunks[0].0.section));
}
#[test]
fn behavioral_conflict() {
    let (_dir, h) = fixture();
    assert!(h.harvest("Tell me about a time you resolved a conflict with cross-functional engineers during an incident.",&[],2,"").chunks[0].0.section.contains("Conflict"));
}
#[test]
fn signature_reload() {
    let (dir, mut h) = context();
    assert!(!h.reload_if_changed(Duration::ZERO));
    fs::write(
        dir.path().join("new.md"),
        "# Live Injection\nReduced pilot refund drift to 0.4% using sealed holdouts.",
    )
    .unwrap();
    assert!(h.reload_if_changed(Duration::ZERO));
    assert!(
        h.harvest("How did you reduce pilot refund drift?", &[], 2, "")
            .chunks[0]
            .0
            .text
            .contains("0.4%")
    );
}
#[test]
fn session_speaker_isolation_and_expiration() {
    let dir = tempdir().unwrap();
    let mut store = SessionMemoryStore {
        path: dir.path().join("mem.json"),
        ..Default::default()
    };
    let turns: Vec<_> = (0..130).map(|i| i.to_string()).collect();
    store.save("Lead", &turns).unwrap();
    assert_eq!(store.load_if_recent("lead"), turns[10..]);
    assert!(store.load_if_recent("Other").is_empty());
    store.max_age_s = 0.;
    assert!(store.load_if_recent("Lead").is_empty());
    store.clear().unwrap();
}
fn turns() -> Vec<String> {
    vec![
        "Lead: Walk me through your history.".into(),
        "Candidate (me): Vector2 was our translation service with a 32ms p99.".into(),
        "Candidate (me): I added a glossary gate.".into(),
    ]
}
fn message(ctx: &ContextHarvester, q: &str, t: &[String], openers: &[String]) -> String {
    build_structured_answer_user_message(
        q,
        &HotContext::default(),
        t,
        "Lead",
        false,
        openers,
        &ctx.harness,
    )
}
#[test]
fn active_lock_repeat_and_pivot() {
    let (_dir, h) = context();
    for q in [
        "Sorry, could you repeat that?",
        "Which project are you talking about for this?",
        "From the top, what challenges did you face?",
    ] {
        let lock = detect_active_project(&turns(), q, &h.harness).unwrap();
        assert_eq!(lock.name, "Vector²");
        assert!(lock.is_followup);
        let msg = message(&h, q, &turns(), &[]);
        assert!(
            msg.contains("active_topic_lock: Vector²")
                && msg.contains("ACTIVE TOPIC LOCK (Vector²)")
                && msg.contains("ENTITY BOUNDARY GUARD:")
                && !msg.contains("DIVERSIFY PROOF:")
        );
        assert!(
            h.harvest(q, &turns(), 1, &lock.search_hint).chunks[0]
                .0
                .section
                .contains("Vector")
        );
    }
    assert_eq!(
        detect_active_project(&turns(), "Now tell me about Trace.", &h.harness)
            .unwrap()
            .name,
        "Trace"
    );
}
#[test]
fn proof_dedup_and_say_ko() {
    let (_dir, h) = context();
    let cited = extract_cited_proofs(&turns(), &h.harness);
    assert_eq!(cited.len(), 1);
    assert!(cited[0].contains("Vector"));
    let msg = message(&h, "How do you handle guardrails?", &turns(), &[]);
    assert!(msg.contains("[CONDITIONAL DIRECTIVES]") && msg.contains("FRESH"));
    let p = parse_partial_card_json(
        r#"{"say":"Hard gates.","say_ko":"가드레일을 둡니다.","points":["Hard veto"]}"#,
    );
    assert!(p.say_ko.contains("가드레일"));
    assert_eq!(p.points, ["Hard veto"]);
}
#[test]
fn prefix_and_diversify() {
    let (_dir, h) = context();
    let mut engine = AnswerEngine::new(
        rikugan_core::http_client::HttpClient::new().unwrap(),
        RikuganConfig::default().into(),
    )
    .unwrap();
    for s in [
        "Honestly, the root cause was timing.",
        "Actually, I agree.",
        "Honestly, I agree.",
    ] {
        engine.record_opener(s)
    }
    assert_eq!(engine.recent_openers, ["Honestly", "Actually"]);
    let msg = message(
        &h,
        "Tell me about a time you disagreed with a customer.",
        &turns(),
        &engine.recent_openers,
    );
    assert!(
        msg.contains("HARD PREFIX BAN")
            && msg.contains("\"Honestly\"")
            && msg.contains("DIVERSIFY PROOF")
    );
}
#[test]
fn repeat_assist_reverse_qa() {
    let (_dir, h) = context();
    let q = "Sorry, could you repeat that? Not a problem, but...";
    assert!(is_repeat_request(q));
    let msg = message(&h, q, &turns(), &[]);
    assert!(msg.contains("REPEAT_RECOVERY") && msg.contains("REPEAT RECOVERY MODE:"));
    let q = "So you prefer working with the customer, right?";
    assert!(is_confirmation_assist(q));
    let msg = message(&h, q, &turns(), &[]);
    assert!(msg.contains("ASSIST_EXPANSION") && msg.contains("ASSIST EXPANSION DIRECTIVE:"));
    let q = "Any other questions I can help to answer?";
    assert!(is_candidate_qa_prompt(q));
    let mut history =
        vec!["Interviewer: Earlier question about systems and reliability".into(); 12];
    history.extend(turns());
    history.push("Candidate (me): I want to know about the hiring process.".into());
    let msg = message(&h, q, &history, &[]);
    for key in [
        "REVERSE_QA_DEPTH",
        "hiring process",
        "[CONVERSATION MEMORY (full session)]",
        "earlier_interviewer_topics:",
    ] {
        assert!(msg.contains(key))
    }
}
#[test]
fn stages_and_contribution() {
    let (_dir, h) = context();
    for (q, name) in [
        ("Walk me through your background", "INTRO"),
        ("How would you design a refund agent?", "SYSTEM_DESIGN"),
        (
            "In this review round, what breaks first?",
            "PLAN_BUILD_REVIEW",
        ),
        (
            "How do you handle stakeholder pushback?",
            "CUSTOMER_ALIGNMENT",
        ),
        ("Why this role?", "WHY_COMPANY"),
        ("Any questions for me?", "REVERSE_QA"),
        (
            "Tell me more about the challenges you faced there.",
            "PROJECT_DEEP_DIVE",
        ),
    ] {
        let stage = detect_interview_stage(&turns(), q, None);
        assert_eq!(stage.name, name);
        let msg = message(&h, q, &turns(), &[]);
        assert!(
            msg.contains(&format!("B->C->D->R FLOW ({name}):"))
                && msg.contains("CONTRIBUTION BRIDGE:")
                && msg.contains(&format!("[PREDICTED NEXT FOLLOW-UP CANDIDATES ({name})]"))
        );
        match name {
            "SYSTEM_DESIGN" => assert!(
                stage.flow_directive.contains("idempotency")
                    && stage.predicted_followups[0].contains("times out")
            ),
            "PLAN_BUILD_REVIEW" => assert!(stage.predicted_followups[0].contains("10x")),
            "CUSTOMER_ALIGNMENT" => assert!(stage.contribution_bridge.contains("stakeholders")),
            "PROJECT_DEEP_DIVE" => assert!(msg.contains("for Vector²?")),
            _ => (),
        }
    }
}
#[test]
fn echo_and_pull_staging() {
    let ear = "It gives the team full confidence to ship daily without breaking core flows.";
    assert!(looks_like_ear_echo(
        "It gives the team full confidence to ship without breaking core flow.",
        ear
    ));
    assert!(!looks_like_ear_echo("Tuning consumer queues.", ear));
    let mut cards = Cards::default();
    for i in 1..9 {
        cards.stage(
            i,
            HudUpdate {
                answer_say: Some(format!("Card {i}")),
                ..Default::default()
            },
        )
    }
    assert_eq!(cards.staged_count(), 6);
    assert!(cards.reveal_next_staged_card());
    assert_eq!(cards.staged_count(), 0);
    assert!(!cards.refine(8, HudUpdate::default()));
    assert_eq!(cards.current.unwrap().answer_say.unwrap(), "Card 8");
}
#[test]
fn only_unseen_cards_refine() {
    let mut c = Cards::default();
    c.stage(
        1,
        HudUpdate {
            answer_quick: Some("First".into()),
            ..Default::default()
        },
    );
    assert!(c.refine(
        1,
        HudUpdate {
            answer_say: Some("Updated".into()),
            ..Default::default()
        }
    ));
    assert!(c.reveal_next_staged_card());
    let card = c.current.unwrap();
    assert_eq!(card.answer_quick.unwrap(), "First");
    assert_eq!(card.answer_say.unwrap(), "Updated");
}
#[test]
fn fast_semantic_eot() {
    let mut vad = AdaptiveVADSegmenter::new(
        Source::Remote,
        VadConfig {
            fast_eot_ms: 380,
            normal_eot_ms: 700,
            ..Default::default()
        },
    );
    let mut events = vec![];
    let mut cb = |e: VadEvent<'_>| {
        if let VadEvent::Segment(s) = e {
            events.push((s.reason, s.audio.len()))
        }
    };
    for chunk in vec![0.08; 19200].chunks(257) {
        vad.push_float32(chunk, &mut cb)
    }
    vad.update_partial_hint("How did you handle consumer backpressure?");
    vad.push_float32(&[0.; 6720], &mut cb);
    assert_eq!(
        events,
        [("partial", 8960), ("partial", 18560), ("fast_eot", 20480)]
    );
}
#[test]
fn barge_in() {
    let mut vad = AdaptiveVADSegmenter::new(Source::Me, VadConfig::mic());
    let mut states = vec![];
    let mut cb = |e: VadEvent<'_>| {
        if let VadEvent::BargeIn(b) = e {
            states.push(b)
        }
    };
    vad.push_float32(&[0.08; 4800], &mut cb);
    vad.push_float32(&[0.; 12800], &mut cb);
    assert_eq!(states, [true, false]);
}
#[test]
fn semantic_heuristic() {
    assert!(is_complete_english_turn(
        "Can you describe a challenging outage?"
    ));
    for s in [
        "We are launching our office this quarter.",
        "Okay.",
        "So when we started migrating the",
    ] {
        assert!(!is_complete_english_turn(s))
    }
    assert!((dbfs(&[0.1; 320]) + 20.).abs() < 0.01)
}
#[test]
fn zoom_tiles() {
    assert_eq!(
        parse_tile_description("Lead, Computer audio unmuted, Video on, active speaker"),
        (Some("Lead"), true)
    );
    assert_eq!(
        parse_tile_description("Guest, Computer audio muted, Video off"),
        (Some("Guest"), false)
    );
    assert_eq!(parse_tile_description("unknown"), (None, false));
}
#[test]
fn speaker_transition_lag() {
    let mut z = ZoomSpeakerTracker::new("", "Interviewer");
    for (s, t) in [("A", 10.), ("B", 12.), ("B", 12.5), ("C", 14.)] {
        z.record(s, t)
    }
    assert_eq!(z.speaker_for_window(12.9, 14.), "B");
}
#[test]
fn wav_layout_and_clipping() {
    let wav = pcm_float32_to_wav_bytes(&[-2., 0., 2., f32::NAN]).unwrap();
    assert_eq!(wav.len(), 52);
    assert_eq!(&wav[..4], b"RIFF");
    let mut r = hound::WavReader::new(wav.as_slice()).unwrap();
    assert_eq!(r.spec().sample_rate, 16000);
    assert_eq!(r.spec().channels, 1);
    assert_eq!(r.spec().bits_per_sample, 16);
    assert_eq!(
        r.samples::<i16>().map(Result::unwrap).collect::<Vec<_>>(),
        [-32767, 0, 32767, 0]
    );
}
#[test]
fn meeting_report() {
    let dir = tempdir().unwrap();
    let r = TurnLatencyRecord {
        turn_id: 3,
        english_text: "Question".into(),
        predicted_next_q: "Why?".into(),
        ..Default::default()
    };
    let path = save_report(dir.path(), "Lead", true, &turns(), &[r]).unwrap();
    assert!(path.with_file_name("records.json").is_file());
    assert!(fs::read_to_string(path).unwrap().contains("Why?"));
}

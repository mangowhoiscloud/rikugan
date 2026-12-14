use crate::{
    answer_engine::*, asr_engine::*, auth::AuthCredential, config::*, context_harvester::*,
    http_client::HttpClient, translator::StreamingTranslator,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use wiremock::{
    Match, Mock, MockServer, Request, ResponseTemplate,
    matchers::{header, method, path},
};

struct Server {
    client: HttpClient,
    cfg: RikuganConfig,
    _guard: Option<MockServer>,
}
type Reply = (u16, String);
impl Server {
    // Use the same Wiremock request matchers in sandboxes without loopback.
    async fn start(respond: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let mut client = HttpClient::new().unwrap();
        let guard = match TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => {
                let server = MockServer::builder().listener(listener).start().await;
                Mock::given(method("POST"))
                    .respond_with(move |req: &Request| {
                        let (status, body) = respond(req);
                        ResponseTemplate::new(status).set_body_string(body)
                    })
                    .mount(&server)
                    .await;
                Some(server)
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                eprintln!("Loopback denied. Using in-process Wiremock requests.");
                client.mock = Some(Arc::new(move |req| {
                    assert!(method("POST").matches(&req));
                    let (status, body) = respond(&req);
                    http::Response::builder()
                        .status(status)
                        .body(body)
                        .unwrap()
                        .into()
                }));
                None
            }
            Err(e) => panic!("{e}"),
        };
        let url = guard
            .as_ref()
            .map_or_else(|| "http://localhost".into(), MockServer::uri);
        let cfg = RikuganConfig {
            google_auth: AuthCredential::new("google", &url).with_secret(
                "api_key",
                "fixture".into(),
                "test",
            ),
            enable_refine: false,
            ..Default::default()
        };
        Self {
            client,
            cfg,
            _guard: guard,
        }
    }
}
fn gemini(text: &str) -> Value {
    json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"omit"},{"text":text}]}}]})
}
fn sse(parts: &[&str]) -> Reply {
    let mut data = String::from("event: message\n");
    for s in parts {
        data.push_str(&format!("data: {}\r\n\r\n", gemini(s)))
    }
    data.push_str("data: [DONE]\n\n");
    (200, data)
}
fn input<'a>(q: &'a str, h: &'a ContextHarvester, hot: &'a HotContext) -> AnswerInput<'a> {
    AnswerInput {
        question: q,
        hot,
        turns: &[],
        speaker: "Lead",
        context: h,
        force_card: false,
        vision_jpeg: None,
    }
}
const Q: &str = "How did you prevent these runner bugs?";
#[tokio::test]
async fn no_credentials_fail_fast() {
    let c = Arc::new(RikuganConfig::default());
    let client = HttpClient::new().unwrap();
    let asr = GeminiAudioASREngine::new(client.clone(), &c, vec![]);
    let err = asr.transcribe(&[0.; 1600], "").await.unwrap_err();
    assert!(err.to_string().contains("No live Google credentials"));
    let tr = StreamingTranslator::new(client.clone(), c.clone()).unwrap();
    let err = tr.translate_stream(Q, |_| {}).await.unwrap_err();
    assert!(
        err.to_string()
            .contains("No live Google or Anthropic credentials")
    );
    let mut eng = AnswerEngine::new(client, c).unwrap();
    let err = eng
        .commit_answer(
            input(
                Q,
                &ContextHarvester::from_paths(&[]),
                &HotContext::default(),
            ),
            |_, _| {},
            None,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("No live Google or Anthropic credentials")
    );
}
#[tokio::test]
async fn wiremock_audio_asr() {
    let s = Server::start(|r| {
        assert!(
            path("/models/gemini-3.6-flash:generateContent").matches(r)
                && header("x-goog-api-key", "fixture").matches(r)
        );
        let v: Value = r.body_json().unwrap();
        let parts = &v["contents"][0]["parts"];
        assert_eq!(v["generationConfig"]["thinkingConfig"]["thinkingBudget"], 0);
        assert!(parts[0]["text"].as_str().unwrap().contains("Indexing"));
        assert_eq!(parts[1]["inlineData"]["mimeType"], "audio/wav");
        let data = STANDARD
            .decode(parts[1]["inlineData"]["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(data.len(), 32044);
        assert_eq!(&data[..4], b"RIFF");
        (200, gemini(Q).to_string())
    })
    .await;
    let asr = GeminiAudioASREngine::new(s.client, &s.cfg, vec!["Indexing".into()]);
    let result = asr.transcribe(&[0.1; 16000], "").await.unwrap();
    assert_eq!(result.text, Q);
    assert_eq!(result.backend, "gemini-audio:gemini-3.6-flash");
}
#[tokio::test]
async fn wiremock_single_pass() {
    let s = Server::start(|r| {
        let v: Value = r.body_json().unwrap();
        assert_eq!(
            v["generationConfig"]["responseMimeType"],
            "application/json"
        );
        assert!(
            v["contents"][0]["parts"][0]["text"]
                .as_str()
                .unwrap()
                .contains("JSON ONLY")
        );
        (
            200,
            gemini(&json!({"transcript":Q,"translation":"어떻게 막았나요?"}).to_string())
                .to_string(),
        )
    })
    .await;
    let asr = GeminiAudioASREngine::new(s.client, &s.cfg, vec![]);
    let r = asr
        .transcribe_and_translate(&[0.1; 3200], "")
        .await
        .unwrap();
    assert_eq!(r.text, Q);
    assert_eq!(r.translated_text, "어떻게 막았나요?");
}
#[tokio::test]
async fn short_audio_silence() {
    let c = RikuganConfig::default();
    let asr = GeminiAudioASREngine::new(HttpClient::new().unwrap(), &c, vec![]);
    assert_eq!(asr.transcribe(&[0.; 100], "").await.unwrap().decode_ms, 0.);
    assert!(clean_asr_text("[silence]").is_empty());
    assert_eq!(clean_asr_text("<en>clean  text</en>"), "clean text");
}
#[tokio::test]
async fn wiremock_translation_deltas() {
    let s = Server::start(|r| {
        assert!(path("/models/gemini-3.6-flash:streamGenerateContent").matches(r));
        assert_eq!(r.url.query(), Some("alt=sse"));
        let v: Value = r.body_json().unwrap();
        assert_eq!(
            v["contents"][0]["parts"][0]["text"],
            format!("<en>{Q}</en>")
        );
        sse(&["어떻게", " 막았나요?"])
    })
    .await;
    let mut deltas = vec![];
    let tr = StreamingTranslator::new(s.client, s.cfg.into()).unwrap();
    let res = tr
        .translate_stream(Q, |s| deltas.push(s.to_owned()))
        .await
        .unwrap();
    assert_eq!(deltas, ["어떻게", "어떻게 막았나요?"]);
    assert_eq!(res.korean, deltas[1]);
    assert!(res.ttft_ms <= res.total_ms)
}
#[tokio::test]
async fn wiremock_anthropic_translation_fallback() {
    let mut s=Server::start(|r|{
    if !path("/messages").matches(r){return (503,String::new())}
    assert!(header("anthropic-version","2023-06-01").matches(r));
    let v:Value=r.body_json().unwrap();assert_eq!(v["model"],HAIKU);
    (200,format!("data: {}\n\n",json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"대체 응답"}})))
 }).await;
    s.cfg.anthropic_auth = AuthCredential::new("anthropic", &s.cfg.google_auth.base_url)
        .with_secret("api_key", "fixture".into(), "test");
    let tr = StreamingTranslator::new(s.client, s.cfg.into()).unwrap();
    let res = tr.translate_stream(Q, |_| {}).await.unwrap();
    assert_eq!(res.korean, "대체 응답");
    assert_eq!(res.backend, format!("anthropic:{HAIKU}"));
}
fn branch(req: &Request) -> Reply {
    let v: Value = req.body_json().unwrap();
    let sys = v["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
    assert_eq!(
        v["generationConfig"]["responseMimeType"],
        "application/json"
    );
    let reply = if sys.contains("Write ONE warm") {
        json!({"quick":"Let me explain.","quick_ko":"설명할게요."})
    } else if sys.contains("AFFIRMATIVE") {
        json!({"recommended":"no","text":"Use checks.","points":["Bounded retries"]})
    } else if sys.contains("DISTINCT") {
        json!({"text":"Push back — on retries.","ko":"<ko>반대해요.</ko>"})
    } else if sys.contains("Ask ONE warm") {
        json!({"text":"What risk?"})
    } else {
        assert!(sys.contains("Predict the SINGLE"));
        json!({"next_q":"How often?","next_a":"Daily."})
    };
    (200, gemini(&reply.to_string()).to_string())
}
#[tokio::test]
async fn wiremock_five_way_answer() {
    let n = Arc::new(AtomicUsize::new(0));
    let count = n.clone();
    let s = Server::start(move |r| {
        count.fetch_add(1, Ordering::SeqCst);
        branch(r)
    })
    .await;
    let mut eng = AnswerEngine::new(s.client, s.cfg.into()).unwrap();
    let mut quick = String::new();
    let res = eng
        .commit_answer(
            input(
                Q,
                &ContextHarvester::from_paths(&[]),
                &HotContext::default(),
            ),
            |p, _| quick.clone_from(&p.quick),
            None,
        )
        .await
        .unwrap();
    assert_eq!(quick, "Let me explain.");
    assert_eq!(n.load(Ordering::SeqCst), 5);
    assert_eq!(res.parsed.say, "Push back, on retries.");
    assert_eq!(res.parsed.say_ko, "반대해요.");
    assert_eq!(res.parsed.yes, "Use checks.");
    assert_eq!(res.parsed.ask, "What risk?");
    assert_eq!(res.parsed.next_q, "How often?");
    assert_eq!(res.parsed.next_a, "Daily.");
    assert_eq!(res.parsed.points, ["Bounded retries"]);
    assert!(res.backend.ends_with(":5x-parallel"));
}
#[tokio::test]
async fn stale_speculative_no_card_reissues_final() {
    let count = Arc::new(AtomicUsize::new(0));
    let n = count.clone();
    let mut s = Server::start(move |_| {
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            sse(&[r#"{"no_card":true}"#])
        } else {
            sse(&[r#"{"yes":"Use "#, r#"deterministic gates."}"#])
        }
    })
    .await;
    s.cfg.fast_answer_model = NEON.into();
    let mut eng = AnswerEngine::new(s.client, s.cfg.into()).unwrap();
    let h = ContextHarvester::from_paths(&[]);
    let hot = HotContext::default();
    eng.start_speculative(input(Q.trim_end_matches('?'), &h, &hot));
    let r = eng
        .commit_answer(input(Q, &h, &hot), |_, _| {}, None)
        .await
        .unwrap();
    assert!(!r.speculative_hit && !r.parsed.no_card);
    assert_eq!(r.parsed.say, "Use deterministic gates.");
    assert_eq!(count.load(Ordering::SeqCst), 2);
}
#[tokio::test]
async fn speculative_hit_only_one_request() {
    let count = Arc::new(AtomicUsize::new(0));
    let n = count.clone();
    let mut s = Server::start(move |_| {
        n.fetch_add(1, Ordering::SeqCst);
        sse(&[r#"{"say":"Already ready."}"#])
    })
    .await;
    s.cfg.fast_answer_model = NEON.into();
    let mut eng = AnswerEngine::new(s.client, s.cfg.into()).unwrap();
    let h = ContextHarvester::from_paths(&[]);
    let hot = HotContext::default();
    eng.start_speculative(input(Q, &h, &hot));
    let r = eng
        .commit_answer(input(Q, &h, &hot), |_, _| {}, None)
        .await
        .unwrap();
    assert!(r.speculative_hit);
    assert_eq!(count.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn wiremock_neon_refinement() {
    let mut s=Server::start(|r|{
    if r.url.path().contains("neon"){
        assert_eq!(r.body_json::<Value>().unwrap()["generationConfig"]["thinkingConfig"]["thinkingLevel"],"LOW");
        sse(&[r#"{"yes":"Refined."}"#])
    }else{branch(r)}
 }).await;
    s.cfg.enable_refine = true;
    let mut eng = AnswerEngine::new(s.client, s.cfg.into()).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let r = eng
        .commit_answer(
            input(
                Q,
                &ContextHarvester::from_paths(&[]),
                &HotContext::default(),
            ),
            |_, _| {},
            Some(tx),
        )
        .await
        .unwrap();
    assert!(r.backend.ends_with("5x-parallel"));
    let deep = tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(deep.parsed.say, "Refined.");
    assert_eq!(deep.tier, "NEON ★");
}

#[tokio::test]
async fn all_five_http_requests_in_flight_before_any_body_completes() {
    let mut client = HttpClient::new().unwrap();
    let barrier = Arc::new(tokio::sync::Barrier::new(5));
    client.mock = Some(Arc::new(move |req| {
        let (_, reply) = branch(&req);
        let wait = barrier.clone();
        let body = reqwest::Body::wrap_stream(futures_util::stream::once(async move {
            wait.wait().await;
            Ok::<_, std::io::Error>(reply)
        }));
        http::Response::new(body).into()
    }));
    let c = RikuganConfig {
        google_auth: AuthCredential::new("google", "http://localhost").with_secret(
            "api_key",
            "fixture".into(),
            "test",
        ),
        ..Default::default()
    };
    let mut eng = AnswerEngine::new(client, c.into()).unwrap();
    let h = ContextHarvester::from_paths(&[]);
    let hot = HotContext::default();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        eng.commit_answer(input(Q, &h, &hot), |_, _| {}, None),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.parsed.quick, "Let me explain.");
}

#[tokio::test]
async fn cancel_pending_refinement_closes_receiver() {
    let mut client = HttpClient::new().unwrap();
    client.mock = Some(Arc::new(move |req| {
        if req.url.path().contains("neon") {
            let stream = futures_util::stream::pending::<std::io::Result<String>>();
            return http::Response::new(reqwest::Body::wrap_stream(stream)).into();
        }
        http::Response::new(branch(&req).1).into()
    }));
    let c = RikuganConfig {
        google_auth: AuthCredential::new("google", "http://localhost").with_secret(
            "api_key",
            "fixture".into(),
            "test",
        ),
        ..Default::default()
    };
    let mut eng = AnswerEngine::new(client, c.into()).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    eng.commit_answer(
        input(
            Q,
            &ContextHarvester::from_paths(&[]),
            &HotContext::default(),
        ),
        |_, _| {},
        Some(tx),
    )
    .await
    .unwrap();
    eng.cancel_refinement();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), rx)
            .await
            .unwrap()
            .is_err()
    );
}
#[tokio::test]
async fn split_utf8_and_unterminated_final_sse_line() {
    let mut client = HttpClient::new().unwrap();
    client.mock = Some(Arc::new(move |_| {
        let data = format!("data: {}", gemini("테스트"));
        let stream = futures_util::stream::iter(
            data.into_bytes()
                .into_iter()
                .map(|b| Ok::<_, std::io::Error>(vec![b])),
        );
        http::Response::new(reqwest::Body::wrap_stream(stream)).into()
    }));
    let c = RikuganConfig {
        google_auth: AuthCredential::new("google", "http://localhost").with_secret(
            "api_key",
            "fixture".into(),
            "test",
        ),
        ..Default::default()
    };
    let tr = StreamingTranslator::new(client, c.into()).unwrap();
    assert_eq!(
        tr.translate_stream("Test", |_| {}).await.unwrap().korean,
        "테스트"
    );
}
#[tokio::test]
async fn replay_two_turns_to_pinned_cards_feed_and_report() {
    use crate::pipeline::{ReplayOptions, RikuganPipeline};
    let mut s = Server::start(|req| {
        let v: Value = req.body_json().unwrap();
        if v["contents"][0]["parts"][1]["inlineData"].is_object() {
            return (200, gemini(Q).to_string());
        }
        if req.url.path().contains("streamGenerateContent") {
            return sse(&["번역"]);
        }
        branch(req)
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    s.cfg.ear_tts_enabled = false;
    s.cfg.enable_speculative = false;
    s.cfg.save_dir = Some(dir.path().join("reports"));
    let wav = dir.path().join("test.wav");
    let pcm = [vec![0.08; 16000], vec![0.; 22400], vec![0.08; 16000]].concat();
    std::fs::write(&wav, pcm_float32_to_wav_bytes(&pcm).unwrap()).unwrap();
    let mut pipe =
        RikuganPipeline::with_client(s.cfg, ContextHarvester::from_paths(&[]), s.client).unwrap();
    pipe.live_feed_path = dir.path().join("feed");
    let replay = ReplayOptions {
        wav,
        fast: true,
        speed: 1.,
        max_seconds: None,
        play_audio: false,
        linger: Duration::ZERO,
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        pipe.replay_wav(replay, Some("Lead")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(pipe.records.len(), 2);
    assert_eq!(pipe.records[0].korean_caption, "번역");
    assert_eq!(pipe.records[1].predicted_next_a, "Daily.");
    assert_eq!(pipe.cards.staged_count(), 1);
    assert!(pipe.cards.reveal_next_staged_card());
    assert!(pipe.records[0].eot_to_first_answer_ms.is_some());
    let rows = std::fs::read_to_string(&pipe.live_feed_path).unwrap();
    assert_eq!(rows.lines().count(), 4);
    assert!(rows.ends_with("}\n") && rows.contains("session_end"));
    assert!(
        std::fs::read_dir(dir.path().join("reports"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("meeting_report.md")
            .is_file()
    );
}

#[tokio::test]
async fn vision_jpeg_attaches_inline_image_to_answer_branches() {
    let saw_image = Arc::new(AtomicUsize::new(0));
    let seen = saw_image.clone();
    let s = Server::start(move |r| {
        let v: Value = r.body_json().unwrap();
        if v["contents"][0]["parts"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|p| p["inlineData"]["mimeType"] == "image/jpeg")
        }) {
            seen.fetch_add(1, Ordering::SeqCst);
        }
        branch(r)
    })
    .await;
    let mut eng = AnswerEngine::new(s.client, s.cfg.into()).unwrap();
    let h = ContextHarvester::from_paths(&[]);
    let hot = HotContext::default();
    let jpeg = [0xffu8, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0xff, 0xd9];
    let mut inp = input(Q, &h, &hot);
    inp.vision_jpeg = Some(&jpeg);
    let res = eng.commit_answer(inp, |_, _| {}, None).await.unwrap();
    assert!(!res.parsed.say.is_empty());
    // yes, no, ask, next all attach the JPEG while quick stays text-only for minimum latency
    assert_eq!(saw_image.load(Ordering::SeqCst), 4);
}

#[test]
fn v04_turn_discipline_next_hit_and_teleprompter_chunking() {
    use crate::prompt_injector::{is_addressed_to_other_speaker, is_thinking_pause_or_backchannel};
    use crate::protocol::format_teleprompter_chunks;

    assert!(is_thinking_pause_or_backchannel("uh..."));
    assert!(is_thinking_pause_or_backchannel("Let me think..."));
    assert!(is_thinking_pause_or_backchannel("mm-hmm"));
    assert!(!is_thinking_pause_or_backchannel(
        "How would you design a payment retry queue?"
    ));
    assert!(!is_answerable_turn("So in that case, um..."));

    let panel = vec!["Alex Chen".into(), "Sarah Kim".into()];
    assert!(is_addressed_to_other_speaker(
        "Alex, do you want to jump in on the backend side?",
        "Sarah Kim",
        &panel
    ));
    assert!(is_addressed_to_other_speaker(
        "Over to you, Sarah for the system design round.",
        "Alex Chen",
        &panel
    ));
    assert!(!is_addressed_to_other_speaker(
        "Can you walk me through your architecture?",
        "Alex Chen",
        &panel
    ));

    assert!(match_predicted_next_q(
        "What happens if the downstream payment API times out mid-refund?",
        "What if the downstream payment API times out during a refund?"
    ));
    assert!(!match_predicted_next_q(
        "What happens if the downstream payment API times out mid-refund?",
        "Tell me about your hobbies outside of work."
    ));

    let chunked = format_teleprompter_chunks(
        "We isolated payment idempotency keys in deterministic code, so retries never double-charge customers during timeouts.",
    );
    assert!(chunked.contains(" / "));
    assert_eq!(
        chunked.replace(" / ", " "),
        "We isolated payment idempotency keys in deterministic code, so retries never double-charge customers during timeouts."
    );
}

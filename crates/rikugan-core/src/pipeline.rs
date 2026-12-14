mod native;
mod storage;
use crate::{
    answer_engine::{
        AnswerEngine, AnswerInput, AnswerResult, is_answerable_turn, match_predicted_next_q,
    },
    asr_engine::{ASRResult, GeminiAudioASREngine},
    config::RikuganConfig,
    context_harvester::{ContextHarvester, HotContext},
    elapsed_ms,
    http_client::HttpClient,
    live_translate::{LiveTranslateConfig, LiveTranslateHandle},
    live_ws::{DEFAULT_WS_IDLE_CLOSE, LiveSttHandle, LiveSttProvider, LiveTurnTranscript},
    prompt_injector::{detect_active_project, is_addressed_to_other_speaker},
    protocol::{HudUpdate, ParsedAnswer, TranscriptPayload, TurnLatencyRecord},
    session_memory::{CANDIDATE, SessionMemoryStore},
    translator::{StreamingTranslator, TranslationResult},
    vad_segmenter::{AdaptiveVADSegmenter, Source, VadConfig, VadEvent},
    zoom_ax::ZoomSpeakerTracker,
};
use anyhow::{Result, ensure};
use native::Frame;
pub use native::{HudBridge, native_binary};
use serde_json::json;
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
pub use storage::save_report;
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio_util::task::AbortOnDropHandle;

pub struct ReplayOptions {
    pub wav: PathBuf,
    pub fast: bool,
    pub speed: f64,
    pub max_seconds: Option<f64>,
    pub play_audio: bool,
    pub linger: Duration,
}

pub fn looks_like_ear_echo(mic: &str, ear: &str) -> bool {
    fn words(s: &str) -> HashSet<String> {
        re!(r"[a-zA-Z0-9]{3,}")
            .find_iter(s)
            .map(|m| m.as_str().to_ascii_lowercase())
            .collect()
    }
    let m = words(mic);
    !m.is_empty() && m.intersection(&words(ear)).count() * 100 >= m.len() * 55
}

#[derive(Default)]
pub struct Cards {
    pub current: Option<HudUpdate>,
    staged: VecDeque<(u64, HudUpdate)>,
}
impl Cards {
    pub fn stage(&mut self, id: u64, card: HudUpdate) {
        if self.staged.len() == 6 {
            self.staged.pop_front();
        }
        self.staged.push_back((id, card))
    }
    pub fn staged_count(&self) -> usize {
        self.staged.len()
    }
    pub fn refine(&mut self, id: u64, mut card: HudUpdate) -> bool {
        let Some((_, old)) = self.staged.iter_mut().find(|(key, _)| *key == id) else {
            return false;
        };
        for (new, previous) in [
            (&mut card.answer_quick, &old.answer_quick),
            (&mut card.answer_quick_ko, &old.answer_quick_ko),
            (&mut card.answer_next_a, &old.answer_next_a),
            (&mut card.answer_next_a_ko, &old.answer_next_a_ko),
            (&mut card.answer_next_q, &old.answer_next_q),
            (&mut card.answer_next_q_ko, &old.answer_next_q_ko),
            (&mut card.interview_stage, &old.interview_stage),
        ] {
            if new.as_ref().is_none_or(String::is_empty) {
                new.clone_from(previous)
            }
        }
        *old = card;
        true
    }
    pub fn reveal_next_staged_card(&mut self) -> bool {
        self.reveal_next_staged_with_id().is_some()
    }
    pub fn reveal_next_staged_with_id(&mut self) -> Option<u64> {
        let (id, mut update) = self.staged.pop_back()?;
        self.staged.clear();
        update.staged_count = Some(0);
        self.current = Some(update);
        Some(id)
    }
}

fn card(p: &ParsedAnswer, speaker: &str, hot: &HotContext, tier: &str, ms: f64) -> HudUpdate {
    HudUpdate {
        phase: Some("answering".into()),
        speaker: Some(speaker.into()),
        badges: Some(hot.badges.clone()),
        answer_say: Some(p.say.clone()),
        answer_say_ko: Some(p.say_ko.clone()),
        answer_quick: Some(p.quick.clone()),
        answer_quick_ko: Some(p.quick_ko.clone()),
        answer_recommended: Some(p.recommended),
        answer_yes: Some(if p.yes.is_empty() {
            p.say.clone()
        } else {
            p.yes.clone()
        }),
        answer_yes_ko: Some(if p.yes_ko.is_empty() {
            p.say_ko.clone()
        } else {
            p.yes_ko.clone()
        }),
        answer_no: Some(p.no.clone()),
        answer_no_ko: Some(p.no_ko.clone()),
        answer_ask: Some(p.ask.clone()),
        answer_ask_ko: Some(p.ask_ko.clone()),
        answer_points: Some(p.points.clone()),
        interview_stage: Some(p.stage.clone()),
        answer_next_q: Some(p.next_q.clone()),
        answer_next_q_ko: Some(p.next_q_ko.clone()),
        answer_next_a: Some(p.next_a.clone()),
        answer_next_a_ko: Some(p.next_a_ko.clone()),
        commit_card: Some(true),
        replace_card: Some(false),
        tier_badge: Some(tier.into()),
        staged_count: Some(0),
        latency_ms: Some(ms as u64),
        ..Default::default()
    }
}
fn transcript(speaker: &str, en: &str, ko: &str) -> TranscriptPayload {
    TranscriptPayload {
        speaker: speaker.into(),
        role: "remote".into(),
        en: en.into(),
        ko: ko.into(),
    }
}
fn retrieve(ctx: &ContextHarvester, q: &str, turns: &[String]) -> HotContext {
    let lock = detect_active_project(turns, q, &ctx.harness);
    ctx.harvest(q, turns, 3, lock.as_ref().map_or("", |p| &p.search_hint))
}
fn display(p: &ParsedAnswer) {
    for (label, s) in [
        ("QUICK", &p.quick),
        ("YES", &p.yes),
        ("뜻", &p.yes_ko),
        ("NO", &p.no),
        ("뜻", &p.no_ko),
        ("ASK", &p.ask),
        ("뜻", &p.ask_ko),
        ("NEXT Q", &p.next_q),
        ("뜻", &p.next_q_ko),
        ("NEXT A", &p.next_a),
        ("뜻", &p.next_a_ko),
    ] {
        if !s.is_empty() {
            println!("  {label:<6} {s}")
        }
    }
    for point in &p.points {
        println!("  ▸ {point}")
    }
}
struct AudioTurn {
    id: u64,
    source: Source,
    audio: Vec<f32>,
    start: Instant,
    speaker: String,
    manual: Option<String>,
    live_rx: Option<oneshot::Receiver<Option<LiveTurnTranscript>>>,
}
enum Event {
    Partial(u64, String, String),
    Quick(u64, Box<HudUpdate>),
    Caption(Box<HudUpdate>),
    Refined(u64, u64, Box<HudUpdate>),
    Complete(Box<Completed>),
    Failed(anyhow::Error),
}
struct Completed {
    turn: AudioTurn,
    asr: ASRResult,
    hot: HotContext,
    ans: Option<AnswerResult>,
    tr: Option<TranslationResult>,
    first: Option<f64>,
    project: String,
    refined: oneshot::Receiver<AnswerResult>,
    epoch: u64,
}
impl Completed {
    fn record(&self, p: &ParsedAnswer) -> TurnLatencyRecord {
        let a = self.ans.as_ref();
        let t = self.tr.as_ref();
        TurnLatencyRecord {
            turn_id: self.turn.id,
            speaker: self.turn.speaker.clone(),
            english_text: self.asr.text.clone(),
            korean_caption: t.map(|t| t.korean.clone()).unwrap_or_default(),
            answer_say: p.say.clone(),
            answer_say_ko: p.say_ko.clone(),
            answer_recommended: p.recommended,
            answer_yes: if p.yes.is_empty() {
                p.say.clone()
            } else {
                p.yes.clone()
            },
            answer_yes_ko: if p.yes_ko.is_empty() {
                p.say_ko.clone()
            } else {
                p.yes_ko.clone()
            },
            answer_no: p.no.clone(),
            answer_no_ko: p.no_ko.clone(),
            answer_ask: p.ask.clone(),
            answer_ask_ko: p.ask_ko.clone(),
            answer_points: p.points.clone(),
            interview_stage: p.stage.clone(),
            predicted_next_q: p.next_q.clone(),
            predicted_next_q_ko: p.next_q_ko.clone(),
            predicted_next_a: p.next_a.clone(),
            predicted_next_a_ko: p.next_a_ko.clone(),
            matched_badges: self.hot.badges.iter().map(|b| b.label.clone()).collect(),
            asr_decode_ms: self.asr.decode_ms,
            context_harvest_ms: self.hot.latency_ms,
            translate_ttft_ms: t.map(|r| r.ttft_ms),
            translate_total_ms: t.map(|r| r.total_ms),
            answer_ttft_ms: a.filter(|r| !r.parsed.no_card).map(|r| r.ttft_ms),
            answer_total_ms: a.map(|r| r.total_ms),
            eot_to_first_answer_ms: self.first,
            speculative_hit: a.is_some_and(|r| r.speculative_hit),
            no_card_skipped: a.is_some_and(|r| r.parsed.no_card),
            translate_backend: t.map(|r| r.backend.clone()).unwrap_or_default(),
            answer_backend: a.map(|r| r.backend.clone()).unwrap_or_default(),
            cache_read_tokens: a.map_or(0, |r| r.cache_read_tokens),
            cache_creation_tokens: a.map_or(0, |r| r.cache_creation_tokens),
        }
    }
}
type Sender = mpsc::UnboundedSender<Event>;
#[derive(Clone)]
struct Engines {
    client: HttpClient,
    cfg: Arc<RikuganConfig>,
    translator: StreamingTranslator,
    answer: Arc<Mutex<AnswerEngine>>,
    index: watch::Receiver<Arc<ContextHarvester>>,
}
#[derive(Clone)]
struct PredictedNext {
    next_q: String,
    next_a: String,
    next_a_ko: String,
}

struct TurnContext {
    turns: Vec<String>,
    known_speakers: Vec<String>,
    prev_next: Option<PredictedNext>,
    vision_jpeg: Option<Arc<Vec<u8>>>,
}

impl Engines {
    fn asr(&self) -> GeminiAudioASREngine {
        GeminiAudioASREngine::new(
            self.client.clone(),
            &self.cfg,
            self.index.borrow().harness.vocabulary_hints(),
        )
    }
    async fn process(
        &self,
        mut turn: AudioTurn,
        tctx: TurnContext,
        tx: &Sender,
        epoch: u64,
    ) -> Result<Completed> {
        let asr = if let Some(q) = &turn.manual {
            ASRResult {
                text: q.clone(),
                ..Default::default()
            }
        } else if turn.source == Source::Remote
            && let Some(mut rx) = turn.live_rx.take()
        {
            // Check immediately for an already-completed live transcript before enforcing deadline
            let live_res = match rx.try_recv() {
                Ok(res) => res,
                Err(oneshot::error::TryRecvError::Closed) => None,
                Err(oneshot::error::TryRecvError::Empty) => {
                    let deadline = turn.start + Duration::from_millis(1200);
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        None
                    } else {
                        tokio::time::timeout(remaining, rx)
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .flatten()
                    }
                }
            };
            if let Some(live_res) = live_res {
                ASRResult {
                    text: live_res.text,
                    translated_text: String::new(),
                    backend: live_res.backend,
                    decode_ms: live_res.decode_ms,
                }
            } else {
                self.asr().transcribe(&turn.audio, "").await?
            }
        } else {
            self.asr().transcribe(&turn.audio, "").await?
        };
        turn.audio = vec![];
        let (send, refined) = oneshot::channel();
        if turn.source == Source::Me || asr.text.is_empty() {
            return Ok(Completed {
                turn,
                asr,
                hot: HotContext::default(),
                ans: None,
                tr: None,
                first: None,
                project: String::new(),
                refined,
                epoch,
            });
        }
        let q = &asr.text;
        let speaker = &turn.speaker;
        let turns = &tctx.turns;
        let ctx = self.index.borrow().clone();
        let hot = retrieve(&ctx, q, turns);
        let project = detect_active_project(turns, q, &ctx.harness)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let force = self.cfg.always_answer || turn.manual.is_some();
        let cross_talk = !force && is_addressed_to_other_speaker(q, speaker, &tctx.known_speakers);
        let answerable = force || (!cross_talk && is_answerable_turn(q));
        let mut first = None;

        // Instant NEXT Q -> A Cache Hit: if interviewer asked our predicted follow-up, promote next_a immediately
        // with honest EOT-to-hit elapsed latency.
        if answerable
            && turn.manual.is_none()
            && let Some(pred) = &tctx.prev_next
            && !pred.next_a.is_empty()
            && match_predicted_next_q(&pred.next_q, q)
        {
            let hit_ms = elapsed_ms(turn.start);
            first = Some(hit_ms);
            let update = HudUpdate {
                phase: Some("answering".into()),
                speaker: Some(speaker.clone()),
                answer_say: Some(pred.next_a.clone()),
                answer_say_ko: Some(pred.next_a_ko.clone()),
                answer_quick: Some(pred.next_a.clone()),
                answer_quick_ko: Some(pred.next_a_ko.clone()),
                badges: Some(hot.badges.clone()),
                commit_card: Some(true),
                tier_badge: Some("⚡ NEXT-HIT".into()),
                next_hit: Some(true),
                latency_ms: Some(hit_ms as u64),
                ..Default::default()
            };
            let _ = tx.send(Event::Quick(turn.id, Box::new(update)));
        }

        let translate = async {
            if turn.manual.is_some() {
                return Ok(None);
            }
            let result = self.translator.translate_stream(q, |_| {}).await?;
            let _ = tx.send(Event::Caption(Box::new(HudUpdate {
                phase: Some(if answerable { "drafting" } else { "listening" }.into()),
                speaker: Some(speaker.clone()),
                caption_ko: Some(result.korean.clone()),
                caption_en: Some(String::new()),
                append_transcript: Some(transcript(speaker, q, &result.korean)),
                badges: Some(hot.badges.clone()),
                ..Default::default()
            })));
            Ok::<_, anyhow::Error>(Some(result))
        };
        let answer = async {
            if !answerable {
                return Ok(None);
            }
            let input = AnswerInput {
                question: q,
                hot: &hot,
                turns,
                speaker,
                context: &ctx,
                force_card: force,
                vision_jpeg: tctx.vision_jpeg.as_deref().map(Vec::as_slice),
            };
            let ans = self
                .answer
                .lock()
                .await
                .commit_answer(
                    input,
                    |p, _| {
                        if first.is_none() {
                            let ms = elapsed_ms(turn.start);
                            first = Some(ms);
                            if !p.quick.is_empty() && turn.manual.is_none() {
                                let update = HudUpdate {
                                    phase: Some("answering".into()),
                                    speaker: Some(speaker.clone()),
                                    answer_say: Some(p.quick.clone()),
                                    answer_say_ko: Some(p.quick_ko.clone()),
                                    answer_quick: Some(p.quick.clone()),
                                    answer_quick_ko: Some(p.quick_ko.clone()),
                                    badges: Some(hot.badges.clone()),
                                    commit_card: Some(true),
                                    tier_badge: Some("⚡ QUICK".into()),
                                    latency_ms: Some(ms as u64),
                                    ..Default::default()
                                };
                                let _ = tx.send(Event::Quick(turn.id, Box::new(update)));
                            }
                        }
                    },
                    Some(send),
                )
                .await?;
            if first.is_none() && !ans.parsed.no_card {
                first = Some(elapsed_ms(turn.start))
            }
            Ok::<_, anyhow::Error>(Some(ans))
        };
        let (tr, ans) = tokio::join!(translate, answer);
        let tr = match tr {
            Ok(t) => t,
            Err(e) => {
                eprintln!("Translation error: {e}");
                None
            }
        };
        let ans = match ans {
            Ok(a) => a,
            Err(e) => {
                eprintln!("Answer error: {e}");
                None
            }
        };
        Ok(Completed {
            turn,
            asr,
            hot,
            ans,
            tr,
            first,
            project,
            refined,
            epoch,
        })
    }
}
pub struct RikuganPipeline {
    engines: Engines,
    pub recent_turns: Vec<String>,
    pub records: Vec<TurnLatencyRecord>,
    pub live_feed_path: PathBuf,
    pub cards: Cards,
    pub speaker_tracker: ZoomSpeakerTracker,
    pub session_memory: SessionMemoryStore,
    pull: bool,
    ear: bool,
    locked: bool,
    hovered: bool,
    epoch: u64,
    last: Option<(String, String)>,
    quick_id: Option<u64>,
    playback: Option<AbortOnDropHandle<()>>,
    ear_text: String,
    ear_end: Option<Instant>,
    prev_next: Option<PredictedNext>,
    known_speakers: Vec<String>,
    candidate_speech_started: Option<Instant>,
    ramble_alerted: bool,
    latest_vision: Option<(Instant, Arc<Vec<u8>>)>,
    vision_notified: bool,
}
impl RikuganPipeline {
    pub fn new(config: RikuganConfig, context: ContextHarvester) -> Result<Self> {
        Self::with_client(config, context, HttpClient::new()?)
    }
    pub fn with_client(
        config: RikuganConfig,
        context: ContextHarvester,
        client: HttpClient,
    ) -> Result<Self> {
        let cfg = Arc::new(config);
        let translator = StreamingTranslator::new(client.clone(), cfg.clone())?;
        let answer = Arc::new(Mutex::new(AnswerEngine::new(client.clone(), cfg.clone())?));
        let index = Arc::new(context).monitor();
        let engines = Engines {
            client,
            cfg: cfg.clone(),
            translator,
            answer,
            index,
        };
        Ok(Self {
            engines,
            recent_turns: vec![],
            records: vec![],
            live_feed_path: PathBuf::from("/tmp/rikugan_live_feed.jsonl"),
            cards: Cards::default(),
            speaker_tracker: ZoomSpeakerTracker::new(&cfg.relay_url, "Interviewer"),
            session_memory: SessionMemoryStore::default(),
            pull: cfg.pull_mode,
            ear: cfg.ear_tts_enabled,
            locked: false,
            hovered: false,
            epoch: 0,
            last: None,
            quick_id: None,
            playback: None,
            ear_text: String::new(),
            ear_end: None,
            prev_next: None,
            known_speakers: vec![],
            candidate_speech_started: None,
            ramble_alerted: false,
            latest_vision: None,
            vision_notified: false,
        })
    }
    fn stop_ear(&mut self) {
        if self.playback.take().is_some() {
            self.ear_end = Some(Instant::now())
        }
    }
    fn speak(&mut self, action: &str) {
        let Some(c) = &self.cards.current else { return };
        let text = match action {
            "speak_quick" => c
                .answer_quick
                .as_ref()
                .filter(|s| !s.is_empty())
                .or(c.answer_say.as_ref()),
            "speak_yes" => c.answer_yes.as_ref().or(c.answer_say.as_ref()),
            "speak_no" => c.answer_no.as_ref(),
            "speak_ask" => c.answer_ask.as_ref(),
            "speak_next_a" => c.answer_next_a.as_ref(),
            _ => c.answer_say.as_ref(),
        };
        let Some(s) = text.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        let clean = s
            .replace("τ²-bench", "tau squared bench")
            .replace("τ²", "tau squared")
            .replace("τ-i18n", "tau i18n");
        self.stop_ear();
        self.ear_text = clean.clone();
        let cfg = self.engines.cfg.clone();
        self.playback = Some(AbortOnDropHandle::new(tokio::spawn(async move {
            if let Err(e) = native::play_ear(&cfg, &clean).await {
                eprintln!("Ear audio: {e}")
            }
        })));
    }
    fn reveal(&mut self, hud: &HudBridge) -> bool {
        let Some(id) = self.cards.reveal_next_staged_with_id() else {
            return false;
        };
        if self
            .cards
            .current
            .as_ref()
            .is_some_and(|c| c.next_hit == Some(true))
        {
            self.quick_id = Some(id);
        }
        if let Some(card) = &self.cards.current {
            hud.send(card.clone(), true)
        }
        if self.ear {
            self.speak("replay_ear")
        }
        true
    }
    fn action(&mut self, s: &str, hud: &HudBridge, queue: &mut VecDeque<AudioTurn>) -> bool {
        match s {
            "quit" => return true,
            "hover_enter" => self.hovered = true,
            "hover_leave" => self.hovered = false,
            "toggle_pull_mode" => {
                self.pull = !self.pull;
                hud.send(
                    HudUpdate {
                        pull_mode: Some(self.pull),
                        ..Default::default()
                    },
                    true,
                );
                if !self.pull {
                    self.reveal(hud);
                }
            }
            "toggle_ear_audio" => {
                self.ear = !self.ear;
                if !self.ear {
                    self.stop_ear()
                }
                hud.send(
                    HudUpdate {
                        ear_audio_enabled: Some(self.ear),
                        ..Default::default()
                    },
                    true,
                );
            }
            "replay_ear" | "speak_yes" | "speak_no" | "speak_ask" | "speak_quick"
            | "speak_next_a" => self.speak(s),
            "reveal_next" | "trigger_answer" => {
                if !self.reveal(hud)
                    && let Some((q, speaker)) = &self.last
                    && !queue.iter().any(|t| t.manual.is_some())
                {
                    queue.push_front(AudioTurn {
                        id: 0,
                        source: Source::Remote,
                        speaker: speaker.clone(),
                        audio: vec![],
                        start: Instant::now(),
                        manual: Some(q.clone()),
                        live_rx: None,
                    });
                }
            }
            _ => (),
        }
        false
    }
    fn vad(
        &mut self,
        event: VadEvent<'_>,
        speaker: Option<&str>,
        hud: &HudBridge,
        queue: &mut VecDeque<AudioTurn>,
        partial: &mut Option<AudioTurn>,
        live_stt: Option<&LiveSttHandle>,
    ) {
        match event {
            VadEvent::BargeIn(b) => {
                self.locked = b;
                let mut clear_banner = None;
                if b {
                    self.epoch += 1;
                    self.candidate_speech_started = Some(Instant::now());
                    self.ramble_alerted = false;
                    if let Ok(mut a) = self.engines.answer.try_lock() {
                        a.cancel_refinement();
                        a.cancel_speculative()
                    }
                } else {
                    self.candidate_speech_started = None;
                    if self.ramble_alerted {
                        self.ramble_alerted = false;
                        clear_banner = Some(String::new());
                    }
                    if !self.pull && self.cards.staged_count() > 0 {
                        let _ = self.reveal(hud);
                    }
                }
                hud.send(
                    HudUpdate {
                        phase: Some(if b { "locked" } else { "listening" }.into()),
                        barge_in_locked: Some(b),
                        coaching_banner: clear_banner,
                        ..Default::default()
                    },
                    true,
                );
            }
            VadEvent::Segment(seg) => {
                if !seg.is_final && seg.source == Source::Me {
                    return;
                }
                let speaker = speaker.unwrap_or_else(|| {
                    self.speaker_tracker
                        .speaker_for_window(seg.start_s, seg.end_s)
                });
                let live_rx = if seg.is_final && seg.source == Source::Remote {
                    live_stt.map(|stt| stt.end_turn(seg.turn_id, seg.unsent_tail.to_vec()))
                } else {
                    None
                };
                let t = AudioTurn {
                    id: seg.turn_id,
                    source: seg.source,
                    audio: seg.audio.to_vec(),
                    start: seg.emitted_monotonic,
                    speaker: speaker.into(),
                    manual: None,
                    live_rx,
                };
                if seg.is_final {
                    if seg.source == Source::Remote {
                        *partial = None
                    }
                    queue.push_back(t)
                } else {
                    *partial = Some(t)
                }
            }
        }
    }
    fn partial(
        &mut self,
        id: u64,
        q: String,
        speaker: String,
        remote: &mut AdaptiveVADSegmenter,
        hud: &HudBridge,
    ) {
        if q.is_empty() || remote.active_turn() != Some(id) {
            return;
        }
        remote.update_partial_hint(&q);
        self.last = Some((q.clone(), speaker.clone()));
        let ctx = self.engines.index.borrow().clone();
        let hot = retrieve(&ctx, &q, &self.recent_turns);
        let vision = self.fresh_vision_jpeg();
        if !self.locked
            && !self.hovered
            && let Ok(mut a) = self.engines.answer.try_lock()
        {
            a.start_speculative(AnswerInput {
                question: &q,
                hot: &hot,
                turns: &self.recent_turns,
                speaker: &speaker,
                context: &ctx,
                force_card: false,
                vision_jpeg: vision.as_deref().map(Vec::as_slice),
            });
        }
        hud.send(
            HudUpdate {
                phase: Some("listening".into()),
                speaker: Some(speaker),
                caption_en: Some(format!("● Listening: {q}")),
                badges: Some(hot.badges),
                ..Default::default()
            },
            false,
        )
    }
    fn finish(&mut self, c: Completed, hud: &HudBridge, tx: &Sender, live: bool) {
        let t = &c.turn;
        let q = &c.asr.text;
        if q.is_empty() {
            return;
        }
        if t.source == Source::Me {
            if (self.playback.is_some()
                || self
                    .ear_end
                    .is_some_and(|x| x.elapsed().as_secs_f32() < 5.5))
                && looks_like_ear_echo(q, &self.ear_text)
            {
                return;
            }
            self.recent_turns.push(format!("{CANDIDATE} {q}"));
            storage::feed(
                &self.live_feed_path,
                json!({"event":"me","turn_id":t.id,"speaker":"Candidate (ME)","en":q}),
            );
            println!("[ME] {q}");
        } else {
            self.last = Some((q.clone(), t.speaker.clone()));
            if !t.speaker.is_empty()
                && !self
                    .known_speakers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&t.speaker))
            {
                self.known_speakers.push(t.speaker.clone());
            }
            let empty = ParsedAnswer::default();
            let p = c
                .ans
                .as_ref()
                .filter(|a| !a.parsed.no_card)
                .map_or(&empty, |a| &a.parsed);
            self.prev_next = if !p.next_q.is_empty() && !p.next_a.is_empty() {
                Some(PredictedNext {
                    next_q: p.next_q.clone(),
                    next_a: p.next_a.clone(),
                    next_a_ko: p.next_a_ko.clone(),
                })
            } else {
                None
            };
            let r = c.record(p);
            let quick = self.quick_id.take() == Some(t.id);
            if let Some(a) = &c.ans
                && !p.say.is_empty()
            {
                let mut update = card(p, &t.speaker, &c.hot, &a.tier, c.first.unwrap_or(a.ttft_ms));
                let should_stage = (self.locked
                    || (self.pull && self.cards.current.is_some() && !quick))
                    && t.manual.is_none();
                if should_stage {
                    if !self.cards.refine(t.id, update.clone()) {
                        self.cards.stage(t.id, update);
                    }
                    hud.send(
                        HudUpdate {
                            phase: Some("listening".into()),
                            staged_count: Some(self.cards.staged_count() as u64),
                            ..Default::default()
                        },
                        true,
                    );
                    if !self.locked && c.epoch == self.epoch {
                        let tx = tx.clone();
                        let id = t.id;
                        let speaker = t.speaker.clone();
                        let begin = t.start;
                        tokio::spawn(async move {
                            if let Ok(a) = c.refined.await {
                                let update =
                                    card(&a.parsed, &speaker, &c.hot, &a.tier, elapsed_ms(begin));
                                let _ = tx.send(Event::Refined(id, c.epoch, Box::new(update)));
                            }
                        });
                    }
                } else {
                    if quick
                        && let Some(cur) = &self.cards.current
                        && let Some(pinned_q) = &cur.answer_quick
                        && !pinned_q.is_empty()
                    {
                        // Keep Rust cards.current QUICK identical to Swift's immutable visible QUICK
                        update.answer_quick = Some(pinned_q.clone());
                        update.answer_quick_ko = cur.answer_quick_ko.clone();
                    }
                    if !self.pull && self.cards.staged_count() > 0 {
                        self.cards.staged.clear();
                        update.staged_count = Some(0);
                    }
                    update.commit_card = Some(!quick);
                    update.replace_card = Some(quick);
                    hud.send(update.clone(), true);
                    self.cards.current = Some(update);
                    if self.ear && !self.locked {
                        self.speak("replay_ear")
                    }
                }
            } else {
                hud.send(
                    HudUpdate {
                        phase: Some("listening".into()),
                        ..Default::default()
                    },
                    true,
                )
            }
            println!(
                "\n── Turn #{} [{} · {}] ──\n  EN     {q}\n  KO     {}\n  CTX    {}",
                t.id,
                p.stage,
                t.speaker,
                r.korean_caption,
                r.matched_badges.join(", ")
            );
            display(p);
            if t.manual.is_some() {
                return;
            }
            let eot_fmt = r
                .eot_to_first_answer_ms
                .map(|ms| format!("{ms:.1}ms"))
                .unwrap_or_else(|| "-".to_owned());
            println!(
                "  ASR {:.1}ms | KO {:.1}ms | EOT → first answer {eot_fmt} | {}",
                r.asr_decode_ms,
                r.translate_ttft_ms.unwrap_or_default(),
                r.answer_backend
            );
            self.recent_turns.push(format!("{}: {q}", t.speaker));
            let stage_label = if p.stage.is_empty() { "LIVE" } else { &p.stage };
            if !p.say.is_empty()
                && let Err(e) = self.engines.index.borrow().harness.accumulate_memory(
                    &t.speaker,
                    stage_label,
                    q,
                    &p.say,
                    &c.project,
                    &p.next_q,
                )
            {
                eprintln!("Memory append failed: {e}")
            }
            storage::emit(&self.live_feed_path, &r, &p.quick, &p.quick_ko);
            self.records.push(r);
        }
        if live && let Err(e) = self.session_memory.save(&t.speaker, &self.recent_turns) {
            eprintln!("Checkpoint failed: {e}")
        }
    }
    pub async fn replay_wav(&mut self, opts: ReplayOptions, speaker: Option<&str>) -> Result<()> {
        self.session(Some(opts), speaker).await
    }
    pub async fn run_live(&mut self, speaker: Option<&str>) -> Result<()> {
        self.session(None, speaker).await
    }
    async fn session(
        &mut self,
        replay: Option<ReplayOptions>,
        speaker: Option<&str>,
    ) -> Result<()> {
        let live = replay.is_none();
        let cfg = self.engines.cfg.clone();
        let has_llm = cfg.google_auth.is_valid() || cfg.anthropic_auth.is_valid();
        ensure!(
            has_llm,
            "No live Google or Anthropic credentials configured for translation/answers"
        );
        if cfg.asr_backend == "openai-live" {
            ensure!(
                cfg.openai_auth.is_valid(),
                "No live OpenAI credentials configured for --asr openai-live (set OPENAI_API_KEY)"
            );
            if !cfg.google_auth.is_valid() && live && cfg.audio_source != "system" {
                eprintln!(
                    "Warning: --asr openai-live without Google credentials disables local mic transcription and unary fallback."
                );
            }
        } else {
            ensure!(
                cfg.google_auth.is_valid(),
                "No live Google credentials configured for Gemini Audio ASR"
            );
        }
        if live
            && let Some(name) = speaker
            && self.recent_turns.is_empty()
        {
            self.recent_turns = self.session_memory.load_if_recent(name)
        }
        let mut hud = HudBridge::start(&cfg).await?;
        let label = speaker.unwrap_or("Zoom Speaker");
        storage::feed(
            &self.live_feed_path,
            json!({"event":"session_start","speaker":label,"app":cfg.zoom_app_bundle,"translate_model":cfg.translate_model}),
        );
        hud.send(
            HudUpdate {
                phase: Some("listening".into()),
                speaker: Some(label.into()),
                audio_label: Some(if live { "CONNECTING" } else { "REPLAY" }.into()),
                audio_active: Some(!live),
                ear_audio_enabled: Some(self.ear),
                pull_mode: Some(self.pull),
                staged_count: Some(0),
                vision_active: Some(cfg.vision_enabled),
                ear_translate_active: Some(cfg.ear_translate_enabled),
                model_label: Some(format!(
                    "{} · {} · {}",
                    cfg.asr_backend, cfg.translate_model, cfg.answer_model
                )),
                ..Default::default()
            },
            true,
        );
        let result = self.drive(replay, speaker, &mut hud).await;
        self.stop_ear();
        self.latest_vision = None;
        self.vision_notified = false;
        let mut engine = self.engines.answer.lock().await;
        engine.cancel_refinement();
        engine.cancel_speculative();
        drop(engine);
        storage::feed(
            &self.live_feed_path,
            json!({"event":"session_end","turns":self.records.len()}),
        );
        let close = hud.close().await;
        if let Some(root) = &cfg.save_dir
            && !self.recent_turns.is_empty()
        {
            let path = save_report(root, label, self.pull, &self.recent_turns, &self.records)?;
            println!("[SESSION_REPORT_PATH] {}", path.display());
        }
        result.and(close)
    }
    fn fresh_vision_jpeg(&self) -> Option<Arc<Vec<u8>>> {
        self.latest_vision
            .as_ref()
            .filter(|(ts, _)| ts.elapsed() <= Duration::from_secs(60))
            .map(|(_, bytes)| bytes.clone())
    }
    async fn drive(
        &mut self,
        replay: Option<ReplayOptions>,
        speaker: Option<&str>,
        hud: &mut HudBridge,
    ) -> Result<()> {
        let cfg = self.engines.cfg.clone();
        let live = replay.is_none();
        let replay_fast = replay.as_ref().is_some_and(|o| o.fast);
        let linger = replay.as_ref().map_or(Duration::ZERO, |o| o.linger);
        let mut live_stt = if live || !replay_fast || cfg.live_ws_url.is_some() {
            LiveSttProvider::from_config(&cfg)
                .map(|p| LiveSttHandle::spawn(p, DEFAULT_WS_IDLE_CLOSE))
        } else {
            None
        };
        let live_translate = if live || cfg.live_translate_ws_url.is_some() {
            let hints = self.engines.index.borrow().harness.vocabulary_hints();
            LiveTranslateConfig::from_config(&cfg, hints)
                .map(|c| LiveTranslateHandle::spawn(c, live, None))
        } else {
            None
        };
        let (frames, mut rx) = mpsc::channel(32);
        let mut audio = Some(AbortOnDropHandle::new(tokio::spawn(async move {
            if let Some(opts) = replay {
                native::replay(opts, frames).await
            } else {
                native::supervise(&cfg, frames).await
            }
        })));
        let (tx, mut events) = mpsc::unbounded_channel();
        let mut remote = AdaptiveVADSegmenter::new(Source::Remote, VadConfig::default());
        let mut mic = AdaptiveVADSegmenter::new(Source::Me, VadConfig::mic());
        let mut queue: VecDeque<AudioTurn> = VecDeque::new();
        let mut partial: Option<AudioTurn> = None;
        let mut decoding = None;
        let mut working = None;
        let mut label = String::from("SYSTEM TAP");
        let mut finished = None;
        let mut flushed = false;
        let mut quitting = false;
        let mut deadline = None;
        let mut tick = tokio::time::interval(Duration::from_millis(80));
        let mut actions = self.engines.cfg.show_hud;
        #[cfg(unix)]
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        loop {
            if working.is_none()
                && let Some(turn) = queue.pop_front()
            {
                let engines = self.engines.clone();
                let tx = tx.clone();
                let tctx = TurnContext {
                    turns: self.recent_turns.clone(),
                    known_speakers: self.known_speakers.clone(),
                    prev_next: self.prev_next.clone(),
                    vision_jpeg: self.fresh_vision_jpeg(),
                };
                let epoch = self.epoch;
                working = Some(AbortOnDropHandle::new(tokio::spawn(async move {
                    let ev = match engines.process(turn, tctx, &tx, epoch).await {
                        Ok(c) => Event::Complete(Box::new(c)),
                        Err(e) => Event::Failed(e),
                    };
                    let _ = tx.send(ev);
                })));
            }
            if live_stt.is_none()
                && decoding.is_none()
                && let Some(t) = partial.take()
            {
                let asr = self.engines.asr();
                let tx = tx.clone();
                decoding = Some(AbortOnDropHandle::new(tokio::spawn(async move {
                    let text = match asr.transcribe(&t.audio, "").await {
                        Ok(r) => r.text,
                        Err(e) => {
                            eprintln!("Partial ASR failed: {e}");
                            String::new()
                        }
                    };
                    let _ = tx.send(Event::Partial(t.id, text, t.speaker));
                })));
            }
            if audio.is_none()
                && working.is_none()
                && queue.is_empty()
                && (quitting
                    || !actions
                    || *deadline.get_or_insert_with(|| Instant::now() + linger) <= Instant::now())
            {
                break;
            }
            #[cfg(unix)]
            let term_sig = async { sigterm.recv().await };
            #[cfg(not(unix))]
            let term_sig = std::future::pending::<Option<()>>();
            let live_interim = async {
                match live_stt.as_mut() {
                    Some(h) => h.interim_rx.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    if quitting { break }
                    quitting = true;
                }
                _ = term_sig => {
                    if quitting { break }
                    quitting = true;
                }
                Some(upd) = live_interim => {
                    self.partial(upd.turn_id, upd.text, upd.speaker, &mut remote, hud);
                }
                action = hud.actions.recv(), if actions => {
                    if let Some(action) = action {
                        quitting |= self.action(&action, hud, &mut queue);
                    } else {
                        actions = false;
                        quitting = true;
                    }
                }
                item = rx.recv(), if audio.is_some() && queue.len() < 32 => {
                    match item {
                        Some(Frame::Samples(local, samples)) => {
                            if local {
                                mic.push_float32(&samples, |e| {
                                    if let VadEvent::BargeIn(b) = e
                                        && let Some(tr) = &live_translate
                                    {
                                        tr.set_muted(b);
                                    }
                                    self.vad(e, speaker, hud, &mut queue, &mut partial, None);
                                });
                            } else {
                                remote.push_float32(&samples, |e| {
                                    self.vad(
                                        e,
                                        speaker,
                                        hud,
                                        &mut queue,
                                        &mut partial,
                                        live_stt.as_ref(),
                                    );
                                });
                                if let Some((turn_id, delta)) = remote.take_live_audio_delta()
                                    && let Some(stt) = &live_stt
                                {
                                    let sp = speaker.unwrap_or("Interviewer");
                                    stt.push_audio(turn_id, sp, &delta);
                                }
                                if let Some(discarded) = remote.take_discarded_turn()
                                    && let Some(stt) = &live_stt
                                {
                                    stt.discard_turn(discarded);
                                }
                                if let Some(tr) = &live_translate {
                                    tr.push_audio(&samples);
                                }
                            }
                        }
                        Some(Frame::VisionJpeg(jpeg)) => {
                            self.latest_vision = Some((Instant::now(), Arc::new(jpeg)));
                            if !self.vision_notified {
                                self.vision_notified = true;
                                hud.send(
                                    HudUpdate {
                                        vision_active: Some(true),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            }
                        }
                        Some(Frame::Status(tag, msg)) => {
                            if tag == 5 && (msg == "reconnect" || msg.starts_with("mic_rebound")) {
                                mic.reset();
                                self.locked = false;
                                self.candidate_speech_started = None;
                                self.ramble_alerted = false;
                                if msg == "reconnect" {
                                    self.latest_vision = None;
                                    self.vision_notified = false;
                                }
                                if let Some(tr) = &live_translate {
                                    tr.set_muted(false);
                                }
                                hud.send(
                                    HudUpdate {
                                        barge_in_locked: Some(false),
                                        coaching_banner: Some(String::new()),
                                        vision_active: (msg == "reconnect").then_some(false),
                                        ..Default::default()
                                    },
                                    true,
                                );
                            }
                            audio_status(hud, &mut label, tag, &msg);
                        }
                        None => {
                            if let Some(task) = audio.take() {
                                finished = Some(task.await?);
                            }
                        }
                    }
                }
                Some(ev) = events.recv() => match ev {
                    Event::Partial(id, q, s) => {
                        decoding = None;
                        self.partial(id, q, s, &mut remote, hud);
                    }
                    Event::Caption(update) => hud.send(*update, true),
                    Event::Quick(id, update) => {
                        if !self.locked && (!self.pull || self.cards.current.is_none()) {
                            self.quick_id = Some(id);
                            hud.send(*update.clone(), true);
                            self.cards.current = Some(*update);
                        } else if update.next_hit == Some(true) {
                            // In PIN mode, stage NEXT-HIT immediately so ⌃⌥N reveals it without waiting for LLM.
                            self.cards.stage(id, *update);
                            hud.send(
                                HudUpdate {
                                    staged_count: Some(self.cards.staged_count() as u64),
                                    ..Default::default()
                                },
                                true,
                            );
                        }
                    }
                    Event::Refined(id, epoch, update) => {
                        if epoch == self.epoch && !self.locked {
                            self.cards.refine(id, *update);
                        }
                    }
                    Event::Complete(c) => {
                        working = None;
                        self.finish(*c, hud, &tx, live);
                    }
                    Event::Failed(e) => {
                        working = None;
                        self.quick_id = None;
                        self.prev_next = None;
                        if !live { return Err(e) }
                        eprintln!("Turn failed: {e}");
                    }
                },
                _ = tick.tick() => {
                    if self.playback.as_ref().is_some_and(|p| p.is_finished()) {
                        self.stop_ear();
                    }
                    if let Some(started) = self.candidate_speech_started
                        && !self.ramble_alerted
                        && started.elapsed() >= Duration::from_secs(35)
                    {
                        self.ramble_alerted = true;
                        hud.send(
                            HudUpdate {
                                coaching_banner: Some(
                                    "⏱ 35s+ · WRAP UP: STATE METRIC & HARD PERIOD (.)".into(),
                                ),
                                ..Default::default()
                            },
                            true,
                        );
                    }
                    if self.engines.index.has_changed().unwrap_or(false)
                        && let Ok(mut engine) = self.engines.answer.try_lock()
                    {
                        self.engines.index.borrow_and_update();
                        engine.cancel_speculative();
                    }
                }
            }
            if quitting {
                audio.take();
                self.stop_ear()
            }
            if audio.is_none() && !flushed {
                flushed = true;
                decoding = None;
                partial = None;
                remote.flush(|e| {
                    self.vad(e, speaker, hud, &mut queue, &mut partial, live_stt.as_ref());
                });
                mic.flush(|e| self.vad(e, speaker, hud, &mut queue, &mut partial, None));
            }
        }
        finished.unwrap_or(Ok(()))
    }
    pub async fn practice(&mut self, prompts: &[(String, String)], linger: Duration) -> Result<()> {
        self.pull = false;
        let mut hud = HudBridge::start(&self.engines.cfg).await?;
        hud.send(
            HudUpdate {
                phase: Some("listening".into()),
                speaker: prompts.first().map(|p| p.0.clone()),
                audio_label: Some("PRACTICE".into()),
                audio_active: Some(true),
                pull_mode: Some(false),
                model_label: Some(format!("PRACTICE · {}", self.engines.cfg.answer_model)),
                ..Default::default()
            },
            true,
        );
        let mut queue = VecDeque::new();
        let mut actions = self.engines.cfg.show_hud;
        'rounds: for (i, (speaker, q)) in prompts.iter().enumerate() {
            let ctx = self.engines.index.borrow().clone();
            let hot = retrieve(&ctx, q, &self.recent_turns);
            let engine = self.engines.answer.clone();
            let turns = self.recent_turns.clone();
            let input = AnswerInput {
                question: q,
                hot: &hot,
                turns: &turns,
                speaker,
                context: &ctx,
                force_card: true,
                vision_jpeg: None,
            };
            let mut engine = engine.lock().await;
            let answer = engine.commit_answer(input, |_, _| {}, None);
            tokio::pin!(answer);
            let res = loop {
                tokio::select! {
                    r = &mut answer => break r?,
                    a = hud.actions.recv(), if actions => {
                        if let Some(a) = a {
                            if self.action(&a, &hud, &mut queue) {
                                actions = false;
                                break 'rounds;
                            }
                        } else {
                            actions = false;
                        }
                    }
                }
            };
            let p = res.parsed;
            println!(
                "\n── Practice #{} [{} · {speaker}] ──\n  Q      {q}",
                i + 1,
                p.stage
            );
            display(&p);
            let mut update = card(&p, speaker, &hot, &res.tier, res.total_ms);
            update.append_transcript = Some(transcript(speaker, q, &format!("[{}] {q}", p.stage)));
            hud.send(update.clone(), true);
            self.cards.current = Some(update);
            self.recent_turns.push(format!("{speaker}: {q}"));
            let line = if p.yes.is_empty() { p.say } else { p.yes };
            if !line.is_empty() {
                self.recent_turns.push(format!("{CANDIDATE} {line}"))
            }
        }
        let deadline = tokio::time::Instant::now() + linger;
        if actions {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    a = hud.actions.recv() => {
                        if a.is_none_or(|a| self.action(&a, &hud, &mut queue)) { break }
                    }
                }
            }
        }
        self.stop_ear();
        hud.close().await
    }
}

fn audio_status(hud: &HudBridge, label: &mut String, tag: u8, msg: &str) {
    if matches!(tag, 4 | 5) {
        eprintln!("[Audio] {msg}");
    }
    let active = match tag {
        5 if msg == "reconnect" || msg.starts_with("tap|") || msg.starts_with("sck|") => {
            *label = if msg == "reconnect" {
                "RECONNECT"
            } else if msg.contains("us.zoom.xos") {
                "ZOOM TAP"
            } else {
                "SYS TAP"
            }
            .into();
            false
        }
        6 => {
            let Some(state) = msg.split('|').nth(2) else {
                return;
            };
            state == "1"
        }
        _ => return,
    };
    hud.send(
        HudUpdate {
            audio_label: Some(label.clone()),
            audio_active: Some(active),
            ..Default::default()
        },
        tag == 5,
    );
}

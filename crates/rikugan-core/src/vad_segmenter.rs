use std::{collections::VecDeque, time::Instant};
pub const SAMPLE_RATE: usize = 16000;
pub const FRAME_SAMPLES: usize = 320;
pub const FRAME_MS: usize = 20;
type Frame = [f32; FRAME_SAMPLES];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Remote,
    Me,
}

pub struct UtteranceSegment<'a> {
    pub source: Source,
    pub turn_id: u64,
    pub start_s: f64,
    pub end_s: f64,
    pub audio: &'a [f32],
    pub unsent_tail: &'a [f32],
    pub is_final: bool,
    pub reason: &'static str,
    pub emitted_monotonic: Instant,
}
pub enum VadEvent<'a> {
    Segment(UtteranceSegment<'a>),
    BargeIn(bool),
}

pub fn is_complete_english_turn(s: &str) -> bool {
    let s = s.trim();
    s.ends_with('?') && s.chars().nth(11).is_some() && s.split_whitespace().nth(3).is_some()
}
pub fn rms(frame: &[f32]) -> f32 {
    let mut sums = [0.0; 8];
    for chunk in frame.chunks(8) {
        for (acc, x) in sums.iter_mut().zip(chunk) {
            *acc += x * x
        }
    }
    let value = (sums.iter().sum::<f32>() / frame.len().max(1) as f32 + 1e-12).sqrt();
    if value.is_finite() { value } else { 0. }
}
pub fn dbfs(frame: &[f32]) -> f32 {
    20. * rms(frame).log10()
}

#[derive(Clone, Copy)]
pub struct VadConfig {
    pub min_threshold_db: f32,
    pub fast_eot_ms: usize,
    pub normal_eot_ms: usize,
    pub soft_split_ms: usize,
    pub partial_first_ms: usize,
    pub partial_step_ms: usize,
}
impl Default for VadConfig {
    fn default() -> Self {
        Self {
            min_threshold_db: -44.,
            fast_eot_ms: 680,
            normal_eot_ms: 1150,
            soft_split_ms: 28000,
            partial_first_ms: 560,
            partial_step_ms: 600,
        }
    }
}
impl VadConfig {
    pub fn mic() -> Self {
        Self {
            min_threshold_db: -32.,
            fast_eot_ms: 520,
            normal_eot_ms: 760,
            ..Self::default()
        }
    }
}

/// All frame buffers are reserved at construction. Consumers borrow the utterance
/// during emission and copy only when handing it off to another task.
pub struct AdaptiveVADSegmenter {
    source: Source,
    min: f32,
    floor: f32,
    fast: usize,
    normal: usize,
    split: usize,
    first: usize,
    step: usize,
    pending: Frame,
    filled: usize,
    preroll: VecDeque<Frame>,
    audio: Vec<f32>,
    total: u64,
    turn: u64,
    voiced: usize,
    quiet: usize,
    active: bool,
    complete: bool,
    live_sent_samples: usize,
    last_discarded_turn: Option<u64>,
}
impl AdaptiveVADSegmenter {
    pub fn new(source: Source, c: VadConfig) -> Self {
        let min = 10_f32.powf(c.min_threshold_db / 20.);
        let fast = (c.fast_eot_ms / FRAME_MS).max(6);
        let split = (c.soft_split_ms / FRAME_MS).max(100);
        Self {
            source,
            min,
            floor: min * 0.5,
            fast,
            normal: (c.normal_eot_ms / FRAME_MS).max(fast),
            split,
            first: (c.partial_first_ms / FRAME_MS).max(10),
            step: (c.partial_step_ms / FRAME_MS).max(10),
            pending: [0.; FRAME_SAMPLES],
            filled: 0,
            preroll: VecDeque::with_capacity(10),
            audio: Vec::with_capacity(split * FRAME_SAMPLES),
            total: 0,
            turn: 0,
            voiced: 0,
            quiet: 0,
            active: false,
            complete: false,
            live_sent_samples: 0,
            last_discarded_turn: None,
        }
    }
    pub fn update_partial_hint(&mut self, text: &str) {
        self.complete = is_complete_english_turn(text)
    }
    pub fn active_turn(&self) -> Option<u64> {
        (!self.audio.is_empty()).then_some(self.turn)
    }
    /// Drains newly buffered audio samples for the currently active turn (including
    /// the 10-frame preroll on onset) so live WebSocket STT sees the exact same sample
    /// sequence as the VAD buffer.
    pub fn take_live_audio_delta(&mut self) -> Option<(u64, Vec<f32>)> {
        if self.audio.is_empty() || self.live_sent_samples >= self.audio.len() {
            return None;
        }
        let delta = self.audio[self.live_sent_samples..].to_vec();
        self.live_sent_samples = self.audio.len();
        Some((self.turn, delta))
    }
    pub fn take_discarded_turn(&mut self) -> Option<u64> {
        self.last_discarded_turn.take()
    }
    pub fn reset(&mut self) {
        self.filled = 0;
        self.preroll.clear();
        self.audio.clear();
        self.voiced = 0;
        self.quiet = 0;
        self.active = false;
        self.complete = false;
        self.live_sent_samples = 0;
        self.last_discarded_turn = None;
    }
    pub fn push_float32(&mut self, mut samples: &[f32], mut emit: impl FnMut(VadEvent<'_>)) {
        while !samples.is_empty() {
            let n = (FRAME_SAMPLES - self.filled).min(samples.len());
            if n == FRAME_SAMPLES {
                self.process(samples.first_chunk().expect("full frame"), &mut emit);
            } else {
                self.pending[self.filled..self.filled + n].copy_from_slice(&samples[..n]);
                self.filled += n;
                if self.filled == FRAME_SAMPLES {
                    let frame = self.pending;
                    self.filled = 0;
                    self.process(&frame, &mut emit);
                }
            }
            samples = &samples[n..];
        }
    }
    fn process(&mut self, frame: &Frame, emit: &mut impl FnMut(VadEvent<'_>)) {
        let level = rms(frame);
        let speech = level >= self.min.max(self.floor * 2.6);
        self.total += 1;
        if !speech {
            self.floor = self.floor * 0.96 + level * 0.04;
        }
        if self.audio.is_empty() {
            if self.preroll.len() == 10 {
                self.preroll.pop_front();
            }
            self.preroll.push_back(*frame);
            if !speech {
                if self.active {
                    self.quiet += 1;
                    if self.quiet >= self.normal {
                        self.unlock(emit)
                    }
                }
                return;
            }
            self.turn += 1;
            self.complete = false;
            self.quiet = 0;
            self.live_sent_samples = 0;
            for f in self.preroll.drain(..) {
                self.audio.extend_from_slice(&f)
            }
        } else {
            self.audio.extend_from_slice(frame)
        }
        if speech {
            self.voiced += 1;
            self.quiet = 0
        } else {
            self.quiet += 1
        }
        if self.source == Source::Me && !self.active && self.voiced >= 6 {
            self.active = true;
            emit(VadEvent::BargeIn(true))
        }
        if speech
            && self.voiced >= self.first
            && (self.voiced - self.first).is_multiple_of(self.step)
        {
            self.emit("partial", emit)
        }
        let len = self.audio.len() / FRAME_SAMPLES;
        if self.quiet
            >= if self.complete {
                self.fast
            } else {
                self.normal
            }
        {
            self.finish(if self.complete { "fast_eot" } else { "pause" }, emit);
        } else if len >= self.split || (len >= self.split * 78 / 100 && self.quiet >= 7) {
            self.finish("soft_split", emit)
        }
    }
    fn emit(&self, reason: &'static str, emit: &mut impl FnMut(VadEvent<'_>)) {
        let is_final = reason != "partial";
        let trim = if is_final {
            self.quiet.saturating_sub(4) * FRAME_SAMPLES
        } else {
            0
        };
        let start_s = (self.total - self.audio.len() as u64 / FRAME_SAMPLES as u64) as f64 * 0.02;
        let audio = &self.audio[..self.audio.len() - trim];
        let tail_start = self.live_sent_samples.min(audio.len());
        let unsent_tail = &audio[tail_start..];
        emit(VadEvent::Segment(UtteranceSegment {
            source: self.source,
            turn_id: self.turn,
            start_s,
            end_s: start_s + audio.len() as f64 / SAMPLE_RATE as f64,
            audio,
            unsent_tail,
            is_final,
            reason,
            emitted_monotonic: Instant::now(),
        }))
    }
    fn unlock(&mut self, emit: &mut impl FnMut(VadEvent<'_>)) {
        if self.active {
            self.active = false;
            emit(VadEvent::BargeIn(false))
        }
    }
    fn finish(&mut self, reason: &'static str, emit: &mut impl FnMut(VadEvent<'_>)) {
        if self.voiced >= 8 {
            self.emit(reason, emit)
        } else if !self.audio.is_empty() {
            self.last_discarded_turn = Some(self.turn);
        }
        if reason != "soft_split" {
            self.unlock(emit)
        }
        self.voiced = 0;
        self.quiet = 0;
        self.audio.clear();
        self.complete = false;
        self.live_sent_samples = 0;
    }
    pub fn flush(&mut self, mut emit: impl FnMut(VadEvent<'_>)) {
        self.finish("eof", &mut emit);
        self.filled = 0;
        self.preroll.clear()
    }
}

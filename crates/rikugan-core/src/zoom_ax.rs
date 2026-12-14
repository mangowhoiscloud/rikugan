use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

pub fn parse_tile_description(s: &str) -> (Option<&str>, bool) {
    let Some(m)=re!(r"^(.*?), (?:Computer audio (?:muted|unmuted)|No audio connected)(?:, Video (?:on|off))?(, active speaker)?").captures(s.trim()) else{return (None,false)};
    (m.get(1).map(|v| v.as_str().trim()), m.get(2).is_some())
}
pub struct ZoomSpeakerTracker {
    relay_url: String,
    default_speaker: String,
    samples: VecDeque<(f64, String)>,
}
impl ZoomSpeakerTracker {
    pub fn new(relay_url: &str, default_speaker: &str) -> Self {
        Self {
            relay_url: relay_url.trim_end_matches('/').into(),
            default_speaker: default_speaker.into(),
            samples: VecDeque::with_capacity(120),
        }
    }
    pub fn record(&mut self, name: &str, ts: f64) {
        if name.trim().is_empty() {
            return;
        }
        if self.samples.len() == 120 {
            self.samples.pop_front();
        }
        self.samples.push_back((ts, name.trim().into()))
    }
    pub fn speaker_for_window(&self, start: f64, end: f64) -> &str {
        let mut counts = HashMap::new();
        for (i, (ts, name)) in self.samples.iter().enumerate() {
            if (start - 0.9..=end - 0.9 + 0.4).contains(ts) {
                counts.entry(name).or_insert((0, std::cmp::Reverse(i))).0 += 1;
            }
        }
        counts
            .into_iter()
            .max_by_key(|(_, rank)| *rank)
            .map(|(name, _)| name.as_str())
            .unwrap_or_else(|| {
                self.samples
                    .back()
                    .map_or(&self.default_speaker, |(_, s)| s)
            })
    }
    pub async fn relay_healthy(&self, client: &reqwest::Client) -> bool {
        client
            .get(format!("{}/health", self.relay_url))
            .timeout(Duration::from_millis(1500))
            .send()
            .await
            .is_ok_and(|r| r.status() == 200)
    }
}

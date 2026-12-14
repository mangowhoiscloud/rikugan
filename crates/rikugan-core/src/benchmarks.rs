use crate::{
    asr_engine::pcm_float32_to_wav_bytes,
    context_harvester::ContextHarvester,
    protocol::parse_speak_first,
    vad_segmenter::{AdaptiveVADSegmenter, FRAME_SAMPLES, Source, VadConfig},
};
use anyhow::{Result, ensure};
use std::{hint::black_box, path::Path, time::Instant};

fn measure<T>(name: &str, n: usize, mut op: impl FnMut() -> T) -> f64 {
    for _ in 0..32 {
        black_box(op());
    }
    let start = Instant::now();
    for _ in 0..n {
        black_box(op());
    }
    let us = start.elapsed().as_secs_f64() * 1e6 / n as f64;
    println!("{name:<34} {us:>10.3} µs/op   n={n}");
    us
}
pub fn bench_local(fixture: &Path) -> Result<bool> {
    ensure!(
        fixture.is_file(),
        "Missing benchmark fixture {}",
        fixture.display()
    );
    bench_local_text(&std::fs::read_to_string(fixture)?)
}

pub fn bench_local_text(fixture_markdown: &str) -> Result<bool> {
    let temp = tempfile::tempdir()?;
    let copy = temp.path().join("sample_resume.md");
    std::fs::write(&copy, fixture_markdown)?;
    let index = ContextHarvester::from_paths(&[copy]);
    let query = "How did you handle consumer backpressure and p99 latency?";
    ensure!(
        !index.harvest(query, &[], 3, "").chunks.is_empty(),
        "No benchmark matches"
    );
    let mut vad = AdaptiveVADSegmenter::new(Source::Remote, VadConfig::default());
    let samples: Vec<f32> = (0..16000).map(|i| (i as f32 * 0.17).sin() * 0.2).collect();
    let frame = &samples[..FRAME_SAMPLES];
    let v = measure("VAD (320 f32 samples)", 100000, || {
        vad.push_float32(black_box(frame), |event| {
            black_box(event);
        })
    });
    let w = measure("WAV (1s f32 to PCM16 RIFF)", 1000, || {
        pcm_float32_to_wav_bytes(black_box(&samples)).expect("one second")
    });
    let b = measure("BM25 (sample_resume.md, top 3)", 10000, || {
        index.harvest(black_box(query), &[], 3, "")
    });
    let partial = r#"{"recommended":"no","yes":"We cut latency.","yes_ko":"지연을 줄였어요.","no":"The trade-off was higher memory","points":["Bounded queues","Load test"#;
    let p = measure("Streaming JSON (partial card)", 10000, || {
        parse_speak_first(black_box(partial))
    });
    Ok(v < 20000. && w < 20000. && b < 1000. && p < 1000.)
}

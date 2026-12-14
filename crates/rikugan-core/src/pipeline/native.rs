use super::ReplayOptions;
use crate::{config::RikuganConfig, protocol::HudUpdate, vad_segmenter::SAMPLE_RATE};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
    time::{Instant, sleep, sleep_until},
};
use tokio_util::task::AbortOnDropHandle;

pub fn native_binary(name: &str) -> PathBuf {
    resolve_native_binary_from(
        name,
        std::env::var_os("RIKUGAN_NATIVE_DIR").map(PathBuf::from),
        std::env::current_exe().ok(),
    )
}

fn resolve_native_binary_from(
    name: &str,
    env_dir: Option<PathBuf>,
    current_exe: Option<PathBuf>,
) -> PathBuf {
    let pick = |dir: &Path| {
        let app = dir.join(format!("{name}.app/Contents/MacOS/{name}"));
        if app.is_file() {
            Some(app)
        } else {
            let direct = dir.join(name);
            direct.is_file().then_some(direct)
        }
    };
    if let Some(dir) = env_dir {
        return pick(&dir).unwrap_or_else(|| dir.join(name));
    }
    if let Some(exe) = &current_exe {
        if let Some(sibling_dir) = exe.parent()
            && let Some(found) = pick(sibling_dir)
        {
            return found;
        }
        if let Some(repo_native) = exe.ancestors().nth(3).map(|d| d.join("native/.build"))
            && let Some(found) = pick(&repo_native)
        {
            return found;
        }
    }
    let cwd = Path::new("native/.build");
    pick(cwd).unwrap_or_else(|| cwd.join(name))
}

pub struct HudBridge {
    tx: Option<mpsc::UnboundedSender<(HudUpdate, bool)>>,
    worker: Option<AbortOnDropHandle<Result<()>>>,
    pub(crate) actions: mpsc::Receiver<String>,
}
impl HudBridge {
    pub async fn start(cfg: &RikuganConfig) -> Result<Self> {
        Self::start_helper(cfg, &native_binary("RikuganHUD")).await
    }
    async fn start_helper(cfg: &RikuganConfig, bin: &Path) -> Result<Self> {
        let (action_tx, actions) = mpsc::channel(32);
        if !cfg.show_hud {
            return Ok(Self {
                tx: None,
                worker: None,
                actions,
            });
        }
        let mut cmd = Command::new(bin);
        if cfg.allow_capture {
            cmd.arg("--allow-capture");
        }
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Cannot start RikuganHUD. Build native helpers first")?;
        let mut input = child.stdin.take().context("HUD stdin")?;
        let mut lines = BufReader::new(child.stdout.take().context("HUD stdout")?).lines();
        let ready = tokio::time::timeout(Duration::from_secs(8), lines.next_line())
            .await??
            .context("HUD closed before ready")?;
        ensure!(
            serde_json::from_str::<serde_json::Value>(&ready)?["event"] == "ready",
            "HUD not ready"
        );
        let (tx, mut rx) = mpsc::unbounded_channel::<(HudUpdate, bool)>();
        let worker = AbortOnDropHandle::new(tokio::spawn(async move {
            let mut due = Instant::now();
            let mut pending = serde_json::Map::new();
            let mut last = Vec::new();
            loop {
                tokio::select! {
                    line = lines.next_line() => {
                        let Some(line) = line? else {
                            let _ = action_tx.send("quit".into()).await;
                            break;
                        };
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                            && let Some(action) = v["action"].as_str()
                        {
                            if matches!(action, "hover_enter" | "hover_leave") {
                                let _ = action_tx.try_send(action.into());
                            } else if action_tx.try_send(action.into()).is_err()
                                && action_tx.send(action.into()).await.is_err()
                            {
                                break;
                            }
                        }
                    }
                    item = rx.recv() => {
                        let Some((update, force)) = item else { break };
                        if let serde_json::Value::Object(fields) = serde_json::to_value(update)? {
                            pending.extend(fields);
                        }
                        if force { due = Instant::now(); }
                    }
                    () = sleep_until(due), if !pending.is_empty() => {}
                }
                if !pending.is_empty() && Instant::now() >= due {
                    let event = pending.contains_key("appendTranscript")
                        || pending.contains_key("commitCard");
                    let mut bytes = serde_json::to_vec(&pending)?;
                    pending.clear();
                    bytes.push(b'\n');
                    if event || bytes != last {
                        input.write_all(&bytes).await?;
                        last = bytes;
                        due = Instant::now() + Duration::from_millis(80)
                    }
                }
            }
            drop(input);
            if tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .is_err()
            {
                child.kill().await?
            }
            Ok(())
        }));
        Ok(Self {
            tx: Some(tx),
            worker: Some(worker),
            actions,
        })
    }
    pub fn send(&self, update: HudUpdate, force: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send((update, force));
        }
    }
    pub async fn close(mut self) -> Result<()> {
        self.tx.take();
        if let Some(worker) = self.worker {
            tokio::time::timeout(Duration::from_secs(2), worker).await???
        }
        Ok(())
    }
}

pub(crate) enum Frame {
    Samples(bool, Vec<f32>),
    Status(u8, String),
    VisionJpeg(Vec<u8>),
}
pub(crate) async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> Result<Frame> {
    let tag = reader.read_u8().await?;
    let size = reader.read_u32_le().await? as usize;
    let max_size = if tag == 7 { 512_000 } else { 4_000_000 };
    ensure!(size <= max_size, "Invalid audio frame length {size}");
    let mut buf = vec![0; size];
    reader.read_exact(&mut buf).await?;
    if tag <= 1 {
        let (samples, rest) = buf.as_chunks::<4>();
        ensure!(rest.is_empty(), "Unaligned audio frame");
        Ok(Frame::Samples(
            tag == 1,
            samples.iter().map(|s| f32::from_le_bytes(*s)).collect(),
        ))
    } else if tag == 7 {
        Ok(Frame::VisionJpeg(buf))
    } else {
        Ok(Frame::Status(
            tag,
            String::from_utf8_lossy(&buf).into_owned(),
        ))
    }
}

pub(crate) async fn supervise(cfg: &RikuganConfig, tx: mpsc::Sender<Frame>) -> Result<()> {
    supervise_helper(cfg, tx, &native_binary("RikuganAudio")).await
}
async fn supervise_helper(cfg: &RikuganConfig, tx: mpsc::Sender<Frame>, bin: &Path) -> Result<()> {
    ensure!(
        bin.is_file(),
        "Native RikuganAudio missing. Build native helpers first"
    );
    let mut delay = 500;
    loop {
        let mut cmd = Command::new(bin);
        cmd.args([
            "--source",
            &cfg.audio_source,
            "--backend",
            &cfg.audio_backend,
            "--app",
            &cfg.zoom_app_bundle,
        ]);
        if cfg.vision_enabled {
            cmd.arg("--vision");
        }
        let mut child = cmd.kill_on_drop(true).stdout(Stdio::piped()).spawn()?;
        let mut stdout = BufReader::new(child.stdout.take().context("audio stdout")?);
        loop {
            match read_frame(&mut stdout).await {
                Ok(frame) => tx.send(frame).await?,
                Err(e) => {
                    eprintln!("Audio stream interrupted ({e}), reconnecting");
                    break;
                }
            }
        }
        let _ = child.kill().await;
        tx.send(Frame::Status(5, "reconnect".into())).await?;
        sleep(Duration::from_millis(delay)).await;
        delay = (delay + 500).min(2000);
    }
}

pub(crate) async fn replay(opts: ReplayOptions, tx: mpsc::Sender<Frame>) -> Result<()> {
    let mut reader = hound::WavReader::open(&opts.wav)?;
    let spec = reader.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 16000
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int,
        "Expected 16 kHz mono PCM16 WAV"
    );
    ensure!(opts.speed.is_finite() && opts.speed > 0., "Invalid speed");
    let _player = if opts.play_audio && !opts.fast {
        Some(
            Command::new("afplay")
                .arg("-r")
                .arg(opts.speed.clamp(0.5, 2.).to_string())
                .arg(&opts.wav)
                .kill_on_drop(true)
                .spawn()?,
        )
    } else {
        None
    };
    let limit = opts
        .max_seconds
        .map_or(usize::MAX, |s| (s * SAMPLE_RATE as f64) as usize);
    let mut samples = reader.samples::<i16>().take(limit);
    let start = Instant::now();
    let mut sent = 0;
    loop {
        let pcm = samples
            .by_ref()
            .take(if opts.fast { 16000 } else { 320 })
            .map(|s| s.map(|i| i as f32 / 32768.))
            .collect::<hound::Result<Vec<_>>>()?;
        if pcm.is_empty() {
            break;
        }
        sent += pcm.len();
        tx.send(Frame::Samples(false, pcm)).await?;
        if !opts.fast {
            sleep_until(start + Duration::from_secs_f64(sent as f64 / 16000. / opts.speed.max(0.1)))
                .await
        }
    }
    Ok(())
}

pub(crate) async fn play_ear(cfg: &RikuganConfig, text: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("ear.aiff");
    let mut say = Command::new("say")
        .args([
            "-v",
            &cfg.ear_tts_voice,
            "-r",
            &cfg.ear_tts_rate.to_string(),
            "-o",
        ])
        .arg(&path)
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    say.stdin
        .take()
        .context("say stdin")?
        .write_all(text.as_bytes())
        .await?;
    ensure!(say.wait().await?.success(), "Speech synthesis failed");
    let status = Command::new("afplay")
        .args(["-v", &cfg.ear_tts_volume.to_string()])
        .arg(path)
        .kill_on_drop(true)
        .status()
        .await?;
    ensure!(status.success(), "Ear playback failed");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn framed_audio() {
        let mut buf = vec![1, 4, 0, 0, 0];
        buf.extend_from_slice(&0.25f32.to_le_bytes());
        let Frame::Samples(true, s) = read_frame(&mut buf.as_slice()).await.unwrap() else {
            panic!()
        };
        assert_eq!(s, [0.25]);
        let Frame::Status(6, s) = read_frame(&mut &b"\x06\x05\0\0\0x|y|1"[..]).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(s, "x|y|1");
        let Frame::VisionJpeg(jpeg) = read_frame(&mut &b"\x07\x04\0\0\0\xff\xd8\xff\xd9"[..])
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(jpeg, [0xff, 0xd8, 0xff, 0xd9]);
    }
    #[test]
    fn resolves_sibling_binary_in_app_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let macos = dir.path().join("Rikugan.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let core = macos.join("rikugan-core");
        let hud = macos.join("RikuganHUD");
        std::fs::write(&core, b"").unwrap();
        std::fs::write(&hud, b"").unwrap();
        let resolved = resolve_native_binary_from("RikuganHUD", None, Some(core));
        assert_eq!(resolved, hud);
    }

    #[tokio::test]
    async fn reject_corrupt_frames_before_allocation() {
        for data in [
            &b"\0\xff\xff\xff\xff"[..],
            b"\0\x01\0\0\0x",
            b"\0\x08\0\0\0x",
        ] {
            assert!(read_frame(&mut &data[..]).await.is_err())
        }
    }
}

#[cfg(all(test, unix))]
mod subprocess_tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};
    fn helper(dir: &Path, body: &str) -> PathBuf {
        let file = dir.join("mock-helper");
        fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        file
    }

    #[tokio::test]
    async fn audio_supervisor_restarts_after_eof() {
        let dir = tempfile::tempdir().unwrap();
        let bin = helper(dir.path(), r#"printf '\005\005\000\000\000ready'"#);
        let (tx, mut rx) = mpsc::channel(4);
        let _task = AbortOnDropHandle::new(tokio::spawn(async move {
            supervise_helper(&RikuganConfig::default(), tx, &bin).await
        }));
        for expected in ["ready", "reconnect", "ready"] {
            let Some(Frame::Status(5, s)) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
            else {
                panic!("missing status")
            };
            assert_eq!(s, expected);
        }
    }

    #[tokio::test]
    async fn hud_round_trip_and_trailing_coalesce() {
        let dir = tempfile::tempdir().unwrap();
        let bin = helper(
            dir.path(),
            r#"echo '{"event":"ready"}'
while IFS= read -r row; do
  printf '%s\n' "$row" >> "$0.log"
  echo '{"action":"hover_enter"}'
done"#,
        );
        let c = RikuganConfig {
            show_hud: true,
            ..Default::default()
        };
        let mut h = HudBridge::start_helper(&c, &bin).await.unwrap();
        for s in ["first", "middle", "last"] {
            h.send(
                HudUpdate {
                    caption_en: Some(s.into()),
                    ..Default::default()
                },
                s == "first",
            );
        }
        for _ in 0..2 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), h.actions.recv())
                    .await
                    .unwrap()
                    .as_deref(),
                Some("hover_enter")
            );
        }
        h.close().await.unwrap();
        let rows = fs::read_to_string(bin.with_extension("log")).unwrap();
        assert_eq!(rows.lines().count(), 2);
        assert!(rows.contains("first") && rows.contains("last") && !rows.contains("middle"));
    }
}

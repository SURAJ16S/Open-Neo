//! Kokoro neural voice (Kokoro v1.0 ONNX via `kokoro-onnx`), run as a Python helper process,
//! with WhiteRabbit's "jarvis" effects chain. Much more natural than the Windows voices.
//!
//! Needs: a Python with `kokoro-onnx` + `pedalboard` (Neo uses `<data_dir>/py`), and
//! `kokoro-v1.0.onnx` + `voices-v1.0.bin` in `<data_dir>/models/kokoro`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::sapi::Bridge;
use crate::{Tts, VoiceError};

const SERVER: &str = include_str!("kokoro_server.py");

#[derive(Debug, Clone)]
pub struct KokoroConfig {
    pub python: PathBuf,
    pub model_dir: PathBuf,
    /// Kokoro voice id, e.g. `bm_fable` (British male). `b*` voices speak en-gb.
    pub voice: String,
    pub speed: f32,
    /// Effects preset: `jarvis`, `clear`, `warm` or `off`.
    pub fx: String,
}

impl KokoroConfig {
    /// Neo's layout under the data dir, with the given voice settings.
    pub fn in_data_dir(data_dir: &Path, voice: &str, speed: f32, fx: &str) -> Self {
        Self {
            python: data_dir.join("py").join("Scripts").join("python.exe"),
            model_dir: data_dir.join("models").join("kokoro"),
            voice: voice.into(),
            speed,
            fx: fx.into(),
        }
    }

    /// Whether the helper's Python and the model files are installed.
    pub fn installed(&self) -> bool {
        self.python.is_file()
            && self.model_dir.join("kokoro-v1.0.onnx").is_file()
            && self.model_dir.join("voices-v1.0.bin").is_file()
    }
}

pub struct KokoroTts {
    cfg: KokoroConfig,
    /// `None` when the helper isn't running; the next sentence starts it again.
    bridge: Option<Bridge>,
    name: String,
}

impl KokoroTts {
    pub fn new(cfg: &KokoroConfig) -> Result<Self, VoiceError> {
        if !cfg.installed() {
            return Err(VoiceError::Unavailable(format!(
                "Kokoro not installed (need {} and the model in {})",
                cfg.python.display(),
                cfg.model_dir.display()
            )));
        }
        let mut tts = Self {
            cfg: cfg.clone(),
            bridge: None,
            name: format!("kokoro ({}, fx {})", cfg.voice, cfg.fx),
        };
        // Installed, so this is the user's voice: if the helper can't start right now, keep trying
        // when there is something to say. Neo never switches to a different voice by itself.
        if tts.start().is_err()
            && let Err(e) = tts.start()
        {
            tracing::warn!("the voice didn't start, will try again: {e}");
        }
        Ok(tts)
    }

    pub fn running(&self) -> bool {
        self.bridge.is_some()
    }

    fn start(&mut self) -> Result<&mut Bridge, VoiceError> {
        let cfg = &self.cfg;
        let mut cmd = Command::new(&cfg.python);
        cmd.args(["-I", "-c", SERVER])
            .env("NEO_KOKORO_DIR", &cfg.model_dir)
            .env("NEO_KOKORO_VOICE", &cfg.voice)
            .env("NEO_KOKORO_SPEED", cfg.speed.to_string())
            .env("NEO_KOKORO_FX", &cfg.fx)
            .env("PYTHONIOENCODING", "utf-8");
        // Loading the model and the warm-up sentence take a few seconds on first start.
        let bridge = Bridge::start(cmd, Duration::from_secs(90))?;
        Ok(self.bridge.insert(bridge))
    }
}

impl Tts for KokoroTts {
    fn synthesize(&mut self, text: &str) -> Result<(Vec<f32>, u32), VoiceError> {
        if let Some(b) = &mut self.bridge {
            match b.call(text.as_bytes()) {
                Ok(pcm) => return decode(&pcm),
                Err(e) => {
                    tracing::warn!("voice helper: {e}; restarting it");
                    self.bridge = None;
                }
            }
        }
        decode(&self.start()?.call(text.as_bytes())?)
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// `rate (u32 LE)` + 16-bit LE mono PCM → samples.
fn decode(b: &[u8]) -> Result<(Vec<f32>, u32), VoiceError> {
    if b.len() < 4 {
        return Err(VoiceError::Engine("empty reply from Kokoro".into()));
    }
    let rate = u32::from_le_bytes(b[..4].try_into().unwrap());
    let pcm = b[4..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| i16::from_le_bytes(*s) as f32 / 32768.0)
        .collect();
    Ok((pcm, rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_rate_and_pcm() {
        let mut b = 24_000u32.to_le_bytes().to_vec();
        b.extend([0, 0, 0, 0x40]); // 0, 16384
        assert_eq!(decode(&b).unwrap(), (vec![0.0, 0.5], 24_000));
        assert!(decode(&[1, 2]).is_err());
    }

    /// Needs Neo's Kokoro install: `cargo test -p neo-voice kokoro -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn fable_speaks_with_jarvis_fx() {
        let home = std::env::var("USERPROFILE").expect("USERPROFILE");
        let cfg =
            KokoroConfig::in_data_dir(&Path::new(&home).join(".neo"), "bm_fable", 1.0, "jarvis");
        let t = std::time::Instant::now();
        let mut tts = KokoroTts::new(&cfg).expect("kokoro");
        eprintln!("started in {} ms", t.elapsed().as_millis());
        for line in [
            "Good evening.",
            "Your ten minute timer is set, and it finishes at six.",
        ] {
            let t = std::time::Instant::now();
            let (pcm, rate) = tts.synthesize(line).expect("speak");
            let secs = pcm.len() as f32 / rate as f32;
            eprintln!(
                "{line:?}: {secs:.1} s of audio at {rate} Hz in {} ms",
                t.elapsed().as_millis()
            );
            assert_eq!(rate, 24_000);
            assert!(secs > 0.5 && pcm.iter().any(|s| s.abs() > 0.05));
        }
        // The helper dies: the next sentence starts it again, as the same voice.
        tts.bridge.as_mut().unwrap().kill();
        assert!(tts.synthesize("Still me.").unwrap().0.len() > 8_000);
        assert!(tts.running() && tts.name().contains("bm_fable"));
    }
}

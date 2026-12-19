//! Local Whisper speech recognition (whisper.cpp via `whisper-rs`) on the NVIDIA GPU.
//!
//! Much better than the Windows dictation engine on free-form speech and accents. The model is
//! a GGML file (`ggml-large-v3-turbo-q5_0.bin`) in `<data_dir>/models/`.

use std::path::{Path, PathBuf};

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::{Stt, VoiceError};

/// Model files Neo looks for, best first.
pub const MODEL_FILES: &[&str] = &[
    "ggml-large-v3-turbo-q5_0.bin",
    "ggml-large-v3-turbo-q8_0.bin",
    "ggml-large-v3-turbo.bin",
];

/// Biases recognition toward the assistant's vocabulary.
const PROMPT: &str = "Hello Neo. Neo, open Chrome, scroll down, scroll up, click on the magnifying glass, go back, \
                      type hello in Notepad, calculate 7 plus 8, turn on Wi-Fi, turn off Bluetooth, volume up, \
                      set a timer for ten minutes, remind me to call Mom, what's the weather, search the web, stop.";

pub struct WhisperStt {
    // `state` borrows nothing from `ctx` (it holds its own reference), but keep ctx alive.
    _ctx: WhisperContext,
    state: WhisperState,
    name: String,
    threads: i32,
    large: bool,
}

/// The first model file present in `dir`.
pub fn find_model(dir: &Path) -> Option<PathBuf> {
    MODEL_FILES
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.is_file())
}

impl WhisperStt {
    pub fn new(model: &Path) -> Result<Self, VoiceError> {
        whisper_rs::install_logging_hooks(); // keep whisper.cpp's chatter off the console
        let mut cp = WhisperContextParameters::default();
        cp.flash_attn(true);
        let ctx = WhisperContext::new_with_params(model, cp)
            .map_err(|e| VoiceError::Unavailable(format!("{}: {e}", model.display())))?;
        let state = ctx
            .create_state()
            .map_err(|e| VoiceError::Unavailable(e.to_string()))?;
        let threads = std::env::var("NEO_WHISPER_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(|n| n.get().min(8) as i32)
                    .unwrap_or(4)
            });
        let name = format!(
            "whisper ({})",
            model
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or("model")
        );
        let large = name.contains("large") || name.contains("turbo") || name.contains("medium");
        Ok(Self {
            _ctx: ctx,
            state,
            name,
            threads,
            large,
        })
    }
}

impl Stt for WhisperStt {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String, VoiceError> {
        // Whisper hallucinates on very short clips; pad to 1 s with silence.
        // No volume or filter "clean-up": measured, it made recognition worse (13/16 vs 15/16
        // commands), because Whisper levels its own input.
        let mut audio = pcm.to_vec();
        if audio.len() < crate::RATE as usize {
            audio.resize(crate::RATE as usize + 1600, 0.0);
        }
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_language(Some("en"));
        p.set_n_threads(self.threads);
        p.set_no_context(true);
        p.set_single_segment(std::env::var_os("NEO_MULTI_SEG").is_none());
        p.set_no_timestamps(true);
        p.set_suppress_blank(true);
        p.set_suppress_nst(true);
        p.set_temperature(0.0);
        p.set_temperature_inc(0.0); // no random retries: a command should not turn into other words
        p.set_no_speech_thold(0.6);
        p.set_logprob_thold(-1.0);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        p.set_initial_prompt(PROMPT);
        // The shortened window is only safe for the small models: large ones loop on it
        // ("Scroll down. Scroll down."). On the GPU the full window costs nothing noticeable.
        if !self.large && std::env::var_os("NEO_FULL_CTX").is_none() {
            p.set_audio_ctx(audio_ctx(audio.len()));
        }
        self.state
            .full(p, &audio)
            .map_err(|e| VoiceError::Engine(e.to_string()))?;
        let mut text = String::new();
        for i in 0..self.state.full_n_segments() {
            if let Some(seg) = self.state.get_segment(i)
                && let Ok(s) = seg.to_str_lossy()
            {
                text.push_str(&s);
            }
        }
        Ok(clean(&text))
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// Encoder frames to run: Whisper always pads to a 30 s window (1500 frames, 50 per second),
/// but encoding only the clip plus a margin is ~6x faster on a short command with the same
/// transcript (measured: 3.8 s → 0.6 s for a 2 s utterance on the i7-13700HX).
fn audio_ctx(samples: usize) -> i32 {
    let frames = samples * 50 / crate::RATE as usize + 128;
    frames.clamp(256, 1500) as i32
}

/// Whisper sometimes loops on a short clip: "Scroll down. Scroll down. Scroll down." or
/// "open open open open". Keep one copy of a phrase that repeats back to back.
pub fn collapse_repeats(text: &str) -> String {
    let mut w: Vec<&str> = text.split_whitespace().collect();
    let key = |x: &str| {
        x.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    // Longest phrase first, so "a b a b" shrinks as a pair rather than word by word.
    for n in (1..=w.len() / 2).rev() {
        let mut i = 0;
        while i + 2 * n <= w.len() {
            if (0..n).all(|k| key(w[i + k]) == key(w[i + n + k])) {
                w.drain(i + n..i + 2 * n);
            } else {
                i += 1;
            }
        }
    }
    w.join(" ")
}

/// Drop Whisper's non-speech markers ("[BLANK_AUDIO]", "(wind blowing)") and tidy spacing.
pub fn clean(raw: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in raw.chars() {
        match c {
            '[' | '(' | '*' if depth == 0 || c != '*' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            '*' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = collapse_repeats(&out.split_whitespace().collect::<Vec<_>>().join(" "));
    // A lone punctuation mark or "you" on silence is a classic Whisper hallucination.
    if out.chars().all(|c| !c.is_alphanumeric()) || out.eq_ignore_ascii_case("you") {
        String::new()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_ctx_covers_the_clip_and_caps_at_30_s() {
        assert_eq!(audio_ctx(16_000), 256); // 1 s: floor
        assert_eq!(audio_ctx(16_000 * 4), 328); // 4 s: 200 frames + margin
        assert_eq!(audio_ctx(16_000 * 40), 1500); // longer than the window: full window
    }

    #[test]
    fn cleans_markers_and_hallucinations() {
        assert_eq!(clean(" [BLANK_AUDIO]"), "");
        assert_eq!(
            clean(" (wind blowing) Open   the browser."),
            "Open the browser."
        );
        assert_eq!(clean(" *music* Hello"), "Hello");
        assert_eq!(clean(" you"), "");
        assert_eq!(clean(" ..."), "");
        assert_eq!(clean(" Set a timer."), "Set a timer.");
        assert_eq!(
            clean(" Scroll down. Scroll down. Scroll down."),
            "Scroll down."
        );
        assert_eq!(
            clean(" Open, note pad and type, hello world, open, open, open,"),
            "Open, note pad and type, hello world, open,"
        );
        // Real repetition inside a sentence is left alone.
        assert_eq!(
            clean(" Call me later, much later."),
            "Call me later, much later."
        );
        assert_eq!(clean(" That is very very good."), "That is very good.");
    }

    /// Which model hears Neo's commands best, and how fast?
    /// `NEO_WHISPER_MODELS=a.bin;b.bin cargo test -p neo-voice --features whisper compare -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn compare_models_on_commands() {
        #[cfg(windows)]
        {
            use crate::Tts;
            let list = std::env::var("NEO_WHISPER_MODELS").expect("set NEO_WHISPER_MODELS");
            let said = [
                "Scroll down.",
                "Scroll up a bit.",
                "Click on the magnifying glass.",
                "Go back.",
                "Open Notepad and type hello world.",
                "Calculate seven plus eight in the calculator.",
                "Turn on Wi-Fi.",
                "Turn off Bluetooth.",
                "Make the volume louder.",
                "Stop.",
                "Set a timer for ten minutes.",
                "What's the weather in London?",
                "Search the web for the latest news.",
                "Hello Neo.",
                "Press enter.",
                "Close this window.",
            ];
            let mut voice = crate::sapi::OneCoreTts::new("George").unwrap();
            let clips: Vec<Vec<f32>> = said
                .iter()
                .map(|t| {
                    let (pcm, rate) = voice.synthesize(t).unwrap();
                    if rate == crate::RATE {
                        pcm
                    } else {
                        let mut r = neo_audio::Resampler::new(rate, crate::RATE);
                        let mut o = Vec::new();
                        r.process(&pcm, &mut o);
                        o
                    }
                })
                .collect();
            for m in list.split(';') {
                let mut stt = WhisperStt::new(Path::new(m)).unwrap();
                let (mut right, mut ms) = (0, 0u128);
                for (t, pcm) in said.iter().zip(&clips) {
                    let st = std::time::Instant::now();
                    let got = stt.transcribe(pcm).unwrap();
                    ms += st.elapsed().as_millis();
                    let norm = |x: &str| {
                        x.to_lowercase()
                            .chars()
                            .filter(|c| c.is_alphanumeric() || *c == ' ')
                            .collect::<String>()
                    };
                    let ok = norm(&got).split_whitespace().collect::<Vec<_>>()
                        == norm(t).split_whitespace().collect::<Vec<_>>();
                    right += ok as usize;
                    if !ok {
                        eprintln!("  {m}: said {t:?} heard {got:?}");
                    }
                }
                eprintln!(
                    "{m}: {right}/{} exact, {} ms per command",
                    said.len(),
                    ms / said.len() as u128
                );
            }
        }
    }

    /// Speak every line of `NEO_SAY_FILE` and write what Whisper hears to the same path + `.heard`,
    /// for `eval/live/spoken.py`.
    #[test]
    #[ignore]
    fn hear_lines_from_file() {
        #[cfg(windows)]
        {
            use crate::Tts;
            let model = std::env::var("NEO_WHISPER_MODEL").expect("set NEO_WHISPER_MODEL");
            let path = std::env::var("NEO_SAY_FILE").expect("set NEO_SAY_FILE");
            let mut stt = WhisperStt::new(Path::new(&model)).unwrap();
            let mut voice = crate::sapi::OneCoreTts::new("Mark").unwrap();
            let mut heard = String::new();
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                let (mut pcm, rate) = voice.synthesize(line).unwrap();
                if rate != crate::RATE {
                    let mut out = Vec::new();
                    neo_audio::Resampler::new(rate, crate::RATE).process(&pcm, &mut out);
                    pcm = out;
                }
                heard += stt.transcribe(&pcm).unwrap().trim();
                heard.push('\n');
            }
            std::fs::write(format!("{path}.heard"), heard).unwrap();
        }
    }

    /// Needs a model in `NEO_WHISPER_MODEL`: `cargo test -p neo-voice --features whisper -- --ignored`
    #[test]
    #[ignore]
    fn transcribes_a_spoken_sentence() {
        let model = std::env::var("NEO_WHISPER_MODEL").expect("set NEO_WHISPER_MODEL");
        let mut stt = WhisperStt::new(Path::new(&model)).unwrap();
        #[cfg(windows)]
        {
            use crate::Tts;
            let mut tts = crate::sapi::SapiTts::new(None).unwrap();
            for (said, must) in [
                ("Set a timer for ten minutes.", &["timer", "minutes"][..]),
                (
                    "Remind me to call my mother at six this evening, and open the browser.",
                    &["remind", "call", "mother", "six", "browser"][..],
                ),
            ] {
                let (pcm, rate) = tts.synthesize(said).unwrap();
                assert_eq!(rate, crate::RATE);
                let t = std::time::Instant::now();
                let text = stt.transcribe(&pcm).unwrap().to_lowercase();
                eprintln!(
                    "whisper: {:.1} s of audio -> {text:?} in {} ms",
                    pcm.len() as f32 / rate as f32,
                    t.elapsed().as_millis()
                );
                assert!(must.iter().all(|w| text.contains(w)), "{text}");
            }
            // The wake phrase, in two different voices.
            for voice in ["George", "Mark", "Hazel"] {
                let mut v = crate::sapi::OneCoreTts::new(voice).unwrap();
                for said in ["Hello Neo.", "Hello Neo, what time is it?"] {
                    let (pcm, rate) = v.synthesize(said).unwrap();
                    let pcm = if rate == crate::RATE {
                        pcm
                    } else {
                        let mut r = neo_audio::Resampler::new(rate, crate::RATE);
                        let mut o = Vec::new();
                        r.process(&pcm, &mut o);
                        o
                    };
                    let text = stt.transcribe(&pcm).unwrap();
                    let woke = crate::wake::match_wake("hello neo", &text);
                    eprintln!("{voice}: {said:?} -> {text:?} -> wake {woke:?}");
                    assert!(woke.is_some(), "{voice} {text}");
                }
            }
        }
    }
}

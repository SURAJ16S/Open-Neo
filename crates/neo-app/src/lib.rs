//! Assembles a running Neo from its parts. The CLI (`neo`) and the desktop app share this, so
//! they get the same agent, tools, safety switch and speech engines.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use neo_agent::{Agent, AgentConfig};
use neo_core::{EventBus, NeoConfig};
use neo_llm::{OllamaLlm, Router};
use neo_security::AuditLog;
use neo_skills::builtin::{self, DueItem};
use neo_skills::{ActionsSwitch, Confirmer, Executor, ToolCtx};
use neo_voice::{Stt, Tts};

pub mod autostart;
pub mod checkup;
pub mod live;
pub mod settings;

pub use neo_skills::ActionsSwitch as Actions;

/// Start Ollama (the language model server) if it isn't already running, so Neo works on its
/// own. Returns true when Neo started it. Neo's children end with Neo (see
/// `neo_audio::os::kill_children_on_exit`), so a server started here stops when Neo quits; one
/// that was already running is left alone (its models are still unloaded by [`shutdown`]).
pub fn ensure_ollama(cfg: &NeoConfig) -> bool {
    let local = cfg.llm.base_url.contains("127.0.0.1") || cfg.llm.base_url.contains("localhost");
    if !local {
        return false;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    let up = |rt: &tokio::runtime::Runtime| {
        rt.block_on(async {
            tokio::time::timeout(Duration::from_millis(1500), ollama(cfg).list_models())
                .await
                .is_ok_and(|r| r.is_ok())
        })
    };
    if up(&rt) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let spawned = std::process::Command::new("ollama")
            .arg("serve")
            .creation_flags(0x0800_0000) // no console window
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Err(e) = spawned {
            tracing::warn!("couldn't start Ollama: {e}");
            return false;
        }
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(250));
            if up(&rt) {
                tracing::info!("started Ollama");
                return true;
            }
        }
        tracing::warn!("Ollama didn't come up in time");
    }
    false
}

/// Free memory on the way out: unload every model Ollama has loaded. Quick and best-effort.
pub fn shutdown(cfg: &NeoConfig) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let r = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), ollama(cfg).unload_all()).await
    });
    match r {
        Ok(Ok(n)) => tracing::info!(models = n, "unloaded models"),
        _ => tracing::debug!("nothing to unload"),
    }
}

pub fn ollama(cfg: &NeoConfig) -> OllamaLlm {
    OllamaLlm::new(
        &cfg.llm.base_url,
        &cfg.llm.keep_alive,
        Duration::from_millis(cfg.llm.request_timeout_ms),
    )
}

/// The agent and its tool executor, with tools behind the user's Actions switch.
pub fn build_agent(
    cfg: &NeoConfig,
    bus: &EventBus,
    confirmer: Arc<dyn Confirmer>,
    actions: ActionsSwitch,
    dry_run: bool,
) -> Result<(Agent, Arc<Executor>)> {
    std::fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("creating {}", cfg.data_dir.display()))?;
    let audit =
        AuditLog::open(cfg.data_dir.join("audit.jsonl")).context("opening the audit log")?;
    let ctx = ToolCtx {
        data_dir: cfg.data_dir.clone(),
        fs_read_roots: cfg.safety.fs_read_roots.clone(),
        dry_run,
    };
    let exec = Arc::new(
        Executor::new(builtin::registry(), audit, confirmer, ctx, bus.clone())
            .with_actions(actions),
    );
    let agent_cfg = AgentConfig {
        persona_name: cfg.persona.name.clone(),
        style: cfg.persona.style.clone(),
        max_steps: cfg.safety.max_agent_steps,
        temperature: cfg.llm.temperature,
        max_tokens: cfg.llm.max_tokens,
        ..AgentConfig::default()
    };
    let agent = Agent::new(
        Arc::new(ollama(cfg)),
        exec.clone(),
        Router::new(&cfg.llm.fast_model, &cfg.llm.main_model),
        agent_cfg,
        bus.clone(),
    );
    std::thread::spawn(neo_agent::ways::warm);
    // Start the screen reader now so the first "what's this?" doesn't wait ~2 s for it.
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::spawn(builtin::winhelper::warm());
    }
    Ok((agent, exec))
}

/// Load the fast model now so the first question doesn't wait for it. Returns the load time.
pub async fn warm_model(cfg: &NeoConfig) -> Result<Duration> {
    Ok(ollama(cfg).warm(&cfg.llm.fast_model).await?)
}

/// Fire due timers and reminders (they persist across restarts) through `on_due`.
pub fn spawn_scheduler(data_dir: PathBuf, on_due: impl Fn(DueItem) + Send + 'static) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            if let Ok(due) = builtin::take_due(&data_dir, neo_core::now_ms()) {
                due.into_iter().for_each(&on_due);
            }
        }
    });
}

/// What Neo says when a timer or reminder is due: "Reminder: take your medicine."
pub fn due_words(d: &DueItem) -> String {
    use builtin::schedule::Kind;
    let label = d.label.trim().trim_end_matches('.');
    match d.kind {
        Kind::Timer if label.eq_ignore_ascii_case("timer") => "Your timer is done.".into(),
        Kind::Timer => format!("Your {label} timer is done."),
        Kind::Reminder => {
            let words: Vec<&str> = label
                .split(' ')
                .map(|w| match w.to_lowercase().as_str() {
                    "my" => "your",
                    "me" | "i" => "you",
                    "i'm" => "you're",
                    "myself" => "yourself",
                    _ => w,
                })
                .collect();
            format!("Reminder: {}.", words.join(" "))
        }
        // No "stop" or "snooze" in here: Neo would hear itself and switch the alarm off.
        Kind::Alarm => {
            let what = match label {
                "" => String::new(),
                l => format!(" {}.", capitalized(l)),
            };
            let now = chrono::Local::now();
            let hello = match chrono::Timelike::hour(&now) {
                4..12 => "Good morning. ",
                _ => "",
            };
            if neo_core::now_ms().saturating_sub(d.due_ms) > builtin::schedule::TOO_LATE_MS {
                let at = builtin::schedule::fmt_local(d.due_ms);
                return format!("You had an alarm for {at}, but this PC was off or asleep.{what}");
            }
            format!("{hello}It's {}.{what}", now.format("%-I:%M %p"))
        }
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Hand each routine whose time has come to `on_due`, by name.
pub fn spawn_routines(data_dir: PathBuf, on_due: impl Fn(String) + Send + 'static) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            match neo_agent::routines::take_due(&data_dir, chrono::Local::now()) {
                Ok(due) => due.into_iter().for_each(&on_due),
                Err(e) => tracing::warn!("routines: {e}"),
            }
        }
    });
}

/// Where speech models live: `<data_dir>/models`.
pub fn models_dir(cfg: &NeoConfig) -> PathBuf {
    cfg.data_dir.join("models")
}

pub struct Engines {
    pub stt: Box<dyn Stt>,
    pub tts: Box<dyn Tts>,
    pub ready_ms: u128,
    /// One line for the user when a better engine could be used.
    pub hint: Option<String>,
}

/// Pick and start the speech engines. Recognition: Whisper when a model is installed (and
/// `NEO_STT` isn't `sapi`), otherwise the Windows offline recognizer. Voice: Windows SAPI.
pub fn speech_engines(cfg: &NeoConfig) -> Result<Engines> {
    let t = Instant::now();
    let models = models_dir(cfg);
    let vs = VoiceSettings::load(&cfg.data_dir);
    let (stt, tts) = std::thread::scope(|s| {
        let stt = s.spawn(|| pick_stt(&models));
        let tts = s.spawn(|| make_tts(&cfg.data_dir, &vs));
        (
            stt.join().expect("stt thread"),
            tts.join().expect("tts thread"),
        )
    });
    let (stt, hint) = stt?;
    Ok(Engines {
        stt,
        tts: tts?,
        ready_ms: t.elapsed().as_millis(),
        hint,
    })
}

fn pick_stt(models: &Path) -> Result<(Box<dyn Stt>, Option<String>)> {
    let choice = std::env::var("NEO_STT").unwrap_or_default().to_lowercase();
    #[cfg(feature = "whisper")]
    if choice != "sapi"
        && let Some(model) = neo_voice::whisper::find_model(models)
    {
        match neo_voice::whisper::WhisperStt::new(&model) {
            Ok(w) => return Ok((Box::new(w), None)),
            Err(e) => tracing::warn!("whisper unavailable, using the Windows recognizer: {e}"),
        }
    }
    let hint = Some(format!(
        "Using the basic Windows recognizer. For much better understanding, put a Whisper model \
         ({}) in {}",
        neo_voice::whisper_model_hint(),
        models.display()
    ));
    let _ = choice;
    Ok((sapi_stt()?, hint))
}

#[cfg(windows)]
fn sapi_stt() -> Result<Box<dyn Stt>> {
    let culture = std::env::var("NEO_STT_CULTURE").unwrap_or_else(|_| "en-US".into());
    Ok(Box::new(
        neo_voice::sapi::SapiStt::new(&culture).context("speech recognizer")?,
    ))
}

/// Voice settings, from `<data_dir>/settings.json` (keys below); `NEO_VOICE` overrides `voice`.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceSettings {
    /// A Kokoro voice id (`bm_fable`, `bm_george`, `af_heart`...) or a Windows voice name.
    pub voice: String,
    /// Kokoro effects preset: `jarvis`, `clear`, `warm` or `off`.
    pub voice_fx: String,
    pub voice_speed: f32,
    /// Phrase that wakes Neo (empty = always listening).
    pub wake_phrase: String,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            voice: "bm_fable".into(),
            voice_fx: "jarvis".into(),
            voice_speed: 1.0,
            wake_phrase: "hello neo".into(),
        }
    }
}

impl VoiceSettings {
    pub fn load(data_dir: &Path) -> Self {
        let mut s = Self::default();
        if let Some(v) = std::fs::read_to_string(data_dir.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        {
            let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
            if let Some(x) = text("voice") {
                s.voice = x;
            }
            if let Some(x) = text("voice_fx") {
                s.voice_fx = x;
            }
            if let Some(x) = text("wake_phrase") {
                s.wake_phrase = x;
            }
            if let Some(x) = v.get("voice_speed").and_then(|x| x.as_f64()) {
                s.voice_speed = (x as f32).clamp(0.5, 2.0);
            }
        }
        // Wake word switched off in Settings: always listening.
        if let Some(false) = std::fs::read_to_string(data_dir.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("wake_enabled").and_then(|x| x.as_bool()))
        {
            s.wake_phrase.clear();
        }
        if let Ok(v) = std::env::var("NEO_VOICE") {
            s.voice = v;
        }
        s
    }
}

/// Kokoro voice ids look like `bm_fable`: language/gender letters, underscore, name.
pub fn is_kokoro_voice(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() > 3 && b[2] == b'_' && b[..2].iter().all(u8::is_ascii_lowercase)
}

/// Neo's voice: Kokoro for Kokoro voice ids (the Windows voice George only where Kokoro isn't
/// installed), otherwise a Windows voice by name.
#[cfg(windows)]
fn make_tts(data_dir: &Path, vs: &VoiceSettings) -> Result<Box<dyn Tts>> {
    use neo_voice::kokoro::{KokoroConfig, KokoroTts};
    use neo_voice::sapi::{OneCoreTts, SapiTts};
    let windows_voice = if is_kokoro_voice(&vs.voice) {
        // Tests run with an empty data folder; NEO_VOICE_DIR lets them speak in the user's voice.
        let home = std::env::var_os("NEO_VOICE_DIR").map(PathBuf::from);
        let home = home.as_deref().unwrap_or(data_dir);
        let cfg = KokoroConfig::in_data_dir(home, &vs.voice, vs.voice_speed, &vs.voice_fx);
        match KokoroTts::new(&cfg) {
            Ok(t) => return Ok(Box::new(t)),
            Err(e) => {
                tracing::warn!("Kokoro voice unavailable ({e}); using the Windows voice George");
                "George".to_string()
            }
        }
    } else {
        vs.voice.clone()
    };
    match OneCoreTts::new(&windows_voice) {
        Ok(t) => Ok(Box::new(t)),
        Err(e) => {
            tracing::warn!(
                "voice {windows_voice} unavailable ({e}); using the default desktop voice"
            );
            Ok(Box::new(SapiTts::new(None).context("speech voice")?))
        }
    }
}

#[cfg(not(windows))]
fn sapi_stt() -> Result<Box<dyn Stt>> {
    anyhow::bail!("no speech recognizer on this platform yet")
}

#[cfg(not(windows))]
fn make_tts(_: &Path, _: &VoiceSettings) -> Result<Box<dyn Tts>> {
    anyhow::bail!("no speech voice on this platform yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without these the apps build fine but quietly fall back to the poor Windows recognizer.
    #[test]
    fn whisper_on_the_gpu_is_built_in() {
        const { assert!(cfg!(feature = "whisper") && cfg!(feature = "cuda")) };
    }

    #[test]
    fn voice_settings_default_to_fable_jarvis_and_hello_neo() {
        let dir = std::env::temp_dir().join(format!("neo-vs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = VoiceSettings::load(&dir);
        if std::env::var("NEO_VOICE").is_err() {
            assert_eq!(s, VoiceSettings::default());
        }
        std::fs::write(
            dir.join("settings.json"),
            r#"{"voice_fx":"clear","voice_speed":9,"wake_phrase":"hey neo","actions_enabled":true}"#,
        )
        .unwrap();
        let s = VoiceSettings::load(&dir);
        assert_eq!(
            (s.voice_fx.as_str(), s.voice_speed, s.wake_phrase.as_str()),
            ("clear", 2.0, "hey neo")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tells_kokoro_ids_from_windows_names() {
        assert!(is_kokoro_voice("bm_fable") && is_kokoro_voice("af_heart"));
        assert!(!is_kokoro_voice("George") && !is_kokoro_voice("Microsoft Zira"));
    }

    #[test]
    fn reminders_are_said_to_the_user() {
        use builtin::schedule::Kind;
        let d = |kind, label: &str| {
            due_words(&DueItem {
                id: "1".into(),
                kind,
                label: label.into(),
                due_ms: 0,
                days: vec![],
                ring: 0,
            })
        };
        assert_eq!(
            d(Kind::Reminder, "take my medicine"),
            "Reminder: take your medicine."
        );
        assert_eq!(d(Kind::Timer, "Timer"), "Your timer is done.");
        assert_eq!(d(Kind::Timer, "pasta"), "Your pasta timer is done.");
    }
}

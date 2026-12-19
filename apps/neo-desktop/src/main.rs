//! Neo desktop app (master plan §12, §23): the voice assistant with its orb, in a Tauri 2
//! window plus a tray icon.
//!
//! - One audio thread owns the mic and speakers (`neo_voice::live`). It cuts speech into
//!   utterances for the voice loop and feeds the orb's meter from the same streams.
//! - The voice loop (Whisper or the Windows recognizer → agent → Windows voice) runs on its own
//!   thread with a single-threaded runtime (the loop isn't `Send`).
//! - **Actions switch** (window button and tray): off = Neo only talks; on = Neo may use its
//!   tools, and risky steps still show a confirmation card. Saved in `settings.json`.
//! - Closing the window hides it to the tray (or quits, if Settings says so); "Quit Neo" in the
//!   tray menu or Settings exits. A second launch shows the running copy.
//! - The page gets core IPC only (capabilities/default.json): no filesystem, shell or network.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hotkey;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_audio::live::MeterTap;
use neo_core::{EventBus, NeoConfig, NeoEvent, NeoState, Tier};
use neo_llm::CancellationToken;
use neo_skills::{ActionsSwitch, Approval, Confirmer};
use neo_voice::VoiceLoop;
use serde::Serialize;
use serde_json::json;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent, Wry};
use tokio::sync::oneshot;

/// The page's frame channel. One window, so the newest subscription replaces the old one
/// (a page reload subscribes again).
type Subscriber = Arc<Mutex<Option<Channel<InvokeResponseBody>>>>;

/// Event name the page listens to for everything that isn't a meter frame.
const EV: &str = "neo://event";

/// Wake-phrase state for a page that loads after the last change (asleep until "Hello Neo").
static AWAKE: AtomicBool = AtomicBool::new(false);

struct Shell {
    mic: Result<(String, String), String>,
    subscriber: Subscriber,
    actions: ActionsSwitch,
    confirms: Arc<Pending>,
    /// Last status lines, replayed to a page that (re)loads after they were sent.
    engines: Arc<Mutex<serde_json::Value>>,
    cfg: NeoConfig,
    /// Set by the Stop button / Esc: Neo stops talking at once.
    stop: Arc<AtomicBool>,
    /// Sound effects and idle chatter, applied live from Settings.
    sfx_on: Arc<AtomicBool>,
    chatter: Arc<std::sync::atomic::AtomicU64>,
    /// Live switch: mic muted while Neo speaks (true) or the user may talk over Neo (false).
    half_duplex: Option<Arc<AtomicBool>>,
    /// The stop shortcut, and why it isn't working if Windows refused it.
    stop_key: Option<hotkey::StopKey>,
    stop_key_error: Mutex<Option<String>>,
    /// Turns the app asks the voice loop for (routines).
    requests: tokio::sync::mpsc::UnboundedSender<String>,
}

#[derive(Default)]
struct Pending {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Approval>>>,
}

struct TrayActions(CheckMenuItem<Wry>);

#[derive(Serialize)]
struct EngineInfo {
    ok: bool,
    mic: Option<String>,
    speakers: Option<String>,
    error: Option<String>,
    actions: bool,
    engines: serde_json::Value,
    awake: bool,
}

#[tauri::command]
fn engine_info(shell: State<'_, Shell>) -> EngineInfo {
    let engines = shell.engines.lock().unwrap().clone();
    match &shell.mic {
        Ok((mic, spk)) => EngineInfo {
            ok: true,
            mic: Some(mic.clone()),
            speakers: Some(spk.clone()),
            error: None,
            actions: shell.actions.is_on(),
            engines,
            awake: AWAKE.load(Ordering::Relaxed),
        },
        Err(e) => EngineInfo {
            ok: false,
            mic: None,
            speakers: None,
            error: Some(e.clone()),
            actions: shell.actions.is_on(),
            engines,
            awake: AWAKE.load(Ordering::Relaxed),
        },
    }
}

/// Subscribe the page to live meter frames (raw 149-byte `AudioMeter`s, ~62 Hz).
#[tauri::command]
fn meter_stream(on_frame: Channel<InvokeResponseBody>, shell: State<'_, Shell>) {
    *shell.subscriber.lock().unwrap() = Some(on_frame);
}

/// The Actions switch, from the window's button. Returns the new state.
#[tauri::command]
fn actions_set(on: bool, app: AppHandle, shell: State<'_, Shell>) -> Result<bool, String> {
    set_actions(&app, &shell.actions, on)
}

/// The page's answer to a confirmation card.
#[tauri::command]
fn confirm_answer(id: u64, yes: bool, always: bool, shell: State<'_, Shell>) {
    if let Some(tx) = shell.confirms.waiting.lock().unwrap().remove(&id) {
        let _ = tx.send(if yes {
            Approval::Approved { remember: always }
        } else {
            Approval::Denied
        });
    }
}

/// Everything the Settings page shows.
#[tauri::command]
fn settings_get(shell: State<'_, Shell>) -> serde_json::Value {
    let mut v = neo_app::settings::read(&shell.cfg.data_dir);
    v["actions"] = json!(shell.actions.is_on());
    v["data_dir"] = json!(shell.cfg.data_dir.display().to_string());
    v["stop_key_error"] = json!(*shell.stop_key_error.lock().unwrap());
    let start = match (neo_app::autostart::folder(), std::env::current_exe()) {
        (Some(d), Ok(exe)) => neo_app::autostart::status(&d, &exe),
        _ => neo_app::autostart::Status::Off,
    };
    v["autostart"] = json!(start == neo_app::autostart::Status::On);
    v["autostart_other"] = json!(start == neo_app::autostart::Status::OtherCopy);
    v
}

/// Save one setting. `restart` says whether Neo must restart for it to take effect.
#[tauri::command]
fn settings_set(
    key: String,
    value: serde_json::Value,
    shell: State<'_, Shell>,
) -> Result<serde_json::Value, String> {
    if key == "autostart" {
        // Kept as the file in the Startup folder, not in settings.json.
        let on = value.as_bool().ok_or("autostart must be on or off")?;
        let dir = neo_app::autostart::folder().ok_or("couldn't find your Startup folder")?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        neo_app::autostart::set(&dir, &exe, on).map_err(|e| format!("{e:#}"))?;
        tracing::info!(on, "start with Windows");
        return Ok(json!({ "restart": false }));
    }
    neo_app::settings::check(&key, &value).map_err(|e| e.to_string())?;
    if key == "stop_key" {
        // Try it first: a shortcut another app owns isn't saved.
        shell
            .stop_key
            .as_ref()
            .ok_or("the shortcut isn't available")?
            .set(value.as_str().unwrap_or("off"))?;
        *shell.stop_key_error.lock().unwrap() = None;
    }
    neo_app::settings::set(&shell.cfg.data_dir, &key, &value).map_err(|e| e.to_string())?;
    tracing::info!(%key, "setting changed");
    if key == "sounds" {
        shell
            .sfx_on
            .store(value.as_bool().unwrap_or(true), Ordering::Relaxed);
        return Ok(json!({ "restart": false }));
    }
    if key == "remember_chats" || key == "stop_key" {
        return Ok(json!({ "restart": false })); // applied above, or read on every turn
    }
    if key == "chatter" {
        let secs = neo_voice::sfx::chatter_level_secs(value.as_str().unwrap_or("off"));
        shell.chatter.store(secs, Ordering::Relaxed);
        return Ok(json!({ "restart": false }));
    }
    if key == "interrupt"
        && let (Some(flag), Some(on)) = (&shell.half_duplex, value.as_bool())
    {
        flag.store(!on, Ordering::Relaxed); // takes effect immediately
        return Ok(json!({ "restart": false }));
    }
    Ok(json!({ "restart": true }))
}

/// Settings > Routines: the routines, and the reminders that repeat.
#[tauri::command]
fn routines_get(shell: State<'_, Shell>) -> Result<serde_json::Value, String> {
    use neo_skills::builtin::schedule;
    let dir = &shell.cfg.data_dir;
    let routines: Vec<_> = neo_agent::routines::load(dir)?
        .into_iter()
        .map(|r| {
            let when = r.when();
            json!({ "name": r.name, "steps": r.steps, "days": r.days, "at": r.at, "when": when })
        })
        .collect();
    let reminders: Vec<_> = schedule::pending(dir)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|i| !i.days.is_empty())
        .map(|mut i| {
            if i.kind == schedule::Kind::Alarm {
                i.label = format!("Alarm {}", i.label).trim().into();
            }
            i
        })
        .map(|i| json!({ "id": i.id, "label": i.label, "days": schedule::days_text(&i.days), "due_ms": i.due_ms }))
        .collect();
    Ok(json!({ "routines": routines, "reminders": reminders }))
}

/// Add a routine, or replace the one called `original`.
#[tauri::command]
fn routine_save(
    original: Option<String>,
    routine: neo_agent::routines::Routine,
    shell: State<'_, Shell>,
) -> Result<(), String> {
    let dir = &shell.cfg.data_dir;
    let r = neo_agent::routines::put(dir, original.as_deref(), routine, chrono::Local::now())?;
    tracing::info!(name = %r.name, when = %r.when(), "routine saved");
    Ok(())
}

#[tauri::command]
fn routine_delete(name: String, shell: State<'_, Shell>) -> Result<(), String> {
    tracing::info!(%name, "routine deleted");
    neo_agent::routines::delete(&shell.cfg.data_dir, &name)
}

/// The Run button: the voice loop runs it like a spoken one, with the same permissions.
#[tauri::command]
fn routine_run(name: String, shell: State<'_, Shell>) -> Result<(), String> {
    let text = format!("{}{name}", neo_agent::routines::MARK);
    if shell.mic.is_err() || shell.requests.send(text).is_err() {
        return Err("the voice engine isn't running".into());
    }
    Ok(())
}

/// Delete a repeating reminder.
#[tauri::command]
fn reminder_delete(id: String, shell: State<'_, Shell>) -> Result<(), String> {
    neo_skills::builtin::schedule::remove(&shell.cfg.data_dir, &id).map_err(|e| e.to_string())
}

/// Settings > Personality > Forget: delete every remembered conversation.
#[tauri::command]
fn conversations_forget(shell: State<'_, Shell>) -> Result<usize, String> {
    let n =
        neo_skills::conversations::forget_all(&shell.cfg.data_dir).map_err(|e| e.to_string())?;
    tracing::info!(n, "conversations forgotten");
    Ok(n)
}

/// Settings > Personality > Preview: play one of Neo's system sounds.
#[tauri::command]
fn sound_preview(name: String) -> bool {
    neo_voice::sfx::preview(&name)
}

/// The Stop button (or Esc): make Neo stop talking right now.
#[tauri::command]
fn stop_speaking(shell: State<'_, Shell>) {
    shell.stop.store(true, Ordering::Release);
}

/// One capability's Allow / Ask / Block choice from the Permissions section. Applies instantly.
#[tauri::command]
fn permission_set(id: String, mode: String, shell: State<'_, Shell>) -> Result<(), String> {
    neo_skills::permissions::set(&shell.cfg.data_dir, &id, &mode)?;
    tracing::info!(%id, %mode, "permission changed");
    Ok(())
}

/// "Check everything": the full health report.
#[tauri::command]
async fn checkup_run(shell: State<'_, Shell>) -> Result<serde_json::Value, String> {
    let engines = shell.engines.lock().unwrap().clone();
    let settings = neo_app::settings::read(&shell.cfg.data_dir);
    let env = neo_app::checkup::Env {
        mic: shell.mic.as_ref().ok().map(|m| m.0.clone()),
        speakers: shell.mic.as_ref().ok().map(|m| m.1.clone()),
        audio_error: shell.mic.as_ref().err().cloned(),
        stt: engines["stt"].as_str().map(str::to_string),
        tts: engines["tts"].as_str().map(str::to_string),
        actions: shell.actions.is_on(),
        interrupt: settings["interrupt"].as_bool().unwrap_or(false),
        wake_phrase: if settings["wake_enabled"].as_bool().unwrap_or(true) {
            settings["wake_phrase"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        } else {
            String::new()
        },
    };
    let checks = neo_app::checkup::run(&shell.cfg, &env).await;
    Ok(json!(checks))
}

/// A Fix button from the report (open a Windows Settings page, start Ollama).
#[tauri::command]
fn checkup_fix(kind: String, target: String) -> Result<(), String> {
    neo_app::checkup::apply_fix(&kind, &target)
}

/// Play the shutdown sound, then exit (off the UI thread so the sound can finish).
fn quit_neo(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        neo_voice::sfx::goodbye();
        app.exit(0);
    });
}

/// Quit Neo completely (the window's close button only hides it, unless Settings says otherwise).
#[tauri::command]
fn quit_app(app: AppHandle) {
    tracing::info!("quit from settings");
    quit_neo(&app);
}

/// Restart Neo (for voice changes, which load at start-up).
#[tauri::command]
fn restart_app(app: AppHandle) {
    // Not `app.restart()`: a copy started that way would join this one's process job and be
    // ended with it, and would start before this one let go of the single-instance lock. So:
    // a detached helper waits ~2 s, then starts Neo again.
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        use std::os::windows::process::CommandExt;
        let r = std::process::Command::new("cmd")
            .arg("/C")
            .raw_arg(format!(
                r#"ping -n 3 127.0.0.1 >nul & start "" "{}""#,
                exe.display()
            ))
            .creation_flags(0x0100_0000 | 0x0800_0000) // outside the job, no window
            .spawn();
        tracing::info!(ok = r.is_ok(), "restarting");
    }
    app.exit(0);
}

/// Health report from the page (frame rate, frames received), logged for headless checks.
#[tauri::command]
fn orb_status(fps: f64, frames: u64, points: u32, renderer: String) {
    tracing::info!(fps, frames, points, renderer = %renderer, "orb status");
}

fn set_actions(app: &AppHandle, actions: &ActionsSwitch, on: bool) -> Result<bool, String> {
    actions
        .set(on)
        .map_err(|e| format!("couldn't save the setting: {e}"))?;
    if let Some(t) = app.try_state::<TrayActions>() {
        let _ = t.0.set_checked(on);
    }
    tracing::info!(on, "actions switch");
    let _ = app.emit(EV, json!({ "kind": "actions", "on": on }));
    Ok(on)
}

/// Confirmation cards in the window for tier 2-3 actions. No answer in 30 s = no.
struct UiConfirmer {
    app: AppHandle,
    pending: Arc<Pending>,
}

#[async_trait]
impl Confirmer for UiConfirmer {
    async fn confirm(&self, tool: &str, tier: Tier, summary: &str, ask_once: bool) -> Approval {
        self.confirm_why(tool, tier, summary, ask_once, &Default::default())
            .await
    }

    async fn confirm_why(
        &self,
        tool: &str,
        tier: Tier,
        summary: &str,
        ask_once: bool,
        why: &neo_skills::executor::ConfirmWhy,
    ) -> Approval {
        let id = self.pending.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.waiting.lock().unwrap().insert(id, tx);
        show_main(&self.app);
        let _ = self.app.emit(
            EV,
            json!({ "kind": "confirm", "id": id, "tool": tool, "tier": tier as u8,
                    "summary": summary, "askOnce": ask_once, "expiresMs": 30_000,
                    "group": why.group.map(|g| g.0), "groupLabel": why.group.map(|g| g.1),
                    "canAllow": why.can_allow, "untrusted": why.untrusted }),
        );
        let answer = tokio::time::timeout(Duration::from_secs(30), rx).await;
        self.pending.waiting.lock().unwrap().remove(&id);
        let _ = self
            .app
            .emit(EV, json!({ "kind": "confirmDone", "id": id }));
        match answer {
            Ok(Ok(a)) => a,
            _ => Approval::Denied,
        }
    }
}

fn state_from(n: u8) -> NeoState {
    match n {
        1 => NeoState::Listening,
        2 => NeoState::Thinking,
        3 => NeoState::Speaking,
        4 => NeoState::Acting,
        5 => NeoState::Error,
        _ => NeoState::Idle,
    }
}

/// Status line for the page (also replayed on reload).
fn status(app: &AppHandle, slot: &Mutex<serde_json::Value>, v: serde_json::Value) {
    *slot.lock().unwrap() = v.clone();
    let _ = app.emit(EV, v);
}

/// Build the agent and speech engines, then run the voice loop until the app exits.
#[allow(clippy::too_many_arguments)]
fn run_voice(
    app: AppHandle,
    cfg: NeoConfig,
    audio: neo_voice::live::LiveAudio,
    capture: tokio::sync::mpsc::Receiver<neo_voice::CaptureEvent>,
    state: Arc<AtomicU8>,
    actions: ActionsSwitch,
    pending: Arc<Pending>,
    engines_slot: Arc<Mutex<serde_json::Value>>,
    stop: Arc<AtomicBool>,
    ambient: (Arc<AtomicBool>, Arc<std::sync::atomic::AtomicU64>),
    requests: (
        tokio::sync::mpsc::UnboundedSender<String>,
        tokio::sync::mpsc::UnboundedReceiver<String>,
    ),
) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("voice runtime");
    rt.block_on(async move {
        status(
            &app,
            &engines_slot,
            json!({ "kind": "engines", "text": "starting speech engines…" }),
        );
        {
            let cfg = cfg.clone();
            tokio::spawn(async move {
                let c = cfg.clone();
                let _ = tokio::task::spawn_blocking(move || neo_app::ensure_ollama(&c)).await;
                match neo_app::warm_model(&cfg).await {
                    Ok(d) => tracing::info!(ms = d.as_millis() as u64, model = %cfg.llm.fast_model, "model warm"),
                    Err(e) => tracing::warn!("model warm-up failed: {e}"),
                }
            });
        }
        let bus = EventBus::default();
        let confirmer = Arc::new(UiConfirmer {
            app: app.clone(),
            pending,
        });
        let agent = match neo_app::build_agent(&cfg, &bus, confirmer, actions, false) {
            Ok((agent, _exec)) => agent,
            Err(e) => {
                status(&app, &engines_slot, json!({ "kind": "engines", "error": format!("{e:#}") }));
                return;
            }
        };
        let cfg2 = cfg.clone();
        let engines = match tokio::task::spawn_blocking(move || neo_app::speech_engines(&cfg2)).await {
            Ok(Ok(e)) => e,
            Ok(Err(e)) => {
                status(&app, &engines_slot, json!({ "kind": "engines", "error": format!("{e:#}") }));
                return;
            }
            Err(e) => {
                status(&app, &engines_slot, json!({ "kind": "engines", "error": e.to_string() }));
                return;
            }
        };
        tracing::info!(stt = engines.stt.name(), tts = engines.tts.name(), ms = engines.ready_ms as u64, "speech engines ready");
        status(
            &app,
            &engines_slot,
            json!({ "kind": "engines", "stt": engines.stt.name(), "tts": engines.tts.name(), "hint": engines.hint }),
        );
        {
            // Live screen / camera awareness (off unless switched on in Settings).
            let busy_state = state.clone();
            let live_app = app.clone();
            neo_app::live::spawn(
                cfg.clone(),
                move || matches!(busy_state.load(Ordering::Relaxed), 2 | 3), // thinking, speaking
                move |screen, camera| {
                    tracing::info!(screen, camera, "live awareness");
                    let _ = live_app.emit(EV, json!({ "kind": "live", "screen": screen, "camera": camera }));
                },
            );
        }
        let (request, requested) = requests;
        {
            let app = app.clone();
            let say = request.clone();
            neo_app::spawn_scheduler(cfg.data_dir.clone(), move |d| {
                show_main(&app);
                let text = if d.kind == neo_skills::builtin::schedule::Kind::Alarm {
                    neo_voice::sfx::alarm();
                    format!("Alarm {} Say stop, or snooze.", d.label)
                } else {
                    d.label.clone()
                };
                let _ = app.emit(EV, json!({ "kind": "notice", "icon": "alarm-clock", "text": text }));
                let _ = say.send(format!("{}{}", neo_agent::SAY_MARK, neo_app::due_words(&d)));
            });
        }
        {
            let app = app.clone();
            neo_app::spawn_routines(cfg.data_dir.clone(), move |name| {
                tracing::info!(%name, "routine is due");
                let _ = app.emit(EV, json!({ "kind": "notice", "text": format!("Routine: {name}") }));
                let _ = request.send(format!("{}{name}", neo_agent::routines::MARK));
            });
        }

        let audio = Arc::new(audio);
        neo_voice::sfx::register_out(audio.clone(), ambient.0.clone());
        let voice = VoiceLoop::new(agent, engines.stt, engines.tts, audio, bus)
            .with_stop_flag(stop)
            .with_requests(requested)
            .with_ambient(ambient.0, ambient.1)
            .with_greeting("Neo is ready.")
            .with_wake_phrase(neo_app::VoiceSettings::load(&cfg.data_dir).wake_phrase);
        {
            let mut rx = voice.ui_bus().subscribe();
            let app = app.clone();
            tokio::spawn(async move {
                while let Ok(ev) = rx.recv().await {
                    let msg = match ev {
                        NeoEvent::State { state: s } => {
                            state.store(s as u8, Ordering::Relaxed);
                            continue;
                        }
                        NeoEvent::Transcript { text, .. } => json!({ "kind": "heard", "text": text }),
                        NeoEvent::Clause { text } => json!({ "kind": "said", "text": text }),
                        NeoEvent::ToolStart { id, name, args_preview } => {
                            json!({ "kind": "toolstart", "id": id.to_string(), "name": name, "text": args_preview })
                        }
                        NeoEvent::ToolEnd { id, ok, summary } => {
                            json!({ "kind": "tool", "id": id.to_string(), "ok": ok, "text": summary.lines().next().unwrap_or("") })
                        }
                        NeoEvent::Notice(n) => json!({ "kind": "notice", "text": n.text }),
                        NeoEvent::Awake { awake } => {
                            AWAKE.store(awake, Ordering::Relaxed);
                            json!({ "kind": "awake", "awake": awake })
                        }
                        _ => continue,
                    };
                    let _ = app.emit(EV, msg);
                }
            });
        }
        voice.run(capture, CancellationToken::new()).await;
    });
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn toggle_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            show_main(app);
        }
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,neo_desktop=info".into()),
        )
        .init();

    // Everything Neo starts ends when Neo ends (voice engine, PC helper, Ollama, web view).
    let in_job = neo_audio::os::kill_children_on_exit();
    tracing::info!(in_job, "child processes end with Neo");

    // Neo sits behind other windows by design: tell Windows not to slow it down there.
    let unthrottled = neo_audio::os::keep_awake_in_background();
    tracing::info!(unthrottled, "background power throttling off");

    // Started by Windows at sign-in: stay in the tray.
    let at_startup = std::env::args().any(|a| a == neo_app::autostart::STARTUP_ARG);

    let cfg = NeoConfig::load(None).unwrap_or_else(|e| {
        tracing::warn!("config: {e}; using defaults");
        NeoConfig::default()
    });
    let _ = std::fs::create_dir_all(&cfg.data_dir);
    let actions = ActionsSwitch::persistent(&cfg.data_dir);

    // Audio first: the orb needs the meter even while the speech engines are still starting.
    let subscriber: Subscriber = Arc::new(Mutex::new(None));
    let state = Arc::new(AtomicU8::new(0));
    let make_tap = || -> neo_voice::live::AudioTap {
        let subscriber = subscriber.clone();
        let state = state.clone();
        let mut meter = MeterTap::default();
        Box::new(move |mic, out| {
            let st = state_from(state.load(Ordering::Relaxed));
            meter.push(mic, out, st, |bytes| {
                let mut slot = subscriber.lock().unwrap();
                if let Some(ch) = slot.as_ref()
                    && ch.send(InvokeResponseBody::Raw(bytes.to_vec())).is_err()
                {
                    *slot = None; // the page went away
                }
            });
        })
    };
    let mut audio = neo_voice::live::start_tapped(Some(make_tap())).map_err(|e| e.to_string());
    if at_startup {
        // Right after sign-in the sound devices may not be there yet.
        for _ in 0..15 {
            let Err(e) = &audio else { break };
            tracing::info!("waiting for the sound devices: {e}");
            std::thread::sleep(Duration::from_secs(2));
            audio = neo_voice::live::start_tapped(Some(make_tap())).map_err(|e| e.to_string());
        }
    }
    let (mic, voice_parts) = match audio {
        Ok((audio, capture)) => {
            tracing::info!(mic = %audio.mic_name, speakers = %audio.speaker_name, "audio up");
            (
                Ok((audio.mic_name.clone(), audio.speaker_name.clone())),
                Some((audio, capture)),
            )
        }
        Err(e) => {
            tracing::warn!("audio unavailable: {e}");
            (Err(e), None)
        }
    };

    let half_duplex = voice_parts.as_ref().map(|(audio, _)| {
        let flag = audio.half_duplex_flag();
        let interrupt = neo_app::settings::read(&cfg.data_dir)["interrupt"]
            .as_bool()
            .unwrap_or(false);
        flag.store(!interrupt, Ordering::Relaxed);
        flag
    });
    let stop = Arc::new(AtomicBool::new(false));
    let sfx_on = Arc::new(AtomicBool::new(neo_app::settings::sounds_on(&cfg.data_dir)));
    let chatter = Arc::new(std::sync::atomic::AtomicU64::new(
        neo_voice::sfx::chatter_level_secs(&neo_app::settings::chatter_level(&cfg.data_dir)),
    ));
    let exit_cfg = cfg.clone();
    let confirms = Arc::new(Pending::default());
    let stop_key = {
        let (stop, confirms) = (stop.clone(), confirms.clone());
        hotkey::start(move || {
            tracing::info!("stop shortcut");
            stop.store(true, Ordering::Release);
            confirms.waiting.lock().unwrap().clear(); // a question left open means no
        })
    };
    let wanted_key = neo_app::settings::stop_key(&cfg.data_dir);
    let stop_key_error = match &stop_key {
        Some(k) => k.set(&wanted_key).err(),
        None => Some("the shortcut isn't available".to_string()),
    };
    tracing::info!(key = %wanted_key, error = stop_key_error.as_deref().unwrap_or("none"), "stop shortcut");
    let engines = Arc::new(Mutex::new(serde_json::Value::Null));
    let (request_tx, request_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let requests = (request_tx.clone(), request_rx);
    let voice_parts = Mutex::new(voice_parts.map(|(audio, capture)| (audio, capture, requests)));
    tauri::Builder::default()
        // A second launch (double-clicking the shortcut again) just shows the running Neo: two
        // copies would fight over the microphone.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|a| a == neo_app::autostart::STARTUP_ARG) {
                return; // Windows starting Neo at sign-in: no window
            }
            tracing::info!("already running: showing the window");
            show_main(app);
        }))
        .manage(Shell {
            mic,
            subscriber,
            actions: actions.clone(),
            confirms: confirms.clone(),
            engines: engines.clone(),
            cfg: cfg.clone(),
            stop: stop.clone(),
            sfx_on: sfx_on.clone(),
            chatter: chatter.clone(),
            half_duplex,
            stop_key,
            stop_key_error: Mutex::new(stop_key_error),
            requests: request_tx,
        })
        .invoke_handler(tauri::generate_handler![
            engine_info,
            meter_stream,
            actions_set,
            confirm_answer,
            orb_status,
            settings_get,
            settings_set,
            permission_set,
            stop_speaking,
            sound_preview,
            conversations_forget,
            routines_get,
            routine_save,
            routine_delete,
            routine_run,
            reminder_delete,
            checkup_run,
            checkup_fix,
            restart_app,
            quit_app
        ])
        .setup(move |app| {
            let toggle = MenuItem::with_id(app, "toggle", "Show / hide Neo", true, None::<&str>)?;
            let act = CheckMenuItem::with_id(
                app,
                "actions",
                "Actions (let Neo do things)",
                true,
                actions.is_on(),
                None::<&str>,
            )?;
            let quit = MenuItem::with_id(app, "quit", "Quit Neo", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle, &act, &quit])?;
            app.manage(TrayActions(act));
            let tray_actions = actions.clone();
            let mut tray = TrayIconBuilder::with_id("neo")
                .tooltip("Neo")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "toggle" => toggle_main(app),
                    "actions" => {
                        let _ = set_actions(app, &tray_actions, !tray_actions.is_on());
                    }
                    "quit" => {
                        tracing::info!("quit from tray");
                        quit_neo(app)
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            if !at_startup {
                show_main(app.handle());
            }

            if let Some((audio, capture, requests)) = voice_parts.lock().unwrap().take() {
                let app = app.handle().clone();
                let (actions, confirms, engines, stop) = (
                    actions.clone(),
                    confirms.clone(),
                    engines.clone(),
                    stop.clone(),
                );
                let ambient = (sfx_on.clone(), chatter.clone());
                std::thread::Builder::new()
                    .name("neo-voice-loop".into())
                    .spawn(move || {
                        run_voice(
                            app, cfg, audio, capture, state, actions, confirms, engines, stop,
                            ambient, requests,
                        )
                    })?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing hides to the tray; the assistant keeps running (quit from the tray).
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                let app = window.app_handle();
                let quit = app
                    .try_state::<Shell>()
                    .map(|s| neo_app::settings::quit_on_close(&s.cfg.data_dir))
                    .unwrap_or(false);
                if quit {
                    tracing::info!("quit: window closed (Settings: closing quits Neo)");
                    quit_neo(app);
                } else {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building Neo")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                // Free the GPU/RAM: unload the models. The processes Neo started end with it.
                neo_app::shutdown(&exit_cfg);
            }
        });
}

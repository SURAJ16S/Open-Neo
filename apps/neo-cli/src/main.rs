//! `neo`: a text REPL over Neo's brain. The voice pipeline and desktop UI plug into the same
//! `Agent` + `EventBus` later; this is the plan's "headless/CLI for testing" app (§15.1).
//!
//! Usage:
//!   neo                       interactive chat
//!   neo --once "open chrome"  one turn, then exit
//!   neo --doctor              check the model server, models, data dir and audit chain
//!   neo --dry-run             tools report what they would do without side effects
//!   neo --devices | --beep | --mic SECS   audio checks (devices, tone + barge-in flush, live mic + VAD)
//!   neo --voice               talk to Neo (mic + speakers, offline Windows speech for now)
//!   neo --orb [PORT]          orb visualizer at http://127.0.0.1:7777 fed by the live mic
//!   neo --actions on|off      let Neo act (open apps, timers, notes, files) or only talk; saved

mod audio_cmds;
mod orb;
mod voice_cmd;

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use neo_agent::{Agent, TurnPath};
use neo_core::{EventBus, NeoConfig, NeoEvent, Tier};
use neo_llm::{CancellationToken, OllamaLlm};
use neo_security::AuditLog;
use neo_skills::{ActionsSwitch, Approval, Confirmer, builtin};
use tokio::sync::{Mutex, mpsc};

struct Args {
    once: Option<String>,
    doctor: bool,
    dry_run: bool,
    config: Option<PathBuf>,
    audio: Option<AudioCmd>,
    voice: bool,
    actions: Option<bool>,
}

enum AudioCmd {
    Devices,
    Beep,
    Mic(u64),
    Orb(u16),
}

fn parse_args() -> Result<Args> {
    let mut a = Args {
        once: None,
        doctor: false,
        dry_run: false,
        config: None,
        audio: None,
        voice: false,
        actions: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--once" => a.once = Some(it.next().context("--once needs text")?),
            "--doctor" => a.doctor = true,
            "--dry-run" => a.dry_run = true,
            "--devices" => a.audio = Some(AudioCmd::Devices),
            "--voice" => a.voice = true,
            "--actions" => {
                a.actions = Some(match it.next().as_deref() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => anyhow::bail!("--actions takes on or off"),
                })
            }
            "--orb" => {
                let port = match it.next() {
                    Some(n) => n.parse().context("--orb takes a port number")?,
                    None => 7777,
                };
                a.audio = Some(AudioCmd::Orb(port));
            }
            "--beep" => a.audio = Some(AudioCmd::Beep),
            "--mic" => {
                let secs = match it.next() {
                    Some(n) => n.parse().context("--mic takes a number of seconds")?,
                    None => 15,
                };
                a.audio = Some(AudioCmd::Mic(secs));
            }
            "--config" => a.config = Some(it.next().context("--config needs a path")?.into()),
            "-h" | "--help" => {
                println!(
                    "neo [--once TEXT] [--doctor] [--dry-run] [--config FILE] [--voice] [--actions on|off] [--devices | --beep | --mic SECS | --orb PORT]"
                );
                std::process::exit(0);
            }
            other => anyhow::bail!("unknown argument `{other}` (try --help)"),
        }
    }
    Ok(a)
}

/// Shared stdin line source so the REPL and confirmation prompts never fight over input.
type Lines = Arc<Mutex<mpsc::Receiver<String>>>;

fn spawn_stdin() -> Lines {
    let (tx, rx) = mpsc::channel(16);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.blocking_send(line.trim_end().to_string()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    Arc::new(Mutex::new(rx))
}

struct StdinConfirmer {
    lines: Option<Lines>,
}

#[async_trait]
impl Confirmer for StdinConfirmer {
    async fn confirm(&self, tool: &str, tier: Tier, summary: &str, ask_once: bool) -> Approval {
        let Some(lines) = &self.lines else {
            println!(
                "\n  {tool} needs confirmation (tier {}), declined in --once mode.",
                tier as u8
            );
            return Approval::Denied;
        };
        let opts = if ask_once {
            "[y]es / [a]lways / [n]o"
        } else {
            "[y]es / [n]o"
        };
        print!(
            "\n  Confirm (tier {}): {summary}\n     {opts} > ",
            tier as u8
        );
        let _ = std::io::stdout().flush();
        let answer =
            match tokio::time::timeout(Duration::from_secs(60), lines.lock().await.recv()).await {
                Ok(Some(l)) => l.trim().to_lowercase(),
                _ => String::new(),
            };
        match answer.as_str() {
            "y" | "yes" => Approval::Approved { remember: false },
            "a" | "always" if ask_once => Approval::Approved { remember: true },
            _ => {
                println!("     declined.");
                Approval::Denied
            }
        }
    }
}

/// Print streamed tokens and tool activity as they happen.
fn spawn_printer(bus: &EventBus) {
    let mut rx = bus.subscribe();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            match ev {
                NeoEvent::Token { text } => {
                    print!("{text}");
                    let _ = std::io::stdout().flush();
                }
                NeoEvent::ToolStart {
                    name, args_preview, ..
                } => println!("\n  ▸ {name} {args_preview}"),
                NeoEvent::ToolEnd { ok, summary, .. } => {
                    let first = summary.lines().next().unwrap_or("");
                    println!("  {} {first}", if ok { "✓" } else { "✗" });
                }
                _ => {}
            }
        }
    });
}

async fn doctor(cfg: &NeoConfig, llm: &OllamaLlm, audit: &AuditLog) -> bool {
    let mut ok = true;
    println!("Neo doctor");
    println!("  data dir     {}", cfg.data_dir.display());
    match audit.verify() {
        Ok(n) => println!("  audit chain  ✓ {n} entries, intact"),
        Err(e) => {
            ok = false;
            println!("  audit chain  ✗ {e}");
        }
    }
    match llm.list_models().await {
        Ok(models) => {
            println!(
                "  model server ✓ {} ({} models installed)",
                cfg.llm.base_url,
                models.len()
            );
            for (role, m) in [("fast", &cfg.llm.fast_model), ("main", &cfg.llm.main_model)] {
                let have = models
                    .iter()
                    .any(|x| x == m || x.strip_suffix(":latest") == Some(m.as_str()));
                if have {
                    println!("  {role} model   ✓ {m}");
                } else {
                    ok &= role != "fast";
                    println!("  {role} model   ✗ {m} not installed → run: ollama pull {m}");
                }
            }
        }
        Err(e) => {
            ok = false;
            println!("  model server ✗ {e}\n               → start Ollama, or set NEO_LLM_URL");
        }
    }
    ok
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("NEO_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args = parse_args()?;
    if let Some(cmd) = &args.audio {
        return match cmd {
            AudioCmd::Devices => audio_cmds::devices(),
            AudioCmd::Beep => audio_cmds::beep(),
            AudioCmd::Mic(secs) => audio_cmds::mic(*secs),
            AudioCmd::Orb(port) => orb::run(*port),
        };
    }
    let cfg_path = args.config.clone().unwrap_or_else(NeoConfig::default_path);
    let cfg = NeoConfig::load(Some(&cfg_path))?;
    std::fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("creating {}", cfg.data_dir.display()))?;

    let audit =
        AuditLog::open(cfg.data_dir.join("audit.jsonl")).context("opening the audit log")?;
    let llm = OllamaLlm::new(
        &cfg.llm.base_url,
        &cfg.llm.keep_alive,
        Duration::from_millis(cfg.llm.request_timeout_ms),
    );

    if args.doctor {
        let ok = doctor(&cfg, &llm, &audit).await;
        std::process::exit(if ok { 0 } else { 1 });
    }

    let actions = ActionsSwitch::persistent(&cfg.data_dir);
    if let Some(on) = args.actions {
        actions.set(on).context("saving the Actions setting")?;
        if args.once.is_none() && !args.voice {
            println!("{}", actions_line(&actions));
            return Ok(());
        }
    }
    drop(audit);

    let interactive = args.once.is_none();
    let lines = interactive.then(spawn_stdin);
    let bus = EventBus::default();
    let (mut agent, exec) = neo_app::build_agent(
        &cfg,
        &bus,
        Arc::new(StdinConfirmer {
            lines: lines.clone(),
        }),
        actions.clone(),
        args.dry_run,
    )?;
    if args.voice {
        // Warm the fast model while the speech engines start, so the first question is quick.
        {
            let cfg = cfg.clone();
            let model = cfg.llm.fast_model.clone();
            tokio::spawn(async move {
                match neo_app::warm_model(&cfg).await {
                    Ok(d) => println!(
                        "  \x1b[2mmodel {model} loaded in {} ms\x1b[0m",
                        d.as_millis()
                    ),
                    Err(e) => println!("  ! {e}"),
                }
            });
        }
        spawn_scheduler(&cfg);
        println!("{}", actions_line(&actions));
        return voice_cmd::run(&cfg, agent, bus).await;
    }
    spawn_printer(&bus);

    if let Some(text) = args.once {
        return run_turn(&mut agent, &text).await;
    }

    spawn_scheduler(&cfg);
    println!("{}", actions_line(&actions));
    let lines = lines.expect("interactive mode has stdin");
    println!(
        "Neo (text mode). Models: {} / {}. Type /help for commands, Ctrl+C stops a reply.",
        cfg.llm.fast_model, cfg.llm.main_model
    );
    loop {
        print!("\nyou › ");
        let _ = std::io::stdout().flush();
        let Some(line) = lines.lock().await.recv().await else {
            break;
        };
        let line = line.trim();
        match line {
            "" => continue,
            "/quit" | "/exit" => break,
            "/help" => println!("/tools  /actions on|off  /profile  /audit  /undo  /clear  /quit"),
            "/actions" => println!("{}", actions_line(&actions)),
            "/actions on" | "/actions off" => {
                if let Err(e) = actions.set(line.ends_with("on")) {
                    println!("  ✗ couldn't save the setting: {e}");
                }
                println!("{}", actions_line(&actions));
            }
            "/tools" => {
                for s in exec.registry().specs() {
                    println!("  [{}] {:<16} {}", s.tier as u8, s.name, s.description);
                }
            }
            "/profile" => println!("{:#?}", builtin::load_profile(&cfg.data_dir)),
            "/audit" => match exec.verify_audit() {
                Ok(n) => println!(
                    "audit chain intact: {n} entries in {}",
                    cfg.data_dir.join("audit.jsonl").display()
                ),
                Err(e) => println!("AUDIT PROBLEM: {e}"),
            },
            "/undo" => println!("{}", exec.undo_last().await.unwrap_or_else(|e| e)),
            "/clear" => {
                agent.clear_history();
                println!("conversation cleared");
            }
            text => {
                if let Err(e) = run_turn(&mut agent, text).await {
                    println!("\n  ✗ {e:#}");
                }
            }
        }
    }
    Ok(())
}

async fn run_turn(agent: &mut Agent, text: &str) -> Result<()> {
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    let guard = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            c.cancel();
        }
    });
    print!("neo › ");
    let _ = std::io::stdout().flush();
    let result = agent.turn(text, cancel).await;
    guard.abort();
    let out = result?;
    match &out.path {
        // Fast-path replies don't stream tokens, so print them here.
        // Fast-path replies don't stream; skip them when the tool line already said the same.
        TurnPath::T0 if out.tools.iter().any(|t| t.summary == out.reply) => {}
        TurnPath::T0 => println!("{}", out.reply),
        TurnPath::Cancelled => println!("\n  (stopped)"),
        TurnPath::Llm(_) => println!(),
    }
    let ft = out
        .first_token_ms
        .map(|m| format!("first token {m} ms, "))
        .unwrap_or_default();
    let model = match &out.path {
        TurnPath::Llm(m) => m.as_str(),
        TurnPath::T0 => "T0 rules",
        TurnPath::Cancelled => "cancelled",
    };
    println!("  · {model} · {ft}total {} ms", out.total_ms);
    Ok(())
}

fn actions_line(a: &ActionsSwitch) -> String {
    if a.is_on() {
        "Actions: ON. Neo can open apps, set timers and reminders, save notes and handle files \
         (risky steps still ask first). Turn off: /actions off or neo --actions off"
            .into()
    } else {
        "Actions: OFF. Neo only talks and answers; it won't do anything on this PC. \
         Turn on: /actions on or neo --actions on"
            .into()
    }
}

/// Fire due timers/reminders (they persist across restarts).
fn spawn_scheduler(cfg: &NeoConfig) {
    neo_app::spawn_scheduler(cfg.data_dir.clone(), |d| {
        println!("\n  {:?}: {}\x07", d.kind, d.label);
    });
}

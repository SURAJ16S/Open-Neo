//! `neo --voice`: talk to Neo. Live mic + speakers, Whisper (when its model is installed) or the
//! Windows recognizer for hearing, the Windows voice for speaking; same agent and tools as text mode.

use std::io::Write;
use std::sync::Arc;

use anyhow::{Context, Result};
use neo_agent::Agent;
use neo_core::{EventBus, NeoConfig, NeoEvent, NeoState};
use neo_llm::CancellationToken;
use neo_voice::VoiceLoop;

pub async fn run(cfg: &NeoConfig, agent: Agent, bus: EventBus) -> Result<()> {
    let (audio, capture) = neo_voice::live::start().context("opening mic and speakers")?;
    println!(
        "Mic: {}  ·  Speakers: {}",
        audio.mic_name, audio.speaker_name
    );
    print!("Starting speech engines… ");
    let _ = std::io::stdout().flush();
    let cfg2 = cfg.clone();
    let engines = tokio::task::spawn_blocking(move || neo_app::speech_engines(&cfg2)).await??;
    println!(
        "ready in {} ms (hearing: {}, voice: {})",
        engines.ready_ms,
        engines.stt.name(),
        engines.tts.name()
    );
    if let Some(h) = &engines.hint {
        println!("  \x1b[33m{h}\x1b[0m");
    }
    let voice = VoiceLoop::new(agent, engines.stt, engines.tts, Arc::new(audio), bus)
        .with_greeting("Neo is ready.")
        .with_wake_phrase(
            neo_app::VoiceSettings::load(&cfg.data_dir)
                .wake_phrase
                .clone(),
        );
    print_events(voice.ui_bus());
    println!("Neo is listening. Speak naturally; talk over Neo to interrupt. Ctrl+C to quit.");

    let shutdown = CancellationToken::new();
    {
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
        });
    }
    voice.run(capture, shutdown).await;
    println!("\nbye");
    Ok(())
}

fn print_events(bus: EventBus) {
    let mut rx = bus.subscribe();
    tokio::spawn(async move {
        let mut last = NeoState::Idle;
        while let Ok(ev) = rx.recv().await {
            match ev {
                NeoEvent::State { state } if state != last => {
                    last = state;
                    let label = match state {
                        NeoState::Idle => "○ ready",
                        NeoState::Listening => "● listening…",
                        NeoState::Thinking => "◌ thinking…",
                        NeoState::Speaking => "◉ speaking",
                        NeoState::Acting => "▸ acting",
                        NeoState::Error => "✗ error",
                    };
                    println!("  \x1b[2m{label}\x1b[0m");
                }
                NeoEvent::Transcript { text, .. } => println!("you › {text}"),
                NeoEvent::Clause { text } => println!("neo › {text}"),
                NeoEvent::ToolEnd { ok, summary, .. } => {
                    println!("  {} {summary}", if ok { "✓" } else { "✗" })
                }
                NeoEvent::Latency { stage, ms } => {
                    let name = match stage.as_str() {
                        "stt" => "speech → text",
                        "end_of_speech_to_audio" => "end of speech → first audio",
                        "barge_in" => "barge-in → silence",
                        _ => continue,
                    };
                    println!("  \x1b[2m{name}: {ms} ms\x1b[0m");
                }
                NeoEvent::Notice(n) => println!("  ! {}", n.text),
                NeoEvent::Awake { awake: false } => {
                    println!("  \x1b[2masleep: say \"Hello Neo\" to wake me\x1b[0m")
                }
                NeoEvent::Awake { awake: true } => println!("  \x1b[2mawake\x1b[0m"),
                _ => {}
            }
            let _ = std::io::stdout().flush();
        }
    });
}

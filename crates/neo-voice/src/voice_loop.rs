//! The conversation loop. Owns the agent; reacts to capture events, runs STT, streams the
//! agent's clauses through TTS into the speaker, and handles barge-in.
//!
//! Barge-in (plan §5.2, MVP story 3): when the user starts talking while Neo is thinking or
//! speaking, the speaker is flushed, the turn's cancellation token fires, and the
//! generation counter moves on so any clause still in flight from the old turn is dropped.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_agent::{Agent, AgentError, TurnOutcome};
use neo_core::{EventBus, NeoEvent, NeoState};
use neo_llm::{CancellationToken, LlmError};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::{CaptureEvent, Stt, Tts, VoiceError};

/// Where speech goes. Implemented by the live speaker and by test fakes.
pub trait AudioOut: Send + Sync {
    /// Queue mono samples at `rate` behind whatever is already playing.
    fn play(&self, pcm: Vec<f32>, rate: u32);
    /// Drop everything queued, now.
    fn flush(&self);
    fn is_playing(&self) -> bool;
}

/// What Neo says on its own when it has been quiet for a while: a friendly remark, or a quick
/// gaming or cybersecurity question. `[idle]` marks it as Neo's own prompt (not the user's).
fn chatter_prompt(n: u64) -> String {
    let topic = match n % 3 {
        0 => {
            "Say one short, warm, casual thing, like a friend sitting nearby: a light remark, a quick check-in on how they are doing, or a tiny joke."
        }
        1 => {
            "Ask the user ONE fun video-game trivia question (any era or genre; vary the game and the difficulty)."
        }
        _ => {
            "Ask the user ONE cybersecurity question (phishing, passwords, encryption, malware types, networking basics, famous incidents, safe habits), beginner to medium difficulty."
        }
    };
    format!(
        "[idle] You and the user have been quiet for a while. {topic} One or two sentences, friendly and natural. If you asked a question, do not reveal the answer: wait for their reply, then say whether they were right and give the answer in one line. Do not use tools. Variation seed: {n}."
    )
}

fn random_u64() -> u64 {
    let mut x = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
        | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

pub struct VoiceLoop {
    agent: Agent,
    stt: Arc<Mutex<Box<dyn Stt>>>,
    tts: Arc<Mutex<Box<dyn Tts>>>,
    out: Arc<dyn AudioOut>,
    /// The agent's bus (clauses, tools, transcripts come from here).
    bus: EventBus,
    /// What the UI should listen to: everything from the agent except its own Idle/Thinking
    /// guesses, plus the loop's authoritative voice states and latencies.
    ui: EventBus,
    greeting: Option<String>,
    /// Sleep until this phrase is heard (None = always awake).
    wake_phrase: Option<String>,
    /// Set from the UI's Stop button: stop speaking now.
    stop: Arc<AtomicBool>,
    /// Turns asked for by the app, not by speech (a routine whose time has come).
    requests: Option<mpsc::UnboundedReceiver<String>>,
    /// Sound effects on/off (Settings).
    sfx_on: Arc<AtomicBool>,
    /// Seconds of quiet before Neo speaks up on its own; 0 = never (Settings).
    chatter: Arc<AtomicU64>,
}

/// What Neo says when told to sleep.
pub const SLEEP_REPLY: &str = "Going to sleep. Say hello Neo when you need me.";

/// How long after Neo's speaker goes quiet a matching transcript still counts as its echo.
const ECHO_WINDOW: Duration = Duration::from_secs(4);

/// Silence after a question before Neo says it is thinking, and before it says it is still busy.
const THINKING_AFTER: Duration = Duration::from_millis(1400);
const STILL_BUSY_AFTER: Duration = Duration::from_secs(9);
/// Speech this soon after a turn began is the user carrying on, not a new request.
const CARRYING_ON: Duration = Duration::from_millis(1500);

/// Words heard but not acted on yet: the sentence sounds unfinished, or the user carried on
/// talking before Neo had said or done anything about it.
struct Held {
    text: String,
    until: Instant,
    /// Taken back from a turn that had already started.
    from_turn: bool,
    pieces: u32,
}

enum Spoken {
    Played { epoch: u64 },
    Skipped,
    Failed(VoiceError),
}

type TurnFuture = Pin<Box<dyn Future<Output = (Agent, Result<TurnOutcome, AgentError>)>>>;

/// What to say when a turn fails, so voice-only users aren't left in silence.
fn spoken_error(e: &AgentError) -> Option<&'static str> {
    match e {
        AgentError::Llm(LlmError::Cancelled) => None,
        AgentError::Llm(LlmError::ModelMissing(_)) => {
            Some("I can't answer that yet. My language model isn't installed.")
        }
        AgentError::Llm(LlmError::Unreachable { .. }) => {
            Some("I can't reach my language model right now.")
        }
        _ => Some("Sorry, something went wrong with that."),
    }
}

impl VoiceLoop {
    pub fn new(
        agent: Agent,
        stt: Box<dyn Stt>,
        tts: Box<dyn Tts>,
        out: Arc<dyn AudioOut>,
        bus: EventBus,
    ) -> Self {
        Self {
            agent,
            stt: Arc::new(Mutex::new(stt)),
            tts: Arc::new(Mutex::new(tts)),
            out,
            bus,
            ui: EventBus::default(),
            greeting: None,
            wake_phrase: None,
            stop: Arc::new(AtomicBool::new(false)),
            requests: None,
            sfx_on: Arc::new(AtomicBool::new(false)),
            chatter: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Use this flag as the stop switch (so the UI can hold it before the loop exists).
    pub fn with_stop_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.stop = flag;
        self
    }

    /// Run these as turns, one at a time, whenever Neo is free (awake or asleep).
    pub fn with_requests(mut self, rx: mpsc::UnboundedReceiver<String>) -> Self {
        self.requests = Some(rx);
        self
    }

    /// Switches for the system sounds and the idle chatter (seconds of quiet; 0 = off).
    pub fn with_ambient(mut self, sfx_on: Arc<AtomicBool>, chatter: Arc<AtomicU64>) -> Self {
        self.sfx_on = sfx_on;
        self.chatter = chatter;
        self
    }

    /// A flag the UI sets to make Neo stop talking immediately (the Stop button, Esc).
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// Start asleep and wake on this phrase (e.g. "hello neo"); until then speech is ignored.
    /// Once awake Neo stays awake until told "go to sleep" / "goodbye Neo".
    pub fn with_wake_phrase(mut self, phrase: impl Into<String>) -> Self {
        let p = phrase.into();
        self.wake_phrase = (!p.trim().is_empty()).then_some(p);
        self
    }

    /// Say this once when the loop starts (also a quick live check of TTS and the speaker).
    pub fn with_greeting(mut self, text: impl Into<String>) -> Self {
        self.greeting = Some(text.into());
        self
    }

    /// Subscribe here (before `run`) for UI events: the orb, captions, latency readouts.
    pub fn ui_bus(&self) -> EventBus {
        self.ui.clone()
    }

    /// Run until `capture` closes or `shutdown` fires. Returns the agent for reuse.
    /// Not `Send` (the agent's turn future isn't required to be): await it, don't spawn it.
    pub async fn run(
        self,
        mut capture: mpsc::Receiver<CaptureEvent>,
        shutdown: CancellationToken,
    ) -> Agent {
        let VoiceLoop {
            agent,
            stt,
            tts,
            out,
            bus,
            ui,
            greeting,
            wake_phrase,
            stop,
            mut requests,
            sfx_on,
            chatter,
        } = self;
        let data_dir = agent.executor().ctx().data_dir.clone();
        let mut sleep_after = false; // "good night, Neo": sleep once the routine is done
        let mut awake = wake_phrase.is_none();
        ui.emit(NeoEvent::Awake { awake });
        let mut agent = Some(agent);
        let mut events = bus.subscribe();
        let state = |s: NeoState| ui.emit(NeoEvent::State { state: s });
        let latency = |stage: &str, since: Instant| {
            ui.emit(NeoEvent::Latency {
                stage: stage.into(),
                ms: since.elapsed().as_millis() as u64,
            })
        };

        // TTS worker: synthesizes clauses in order, drops stale generations, plays the rest.
        let live_epoch = Arc::new(AtomicU64::new(0));
        let (say_tx, mut say_rx) = mpsc::unbounded_channel::<(u64, String)>();
        let (spoken_tx, mut spoken_rx) = mpsc::unbounded_channel::<Spoken>();
        let worker = {
            let (live_epoch, out, tts) = (live_epoch.clone(), out.clone(), tts.clone());
            tokio::spawn(async move {
                while let Some((epoch, text)) = say_rx.recv().await {
                    let msg = if epoch != live_epoch.load(Ordering::Acquire) {
                        Spoken::Skipped
                    } else {
                        let tts = tts.clone();
                        match tokio::task::spawn_blocking(move || {
                            tts.lock().unwrap().synthesize(&text)
                        })
                        .await
                        {
                            Ok(Ok((pcm, rate))) if epoch == live_epoch.load(Ordering::Acquire) => {
                                out.play(pcm, rate);
                                Spoken::Played { epoch }
                            }
                            Ok(Ok(_)) => Spoken::Skipped,
                            Ok(Err(e)) => Spoken::Failed(e),
                            Err(e) => Spoken::Failed(VoiceError::Engine(e.to_string())),
                        }
                    };
                    if spoken_tx.send(msg).is_err() {
                        break;
                    }
                }
            })
        };

        let mut epoch = 0u64; // bumps on every barge-in
        let mut turn_epoch = 0u64; // generation the running turn belongs to
        let mut cancel = CancellationToken::new();
        let mut turn: Option<TurnFuture> = None;
        let mut stt_job: Option<JoinHandle<Result<String, VoiceError>>> = None;
        let mut queued_text: Option<String> = None;
        let mut stt_over = false; // the running transcription is of speech heard over Neo's own
        let mut pending = 0usize; // clauses sent to the worker, not yet reported back
        let mut clauses_this_turn = 0usize;
        let mut acked_this_turn = false;
        let mut said_still_busy = false;
        let mut turn_acted = false; // a tool started (or asked): the turn can't be taken back
        let mut turn_text = String::new();
        let mut dictating = false; // what is said is typed: no waiting, no chatter
        let mut turn_started = Instant::now();
        let mut held: Option<Held> = None;
        let mut user_talking: Option<Instant> = None;
        // Audio that ended while the previous piece was still being transcribed.
        let mut stt_queue: std::collections::VecDeque<Vec<f32>> = Default::default();
        let mut speaking = false;
        let mut speech_end: Option<Instant> = None;
        // What Neo said lately, and when its speaker last made sound: a transcript made only of
        // those words, right after, is Neo hearing itself.
        let mut recent_said: std::collections::VecDeque<(Instant, String)> = Default::default();
        let mut last_playing = Instant::now() - Duration::from_secs(3600);
        let mut first_audio_done = false;
        let mut tick = tokio::time::interval(Duration::from_millis(30));
        // Idle chatter: quiet since `last_activity`; speak up once it exceeds `chat_after`.
        let mut last_activity = Instant::now();
        let mut recent_stops: std::collections::VecDeque<Instant> = Default::default();
        let mut chat_after = Duration::ZERO;

        macro_rules! say {
            ($text:expr) => {{
                pending += 1;
                let said_text = String::from($text);
                recent_said.push_back((Instant::now(), said_text.clone()));
                let _ = say_tx.send((turn_epoch, said_text));
            }};
        }
        macro_rules! start_stt {
            ($pcm:expr, $over:expr) => {{
                let (pcm, stt): (Vec<f32>, _) = ($pcm, stt.clone());
                stt_over = $over;
                stt_job = Some(tokio::task::spawn_blocking(move || {
                    stt.lock().unwrap().transcribe(&pcm)
                }));
            }};
        }
        macro_rules! start_turn {
            ($text:expr) => {{
                let text: String = $text;
                cancel = CancellationToken::new();
                turn_epoch = epoch;
                clauses_this_turn = 0;
                acked_this_turn = false;
                said_still_busy = false;
                turn_acted = false;
                turn_text = text.clone();
                turn_started = Instant::now();
                first_audio_done = false;
                let mut a = agent.take().expect("agent is idle when a turn starts");
                let c = cancel.clone();
                turn = Some(Box::pin(async move {
                    let r = a.turn(&text, c).await;
                    (a, r)
                }));
            }};
        }

        // Stop talking now: cut the speaker, drop queued clauses, cancel the running turn.
        macro_rules! barge_in {
            () => {{
                let t = Instant::now();
                cancel.cancel();
                epoch += 1;
                live_epoch.store(epoch, Ordering::Release);
                out.flush();
                speaking = false;
                latency("barge_in", t);
                tracing::info!("barge-in: speaker flushed, turn cancelled");
            }};
        }

        // Back to waiting for the wake phrase (needs "hello neo" again).
        macro_rules! go_to_sleep {
            () => {{
                awake = false;
                dictating = false;
                if let Some(a) = agent.as_mut() {
                    a.end_dictation();
                }
                crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::Sleep);
                cancel.cancel();
                turn_epoch = epoch;
                ui.emit(NeoEvent::Awake { awake });
                ui.emit(NeoEvent::Clause {
                    text: SLEEP_REPLY.into(),
                });
                say!(SLEEP_REPLY);
            }};
        }

        // "Stop" was asked for: barge in, then a short falling blip.
        macro_rules! stopped {
            () => {{
                barge_in!();
                crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::Stop);
                state(NeoState::Idle);
            }};
        }

        crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::Boot);
        if let Some(g) = greeting {
            ui.emit(NeoEvent::Clause { text: g.clone() });
            say!(g);
        }

        // Agent events → UI, and clauses of the current epoch → TTS. Staleness is decided by
        // epoch alone: a fast turn can finish before its events are read, and those clauses
        // still belong to it. Only a barge-in (epoch bump) makes them stale.
        macro_rules! handle_event {
            ($ev:expr) => {{
                let ev: NeoEvent = $ev;
                let current = turn_epoch == epoch;
                let forward = match &ev {
                    // The loop owns voice states: the agent says Idle when its text is done,
                    // but the audio is still playing.
                    NeoEvent::State {
                        state:
                            NeoState::Idle
                            | NeoState::Thinking
                            | NeoState::Listening
                            | NeoState::Speaking,
                    } => false,
                    NeoEvent::Clause { text } if current => {
                        clauses_this_turn += 1;
                        say!(text.as_str());
                        true
                    }
                    // Leftovers from a turn the user talked over: don't speak or caption them.
                    NeoEvent::Clause { .. } | NeoEvent::Token { .. } => current,
                    NeoEvent::ToolStart { name, .. } => {
                        turn_acted |= current;
                        // A slow action starts: say "On it." now, unless something was already said.
                        if current && clauses_this_turn == 0 && !acked_this_turn && !dictating {
                            if let Some(a) = neo_agent::humanize::acknowledgement(name) {
                                acked_this_turn = true;
                                say!(a);
                            }
                        }
                        crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::ToolStart);
                        true
                    }
                    NeoEvent::ToolEnd { ok, .. } => {
                        let s = if *ok {
                            crate::sfx::Sfx::ToolOk
                        } else {
                            crate::sfx::Sfx::ToolFail
                        };
                        crate::sfx::play_on(&*out, &sfx_on, s);
                        true
                    }
                    NeoEvent::ConfirmRequest { .. } => {
                        turn_acted |= current;
                        said_still_busy = true; // it is waiting for the user, not working
                        crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::Confirm);
                        true
                    }
                    _ => true,
                };
                if forward {
                    ui.emit(ev);
                }
            }};
        }

        loop {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {
                    cancel.cancel();
                    out.flush();
                    break;
                }
                ev = capture.recv() => match ev {
                    None => break,
                    // Asleep: no listening state, no barge-in; just wait for the utterance.
                    Some(CaptureEvent::SpeechStart) if !awake => {
                        last_activity = Instant::now();
                    }
                    Some(CaptureEvent::SpeechStart) => {
                        last_activity = Instant::now();
                        user_talking = Some(Instant::now());
                        while let Ok(ev) = events.try_recv() {
                            handle_event!(ev);
                        }
                        // Carrying on mid-thought, before Neo said or did anything: take the
                        // first half back and answer the whole sentence.
                        if turn.is_some()
                            && turn_epoch == epoch
                            && clauses_this_turn == 0
                            && !turn_acted
                            && !turn_text.starts_with('[') // idle chatter, a routine
                            && turn_started.elapsed() < CARRYING_ON
                        {
                            held = Some(Held {
                                text: std::mem::take(&mut turn_text),
                                until: Instant::now(),
                                from_turn: true,
                                pieces: 1,
                            });
                        }
                        if turn.is_some() || pending > 0 || out.is_playing() {
                            barge_in!();
                        }
                        state(NeoState::Listening);
                    }
                    Some(CaptureEvent::Utterance(pcm)) => {
                        speech_end = Some(Instant::now());
                        user_talking = None;
                        if awake {
                            state(NeoState::Thinking);
                        }
                        if stt_job.is_some() {
                            stt_queue.push_back(pcm);
                        } else {
                            start_stt!(pcm, false);
                        }
                    }
                    // Heard while Neo was speaking: transcribe, but act only on "stop".
                    Some(CaptureEvent::OverSpeech(pcm)) => {
                        if stt_job.is_none() {
                            speech_end = Some(Instant::now());
                            start_stt!(pcm, true);
                        }
                    }
                },
                Ok(ev) = events.recv() => handle_event!(ev),
                Some(msg) = spoken_rx.recv() => {
                    pending = pending.saturating_sub(1);
                    match msg {
                        Spoken::Played { epoch: g } if g == epoch => {
                            if !speaking {
                                speaking = true;
                                state(NeoState::Speaking);
                            }
                            if !first_audio_done {
                                first_audio_done = true;
                                if let Some(t) = speech_end {
                                    latency("end_of_speech_to_audio", t);
                                }
                            }
                        }
                        Spoken::Failed(e) => tracing::warn!("tts: {e}"),
                        _ => {}
                    }
                }
                r = async { stt_job.as_mut().unwrap().await }, if stt_job.is_some() => {
                    stt_job = None;
                    let heard_over = std::mem::take(&mut stt_over);
                    if let Some(pcm) = stt_queue.pop_front() {
                        start_stt!(pcm, false);
                    }
                    if let Some(t) = speech_end {
                        latency("stt", t);
                    }
                    let text = match r {
                        Ok(Ok(t)) => t.trim().to_string(),
                        Ok(Err(e)) => {
                            tracing::warn!("stt: {e}");
                            String::new()
                        }
                        Err(e) => {
                            tracing::warn!("stt task: {e}");
                            String::new()
                        }
                    };
                    // Coughs, breaths and Whisper's phantom "Thank you." on silence: not for Neo.
                    let text = if crate::noise::is_noise(&text) {
                        if !text.is_empty() {
                            tracing::debug!("ignored as noise: {text:?}");
                        }
                        String::new()
                    } else {
                        text
                    };
                    // A ringing alarm is answered at any time, without "hello neo".
                    if neo_agent::daily::answers_alarm(&data_dir, &text) {
                        tracing::info!("alarm answered: {text:?}");
                        held = None;
                        barge_in!();
                        if turn.is_some() {
                            queued_text = Some(text);
                        } else {
                            start_turn!(text);
                        }
                        continue;
                    }
                    // "Please stop" three times (in one go, or three in a row within 20 s): go
                    // back to sleep, so it takes "hello neo" to wake Neo again.
                    if awake && wake_phrase.is_some() {
                        let said = crate::wake::stop_repeats(&text);
                        if said > 0 {
                            recent_stops.retain(|t| t.elapsed() < Duration::from_secs(20));
                            for _ in 0..said {
                                recent_stops.push_back(Instant::now());
                            }
                        }
                        if recent_stops.len() >= 3 {
                            recent_stops.clear();
                            tracing::info!("stop x3: going to sleep");
                            held = None;
                            barge_in!();
                            go_to_sleep!();
                            continue;
                        }
                    }
                    // "Stop" is heard at all times, awake or asleep, whatever Neo is doing.
                    if crate::wake::is_stop_command(&text)
                        && (held.is_some()
                            || turn.is_some()
                            || pending > 0
                            || speaking
                            || out.is_playing())
                    {
                        tracing::info!("stop heard: {text:?}");
                        held = None;
                        queued_text = None;
                        stopped!();
                        continue;
                    }
                    // Neo's own voice coming back in through the mic.
                    let text = if !text.is_empty() && last_playing.elapsed() < ECHO_WINDOW {
                        recent_said.retain(|(t, _)| t.elapsed() < Duration::from_secs(45));
                        let said: Vec<String> =
                            recent_said.iter().map(|(_, s)| s.clone()).collect();
                        if crate::echo::is_echo(&text, &said) {
                            tracing::info!("ignored own voice: {text:?}");
                            String::new()
                        } else {
                            text
                        }
                    } else {
                        text
                    };
                    // Over Neo's own voice: only a stop word counts; the rest is its echo.
                    let text = if heard_over {
                        if crate::wake::is_stop_command(&text)
                            && (turn.is_some() || pending > 0 || speaking || out.is_playing())
                        {
                            tracing::info!("stop heard over Neo's voice: {text:?}");
                            stopped!();
                            continue;
                        }
                        // Not a stop word. The echo filter above already dropped Neo's own words,
                        // so real, new speech is the user talking over Neo: stop talking and
                        // listen to it as the next command.
                        let words = text.split_whitespace().count();
                        if !text.is_empty() && words >= 2 && awake {
                            tracing::info!("user spoke over Neo, listening: {text:?}");
                            barge_in!();
                            text
                        } else {
                            String::new()
                        }
                    } else {
                        text
                    };
                    // Wake phrase gate: asleep, only "Hello Neo" (and what follows it) gets through.
                    let mut text = text;
                    if !awake {
                        let phrase = wake_phrase.as_deref().unwrap_or_default();
                        match crate::wake::match_wake(phrase, &text) {
                            Some(rest) => {
                                awake = true;
                                crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::Wake);
                                tracing::info!("woken by {text:?}");
                                ui.emit(NeoEvent::Awake { awake });
                                if rest.is_empty() {
                                    turn_epoch = epoch;
                                    let hi = neo_agent::humanize::wake_reply();
                                    ui.emit(NeoEvent::Clause { text: hi.into() });
                                    say!(hi);
                                }
                                text = rest;
                            }
                            None => {
                                tracing::debug!("asleep, ignored {text:?}");
                                continue;
                            }
                        }
                    } else if wake_phrase.is_some()
                        && !dictating // "good night" may end the letter
                        && crate::wake::is_sleep_command(&text)
                    {
                        held = None;
                        // "Good night, Neo" may also be the name of a routine: run it, then sleep.
                        if turn.is_none() && neo_agent::routines::is_name(&data_dir, &text) {
                            sleep_after = true;
                            start_turn!(text);
                        } else {
                            go_to_sleep!();
                        }
                        continue;
                    }
                    if text.is_empty() {
                        // A cough after half a sentence: the held half still runs (see tick).
                        if held.is_none()
                            && turn.is_none()
                            && pending == 0
                            && !out.is_playing()
                        {
                            state(NeoState::Idle);
                        }
                        continue;
                    }
                    let (text, pieces) = match held.take() {
                        // A complete command of its own replaces a request Neo had only begun on.
                        Some(h) if dictating => (format!("{} {text}", h.text), 1),
                        Some(h) if h.from_turn && neo_agent::parse_intent(&text).is_some() => {
                            (text, 1)
                        }
                        Some(h) => (crate::patience::join(&h.text, &text), h.pieces + 1),
                        None => (text, 1),
                    };
                    if !dictating
                        && let Some(wait) = crate::patience::wait_for_more(&text)
                        && pieces < 5
                    {
                        tracing::info!("sounds unfinished, waiting for the rest: {text:?}");
                        held = Some(Held {
                            text,
                            until: Instant::now() + wait,
                            from_turn: false,
                            pieces,
                        });
                        state(NeoState::Listening);
                    } else if turn.is_some() {
                        // The old turn is still winding down after a barge-in.
                        queued_text = Some(match queued_text.take() {
                            Some(q) if dictating => format!("{q} {text}"),
                            Some(q) => crate::patience::join(&q, &text),
                            None => text,
                        });
                    } else {
                        start_turn!(text);
                    }
                }
                r = async { turn.as_mut().unwrap().await }, if turn.is_some() => {
                    turn = None;
                    let (a, res) = r;
                    dictating = a.dictating();
                    agent = Some(a);
                    // The turn's events are all queued by now; take them before deciding
                    // whether the safety net below is needed.
                    while let Ok(ev) = events.try_recv() {
                        handle_event!(ev);
                    }
                    if turn_epoch == epoch {
                        match res {
                            // Safety net: if a path produced no clause events, speak the reply.
                            Ok(o) if clauses_this_turn == 0 => {
                                for c in o.clauses.iter().filter(|c| !c.trim().is_empty()) {
                                    say!(c.as_str());
                                }
                            }
                            Ok(_) => {}
                            Err(e) => {
                                tracing::warn!("turn failed: {e}");
                                if let Some(msg) = spoken_error(&e) {
                                    say!(msg);
                                }
                            }
                        }
                    }
                    if std::mem::take(&mut sleep_after) && turn_epoch == epoch {
                        awake = false;
                        ui.emit(NeoEvent::Awake { awake });
                    }
                    if let Some(t) = queued_text.take() {
                        start_turn!(t);
                    } else if pending == 0 && !speaking && !out.is_playing() {
                        state(NeoState::Idle); // nothing to say (e.g. a silent tool result)
                    }
                }
                _ = tick.tick() => {
                    // The longest utterance is 20 s; past that its end got lost.
                    if user_talking.is_some_and(|t| t.elapsed() > Duration::from_secs(25)) {
                        user_talking = None;
                    }
                    // Nothing more came: act on what was said.
                    if user_talking.is_none()
                        && stt_job.is_none()
                        && turn.is_none()
                        && let Some(h) = held.take_if(|h| Instant::now() >= h.until)
                    {
                        state(NeoState::Thinking);
                        start_turn!(h.text);
                    }
                    // Something the app asked for, once nothing else is going on.
                    if user_talking.is_none()
                        && stt_job.is_none()
                        && turn.is_none()
                        && held.is_none()
                        && pending == 0
                        && !out.is_playing()
                        && let Some(text) = requests.as_mut().and_then(|r| r.try_recv().ok())
                    {
                        state(NeoState::Thinking);
                        start_turn!(text);
                    }
                    // Think out loud instead of leaving a silence.
                    if turn.is_some()
                        && turn_epoch == epoch
                        && clauses_this_turn == 0
                        && user_talking.is_none()
                        && !dictating
                        && !turn_text.starts_with("[idle]")
                    {
                        if !acked_this_turn && !turn_acted && turn_started.elapsed() >= THINKING_AFTER {
                            acked_this_turn = true;
                            say!(neo_agent::humanize::thinking());
                        } else if !said_still_busy && turn_started.elapsed() >= STILL_BUSY_AFTER {
                            said_still_busy = true;
                            say!(neo_agent::humanize::still_busy());
                        }
                    }
                    if held.is_some() || turn.is_some() || pending > 0 || speaking || out.is_playing() || stt_job.is_some() {
                        last_activity = Instant::now();
                    } else if awake && !dictating && agent.is_some() && chatter.load(Ordering::Relaxed) > 0 {
                        if chat_after.is_zero() {
                            let base = chatter.load(Ordering::Relaxed) as f64;
                            chat_after = Duration::from_secs_f64(base * (0.7 + (random_u64() % 60) as f64 / 100.0));
                        }
                        if last_activity.elapsed() >= chat_after {
                            last_activity = Instant::now();
                            chat_after = Duration::ZERO;
                            let n = random_u64();
                            if n.is_multiple_of(4) {
                                crate::sfx::play_on(&*out, &sfx_on, crate::sfx::Sfx::Whistle);
                            } else {
                                tracing::info!("idle chatter");
                                state(NeoState::Thinking);
                                start_turn!(chatter_prompt(n >> 3));
                            }
                        }
                    }
                    let pressed = stop.swap(false, Ordering::AcqRel);
                    if pressed {
                        neo_agent::daily::silence_alarm(&data_dir);
                    }
                    if pressed
                        && (held.take().is_some() || turn.is_some() || pending > 0 || speaking || out.is_playing())
                    {
                        stopped!();
                    }
                    if speaking || pending > 0 || out.is_playing() {
                        last_playing = Instant::now();
                    }
                    if speaking && pending == 0 && turn.is_none() && !out.is_playing() {
                        speaking = false;
                        state(NeoState::Idle);
                    }
                }
            }
        }

        drop(say_tx);
        let _ = worker.await;
        if let Some(t) = turn.take() {
            let (a, _) = t.await; // cancelled above; let it unwind cleanly
            agent = Some(a);
        }
        agent.expect("agent returned")
    }
}

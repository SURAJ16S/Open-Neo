//! Headless voice-loop tests: scripted transcripts, tone "speech", a fake speaker that keeps
//! real playback timing, and the real agent (T0 rules + MockLlm).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_agent::{Agent, AgentConfig};
use neo_core::{EventBus, NeoEvent, NeoState};
use neo_llm::{CancellationToken, MockLlm, Router, mock::MockReply};
use neo_security::AuditLog;
use neo_skills::{Approval, Confirmer, Executor, ToolCtx, builtin};
use neo_voice::stub::{ScriptedStt, ToneTts};
use neo_voice::{AudioOut, CaptureEvent, VoiceLoop};
use tokio::sync::{broadcast, mpsc};

struct Yes;
#[async_trait::async_trait]
impl Confirmer for Yes {
    async fn confirm(&self, _: &str, _: neo_core::Tier, _: &str, _: bool) -> Approval {
        Approval::Approved { remember: false }
    }
}

/// Plays in real time without a device: `is_playing` is true until the queued audio would end.
#[derive(Default)]
struct FakeSpeaker {
    until: Mutex<Option<Instant>>,
    clips: AtomicUsize,
    flushes: AtomicUsize,
}

impl AudioOut for FakeSpeaker {
    fn play(&self, pcm: Vec<f32>, rate: u32) {
        let dur = Duration::from_secs_f64(pcm.len() as f64 / rate as f64);
        let mut u = self.until.lock().unwrap();
        let start = u
            .filter(|t| *t > Instant::now())
            .unwrap_or_else(Instant::now);
        *u = Some(start + dur);
        self.clips.fetch_add(1, Ordering::SeqCst);
    }
    fn flush(&self) {
        *self.until.lock().unwrap() = None;
        self.flushes.fetch_add(1, Ordering::SeqCst);
    }
    fn is_playing(&self) -> bool {
        self.until
            .lock()
            .unwrap()
            .is_some_and(|t| t > Instant::now())
    }
}

struct Rig {
    voice: VoiceLoop,
    speaker: Arc<FakeSpeaker>,
    events: broadcast::Receiver<NeoEvent>,
    _dir: tempfile::TempDir,
}

fn rig(transcripts: &[&str], llm: Vec<Vec<MockReply>>, ms_per_word: u32) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolCtx {
        data_dir: dir.path().into(),
        fs_read_roots: vec![dir.path().into()],
        dry_run: true,
    };
    let bus = EventBus::default();
    let exec = Arc::new(Executor::new(
        builtin::registry(),
        AuditLog::open(dir.path().join("audit.jsonl")).unwrap(),
        Arc::new(Yes),
        ctx,
        bus.clone(),
    ));
    let agent = Agent::new(
        Arc::new(MockLlm::new(llm)),
        exec,
        Router::new("fast", "main"),
        AgentConfig::default(),
        bus.clone(),
    );
    let speaker = Arc::new(FakeSpeaker::default());
    let voice = VoiceLoop::new(
        agent,
        Box::new(ScriptedStt::new(transcripts.iter().copied())),
        Box::new(ToneTts {
            rate: 16_000,
            ms_per_word,
        }),
        speaker.clone(),
        bus,
    );
    let events = voice.ui_bus().subscribe();
    Rig {
        voice,
        speaker,
        events,
        _dir: dir,
    }
}

/// Wait for an event matching `pred`, returning it with everything seen before it.
async fn until(
    rx: &mut broadcast::Receiver<NeoEvent>,
    seen: &mut Vec<NeoEvent>,
    pred: impl Fn(&NeoEvent) -> bool,
) -> NeoEvent {
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => panic!("timed out; saw {seen:#?}"),
            ev = rx.recv() => {
                let ev = ev.expect("bus open");
                seen.push(ev.clone());
                if pred(&ev) {
                    return ev;
                }
            }
        }
    }
}

fn is_state(s: NeoState) -> impl Fn(&NeoEvent) -> bool {
    move |e| matches!(e, NeoEvent::State { state } if *state == s)
}

fn states(seen: &[NeoEvent]) -> Vec<NeoState> {
    let mut v: Vec<NeoState> = seen
        .iter()
        .filter_map(|e| match e {
            NeoEvent::State { state } => Some(*state),
            _ => None,
        })
        .collect();
    v.dedup();
    v
}

fn speech() -> Vec<f32> {
    vec![0.0; 16_000]
}

/// The app asks for a routine while Neo is asleep; then "good night, Neo" runs one and sleeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routines_run_on_request_and_before_sleeping() {
    let Rig {
        voice,
        mut events,
        _dir,
        ..
    } = rig(&["hello neo", "Good night, Neo."], vec![], 20);
    let (req_tx, req_rx) = mpsc::unbounded_channel();
    let voice = voice.with_wake_phrase("hello neo").with_requests(req_rx);
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let said = |w: &'static str| move |e: &NeoEvent| matches!(e, NeoEvent::Clause { text } if text.contains(w));
        let locked = |e: &NeoEvent| matches!(e, NeoEvent::ToolEnd { ok: true, summary, .. } if summary.contains("Locking"));
        let awake =
            |a: bool| move |e: &NeoEvent| matches!(e, NeoEvent::Awake { awake } if *awake == a);
        let mut seen = vec![];
        req_tx.send("[routine] good night".into()).unwrap();
        until(&mut events, &mut seen, said("Good night")).await;
        until(&mut events, &mut seen, locked).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        assert!(
            !seen
                .iter()
                .any(|e| matches!(e, NeoEvent::Transcript { .. })),
            "nothing was said by the user"
        );

        seen.clear();
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, awake(true)).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        seen.clear();
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, locked).await;
        until(&mut events, &mut seen, awake(false)).await;
        drop(tx);
    };
    tokio::join!(voice.run(rx, CancellationToken::new()), driver);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spoken_command_runs_and_speaks_the_reply() {
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(&["what time is it"], vec![], 60);
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Speaking)).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);

    let st = states(&seen);
    let pos = |s| {
        st.iter()
            .position(|x| *x == s)
            .unwrap_or_else(|| panic!("no {s:?} in {st:?}"))
    };
    assert!(pos(NeoState::Listening) < pos(NeoState::Thinking));
    assert!(pos(NeoState::Thinking) < pos(NeoState::Speaking));
    // Tools may show Acting in between, but never Idle before the reply is spoken.
    let spoken = pos(NeoState::Speaking);
    assert!(
        !st[..spoken].contains(&NeoState::Idle),
        "Idle flicker before speaking: {st:?}"
    );
    assert_eq!(st.last(), Some(&NeoState::Idle), "{st:?}");
    assert!(
        seen.iter()
            .any(|e| matches!(e, NeoEvent::Transcript { text, .. } if text == "what time is it"))
    );
    assert!(speaker.clips.load(Ordering::SeqCst) >= 1);
    assert!(
        seen.iter().any(
            |e| matches!(e, NeoEvent::Latency { stage, .. } if stage == "end_of_speech_to_audio")
        ),
        "first-audio latency is reported"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_reply_is_spoken_clause_by_clause() {
    let reply =
        "Paris is the capital of France. It sits on the river Seine, which is lovely in spring.";
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(&["tell me about paris"], vec![MockLlm::text(reply)], 20);
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Speaking)).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    let clauses = seen
        .iter()
        .filter(|e| matches!(e, NeoEvent::Clause { .. }))
        .count();
    assert!(
        clauses >= 2,
        "expected the reply split into clauses, saw {clauses}: {seen:#?}"
    );
    assert_eq!(
        speaker.clips.load(Ordering::SeqCst),
        clauses,
        "one clip per clause"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn barge_in_flushes_speech_and_takes_the_next_command() {
    // Long reply at 300 ms per word: Neo is mid-sentence when the user cuts in.
    let reply = "Here is a long answer that keeps going for quite a while so there is time to interrupt it.";
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(
        &["tell me something long", "what time is it"],
        vec![MockLlm::text(reply)],
        300,
    );
    let (tx, rx) = mpsc::channel(8);
    let sp = speaker.clone();
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Speaking)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(sp.is_playing(), "still talking before the interruption");

        let t = Instant::now();
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Listening)).await;
        let silenced_in = t.elapsed();
        assert!(!sp.is_playing(), "speaker flushed");
        assert!(
            silenced_in < Duration::from_millis(200),
            "barge-in took {silenced_in:?}"
        );

        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(
            &mut events,
            &mut seen,
            |e| matches!(e, NeoEvent::Transcript { text, .. } if text == "what time is it"),
        )
        .await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert_eq!(speaker.flushes.load(Ordering::SeqCst), 1);
    assert!(
        seen.iter()
            .any(|e| matches!(e, NeoEvent::Latency { stage, .. } if stage == "barge_in"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unintelligible_audio_returns_to_idle_without_a_turn() {
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(&[""], vec![], 60);
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, NeoEvent::Transcript { .. })),
        "no turn ran"
    );
    assert_eq!(speaker.clips.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn sleeps_until_hello_neo_then_stays_awake_until_told_to_sleep() {
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(
        &[
            "what time is it",           // asleep: ignored
            "Hello, Neo.",               // wakes, answers "Yes?"
            "what time is it",           // awake: answered
            "Go to sleep.",              // sleeps
            "what time is it",           // asleep again: ignored
            "Hey Neo, what time is it?", // wakes and answers in one go
        ],
        vec![],
        20,
    );
    let voice = voice.with_wake_phrase("hello neo");
    let (tx, rx) = mpsc::channel(8);
    let awake =
        |want: bool| move |e: &NeoEvent| matches!(e, NeoEvent::Awake { awake } if *awake == want);
    let is_transcript = |e: &NeoEvent| matches!(e, NeoEvent::Transcript { .. });
    let driver = async move {
        let mut seen = vec![];
        let utter = || async {
            tx.send(CaptureEvent::SpeechStart).await.unwrap();
            tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        };
        until(&mut events, &mut seen, awake(false)).await; // starts asleep
        utter().await;
        utter().await;
        until(&mut events, &mut seen, awake(true)).await;
        assert!(
            !seen.iter().any(is_transcript),
            "asleep speech must not reach the agent"
        );
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await; // "Yes?" spoken
        utter().await;
        until(&mut events, &mut seen, is_transcript).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        utter().await;
        until(&mut events, &mut seen, awake(false)).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        utter().await;
        utter().await;
        until(&mut events, &mut seen, awake(true)).await;
        let t = until(&mut events, &mut seen, is_transcript).await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        (seen, t)
    };
    let (_agent, (seen, last)) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    let transcripts = seen.iter().filter(|e| is_transcript(e)).count();
    assert_eq!(transcripts, 2, "only the two awake commands ran: {seen:#?}");
    assert!(matches!(last, NeoEvent::Transcript { text, .. } if text == "what time is it"));
    let said: Vec<_> = seen
        .iter()
        .filter_map(|e| match e {
            NeoEvent::Clause { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        said.iter().any(|s| neo_agent::humanize::is_wake_reply(s)),
        "{said:?}"
    );
    assert!(
        said.contains(&neo_voice::voice_loop::SLEEP_REPLY),
        "{said:?}"
    );
    assert!(speaker.clips.load(Ordering::SeqCst) >= 4);
}

fn transcripts(seen: &[NeoEvent]) -> Vec<&str> {
    seen.iter()
        .filter_map(|e| match e {
            NeoEvent::Transcript { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thinking_pause_does_not_cut_the_sentence_in_two() {
    let Rig {
        voice,
        mut events,
        _dir,
        ..
    } = rig(
        &["What time", "Tell me about the.", "city of Paris."],
        vec![MockLlm::text("It is lovely there.")],
        20,
    );
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let mut seen = vec![];
        // Drop the first scripted line into a turn of its own so only the pair is under test.
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        seen.clear();
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await; // still thinking
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await; // a long second half
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, |e| {
            matches!(e, NeoEvent::Transcript { .. })
        })
        .await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert_eq!(transcripts(&seen), ["Tell me about the city of Paris."]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn half_a_sentence_is_still_answered_when_nothing_follows() {
    let Rig {
        voice,
        mut events,
        _dir,
        ..
    } = rig(
        &["Remind me to", ""],
        vec![MockLlm::text("To do what?")],
        20,
    );
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let mut seen = vec![];
        let t = Instant::now();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap(); // a cough
        until(&mut events, &mut seen, |e| {
            matches!(e, NeoEvent::Transcript { .. })
        })
        .await;
        let waited = t.elapsed();
        assert!(waited > Duration::from_millis(1500), "waited {waited:?}");
        assert!(waited < Duration::from_millis(3000), "waited {waited:?}");
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert_eq!(transcripts(&seen), ["Remind me to"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn carrying_on_before_neo_answers_makes_one_request() {
    let slow = vec![
        MockReply::Wait(Duration::from_secs(3)),
        MockReply::Text("Never said.".into()),
    ];
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(
        &["I'm planning a trip to Goa.", "for about five days."],
        vec![slow, MockLlm::text("Five days is plenty.")],
        20,
    );
    let (tx, rx) = mpsc::channel(8);
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.send(CaptureEvent::SpeechStart).await.unwrap();
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, |e| {
            matches!(e, NeoEvent::Clause { .. })
        })
        .await;
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        drop(tx);
        seen
    };
    let (_agent, seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert_eq!(
        transcripts(&seen).last(),
        Some(&"I'm planning a trip to Goa for about five days.")
    );
    assert!(!format!("{seen:?}").contains("Never said"));
    assert!(speaker.clips.load(Ordering::SeqCst) >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn neo_thinks_out_loud_when_the_answer_is_slow() {
    for (wait, clips) in [(2500, 2), (200, 1)] {
        let Rig {
            voice,
            speaker,
            mut events,
            _dir,
        } = rig(
            &["tell me about rain"],
            vec![vec![
                MockReply::Wait(Duration::from_millis(wait)),
                MockReply::Text("Rain is water".into()),
            ]],
            20,
        );
        let (tx, rx) = mpsc::channel(8);
        let driver = async move {
            let mut seen = vec![];
            tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
            until(&mut events, &mut seen, |e| {
                matches!(e, NeoEvent::Clause { .. })
            })
            .await;
            until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
            drop(tx);
        };
        tokio::join!(voice.run(rx, CancellationToken::new()), driver);
        assert_eq!(
            speaker.clips.load(Ordering::SeqCst),
            clips,
            "after {wait} ms: a filler only when it is slow, then the answer"
        );
    }
}

const LONG_REPLY: &str =
    "Here is a long answer that keeps going for quite a while so there is time to interrupt it.";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saying_stop_over_neos_voice_silences_it_but_other_speech_does_not() {
    // While Neo talks, the mic hears its own voice (OverSpeech). Only "stop" may act on it.
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(
        &["tell me something long", "here is a long answer", "stop"],
        vec![MockLlm::text(LONG_REPLY)],
        300,
    );
    let (tx, rx) = mpsc::channel(8);
    let sp = speaker.clone();
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Speaking)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        // Neo's own words coming back: ignored, still talking.
        tx.send(CaptureEvent::OverSpeech(speech())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(sp.is_playing(), "its own echo must not stop it");
        assert_eq!(sp.flushes.load(Ordering::SeqCst), 0);

        // The user says "stop".
        let t = Instant::now();
        tx.send(CaptureEvent::OverSpeech(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        assert!(!sp.is_playing(), "stop silences the speaker");
        assert!(t.elapsed() < Duration::from_millis(500));
        drop(tx);
        seen
    };
    let (_agent, _seen) = tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert_eq!(speaker.flushes.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stop_button_silences_neo() {
    let Rig {
        voice,
        speaker,
        mut events,
        _dir,
    } = rig(
        &["tell me something long"],
        vec![MockLlm::text(LONG_REPLY)],
        300,
    );
    let stop = voice.stop_flag();
    let (tx, rx) = mpsc::channel(8);
    let sp = speaker.clone();
    let driver = async move {
        let mut seen = vec![];
        tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
        until(&mut events, &mut seen, is_state(NeoState::Speaking)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(sp.is_playing());
        stop.store(true, Ordering::SeqCst);
        until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
        assert!(!sp.is_playing());
        drop(tx);
    };
    tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    assert_eq!(speaker.flushes.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sound_effects_play_at_start_and_can_be_off() {
    for on in [true, false] {
        let Rig { voice, speaker, .. } = rig(&[], vec![], 10);
        let voice = voice.with_ambient(
            Arc::new(std::sync::atomic::AtomicBool::new(on)),
            Arc::new(std::sync::atomic::AtomicU64::new(0)),
        );
        let (tx, rx) = mpsc::channel(1);
        let sp = speaker.clone();
        let driver = async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(tx);
        };
        tokio::join!(voice.run(rx, CancellationToken::new()), driver);
        assert_eq!(
            sp.clips.load(Ordering::SeqCst),
            usize::from(on),
            "boot sound, on={on}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_chatter_speaks_up_after_quiet_and_not_when_off() {
    for secs in [1u64, 0] {
        let Rig { voice, speaker, .. } = rig(
            &[],
            vec![MockLlm::text("Quick one: who is Mario's brother?"); 4],
            10,
        );
        let voice = voice.with_ambient(
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            Arc::new(std::sync::atomic::AtomicU64::new(secs)),
        );
        let (tx, rx) = mpsc::channel(1);
        let sp = speaker.clone();
        let driver_sp = speaker.clone();
        let driver = async move {
            // Off: silence for the whole time. On: until it speaks, however busy the computer is.
            let limit = Duration::from_millis(if secs > 0 { 20_000 } else { 2600 });
            let _ = tokio::time::timeout(limit, async {
                while secs == 0 || driver_sp.clips.load(Ordering::SeqCst) == 0 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await;
            drop(tx);
        };
        tokio::join!(voice.run(rx, CancellationToken::new()), driver);
        let clips = sp.clips.load(Ordering::SeqCst);
        if secs > 0 {
            assert!(clips >= 1, "chatter or whistle expected, got {clips} clips");
        } else {
            assert_eq!(clips, 0, "chatter off means silence");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn please_stop_three_times_puts_neo_to_sleep() {
    for transcripts in [
        vec!["Hello Neo.", "Please stop. Please stop. Please stop."],
        vec!["Hello Neo.", "please stop", "please stop", "please stop"],
    ] {
        let Rig {
            voice,
            mut events,
            _dir,
            ..
        } = rig(&transcripts, vec![], 20);
        let voice = voice.with_wake_phrase("hello neo");
        let (tx, rx) = mpsc::channel(8);
        let n = transcripts.len();
        let driver = async move {
            let mut seen = vec![];
            let awake = |want: bool| move |e: &NeoEvent| matches!(e, NeoEvent::Awake { awake } if *awake == want);
            until(&mut events, &mut seen, awake(false)).await;
            for i in 0..n {
                tx.send(CaptureEvent::SpeechStart).await.unwrap();
                tx.send(CaptureEvent::Utterance(speech())).await.unwrap();
                if i == 0 {
                    until(&mut events, &mut seen, awake(true)).await;
                    until(&mut events, &mut seen, is_state(NeoState::Idle)).await;
                }
                tokio::time::sleep(Duration::from_millis(250)).await; // people pause between phrases
            }
            until(&mut events, &mut seen, awake(false)).await; // asleep again
            drop(tx);
        };
        tokio::join!(voice.run(rx, CancellationToken::new()), driver);
    }
}

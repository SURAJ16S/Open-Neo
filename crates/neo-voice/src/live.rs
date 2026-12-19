//! Real devices: a dedicated audio thread owns the mic and speaker (cpal streams stay on the
//! thread that opened them), cuts the mic into utterances and plays what the loop sends.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use neo_audio::{Mic, Player};
use tokio::sync::mpsc;

use crate::capture::FRAME;
use crate::{AudioOut, CaptureEvent, RATE, UtteranceCapture, VoiceError};

/// Keep the echo gate up this long after playback stops: device buffer + room reverb.
const ECHO_TAIL: Duration = Duration::from_millis(250);
/// Half-duplex keeps the mic shut a little longer: reverb and the device's output buffer.
const HALF_DUPLEX_TAIL: Duration = Duration::from_millis(700);

enum Cmd {
    Play(Vec<f32>, u32),
    Flush,
}

pub struct LiveAudio {
    tx: std_mpsc::Sender<Cmd>,
    playing: Arc<AtomicBool>,
    /// Play commands sent vs. picked up by the audio thread: a clip in transit counts as playing.
    sent: AtomicU64,
    taken: Arc<AtomicU64>,
    pub mic_name: String,
    pub speaker_name: String,
    /// Mic is ignored while Neo speaks (and a moment after), so it can't hear itself. Off lets
    /// the user talk over Neo (barge-in), which wants headphones. Live: flip it any time.
    half_duplex: Arc<AtomicBool>,
}

impl LiveAudio {
    pub fn half_duplex_flag(&self) -> Arc<AtomicBool> {
        self.half_duplex.clone()
    }
}

impl AudioOut for LiveAudio {
    fn play(&self, pcm: Vec<f32>, rate: u32) {
        self.sent.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(Cmd::Play(pcm, rate));
    }
    fn flush(&self) {
        let _ = self.tx.send(Cmd::Flush);
    }
    fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
            || self.sent.load(Ordering::Acquire) != self.taken.load(Ordering::Acquire)
    }
}

/// Called on the audio thread with each mic frame and the matching slice of what the speaker
/// is playing (16 kHz, same length). The desktop app turns these into orb meter frames.
pub type AudioTap = Box<dyn FnMut(&[f32], &[f32]) + Send>;

/// Open the default mic and speaker. Capture events arrive on the returned receiver; the
/// thread exits when the receiver and the `LiveAudio` are both dropped.
pub fn start() -> Result<(LiveAudio, mpsc::Receiver<CaptureEvent>), VoiceError> {
    start_tapped(None)
}

/// [`start`], plus a tap on the audio (see [`AudioTap`]).
pub fn start_tapped(
    mut tap: Option<AudioTap>,
) -> Result<(LiveAudio, mpsc::Receiver<CaptureEvent>), VoiceError> {
    let (tx, rx) = std_mpsc::channel::<Cmd>();
    let (ev_tx, ev_rx) = mpsc::channel(32);
    let (ready_tx, ready_rx) = std_mpsc::channel();
    let playing = Arc::new(AtomicBool::new(false));
    let playing2 = playing.clone();
    let taken = Arc::new(AtomicU64::new(0));
    let taken2 = taken.clone();
    let half_duplex = Arc::new(AtomicBool::new(true));
    let half_duplex2 = half_duplex.clone();
    std::thread::Builder::new()
        .name("neo-voice-audio".into())
        .spawn(move || {
            // Stay responsive while other windows cover the app (see neo_audio::os).
            let boosted = neo_audio::os::prioritise_audio_thread();
            tracing::debug!(boosted, "audio thread priority");
            let opened =
                Mic::open_default(RATE).and_then(|m| Player::open_default().map(|p| (m, p)));
            let (mut mic, mut player) = match opened {
                Ok(x) => x,
                Err(e) => {
                    let _ = ready_tx.send(Err(VoiceError::Unavailable(e.to_string())));
                    return;
                }
            };
            let _ = ready_tx.send(Ok((mic.device_name.clone(), player.device_name.clone())));
            let mut capture = UtteranceCapture::default();
            // Listens while Neo speaks (half-duplex): stricter, so its own voice rarely triggers it.
            let mut over = UtteranceCapture::default();
            over.echo_margin_db = 9.0;
            let mut pending: Vec<f32> = Vec::new();
            let mut last_audible = Instant::now() - ECHO_TAIL;
            // 16 kHz copy of what's queued on the speaker, consumed in step with the mic.
            let mut echo: std::collections::VecDeque<f32> = Default::default();
            let mut out_frame = vec![0.0f32; FRAME];
            let mut last_turn = Instant::now();
            loop {
                // A loop turn that takes far longer than its 5 ms sleep means Windows is
                // starving this thread (e.g. throttling a covered window); the mic overflows.
                let gap = last_turn.elapsed();
                last_turn = Instant::now();
                if gap > Duration::from_millis(120) {
                    tracing::warn!(ms = gap.as_millis() as u64, "audio loop stalled");
                }
                loop {
                    match rx.try_recv() {
                        Ok(Cmd::Play(pcm, rate)) => {
                            if tap.is_some() {
                                if rate == RATE {
                                    echo.extend(&pcm);
                                } else {
                                    let mut r = neo_audio::Resampler::new(rate, RATE);
                                    let mut v = Vec::new();
                                    r.process(&pcm, &mut v);
                                    echo.extend(v);
                                }
                            }
                            player.push(&pcm, rate);
                            taken2.fetch_add(1, Ordering::AcqRel);
                        }
                        Ok(Cmd::Flush) => {
                            echo.clear();
                            player.flush();
                            playing2.store(false, Ordering::Release);
                        }
                        Err(std_mpsc::TryRecvError::Empty) => break,
                        Err(std_mpsc::TryRecvError::Disconnected) => return,
                    }
                }
                let queued = player.queued() > 0;
                if queued {
                    last_audible = Instant::now();
                }
                playing2.store(queued, Ordering::Release);
                let hd = half_duplex2.load(Ordering::Relaxed);
                let tail = if hd { HALF_DUPLEX_TAIL } else { ECHO_TAIL };
                let speaker_active = queued || last_audible.elapsed() < tail;
                let silence = [0.0f32; FRAME];

                mic.read(&mut pending);
                let mut used = 0;
                while pending.len() - used >= FRAME {
                    if let Some(tap) = tap.as_mut() {
                        for s in out_frame.iter_mut() {
                            *s = echo.pop_front().unwrap_or(0.0);
                        }
                        tap(&pending[used..used + FRAME], &out_frame);
                    }
                    // Half-duplex: while Neo talks the main capture hears silence, so Neo's own
                    // voice never becomes a command. A second, stricter capture still listens, so
                    // "stop" can get through (the loop acts on stop words only).
                    let real = &pending[used..used + FRAME];
                    let mut events: Vec<CaptureEvent> = Vec::new();
                    if hd && speaker_active {
                        if let Some(CaptureEvent::Utterance(p)) = over.push(real, true) {
                            events.push(CaptureEvent::OverSpeech(p));
                        }
                        events.extend(capture.push(&silence, true));
                    } else {
                        if over.in_speech()
                            && let Some(CaptureEvent::Utterance(p)) = over.push(&silence, false)
                        {
                            events.push(CaptureEvent::OverSpeech(p));
                        }
                        events.extend(capture.push(real, speaker_active));
                    }
                    for ev in events {
                        match &ev {
                            CaptureEvent::SpeechStart => {
                                tracing::debug!(
                                    speaker_active,
                                    since_audio_ms = last_audible.elapsed().as_millis() as u64,
                                    "speech start"
                                )
                            }
                            CaptureEvent::Utterance(pcm) | CaptureEvent::OverSpeech(pcm) => {
                                tracing::debug!(
                                    ms = pcm.len() / 16,
                                    db = neo_audio::vad::rms_db(pcm),
                                    over_speech = matches!(ev, CaptureEvent::OverSpeech(_)),
                                    "utterance"
                                )
                            }
                        }
                        if ev_tx.blocking_send(ev).is_err() {
                            return; // the loop is gone
                        }
                    }
                    used += FRAME;
                }
                pending.drain(..used);
                std::thread::sleep(Duration::from_millis(5));
            }
        })
        .map_err(|e| VoiceError::Unavailable(e.to_string()))?;
    let (mic_name, speaker_name) = ready_rx
        .recv()
        .map_err(|_| VoiceError::Unavailable("audio thread exited".into()))??;
    Ok((
        LiveAudio {
            tx,
            playing,
            sent: AtomicU64::new(0),
            taken,
            mic_name,
            speaker_name,
            half_duplex,
        },
        ev_rx,
    ))
}

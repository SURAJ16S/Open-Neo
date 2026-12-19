//! The event bus: the single contract between neo-core and any UI (master plan §21, §23.1).

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{NeoState, Tier};

/// One analysis frame for the visualizer. Fixed-size so it can travel as a binary
/// payload at 60-120 Hz instead of JSON (master plan §23.1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioMeter {
    pub t_ms: u32,
    pub state: NeoState,
    pub rms_out: f32,
    pub rms_in: f32,
    /// Voice brightness, 0..1.
    pub centroid_out: f32,
    /// 0..1 spike on syllable/beat onsets.
    pub onset: f32,
    #[serde(with = "bands")]
    pub bands_out: [u8; 64],
    #[serde(with = "bands")]
    pub bands_in: [u8; 64],
}

impl Default for AudioMeter {
    fn default() -> Self {
        Self {
            t_ms: 0,
            state: NeoState::Idle,
            rms_out: 0.0,
            rms_in: 0.0,
            centroid_out: 0.0,
            onset: 0.0,
            bands_out: [0; 64],
            bands_in: [0; 64],
        }
    }
}

impl AudioMeter {
    /// Byte size of [`AudioMeter::to_bytes`].
    pub const WIRE_SIZE: usize = 4 + 1 + 4 * 4 + 64 + 64;

    /// Little-endian packed form for the high-rate binary channel to the UI.
    pub fn to_bytes(&self) -> [u8; Self::WIRE_SIZE] {
        let mut out = [0u8; Self::WIRE_SIZE];
        out[0..4].copy_from_slice(&self.t_ms.to_le_bytes());
        out[4] = self.state as u8;
        let mut i = 5;
        for f in [self.rms_out, self.rms_in, self.centroid_out, self.onset] {
            out[i..i + 4].copy_from_slice(&f.to_le_bytes());
            i += 4;
        }
        out[i..i + 64].copy_from_slice(&self.bands_out);
        out[i + 64..i + 128].copy_from_slice(&self.bands_in);
        out
    }
}

mod bands {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(b: &[u8; 64], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(b)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 64], D::Error> {
        let v: Vec<u8> = Deserialize::deserialize(d)?;
        v.try_into()
            .map_err(|_| serde::de::Error::custom("expected 64 bands"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub level: NoticeLevel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NeoEvent {
    State {
        state: NeoState,
    },
    Transcript {
        text: String,
        is_final: bool,
        speaker: Option<String>,
    },
    /// Streamed assistant text for captions.
    Token {
        text: String,
    },
    /// A complete clause ready for TTS.
    Clause {
        text: String,
    },
    ToolStart {
        id: Uuid,
        name: String,
        args_preview: String,
    },
    ToolEnd {
        id: Uuid,
        ok: bool,
        summary: String,
    },
    ConfirmRequest {
        id: Uuid,
        tier: Tier,
        summary: String,
        expires_ms: u32,
    },
    Meter(AudioMeter),
    Notice(Notice),
    /// Per-turn latency waterfall entry (master plan §29).
    Latency {
        stage: String,
        ms: u64,
    },
    /// Wake phrase state: asleep = only listening for "Hello Neo".
    Awake {
        awake: bool,
    },
}

/// Fan-out bus. Slow subscribers lag and drop old events rather than blocking the core.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<NeoEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    /// Publish; having no subscribers is not an error.
    pub fn emit(&self, ev: NeoEvent) {
        let _ = self.tx.send(ev);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<NeoEvent> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bus_delivers_to_all_subscribers() {
        let bus = EventBus::default();
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        bus.emit(NeoEvent::Token { text: "hi".into() });
        assert_eq!(
            a.recv().await.unwrap(),
            NeoEvent::Token { text: "hi".into() }
        );
        assert_eq!(
            b.recv().await.unwrap(),
            NeoEvent::Token { text: "hi".into() }
        );
    }

    #[test]
    fn emit_without_subscribers_is_fine() {
        EventBus::default().emit(NeoEvent::State {
            state: NeoState::Idle,
        });
    }

    #[test]
    fn meter_packs_to_fixed_size() {
        let mut m = AudioMeter {
            t_ms: 7,
            state: NeoState::Speaking,
            rms_out: 0.5,
            ..Default::default()
        };
        m.bands_in[63] = 255;
        let b = m.to_bytes();
        assert_eq!(b.len(), AudioMeter::WIRE_SIZE);
        assert_eq!(u32::from_le_bytes(b[0..4].try_into().unwrap()), 7);
        assert_eq!(b[4], NeoState::Speaking as u8);
        assert_eq!(f32::from_le_bytes(b[5..9].try_into().unwrap()), 0.5);
        assert_eq!(*b.last().unwrap(), 255);
    }

    #[test]
    fn events_serialize_tagged() {
        let s = serde_json::to_string(&NeoEvent::Clause {
            text: "Hello.".into(),
        })
        .unwrap();
        assert_eq!(s, r#"{"type":"clause","text":"Hello."}"#);
    }
}

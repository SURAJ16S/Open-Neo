//! neo-core: the UI-agnostic contracts every other crate shares (master plan §3, §21, §24).
//!
//! Nothing here depends on audio, models or UI, so a CLI, the Tauri shell or a test
//! harness can all drive Neo through the same [`EventBus`] and [`NeoEvent`] stream.

pub mod config;
pub mod event;
pub mod state;

pub use config::{ConfigError, NeoConfig};
pub use event::{AudioMeter, EventBus, NeoEvent, Notice, NoticeLevel};
pub use state::{NeoState, TurnInput, TurnMachine};

use serde::{Deserialize, Serialize};

/// Permission tier of an action (master plan §13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum Tier {
    /// Read-only / benign: time, weather, calculator. Auto-allow.
    Benign = 0,
    /// Reversible local: open app, volume, create note. Auto-allow, logged.
    Reversible = 1,
    /// Sensitive: read files/email, shell. Ask once per scope.
    Sensitive = 2,
    /// Destructive or external: delete/move files, send messages. Confirm every time.
    Destructive = 3,
    /// Never allowed: moving money, disabling security software.
    Forbidden = 4,
}

impl TryFrom<u8> for Tier {
    type Error = String;
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Ok(match v {
            0 => Tier::Benign,
            1 => Tier::Reversible,
            2 => Tier::Sensitive,
            3 => Tier::Destructive,
            4 => Tier::Forbidden,
            other => return Err(format!("invalid permission tier {other} (expected 0-4)")),
        })
    }
}

impl From<Tier> for u8 {
    fn from(t: Tier) -> u8 {
        t as u8
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_roundtrips_through_u8() {
        for t in [
            Tier::Benign,
            Tier::Reversible,
            Tier::Sensitive,
            Tier::Destructive,
            Tier::Forbidden,
        ] {
            assert_eq!(Tier::try_from(u8::from(t)).unwrap(), t);
        }
        assert!(Tier::try_from(9).is_err());
        assert_eq!(serde_json::to_string(&Tier::Destructive).unwrap(), "3");
    }
}

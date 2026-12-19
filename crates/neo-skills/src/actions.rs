//! The Actions switch: the user's master on/off for anything Neo *does*.
//!
//! Off: Neo is a conversational assistant only. It can answer, and use read-only (tier 0)
//! tools such as the clock, the calculator or recalling saved notes, but it cannot open apps,
//! set timers or reminders, write notes or memories, or touch files. On: tools run under the
//! normal permission tiers and confirmations.
//!
//! Off is the default and the setting persists in `settings.json` in the data dir.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use neo_core::Tier;

/// What Neo says when asked to act while Actions are off.
pub const ACTIONS_OFF_REPLY: &str =
    "Actions are off, so I can't do that. Turn on Actions if you want me to.";

const KEY: &str = "actions_enabled";

#[derive(Clone, Debug)]
pub struct ActionsSwitch {
    on: Arc<AtomicBool>,
    path: Option<PathBuf>,
}

impl ActionsSwitch {
    /// Always on and not saved (tests, scripted runs).
    pub fn always_on() -> Self {
        Self {
            on: Arc::new(AtomicBool::new(true)),
            path: None,
        }
    }

    /// Backed by `<data_dir>/settings.json`; off unless the user turned it on before.
    pub fn persistent(data_dir: &Path) -> Self {
        let path = data_dir.join("settings.json");
        let on = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.get(KEY).and_then(|b| b.as_bool()))
            .unwrap_or(false);
        Self {
            on: Arc::new(AtomicBool::new(on)),
            path: Some(path),
        }
    }

    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Acquire)
    }

    /// Whether a tool of this tier may run right now.
    pub fn allows(&self, tier: Tier) -> bool {
        tier == Tier::Benign || self.is_on()
    }

    /// Flip the switch (and save it, keeping any other settings in the file).
    pub fn set(&self, on: bool) -> std::io::Result<()> {
        self.on.store(on, Ordering::Release);
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut v = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        v[KEY] = serde_json::Value::Bool(on);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&v)?)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let s = ActionsSwitch::persistent(dir.path());
        assert!(!s.is_on(), "safe default");
        assert!(s.allows(Tier::Benign));
        assert!(!s.allows(Tier::Reversible));
        s.set(true).unwrap();
        assert!(
            ActionsSwitch::persistent(dir.path()).is_on(),
            "survives a restart"
        );
        s.set(false).unwrap();
        assert!(!ActionsSwitch::persistent(dir.path()).is_on());
    }

    #[test]
    fn keeps_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        ActionsSwitch::persistent(dir.path()).set(true).unwrap();
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["actions_enabled"], true);
    }

    #[test]
    fn clones_share_state() {
        let a = ActionsSwitch::always_on();
        let b = a.clone();
        a.set(false).unwrap();
        assert!(!b.is_on());
    }
}

//! Built-in P1 tools (master plan §8.1, §20). Few, excellent, well described (pitfall 7).
#![allow(clippy::new_without_default)] // tools are built explicitly by `registry()`

pub mod basic;
pub mod capture;
mod control;
pub mod convert;
pub mod docs;
mod edit;
pub mod fileops;
pub mod files;
pub mod lists;
pub mod memory;
pub mod pc;
pub mod radio;
pub mod schedule;
pub mod screen;
pub mod system;
pub mod web;
pub mod winhelper;
pub mod winperm;
mod winset;

use std::sync::Arc;

use neo_core::Tier;
use serde_json::Value;

use crate::{Registry, ToolSpec};

pub use memory::load_profile;
pub use schedule::{DueItem, take_due};

pub(crate) fn spec(
    name: &str,
    tier: Tier,
    description: &str,
    schema: Value,
    examples: &[&str],
) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        tier,
        timeout_ms: 10_000,
        undoable: false,
        schema,
        examples: examples.iter().map(|s| s.to_string()).collect(),
    }
}

/// Registry with every built-in tool.
pub fn registry() -> Registry {
    let mut r = Registry::new();
    r.register(Arc::new(basic::TimeNow::new()));
    r.register(Arc::new(basic::Calc::new()));
    r.register(Arc::new(basic::Spell::new()));
    r.register(Arc::new(convert::UnitConvert::new()));
    r.register(Arc::new(convert::MoneyConvert::new()));
    r.register(Arc::new(lists::ListChange::new()));
    r.register(Arc::new(lists::ListShow::new()));
    r.register(Arc::new(winset::PcSwitch::new()));
    r.register(Arc::new(winset::SoundOutput::new()));
    r.register(Arc::new(winset::RecycleEmpty::new()));
    r.register(Arc::new(memory::NotesAdd::new()));
    r.register(Arc::new(memory::NotesList::new()));
    r.register(Arc::new(memory::Remember::new()));
    r.register(Arc::new(memory::Recall::new()));
    r.register(Arc::new(schedule::TimerSet::new()));
    r.register(Arc::new(schedule::ReminderAdd::new()));
    r.register(Arc::new(schedule::ReminderCancel::new()));
    r.register(Arc::new(schedule::ScheduleList::new()));
    r.register(Arc::new(schedule::AlarmSet::new()));
    r.register(Arc::new(schedule::AlarmCancel::new()));
    r.register(Arc::new(system::AppsOpen::new()));
    r.register(Arc::new(files::FilesSearch::new()));
    r.register(Arc::new(files::FilesOpen::new()));
    r.register(Arc::new(files::FilesMove::new()));
    r.register(Arc::new(fileops::FilesCreate::new()));
    r.register(Arc::new(fileops::FilesCopy::new()));
    r.register(Arc::new(fileops::FilesRename::new()));
    r.register(Arc::new(fileops::FilesDelete::new()));
    r.register(Arc::new(fileops::FilesZip::new()));
    r.register(Arc::new(fileops::FilesUnzip::new()));
    r.register(Arc::new(docs::DocRead::new()));
    r.register(Arc::new(screen::ScreenRead::new()));
    r.register(Arc::new(capture::ScreenCapture::new()));
    r.register(Arc::new(capture::CameraCapture::new()));
    r.register(Arc::new(capture::VisionLook::new()));
    r.register(Arc::new(pc::MediaControl::new()));
    r.register(Arc::new(pc::MediaNow::new()));
    r.register(Arc::new(pc::VolumeSet::new()));
    r.register(Arc::new(pc::VolumeGet::new()));
    r.register(Arc::new(pc::BrightnessSet::new()));
    r.register(Arc::new(pc::BrightnessGet::new()));
    r.register(Arc::new(pc::WindowControl::new()));
    r.register(Arc::new(pc::WindowClose::new()));
    r.register(Arc::new(pc::WindowList::new()));
    r.register(Arc::new(pc::SystemLock::new()));
    r.register(Arc::new(pc::SystemPower::new()));
    r.register(Arc::new(pc::SystemStatus::new()));
    r.register(Arc::new(pc::ClipboardRead::new()));
    r.register(Arc::new(control::InputType::new()));
    r.register(Arc::new(radio::RadioSet::new()));
    r.register(Arc::new(radio::RadioGet::new()));
    r.register(Arc::new(web::WeatherGet::new()));
    r.register(Arc::new(web::WebSearch::new()));
    r.register(Arc::new(web::WebRead::new()));
    r.register(Arc::new(web::WebOpen::new()));
    r.register(Arc::new(control::InputErase::new()));
    r.register(Arc::new(edit::TextEdit::new()));
    r.register(Arc::new(edit::Dictate::new()));
    r.register(Arc::new(edit::SaveAs::new()));
    r.register(Arc::new(control::UiNumbers::new()));
    r.register(Arc::new(control::NavGo::new()));
    r.register(Arc::new(control::ScreenClick::new()));
    r.register(Arc::new(control::ScreenFind::new()));
    r.register(Arc::new(control::AppType::new()));
    r.register(Arc::new(control::InputKeys::new()));
    r.register(Arc::new(control::InputScroll::new()));
    r.register(Arc::new(control::UiElements::new()));
    r.register(Arc::new(control::UiClick::new()));
    r.register(Arc::new(control::WindowLocate::new()));
    r.register(Arc::new(control::WindowArrange::new()));
    r.register(Arc::new(control::ClipboardWrite::new()));
    r
}

#[cfg(test)]
mod tests {
    #[test]
    fn all_builtins_have_object_schemas_and_unique_names() {
        let r = super::registry();
        assert!(r.len() >= 13);
        for s in r.specs() {
            assert_eq!(s.schema["type"], "object", "{}", s.name);
            assert!(s.name.contains('.'), "{} must be namespaced", s.name);
            assert!(!s.description.is_empty());
        }
    }
}

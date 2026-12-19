//! "Start with Windows": one small file in the user's Startup folder that starts this copy of
//! Neo, quietly in the tray. The file itself is the setting, so what Settings shows is what
//! Windows will do. Only a file Neo wrote is ever changed or removed.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Passed to Neo when Windows starts it: stay in the tray and wait for the sound devices.
pub const STARTUP_ARG: &str = "--startup";

const FILE: &str = "Neo.cmd";
const MARK: &str = "rem Written by Neo (Settings > App > Start with Windows).";

/// The user's Startup folder. `NEO_STARTUP_DIR` replaces it in tests.
pub fn folder() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("NEO_STARTUP_DIR") {
        return Some(d.into());
    }
    let d = PathBuf::from(std::env::var_os("APPDATA")?)
        .join(r"Microsoft\Windows\Start Menu\Programs\Startup");
    d.is_dir().then_some(d)
}

fn script(exe: &Path) -> String {
    // In a .cmd file `%` starts a variable, so it is doubled; a path can't contain quotes.
    let exe = exe.display().to_string().replace('%', "%%");
    format!(
        "@echo off\r\n{MARK}\r\nchcp 65001 >nul\r\n\
         if exist \"{exe}\" start \"\" /min \"{exe}\" {STARTUP_ARG}\r\n"
    )
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Status {
    Off,
    On,
    /// On, but for another copy of Neo (the other build, or a moved folder).
    OtherCopy,
}

pub fn status(folder: &Path, exe: &Path) -> Status {
    match std::fs::read_to_string(folder.join(FILE)) {
        Ok(s) if s == script(exe) => Status::On,
        Ok(s) if s.contains(MARK) => Status::OtherCopy,
        _ => Status::Off,
    }
}

pub fn set(folder: &Path, exe: &Path, on: bool) -> Result<()> {
    let path = folder.join(FILE);
    if path.exists() && !std::fs::read_to_string(&path).is_ok_and(|s| s.contains(MARK)) {
        if on {
            bail!(
                "{} exists and isn't Neo's, so I left it alone",
                path.display()
            );
        }
        return Ok(());
    }
    if on {
        std::fs::write(&path, script(exe))
            .with_context(|| format!("writing {}", path.display()))?;
    } else if path.exists() {
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_on_and_off_and_leaves_other_files_alone() {
        let d = std::env::temp_dir().join(format!("neo-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Other.lnk"), "x").unwrap();
        let (a, b) = (
            Path::new(r"C:\a ` 100%\neo.exe"),
            Path::new(r"C:\b\neo.exe"),
        );

        assert_eq!(status(&d, a), Status::Off);
        set(&d, a, true).unwrap();
        assert_eq!(status(&d, a), Status::On);
        assert_eq!(status(&d, b), Status::OtherCopy);
        let s = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(
            s.contains(r#"start "" /min "C:\a ` 100%%\neo.exe" --startup"#),
            "{s}"
        );
        set(&d, b, true).unwrap();
        assert_eq!(status(&d, b), Status::On);
        set(&d, b, false).unwrap();
        assert_eq!(status(&d, b), Status::Off);
        set(&d, b, false).unwrap(); // already off

        // Someone else's file with the same name is never overwritten or removed.
        std::fs::write(d.join(FILE), "echo mine").unwrap();
        assert_eq!(status(&d, a), Status::Off);
        assert!(set(&d, a, true).is_err());
        set(&d, a, false).unwrap();
        assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), "echo mine");
        assert!(d.join("Other.lnk").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

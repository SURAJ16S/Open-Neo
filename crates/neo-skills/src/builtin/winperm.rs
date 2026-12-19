//! Windows privacy switches (Settings > Privacy & security > Camera / Microphone). Windows keeps
//! them in the registry's CapabilityAccessManager; apps can read them but only the user may
//! change them, so Neo reports the state and opens the right Settings page.

/// `Some(true)` = allowed, `Some(false)` = blocked, `None` = couldn't tell.
pub fn privacy_allowed(capability: &str) -> Option<bool> {
    #[cfg(windows)]
    {
        let key = format!(
            r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{capability}"
        );
        // The device-wide switch (HKLM) and this user's switch (HKCU): either one off blocks.
        let mut seen = false;
        for hive in ["HKCU", "HKLM"] {
            if let Some(v) = reg_value(&format!(r"{hive}\{key}")) {
                seen = true;
                if v.eq_ignore_ascii_case("deny") {
                    return Some(false);
                }
            }
        }
        seen.then_some(true)
    }
    #[cfg(not(windows))]
    {
        let _ = capability;
        None
    }
}

#[cfg(windows)]
fn reg_value(key: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("reg.exe")
        .args(["query", key, "/v", "Value"])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "    Value    REG_SZ    Allow"
    text.lines()
        .find(|l| l.trim_start().starts_with("Value"))
        .and_then(|l| l.split_whitespace().last())
        .map(str::to_string)
}

/// The Settings page where the user flips a switch.
pub fn settings_page(capability: &str) -> &'static str {
    match capability {
        "microphone" => "ms-settings:privacy-microphone",
        "webcam" => "ms-settings:privacy-webcam",
        _ => "ms-settings:privacy",
    }
}

/// The switch for one app (a substring of its package name, e.g. "WindowsCamera"):
/// `Some("Allow" | "Deny" | "Prompt")`.
pub fn app_privacy(capability: &str, app: &str) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let key = format!(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{capability}"
        );
        let out = std::process::Command::new("reg.exe")
            .args(["query", &key, "/s", "/v", "Value"])
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut in_app = false;
        for line in text.lines() {
            if line.starts_with("HKEY") {
                in_app = line.contains(app);
            } else if in_app && line.trim_start().starts_with("Value") {
                return line.split_whitespace().last().map(str::to_string);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = (capability, app);
        None
    }
}

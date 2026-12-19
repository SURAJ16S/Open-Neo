//! The stop shortcut: one key combination that works in any app (Windows `RegisterHotKey`).
//!
//! Windows delivers it to the thread that registered it, so a small thread owns the
//! registration and waits for messages. Nothing else the user types is seen by Neo.

use std::sync::mpsc;

/// Windows codes for a choice in `neo_app::settings::STOP_KEYS` (modifiers, key); `None` = off.
fn codes(id: &str) -> Option<(u32, u32)> {
    const ALT: u32 = 1;
    const CTRL: u32 = 2;
    const SHIFT: u32 = 4;
    Some(match id {
        "ctrl+alt+q" => (CTRL | ALT, 0x51),
        "ctrl+alt+backspace" => (CTRL | ALT, 0x08),
        "ctrl+shift+f12" => (CTRL | SHIFT, 0x7B),
        "pause" => (0, 0x13),
        _ => return None,
    })
}

type Request = (String, mpsc::Sender<Result<(), String>>);

pub struct StopKey {
    tx: mpsc::Sender<Request>,
    thread: u32,
}

impl StopKey {
    /// Change the shortcut now ("off" removes it). If another app owns the new one, the old one
    /// stays in place and the error says so.
    pub fn set(&self, id: &str) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send((id.to_string(), tx))
            .map_err(|_| "the shortcut isn't available".to_string())?;
        win::wake(self.thread);
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| "the shortcut didn't respond".to_string())?
    }
}

/// Start the thread that owns the shortcut. `pressed` runs on it, so it must be quick.
pub fn start(pressed: impl Fn() + Send + 'static) -> Option<StopKey> {
    let (tx, rx) = mpsc::channel::<Request>();
    let (id_tx, id_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("neo-stop-key".into())
        .spawn(move || {
            let _ = id_tx.send(win::ready());
            let mut current: Option<(u32, u32)> = None;
            while let Some(msg) = win::next() {
                if msg == win::HOTKEY {
                    pressed();
                }
                while let Ok((id, reply)) = rx.try_recv() {
                    let want = codes(&id);
                    let r = if want == current {
                        Ok(())
                    } else {
                        if current.is_some() {
                            win::unregister();
                        }
                        match want {
                            Some(c) if !win::register(c) => {
                                if current.is_some_and(|old| !win::register(old)) {
                                    current = None;
                                }
                                Err("another app already uses that shortcut".to_string())
                            }
                            _ => {
                                current = want;
                                Ok(())
                            }
                        }
                    };
                    let _ = reply.send(r);
                }
            }
        })
        .ok()?;
    let thread = id_rx.recv().ok().filter(|id| *id != 0)?;
    Some(StopKey { tx, thread })
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    pub const HOTKEY: u32 = 0x0312;
    const WM_APP: u32 = 0x8000;
    const NO_REPEAT: u32 = 0x4000;
    const ID: i32 = 1;

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        x: i32,
        y: i32,
        private: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32, remove: u32) -> i32;
        fn PostThreadMessageW(thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    fn empty() -> Msg {
        Msg {
            hwnd: null_mut(),
            message: 0,
            wparam: 0,
            lparam: 0,
            time: 0,
            x: 0,
            y: 0,
            private: 0,
        }
    }

    /// Give this thread a message queue (so `wake` can reach it) and return its id.
    pub fn ready() -> u32 {
        let mut m = empty();
        // SAFETY: `m` is a valid out pointer; remove = 0 only looks.
        unsafe {
            PeekMessageW(&mut m, null_mut(), 0, 0, 0);
            GetCurrentThreadId()
        }
    }

    pub fn next() -> Option<u32> {
        let mut m = empty();
        // SAFETY: `m` is a valid out pointer for the whole call.
        (unsafe { GetMessageW(&mut m, null_mut(), 0, 0) } > 0).then_some(m.message)
    }

    pub fn wake(thread: u32) {
        // SAFETY: no pointers involved.
        unsafe { PostThreadMessageW(thread, WM_APP, 0, 0) };
    }

    pub fn register((modifiers, vk): (u32, u32)) -> bool {
        // SAFETY: a null window means "this thread".
        unsafe { RegisterHotKey(null_mut(), ID, modifiers | NO_REPEAT, vk) != 0 }
    }

    pub fn unregister() {
        // SAFETY: as above.
        unsafe { UnregisterHotKey(null_mut(), ID) };
    }
}

#[cfg(not(windows))]
mod win {
    pub const HOTKEY: u32 = 0x0312;
    pub fn ready() -> u32 {
        0
    }
    pub fn next() -> Option<u32> {
        None
    }
    pub fn wake(_: u32) {}
    pub fn register(_: (u32, u32)) -> bool {
        false
    }
    pub fn unregister() {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_offered_shortcut_has_codes() {
        for (id, _) in neo_app::settings::STOP_KEYS {
            assert_eq!(super::codes(id).is_none(), *id == "off", "{id}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_taken_shortcut_is_reported_and_the_old_one_kept() {
        let (a, b) = (super::start(|| {}).unwrap(), super::start(|| {}).unwrap());
        // Skip quietly if something on this PC already owns either key.
        if a.set("ctrl+shift+f12").is_err() || b.set("ctrl+alt+backspace").is_err() {
            return;
        }
        assert!(b.set("ctrl+shift+f12").is_err(), "owned by a");
        assert!(a.set("ctrl+alt+backspace").is_err(), "b kept its own");
        b.set("off").unwrap();
        a.set("ctrl+alt+backspace").unwrap();
        b.set("ctrl+shift+f12").unwrap();
        a.set("off").unwrap();
        b.set("off").unwrap();
    }
}

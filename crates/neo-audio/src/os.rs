//! Keep Neo listening when another window covers it.
//!
//! Windows 11 treats a program whose window is hidden or covered as background work: it lowers
//! the CPU speed it runs at ("power throttling") and stretches its timers, so a loop that sleeps
//! 5 ms wakes late, the mic's buffer overflows and speech is lost. Neo is a voice assistant that
//! is *meant* to sit behind other windows, so it opts out, and its audio thread asks for the
//! scheduling class Windows built for audio.

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    #[repr(C)]
    struct PowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThread() -> *mut c_void;
        fn SetProcessInformation(
            process: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
        fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    }

    /// Everything Neo starts (the voice engine, PC helper, Ollama, the web view) joins a job
    /// that Windows ends when Neo ends, however Neo ends (Quit, crash, killed).
    pub fn kill_children_on_exit() -> bool {
        // JOBOBJECT_EXTENDED_LIMIT_INFORMATION is 144 bytes on 64-bit Windows; LimitFlags sits
        // at offset 16. 0x2000 = kill everything when the job closes, 0x800 = a process may
        // still opt out with CREATE_BREAKAWAY_FROM_JOB (apps the user asked Neo to open do).
        let mut info = [0u8; 144];
        info[16..20].copy_from_slice(&(0x2000u32 | 0x800).to_le_bytes());
        // SAFETY: valid pointers and sizes; the job handle is deliberately never closed, so it
        // lives exactly as long as this process.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return false;
            }
            SetInformationJobObject(job, 9, info.as_ptr() as *const c_void, info.len() as u32) != 0
                && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
        }
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
    }
    #[link(name = "avrt")]
    unsafe extern "system" {
        fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> *mut c_void;
    }

    pub fn no_power_throttling() -> bool {
        // ProcessPowerThrottling = 4. Control both "execution speed" (0x1) and "timer
        // resolution" (0x4), state 0 = not throttled.
        let s = PowerThrottlingState {
            version: 1,
            control_mask: 0x1 | 0x4,
            state_mask: 0,
        };
        // SAFETY: plain Win32 calls with a valid pointer to a correctly sized struct.
        let ok = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                4,
                &s as *const _ as *const c_void,
                size_of::<PowerThrottlingState>() as u32,
            )
        } != 0;
        // 1 ms timers while Neo runs: the audio loop's short sleeps stay short.
        // SAFETY: no pointers involved.
        unsafe { timeBeginPeriod(1) };
        ok
    }

    pub fn audio_thread() -> bool {
        let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        let mut index = 0u32;
        // SAFETY: `task` is NUL-terminated and outlives the call; `index` is a valid out pointer.
        unsafe {
            let h = AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index);
            SetThreadPriority(GetCurrentThread(), 2); // THREAD_PRIORITY_HIGHEST
            !h.is_null()
        }
    }
}

/// Opt this process out of Windows' background throttling. Call once at start-up.
/// Returns whether Windows accepted it (always false off Windows). `NEO_NO_BOOST=1` skips it.
pub fn keep_awake_in_background() -> bool {
    if std::env::var_os("NEO_NO_BOOST").is_some() {
        return false;
    }
    #[cfg(windows)]
    return win::no_power_throttling();
    #[cfg(not(windows))]
    false
}

/// Make everything this process starts end when it ends (Windows job object). Call once,
/// early, in the app only. Programs that must outlive Neo (apps it opens for the user) start
/// with `CREATE_BREAKAWAY_FROM_JOB` (0x0100_0000).
pub fn kill_children_on_exit() -> bool {
    #[cfg(windows)]
    return win::kill_children_on_exit();
    #[cfg(not(windows))]
    false
}

/// Give the calling thread audio scheduling priority. Call from the audio thread itself.
pub fn prioritise_audio_thread() -> bool {
    if std::env::var_os("NEO_NO_BOOST").is_some() {
        return false;
    }
    #[cfg(windows)]
    return win::audio_thread();
    #[cfg(not(windows))]
    false
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn windows_accepts_the_opt_out_and_audio_priority() {
        assert!(super::keep_awake_in_background());
        assert!(super::prioritise_audio_thread());
    }
}

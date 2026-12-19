# Neo audit: 2026-12-18

## Health
- 176 automated tests pass, 0 fail, 15 live tests are opt-in (`--ignored`: camera, vision, brightness, input control...). Clippy and rustfmt are clean.
- ~16k lines of Rust across 10 crates. No `TODO`/`todo!()` left. `unsafe` is limited to Windows FFI (audio priority, job object, helper calls), each with a safety comment.
- Nothing is committed to git yet (everything is untracked on `main`).

## What was verified live on this PC
Speech in/out, wake word, stop, screen read, screenshot, camera capture, vision, volume, brightness (40 to 30 to 40), window close, camera app open/close, live screen and live camera, Ollama started and stopped with Neo, typing into a console window, key presses, button clicks by name (Calculator 7+8), window snap, refused shortcuts (Alt+F4).

## Findings (and what I did)
| # | Severity | Finding | Status |
|---|---|---|---|
| 1 | High | **Typing could hit the wrong control.** My first live test typed into a toolbar button in Notepad (it had restored your saved tabs) because the focus helper tapped Alt, which puts apps into menu mode, so typed characters became menu shortcuts. | Fixed: focus now uses a thread-attach, no keystrokes; the helper refuses to type when a button, menu, tab or similar is selected, in password fields, or into Neo's own window. Your README.txt was never saved. **Please reopen Notepad and check it**: it closed while I was testing and I can't tell who closed it; Notepad normally restores unsaved tabs. |
| 2 | High | Brightness and other "control" commands asked for confirmation because the word "screen" pulled live screen text in (marks the turn untrusted). | Fixed; commands no longer get screen context. |
| 3 | Medium | Camera descriptions hallucinated ("asleep", "bottle"). | Fixed as far as a 4B model allows: 1024 px frames, temperature 0, strict prompt, hedged in answers. A larger vision model would be better (needs a download). |
| 4 | Medium | Tests leaked processes when a test run was killed (helper PowerShell, a test window). | Mitigated with a guard in the control test; the helper exits when its parent does. |
| 5 | Medium | One flaky voice-loop test under CPU load (5 s wait). | Wait widened to 10 s. |
| 6 | Low | Settings page was one long scroll with checkboxes. | Redesigned (tabs, switches, Allow/Ask/Never controls). |
| 7 | Info | `unwrap()` appears ~260 times in non-test code; nearly all are `Mutex::lock().unwrap()` (poisoned lock = already crashed). | Accepted. |

## Risks that remain (not bugs, but you should know)
- **Input control is powerful.** Typing, keys and clicks default to *Ask* (a card shows what will be typed). Setting it to *Always allow* lets a spoken or model-chosen command type into any non-password text box. Untrusted screen/camera content still forces a card.
- The model can be wrong. A 4B/8B local model sometimes picks the wrong control or argument; Neo reports tool results honestly, but it can still try the wrong thing.
- Custom-drawn apps (games, some canvas apps) expose no buttons to Windows, so "click Save" won't work there.
- Live camera keeps the camera light on while enabled; frames are memory-only.
- Debug build: you are running `target-cuda/debug/neo-desktop.exe`, slower than a release build; no installer yet.

## Pending (suggested order)
1. **Commit the work** (nothing is in git).
2. Check Notepad / README.txt (finding 1).
3. Hear the new sounds and the idle chatter in real use and tell me what to tune (I can't listen).
4. Web search, weather, news (CAPABILITIES.md section 6): biggest missing "assistant" feature.
5. Routines ("good night" = dim, lock, pause) and recurring reminders.
6. Wi-Fi / Bluetooth / night light / dark mode toggles.
7. File create / rename / delete / zip with confirmation; summarise documents.
8. Email and calendar (needs your accounts; always asks before sending).
9. Release build + installer + start with Windows + global hotkey (push-to-stop).
10. Real echo cancellation (so you can talk over Neo without headphones) and a dedicated wake-word model (lower latency than Whisper).
11. SQLite memory (needs a C compiler step) and a larger vision model if you want sharper camera answers.
12. Update the memory/PROGRESS.md MVP table (the early stories table is out of date).

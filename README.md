<div align="center">

# Neo

**A voice assistant for Windows that runs on your own PC and can use it for you.**

Say "Hello Neo". It opens apps, clicks buttons, types, edits text, manages files, sets alarms and answers questions.<br>
Speech recognition, the language model and the voice all run locally. No account, no API key, no subscription.

![Platform](https://img.shields.io/badge/platform-Windows%2011-0078D6)
![Rust](https://img.shields.io/badge/built%20with-Rust-B7410E)
![GPU](https://img.shields.io/badge/GPU-NVIDIA%20CUDA-76B900)
![License](https://img.shields.io/badge/license-MIT-blue)
![Status](https://img.shields.io/badge/status-early%20development-orange)

<img src="docs/images/orb.png" width="720" alt="Neo's main window: a glowing orb of 16,000 points that moves with your voice and Neo's">

[What it does](#what-it-does) · [Install](#install) · [Things to say](#things-to-say) · [Safety](#safety) · [Privacy](#privacy) · [How it works](#how-it-works) · [Contributing](#contributing)

</div>

> [!IMPORTANT]
> Neo is early software and has been tested on one PC. You build it from source, and it needs Windows 11 and an NVIDIA graphics card. There is no installer yet.

## Why Neo

- **It acts, not just talks.** Neo has more than 70 built-in tools, from volume and Wi-Fi to clicking a button in another app.
- **It is quick.** Common commands are understood by rules, without waiting for the language model. A short spoken command takes about 0.15 seconds to transcribe on an RTX 4050 laptop.
- **You stay in charge.** Actions are off until you turn them on, 14 permission groups decide what needs asking, and most changes can be undone with "undo".
- **It tells you when it can't.** Neo checks the result of many actions and says so when something did not work.
- **You can interrupt it.** Talk over it, say "stop", or press Ctrl+Alt+Q in any app.

## What it does

| Area | What Neo can do |
|---|---|
| **Voice** | Wake phrase, interrupting mid-sentence, echo and noise filtering, waiting when your sentence sounds unfinished |
| **Apps and windows** | Open any installed app; switch, minimise, maximise, snap and close windows |
| **Clicking** | Click buttons, links, tabs and icons by name, or say "show numbers" and then "click 5" |
| **Typing and editing** | Type into other apps, dictate, delete or replace words and sentences, fix grammar, change the tone, draft a letter |
| **Seeing** | Read the screen, take screenshots, describe the screen or camera picture with a local vision model |
| **Files** | Find, open, create, copy, move, rename, zip and delete (to the Recycle Bin); summarise PDF, Word, PowerPoint, Excel and text files |
| **PC settings** | Volume, brightness, dark mode, night light, do not disturb, energy saver, microphone mute, Wi-Fi, Bluetooth, lock, shut down |
| **Time and lists** | Alarms, timers, repeating reminders, notes, shopping and to-do lists |
| **Web** | Search, weather, news headlines, reading a page, opening sites, playing a YouTube video or channel |
| **Sums** | Arithmetic, percentages, splitting a bill, units, currencies, spelling |
| **Routines** | Several steps under one name, such as "good night", run by voice or at a set time |
| **Memory** | Remembers facts you tell it and earlier conversations, on your PC only |

[CAPABILITIES.md](CAPABILITIES.md) has the full list, including what only partly works.

## Things to say

You don't need exact words. "Start Chrome", "launch Chrome" and "can you open Chrome for me" all do the same thing.

| Say | What happens |
|---|---|
| "Open Notepad and type hello world" | Opens a new tab in Notepad and types it |
| "Open YouTube and play lofi music" | Plays the first match |
| "Show numbers", then "click 5" | Puts a number on everything clickable, then clicks number 5 |
| "Replace Monday with Tuesday" | Edits the text in the app you are using |
| "Wake me up at 6:30" | Sets an alarm that rings until you answer it |
| "Add milk and eggs to my shopping list" | Saves both items |
| "Summarise the lease PDF" | Finds the file, reads it and tells you the main points |
| "What's 18 percent of 2400?" | Works it out exactly, without the language model |
| "When I say movie time, dim the screen and pause the music" | Creates a routine |
| "Undo" | Puts back the last change, where that is possible |

The **GUIDE** button in the app lists many more, with search.

<p align="center"><img src="docs/images/guide.png" width="720" alt="The searchable guide inside Neo, with example sentences for each kind of task"></p>

## What you need

| | |
|---|---|
| **System** | Windows 11 |
| **Graphics card** | NVIDIA. Tested on an RTX 4050 Laptop with 6 GB, where Neo's speech and language models use about 4 GB together |
| **Memory** | Tested with 16 GB |
| **Disk** | About 12 GB for the CUDA toolkit and all the models, plus the Visual Studio Build Tools and about 5 GB for a debug build |
| **Other** | Microphone and speakers |

Only the RTX 40 series has been tested. For another series, change one line in the build settings (step 3).

## Install

Run the commands in PowerShell. Most of the time goes on downloads.

### 1. Install the tools

```powershell
winget install Rustlang.Rustup
winget install Python.Python.3.12
winget install Ollama.Ollama
winget install Nvidia.CUDA
winget install Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

Open a new PowerShell window afterwards, so it finds the new programs. If CUDA was installed before the Visual Studio Build Tools, run the CUDA installer again so it adds its Visual Studio support.

### 2. Get the code

```powershell
git clone https://github.com/SURAJ16S/Open-Neo.git
cd Open-Neo
```

Keep the folder path short, for example `C:\Users\you\Open-Neo`. The compiler tools fail when paths get longer than about 260 characters, and the build adds a lot of its own.

### 3. Set up the build

```powershell
py -3.12 -m pip install --target .tools/libclang libclang
Copy-Item .cargo/config.example.toml .cargo/config.toml
```

Open `.cargo/config.toml` and check two things:

- The CUDA version in the paths matches the one you installed. The file says `v13.5`.
- `CMAKE_CUDA_ARCHITECTURES` matches your card: `75` for RTX 20, `86` for RTX 30, `89` for RTX 40, `120` for RTX 50.

### 4. Download the models

Language model, and the optional vision model for "what do you see?":

```powershell
ollama pull qwen3:4b-instruct
ollama pull qwen3-vl:4b-instruct
```

Speech recognition (574 MB):

```powershell
New-Item -ItemType Directory -Force "$HOME\.neo\models\kokoro"
curl.exe -L -o "$HOME\.neo\models\ggml-large-v3-turbo-q5_0.bin" "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin"
```

Neo's voice (354 MB, plus a small Python environment):

```powershell
py -3.12 -m venv "$HOME\.neo\py"
& "$HOME\.neo\py\Scripts\python.exe" -m pip install kokoro-onnx pedalboard
curl.exe -L -o "$HOME\.neo\models\kokoro\kokoro-v1.0.onnx" "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.onnx"
curl.exe -L -o "$HOME\.neo\models\kokoro\voices-v1.0.bin" "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin"
```

Without the voice files Neo uses a built-in Windows voice. Without the speech file it uses the basic Windows recognizer, which is much less accurate.

### 5. Build and run

```powershell
cargo build -p neo-cli -p neo-desktop
.\target-cuda\debug\neo-desktop.exe
```

The first build compiles whisper.cpp for your graphics card. It took about 9 minutes on an i7-13700HX. Neo starts Ollama itself if it isn't running.

### 6. First steps

1. Say **"Hello Neo"**.
2. Turn on **ACTIONS** (top right) when you want Neo to do things. Until then it only talks.
3. Open **Settings > Status** to check that everything is found. It offers a fix button for common problems.

Say "please stop" three times to send Neo back to sleep.

## Safety

Software that can click and type needs limits. These are Neo's:

- **Actions switch.** Off by default. While it is off, Neo can answer but not change anything.
- **Permissions.** Each of 14 groups is set to Allow, Ask or Never. Typing, clicking, closing windows, Wi-Fi and Bluetooth start on Ask.
- **Some things always ask.** Shutting down, and moving, renaming or deleting files, can't be set to Allow.
- **Deleting means the Recycle Bin.** File tools work only in Documents, Downloads and Desktop, and never overwrite a file.
- **Password fields are off limits.** Neo does not type into them.
- **Outside text is not trusted.** If a web page, document or screen that Neo has read is involved, actions ask first, even when set to Allow.
- **A record is kept.** Every tool use goes into a log in which each entry is chained to the one before, so edits show up.

<p align="center"><img src="docs/images/permissions.png" width="720" alt="The permissions page: each kind of action can be set to Allow, Ask or Never"></p>

These limits lower the risk but do not remove it. A small language model can misunderstand you, so leave typing and clicking on Ask until you trust it.

## Privacy

Your voice, screen, camera pictures, documents and conversations are processed on your PC. Neo has no telemetry.

**What uses the internet**, only when a question or command needs it:

| For | Neo contacts | What is sent |
|---|---|---|
| A web search | Bing, with DuckDuckGo and Wikipedia as backups | The search words |
| News | Google News | The topic |
| Weather | Open-Meteo | The city |
| Currency conversion | open.er-api.com | Nothing about the amount or currencies |
| A web page or YouTube | That site | The page address or search words |

As with any connection, these services can see your IP address.

**What is stored**, all in `%USERPROFILE%\.neo`: settings, notes, lists, schedule, routines, facts you asked it to remember, conversations, the action log, and the last 300 sentences Neo heard as text (`heard.log`). These files are not encrypted. Sound recordings are never kept. You can turn off and erase conversation memory in **Settings > Personality**.

## How it works

```mermaid
flowchart LR
    Mic([Microphone]) --> VAD[Speech detection<br>echo and noise filter]
    VAD --> STT[Whisper large-v3-turbo<br>on the GPU]
    STT --> Rules{Known<br>command?}
    Rules -- yes --> Gate[Permission check]
    Rules -- no --> LLM[Qwen3 4B<br>through Ollama]
    LLM -- needs a tool --> Gate
    Gate --> Tools[70+ tools]
    Tools --> Reply[Reply]
    LLM -- just an answer --> Reply
    Reply --> TTS[Kokoro voice]
    TTS --> Speaker([Speakers])
```

1. **Listening.** Neo waits for its wake phrase, then records until you finish the sentence.
2. **Rules first.** A hand-written parser handles commands it recognises straight away. On wording it had never seen, it understood 82% of commands by itself.
3. **Language model second.** Everything else goes to a local model, which can answer or call tools in several steps.
4. **Doing it.** To click and type, Neo uses Windows' accessibility interface. If an app doesn't name its controls, Neo reads the window's text, and then tries the vision model.

### Project layout

| Folder | What's in it |
|---|---|
| `crates/neo-core` | Events, states and configuration |
| `crates/neo-audio` | Microphone, speakers, speech detection |
| `crates/neo-voice` | Wake phrase, Whisper, Kokoro, interruptions |
| `crates/neo-llm` | Ollama client and streaming |
| `crates/neo-agent` | Command rules, prompts, the agent loop, routines |
| `crates/neo-skills` | The tools, permissions and undo |
| `crates/neo-security` | Risk levels, action log, handling of untrusted text |
| `crates/neo-app` | Puts it together for both apps |
| `apps/neo-desktop` | Desktop app (Tauri 2) |
| `apps/neo-cli` | Command-line version |
| `ui/orb` | The orb, settings and guide: one HTML file with no framework |
| `eval` | Test sentences and live tests |

## Command line

The same assistant without a window, useful for testing:

```powershell
.\target-cuda\debug\neo.exe                          # type to Neo
.\target-cuda\debug\neo.exe --doctor                 # check the model server, models and log
.\target-cuda\debug\neo.exe --once "what time is it" # one question, then exit
.\target-cuda\debug\neo.exe --dry-run                # say what would be done, without doing it
.\target-cuda\debug\neo.exe --voice                  # talk to Neo in the terminal
```

## Configuration

Most options are in **Settings**. These environment variables work for both apps:

| Variable | Meaning | Default |
|---|---|---|
| `NEO_FAST_MODEL` | Ollama model for most replies | `qwen3:4b-instruct` |
| `NEO_MAIN_MODEL` | Ollama model for longer tasks | `qwen3:4b-instruct` |
| `NEO_LLM_URL` | Address of the Ollama server | `http://127.0.0.1:11434` |
| `NEO_DATA_DIR` | Where Neo keeps its data | `%USERPROFILE%\.neo` |

If you point `NEO_LLM_URL` at another computer, your conversations go there.

## Troubleshooting

| Problem | Try |
|---|---|
| Neo mishears almost everything | The top left of the window should say `hearing: whisper`. If it says `windows-sapi`, the speech file is missing from `%USERPROFILE%\.neo\models` |
| Neo talks but does nothing | Turn on **ACTIONS** at the top right |
| It can't reach the language model | Check that Ollama is installed, then run `neo.exe --doctor` |
| The build can't find CUDA, CMake or libclang | Check the paths in `.cargo/config.toml` |
| The build says the C compiler "is not able to compile a simple test program" | The folder path is probably too long. Move the project somewhere shorter, such as `C:\Users\you\Open-Neo` |
| A `cublas` DLL is missing at start | Add the CUDA `bin\x64` folder to your PATH, then open a new window |
| It can't click something | Say "show numbers", then "click" and the number |

## Known limits

- Windows and NVIDIA only. English only; a few Hindi-style commands work when typed.
- No email, calendar, WhatsApp or smart-home support.
- It does not tell voices apart: anyone near the microphone can wake it.
- Alarms don't ring while the PC sleeps.
- Scanned PDFs can't be read.
- The small models make mistakes, above all in camera descriptions, translation and live facts such as prices.

## Where it's going

Ideas for what comes next, in no fixed order. Help is welcome with any of them:

- An installer and ready-made releases
- Support for AMD and Intel graphics, and for PCs without a graphics card
- Newer speech models, such as NVIDIA Parakeet
- More languages
- Calendar and email
- Recognising who is speaking

## Contributing

Bug reports, new ways of saying things and pull requests are all welcome.

**The easiest way to help:** find a sentence Neo doesn't understand and add it to [`eval/phrasings.txt`](eval/phrasings.txt) under the tool it should use. The tests will show whether it works.

Before you open a pull request, run:

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
```

Quit Neo first, or the build can't replace the running program. If you changed how commands are understood, also run `python eval/run_actions.py`, which tests the language model without doing anything on your PC. The scripts in `eval/live` really open windows and use the mouse and keyboard, so don't touch the PC while they run.

A new tool should say what it changes, have the right risk level, and be undoable if it can be. Please report security problems privately through the repository's **Security** tab, not in a public issue.

## Credits

Neo stands on [whisper.cpp](https://github.com/ggml-org/whisper.cpp) and [whisper-rs](https://codeberg.org/tazz4843/whisper-rs), [Ollama](https://ollama.com), [Qwen3](https://github.com/QwenLM/Qwen3), [Kokoro](https://huggingface.co/hexgrad/Kokoro-82M) and [kokoro-onnx](https://github.com/thewh1teagle/kokoro-onnx), [pedalboard](https://github.com/spotify/pedalboard) and [Tauri](https://tauri.app). The icons are from [Lucide](https://lucide.dev). Weather data is by [Open-Meteo](https://open-meteo.com). Exchange rates are by [ExchangeRate-API](https://www.exchangerate-api.com).

## License

Neo's code is available under the [MIT License](LICENSE). Contributions are accepted under the same licence.

The models and Python packages you download have licences of their own. One to know about is pedalboard, which is GPL-3.0; Neo runs it in a separate program and does not include it.

Neo is an independent project and is not connected with NVIDIA, Microsoft or any other company named here.

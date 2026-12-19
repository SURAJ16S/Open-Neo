# What Neo can do, and what an assistant like Neo should be able to do

Safety tiers: reading is free; changing things needs the **Actions** switch on; risky things (close, power, move files) ask first. Permissions are set in Settings.

## 1. Talking and listening

**Works now**

- Wake word ("hello neo"), sleep command, always-on stop word ("stop", "be quiet"), STOP button, Esc
- Speech to text (Whisper, offline) · text to speech (Kokoro, British voice, effect, speed)
- Talk over Neo (interrupt), echo and noise filtering
- Waits when a sentence sounds unfinished, joins the halves, and thinks out loud when slow
- Remembers earlier conversations (on this PC only; switch and Forget all in Settings > Personality)

**Partly works**

- Follow-up questions after a web search may lose the thread

**Not built yet**

- voice profiles (only your voice)
- multiple languages
- read-aloud of any selected text

## 2. Awareness (seeing)

**Works now**

- Read the screen as text (UI Automation + OCR)
- Live screen mode
- Screenshot (saved + clipboard)
- Camera photo
- "What do you see?" on screen or camera (local vision model)
- Live camera mode (in memory, nothing saved)
- **Read documents** ("summarise the lease pdf", "what does it say about rent?"; PDF, Word, PowerPoint, Excel, text; not scanned pages yet)

**Partly works**

- Camera descriptions come from a small model and can miss detail

**Not built yet**

- Watch for something on screen and alert you

## 3. PC control

**Works now**

- Volume (get, set, up, down, mute)
- **Brightness (built-in display)**
- Media (play, pause, next, previous, what's playing)
- Windows: list, switch to, minimise, maximise, restore, close, minimise all, show desktop
- Lock
- Shut down / restart / sleep (60 s delay, always asks)
- Battery and system status
- Read clipboard
- Open apps and websites (Chrome, Notepad, camera, settings, etc.)
- Write to clipboard
- **Type text, press keys and shortcuts, scroll** (into the window you name or the one in front; never into password fields)
- **Click buttons, links, tabs and checkboxes by name; list what can be clicked**
- Find where a window is, snap it left/right/top/bottom/center/maximize
- **Wi-Fi and Bluetooth on/off and status** (asks first by default)
- Night light, dark mode, do not disturb, energy saver
- Several commands in one sentence ("open terminal, type ipconfig and press enter")
- Erase text: that, last word(s), line, everything, a named word; replace X with Y
- Type with spoken punctuation ("comma", "new line", "sam at example dot com"), today's date, capitals, and into a named box ("type Sam in the first name box")
- Edit by word, sentence, line or paragraph: delete, select, replace one or every place, insert, capitals, move the cursor; "undo" restores the text
- Fix spelling and grammar, make polite/formal/shorter, draft a letter (local model; "undo" restores)
- "Save this as report" (never over an existing file); typing in Notepad; any alphabet (é, ₹, Hindi)
- "Show numbers" then "click 5"
- Maximise, minimise, restore, switch, snap, side by side
- Open any installed app

**Partly works**

- Audio output switch
- Empty the Recycle Bin
- External monitors: brightness needs the monitor's own buttons (software can't dim most of them)
- Bold, italic, underline: tried live in a browser box only. Sizes, alignment, bullets and headings send the shortcuts for Word, WordPad and Google Docs; not tried live
- Dictation: "start dictation" ... "stop dictation". Tried live with typed sentences, not yet by voice
- Translate: works, but the small local model's Hindi is poor
- "click the second video / third link" (new, depends on the page)
- Open websites and site searches (new)

**Not built yet**

- Airplane mode
- Resolution / multi-monitor
- Kill a stuck process
- Clean temp files
- Install or update apps
- Printing

## 4. Files

**Works now**

- Search files
- Open a file
- Move files (asks first)
- **Create, rename, copy, move, delete (Recycle Bin), zip, unzip** in Documents, Downloads and Desktop; never overwrites, can be undone
- **Summarise a document**

**Not built yet**

- Summarise a folder
- Find duplicates, large files

## 5. Time, memory, planning

**Works now**

- Time and date
- Calculator
- Timers
- Reminders
- List what's scheduled
- Notes (add, list)
- Remember and recall facts about you
- Timers and reminders are **spoken**
- **Repeating reminders** ("remind me every weekday at 9 am to ...", "stop reminding me to ...")
- To-do lists
- **Routines** (Settings > Routines): "good night", "good morning" or your own; by name, or by themselves at a set time · "when I say movie time, dim the screen and pause the music" · "run good night every day at 11 pm" · "what routines do I have"

**Not built yet**

- Alarms that ring while the PC sleeps
- Calendar events

## 6. Knowledge and the internet

**Works now**

- Answers general questions with the local language model (offline)
- **Web search** ("look it up", facts, prices, how-to; Bing, with DuckDuckGo and Wikipedia as backups)
- **Weather and forecast** (now / today / tomorrow / week; saves your city)
- **News headlines**
- Read a public web page and summarise it
- Unit and currency conversion

**Partly works**

- Live numbers (prices, scores) come from search snippets and can be out of date
- Translation

## 7. Communication (needs your accounts, always asks before sending)

**Not built yet**

- Email read / draft / send
- Calendar
- Messages (WhatsApp, Telegram, Slack)
- Phone calls
- Notification reading

## 8. Work and creation

**Works now**

- Write or rewrite text in the app you're in

**Not built yet**

- Summarise what's on screen into a note
- Explain / fix errors on screen (can read them now, can't edit)
- Coding helper (run commands, edit files in a project)
- Spreadsheet / document generation

## 9. Smart home and devices

**Not built yet**

- Lights, plugs, TV, speakers
- Phone sync
- Music services (Spotify search) beyond play/pause

## 10. The assistant itself

**Works now**

- Settings page, permissions, "Is everything running?" checkup with one-click fixes
- Actions on/off switch, confirmation cards, audit log, undo for volume/brightness
- Everything stops when you close Neo
- **Start with Windows** (Settings > App, off by default; starts hidden in the tray)
- **Stop shortcut** Ctrl+Alt+Q in any app (Settings > App)

**Not built yet**

- Personality / name / voice profiles to switch
- Usage summary ("what did you do today?")
- Phone / mobile companion

## Click anything, icons, going back (latest)
- **"click Apps in Settings"**: `ui.click` finds the control by name (UI Automation); if the app doesn't name it, `screen.click` reads the window with OCR and clicks the matching visible text.
- **Icons**: about 80 icons are mapped from what people say ("magnifying glass", "three dots", "hamburger menu", "trash can", "gear", "bell"...) to the names apps give them (57/57 test phrasings covered). If an icon still isn't found, the vision model looks at a screenshot of that window (deleted right away) and Neo clicks where it points, then says whether the screen changed.
- **"go back / forward / up"**: `nav.go` presses the app's own Back button, else Alt+Left/Right/Up, and reports if the screen changed.
- Permissions: all of these sit in the **control** group (Ask by default); the screenshot step honours the screen setting.
- Verified live on Windows Settings (opened by the test): click Apps, go back, search icon by synonym, and visual clicks on a menu item and the back arrow. The visual search-icon click did not change the screen, and Neo says so when that happens.

## Everyday tasks (added 19 Dec 2026)

**Works now**

- Lists: "add milk and eggs to my shopping list", "what's on my to-do list", "take milk off", "mark call Sam as done", "clear my shopping list"; any list name; "undo" restores
- Sums: "what's 18 percent of 2400", "25 percent off 1200", "split 1200 between 4 people", "square root of 144"; lakh and crore understood
- Units: length, weight, volume, temperature, speed, area, time, file size ("how many cm in 5 feet 6 inches")
- Currency: "convert 100 dollars to rupees"; one table of rates is downloaded a day (rates by exchangerate-api.com), so amounts and currencies never leave this PC
- Spelling: "how do you spell necessary"
- Alarms: "wake me up at 6:30", "set an alarm for 6 am every weekday", "cancel my 6 am alarm"; rings every 30 s for 10 minutes until answered
- Dark mode, microphone mute, night light, do not disturb, energy saver: changed and read back, "undo" works. The last three open their Settings page for a moment
- "What's using my memory"

**Partly works**

- Answering an alarm by voice ("stop", "snooze", "I'm up", no "hello Neo" needed): tried live by typing, not yet by voice. The PC must be on and awake, and the sound not muted
- Choosing the speaker: listing tried live; switching not tried (one device connected). Neo's own voice may stay on the old speaker until restarted
- Emptying the Recycle Bin: always asks and can't be undone. The asking was tried live, the emptying not

**Not built yet**

- Calendar, email, WhatsApp, force-closing a stuck app, YouTube search inside the page, bookmarks, downloads

## Ways of saying things, and the guide (added 19 Dec 2026)

**Works now**

- **GUIDE** button under Settings: what to say for every kind of task, with search. A test checks that every example in it is understood (rows that need the language model are marked `ai` and not checked)
- Over 1,050 different sentences are checked without the language model. On wording never seen before, 82% of commands were understood by the rules at once; the rest go to the language model
- YouTube: "play a video from the Deshbhakt channel" starts that channel's newest video; "play X on YouTube" starts the first match; "open the X channel" shows it. If YouTube's pages change, Neo opens the search instead and says so

**Partly works**

- Some Hindi-style commands ("chrome kholo", "volume kam karo") work when written that way; not tried by voice

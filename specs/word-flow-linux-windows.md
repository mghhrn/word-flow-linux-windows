# Word Flow for Linux and Windows: specification

Written 1 January 2027, for a new session working in a new, empty repository.

## 1. What to build

Word Flow is private dictation: **hold a key, speak, release, and the text appears at the cursor** in almost any app. A Mac version exists. Build the same product for Linux first, then Windows, in one repository.

| | Linux (build first) | Windows (build second) |
|---|---|---|
| Target | Ubuntu 26.04 LTS desktop: GNOME 50, Wayland, x86-64 | Windows 11, x86-64 |
| Package | `.deb` | Per-user installer |
| Tester | A friend with an Ubuntu 26.04 laptop. Replies may take days | Nobody yet. Find one before starting it |

The owner has only an Apple Silicon Mac. You cannot run the Linux build on real hardware, so section 13 (self-test and test rounds) is part of the product, not an extra.

**Not verified yet:** that the friend runs standard Ubuntu (GNOME) and not Kubuntu or another flavour, their processor, and their keyboard. The probe in milestone 1 reports all three.

### Reference code

The Mac app is public, Apache 2.0, by the same owner: <https://github.com/mghhrn/word-flow>, commit `adaabf337a659e5f1cc661d7a66da776085e2d6c`. Clone it beside the new repository and read it. Where this spec says **port**, reproduce that file's behaviour exactly, including its constants and its unit tests. Where this spec and the Mac code disagree, this spec wins.

Never copy code from `rmay1er/tinyasr-desktop`: it is GPL-3.0. Check the licence of any other dictation project before reading it for ideas, and copy no code from them.

## 2. Rules that must not be broken

1. Audio and transcripts never leave the computer, and are never written to disk, logs, crash dumps or the self-test report. The last transcript lives in memory only.
2. The microphone is open only while the key is held.
3. The only network code is the language downloader. It runs only when the user clicks Download, and contacts only Hugging Face and the servers it redirects to, over HTTPS.
4. No analytics, crash reporting, update checks or accounts.
5. Never record or insert in a field known to be a password field, on the lock screen, or in a system password prompt. Show a short message instead.
6. Inserted text never contains Return, Tab or other control characters, whichever method is used: a Return could send a message or run a command.
7. The component that can see the keyboard never reports, stores or logs which ordinary keys were pressed (section 6).

**Left out on purpose. Do not add:** live text, automatic language detection, AI rewriting, transcript history, paragraph formatting, auto-update, a press-to-toggle mode.

## 3. One repository for both systems

**Decision: one new repository for Linux and Windows, separate from the Mac one.** Suggested name: `word-flow-desktop`.

- The engine is a Rust library with no dependencies, and its source has code for x86-64 processors. About half of the app is pure logic that is the same everywhere.
- What differs (keys, insertion, microphone, overlay, windows) sits behind traits, in separate crates. A change for one system cannot break the other without CI noticing, because CI builds and tests both on every push.
- The Mac app stays in Swift in its own repository. It works, and rewriting it would gain nothing. The ported unit tests keep the behaviour the same.

Use **Rust**, one Cargo workspace:

```
crates/
  core/            no system calls: dictation controller, hold-key machine, pause splitter,
                   transcript joiner, spacing, catalogue, language store, settings, traits
  engine/          TinyASR behind the SpeechEngine trait
  packs/           the only network code: download, verify, unpack, install
  linux-app/       the Linux app: GTK 4 and libadwaita windows, tray, PipeWire, D-Bus
  linux-keywatch/  the small system service that watches the hold key
  windows-app/     the Windows app (milestone 5)
  dev/             developer tool, never shipped
gnome-extension/   GNOME Shell extension: insertion, overlay, language shortcut
packaging/         deb files, later the Windows installer
testdata/          only audio that may be public. Never the owner's voice
```

**The interfaces are native and separate**, with shared state and wording in `core`. GTK 4 and libadwaita suit Ubuntu best: native look, Wayland, screen reader support, and correct shaping for the native names of 94 languages. They are a poor fit on Windows, where the windows are made of the controls that Windows itself brings. (WebView2 was the first recommendation. It keeps a profile on disk, makes connections and sends crash reports of its own, and the dictated text in "Try it here" would pass through it. That does not fit section 2.) The overlay is platform code in any case, so only the settings and setup windows are written twice.

Pin the Rust toolchain and commit `Cargo.lock`. Forbid `unsafe` in `core`, `packs` and `linux-keywatch`, except in small commented blocks where a system call requires it.

## 4. Behaviour shared by both systems

### 4.1 Hold key

Port `Hotkey/HoldKeyMachine.swift`. It is pure: it receives events with a time and returns `start`, `finish`, `cancel` or nothing.

- Key down starts recording at once. Key up finishes.
- Held for less than **0.25 s**: cancel, silently.
- Any other key during a hold, including other modifiers: cancel, and stay cancelled until the hold key is released. The user was making a shortcut.
- Escape during a hold: cancel.
- Another modifier already down when the hold key goes down: not a dictation. Left and right twins are different keys.
- After **5 minutes**: finish by itself.
- While holding, check every **0.25 s** that the key is really still down, in case a release was missed. If it is not, treat that as a release.
- Sleep, screen lock, user switch, or a changed hold key: cancel.
- No timers run while idle.

**Keys offered in Settings**

| Key | Linux code | Windows code | Note |
|---|---|---|---|
| **Right Ctrl** (default) | `KEY_RIGHTCTRL` | `VK_RCONTROL` | Does nothing on its own, and is next to the space bar |
| Right Alt | `KEY_RIGHTALT` | `VK_RMENU` | Not suitable if the layout uses it as AltGr. Show that note when it does |
| Menu | `KEY_COMPOSE` | `VK_APPS` | Also opens a menu on release. Say so |
| Pause | `KEY_PAUSE` | `VK_PAUSE` | Some keyboards send its release immediately |
| Scroll Lock | `KEY_SCROLLLOCK` | `VK_SCROLL` | |
| F13 | `KEY_F13` | `VK_F13` | For external keyboards |
| Copilot | `KEY_F23` | `VK_F23` | Found on newer laptops, often in place of right Ctrl |
| Other… | recorded | recorded | See below |

"Other…" records the next key pressed. Refuse letters, digits, punctuation, Space, Enter, Tab, Backspace, Delete, Escape, arrows, Caps Lock, Num Lock, and the left-hand modifiers, with the message "That key is needed for typing. Try another".

The Copilot key arrives as left Super + left Shift + F23, and some models send the F23 release immediately even while the key is held. For this key only, ignore those two modifiers when deciding whether another modifier is down. If the release arrives within 50 ms, the key cannot be held: show "This key can't be held on your keyboard. Choose another".

Laptops often have no Menu, Pause or F13 key. Fn is usually handled inside the keyboard and never reaches the system, so do not offer it.

### 4.2 Dictation

Port `Dictation/DictationController.swift` and its tests. In order:

1. **Key down.** Fix the plan for this dictation: microphone, language, model, words. Later changes in settings do not affect it. If dictation is off for the focused app, do nothing at all. Check for a password field before opening the microphone.
2. **Open the microphone.** The overlay and start sound wait until sound is really arriving, not merely until the device opened. Exact zeros mean a microphone that is still waking up. After **2 s** of pure zeros, count it as muted and show the overlay anyway. If nothing arrives at all, never claim to be recording. Check every 10 ms.
3. **Work ahead.** Every **400 ms** during recording, give the engine the audio so far, so little is left at the end. Show none of it.
4. **Key up.** Close the microphone, recognize what is left, insert.
5. A new dictation may start while earlier ones are processed. Texts are always inserted in the order spoken. All engine work runs strictly one after another.
6. Changing language during a dictation loads the new model only after it ends.

Phases are `idle`, `recording`, `processing`.

**Messages** (exact wording, shown in the overlay for 2.5 s)

| When | Text |
|---|---|
| Password field | Can't dictate in a secure field |
| No microphone | No microphone found |
| Microphone did not open | The microphone didn't start. Try again |
| Empty result | Nothing heard |
| Recognition failed | That didn't work. Try again |
| Text could not be inserted | Not inserted. Copy it from the Word Flow menu |
| The app's own model is unreadable | Word Flow is damaged. Install it again |
| Downloaded language unreadable | *Name* is damaged. Switched to English |
| Saved language not installed | *Name* is missing. Switched to English |
| Active language removed | *Name* was removed. Switched to English |

When insertion fails or is off, the text is still kept as the last transcript.

### 4.3 Recording

- Output is mono `f32`, 16 kHz, in memory. Resample with a good band-limited resampler. Port the resampling tests (44.1, 48, 24, 16 and 96 kHz).
- Average the first two channels at most: interfaces with many inputs carry the microphone on the first pair.
- If the microphone disappears or changes format during a recording, keep what was heard and continue with the microphone available now.
- Level meter: map -55 to -15 dBFS to 0…1.
- Never do slow work in the audio callback.

**Choice of microphone in Settings**

- **Follow the system** (default, by the owner's decision of 1 January 2027): whatever the system's input is set to.
- **Built-in microphone**.
- Every other connected microphone, by name. Store its stable identifier, not its name.

If the chosen microphone is not connected, use the system's input and show "Not connected" beside the saved choice. Computers without a built-in microphone do the same. Refresh the list when the window opens and when devices change. Never list monitors or loopbacks of speakers.

The Mac app's default follows the system too.

### 4.4 Speech engine

TinyASR, pinned to what the Mac app uses:

- Source `https://github.com/dkaraush/tinyasr`, commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`, Apache 2.0
- Models `https://huggingface.co/TelegramMessenger/TinyASR`, revision `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`
- `models/en-ru-uk.tzf.gz`, SHA-256 `5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53` (36 MB unpacked)
- `models/fa.tzf.gz`, SHA-256 `88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f` (38 MB unpacked)
- `models/silero_vad.onnx.gz`, SHA-256 `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13`

The hashes are of the gzipped files. All three models ship inside the package, on Linux and on Windows.

Use the crate directly: `Models::load_file`, `Models::set_threads`, `Models::langs`, and `Transcription` (`new`, `set_context`, `push`, `finish`, then iterate).

> **Trap.** In the C interface used by the Mac app, `beam: 0` means the default width. In the Rust interface, 0 becomes 1, which is the fast and less accurate search. Pass the crate's `DEFAULT_BEAM` wherever the Mac code passes 0.

Port `TinyASREngine.swift` in its `checked` mode, `PauseSplitter.swift`, `TranscriptJoiner.swift`, and `Draft` from `SpeechEngine.swift`. These hold the product's accuracy work. Do not simplify them. The reasons:

- Recognizing only the whole recording loses small words (TinyASR issue 107).
- Recognizing only the pieces between pauses adds full stops at hesitations.
- So both are done and combined word by word.
- Steady speech without pauses is cut after 4 to 8 s at the quietest moment. Both sides overlap by 1.5 s and join at a word both heard.
- 0.3 s of silence is put before every recognition.
- A piece that returns nothing is tried once more with beam 1.

Other rules:

- Only one model is in memory at a time. Free the old one before loading the new one.
- After loading, check that the model contains every language code the catalogue lists for it. Otherwise it counts as damaged.
- Word hints go in as one string joined by spaces, as source `(text, 2.0)` with score 0, which selects the default.
- One recognition takes exactly one language code.
- Use a dedicated thread. Start with 4 threads, and no more than the number of performance cores. Measure 1, 2, 4 and 6 on the friend's laptop before settling.
- The engine selects the best instructions when it runs (AVX-512, AVX2, AVX, or plain SSE2). Build for baseline x86-64, never with `target-cpu=native`.

### 4.5 Languages

- Copy `catalogue.json` from the Mac repository: 37 packs, 94 languages and variants, with sizes and hashes. Port its generator and tests.
- **English** is built in and cannot be removed.
- **Persian** is installed from the start, on Linux and on Windows. The user can remove it like any other language. Its file stays with the app, so adding it back is instant and needs no download. (The Mac app downloads Persian on demand.)
- Russian and Ukrainian are in the same file as English. List them as available with the button "Add" and the text "No download needed". Adding them is instant. A removed Persian is listed the same way.
- Every other language is downloaded on demand, about 30 to 40 MB per pack. A pack can hold several languages: show "Includes …".
- Address: `https://huggingface.co/TelegramMessenger/TinyASR/resolve/<revision>/models/<pack>.tzf.gz`

**Download and install.** Port `PackDownloader.swift`, `PackInstaller.swift` and `LanguageStore.swift`:

1. Check for free space: 2.5 times the download plus 50 MB.
2. Download to a temporary file with progress and Cancel. HTTPS only, also after redirects. No cookies, no cache, a 30 s timeout. The User-Agent is exactly `WordFlow`, with no version or system name.
3. Check the SHA-256 before unpacking anything.
4. Unpack into a `.partial` folder on the same disk, then move it into place in one step. A truncated archive installs nothing.
5. Delete leftovers of interrupted downloads at startup.

| Problem | Text |
|---|---|
| Offline | No internet connection. Connect and try again. |
| Disk full | Not enough disk space. Free some up and try again. |
| Wrong hash | The download was damaged. Try again. |
| Server or other | The download didn't finish. Try again. |
| Engine cannot read it | This language is damaged. Download it again. |

Removing a downloaded pack asks for confirmation and names every language it holds. Removing Persian, Russian or Ukrainian needs none. If the active language is removed, switch to English. The bundled files can never be removed.

**Language shortcut.** Cycles through the installed languages in alphabetical order and shows the new name in the overlay. Default Ctrl+Alt+L. It can be changed or turned off. It needs Ctrl, Alt or Super. If it is already taken, keep the old one and say "In use, try another".

### 4.6 Inserting text

- **Space before the text.** Port `Spacing.needsSpace` and its tests. If the character before the cursor is known, use it. If it is unknown, add a space only when the last dictation went into the same app and the user has not typed since. Chinese, Cantonese and Japanese never get one.
- Turn line breaks, tabs and control characters into single spaces for **every** method.
- The app in front when the text is ready receives it, as on the Mac.
- **Borrowing the clipboard** (paste only): save its contents, offer the text, send the paste shortcut, wait until the app has taken it, restore the old contents. Wait at least 400 ms, then until 150 ms have passed since the last read, and at most 1.5 s. If nobody took the text, report "Not inserted". If something else was copied meanwhile, leave that alone. Mark the text as sensitive so clipboard managers do not keep it.
- **Wait for the hold key to be released** before sending any keystroke. A new dictation may already have begun, and the system would combine the held key with the paste shortcut. This does not apply to direct insertion. Keep the order of texts.

### 4.7 Overlay

A small capsule at the bottom centre of the monitor that has the focused window, 8 px above the dock or taskbar.

- **Recording:** nine thin bars that rise with the voice, tallest in the middle. Sample the level every 40 ms. Each step outwards shows an older value and is 13% lower.
- **Processing:** nine dots, fading gently between full and 35% opacity, 0.7 s each way.
- **Message:** text only.
- Once two languages have been used, show the language code, such as `EN`, beside the bars.
- Never takes focus, never receives clicks, and appears over full-screen apps and on every workspace.
- Fades in and out over 0.2 s. No animation when the system asks for reduced motion.
- Recording takes priority over messages, and messages over processing.
- Messages are announced to screen readers. The bars are hidden from them.
- At least 72 × 34 px, readable in light and dark mode and in high contrast.

### 4.8 Tray icon and menu

Three icon states: normal, recording, needs attention. The menu, in order:

1. A warning with its fix, only when something is missing
2. The active language, with a submenu of installed languages, the active one ticked
3. Copy Last Transcript, disabled when there is none
4. Settings…
5. Quit Word Flow

Opening the app a second time opens Settings, or setup if it was never finished. That is the way back when the tray icon is hidden. Only one copy runs at a time.

### 4.9 Settings window

| Tab | Contents |
|---|---|
| General | Hold to dictate. Microphone. Switch language shortcut (click and press; Backspace turns it off, Escape keeps the old one). Start at login. Play sounds (off by default) |
| Languages | Search by English name, native name or code, ignoring case and accents. Installed first, then available, each sorted by name. Each row shows the native name, the size, what else the pack includes, and Download, Add, progress with Cancel, Try Again, Select or Remove |
| Words | Add and remove names and jargon. Newest first, duplicates replaced ignoring case. Footer: "Hints, not guarantees. They help more in some languages than in others. Only about 30 are used at once." |
| Apps | Apps that do not use the default method. Choose from installed apps. A newly added app starts with Direct on Linux and Type on Windows |
| About | Version, the privacy statement, and licences with their full text |

Changes apply immediately. There is no Save button. Everything works by keyboard and with a screen reader.

Privacy statement: "Your voice and text never leave this computer. The microphone is on only while you hold the key, and nothing you say is saved. Word Flow goes online only to download a language you choose."

Sounds: one short sound when recording really starts and one when it ends. Make new ones or use ones with a compatible licence. Do not use Apple's.

### 4.10 Stored data

Settings are one JSON file, written to a temporary file and renamed. An unreadable file is set aside and defaults are used. Keys: `holdKey`, `microphone`, `playsSounds`, `language`, `languageShortcut`, `usedLanguages`, `addedLanguages`, `words`, `appMethods`, `hasFinishedSetup`. Word hints are typed by the user and may be stored. Dictated text never is.

App ID: `io.github.mghhrn.wordflow`. Name: Word Flow. Licence: Apache 2.0.

## 5. Linux: how the parts fit

Wayland stops ordinary apps from seeing keys meant for others, knowing which app is in front, typing into it, or floating a window above it. GNOME 50 on Ubuntu 26.04 has no X11 session to fall back to. So the Linux version has three parts:

```
 keyboard ──> keywatch (system service)          microphone ──> PipeWire
                 │  "hold key down / up"                            │
                 ▼                                                  ▼
              word-flow (user's app: engine, tray, settings) <──────┘
                 │  D-Bus, session bus
                 ▼
              GNOME Shell extension (insertion, overlay, focused app, password check)
```

**Why this design.** Checked in the GNOME 50 source on 1 January 2027:

| Alternative | Why not |
|---|---|
| Global Shortcuts portal for the hold key | Made for key combinations. No evidence was found that GNOME accepts a lone right Ctrl |
| Adding the user to the `input` group | Every program the user runs could then read every key, including passwords |
| GNOME's accessibility keyboard monitor | Mutter allows only the Orca screen reader. Do not pretend to be Orca |
| Asking GNOME which app is in front (`org.gnome.Shell.Introspect`) | Allowed only for the system's own portals |
| `wtype` or the layer-shell overlay | GNOME does not support the protocols they need |
| `ydotool` | Needs broad access to `/dev/uinput`, and does not know which app or field has the focus |
| Simulated typing | Mutter can only type characters on the current keyboard layout, so Persian text on an English layout fails |
| Remote Desktop portal | Could work without an extension, but asks to control the computer, and gives no overlay, app name or password check. Keep it as a documented fallback if the extension fails in milestone 1 |

Ubuntu 26.04 versions found: GNOME Shell 50.1, GTK 4.22.2, libadwaita 1.9.0, PipeWire 1.6.2, glibc 2.43, rustc 1.93.1, IBus 1.5.34.

## 6. Linux: `keywatch`, the key service

A tiny system service that reads `/dev/input/event*`. It is the most sensitive part: keep it small, with few dependencies, easy to read in one sitting.

**It may say only this:**

- hold key down, and whether another modifier was down
- hold key up
- during a hold: "another key" (never which one) or "Escape"
- "the user typed something", once, and only after the app asked
- while Settings records a new key: one key code, and only if it is on the allowed list in 4.1. For any other key it says only "refused". This mode ends after one key or 10 s

It never writes key codes to the journal, at any log level.

**Requirements**

- Talk over a Unix socket at `/run/word-flow/keywatch.sock`. Check the caller with `SO_PEERCRED`, and accept only a user with an active local session according to logind. Stop sending when that session becomes inactive.
- Open no input devices while no app is connected.
- Read only. Never grab a keyboard: a crash must not be able to block typing. So the hold key also reaches the app in front. That is why the default is a key that does nothing alone.
- Watch every keyboard, including ones connected later. Answer "is it still down?" with `EVIOCGKEY`.
- Ignore key repeat.
- systemd hardening: a dedicated system user with only the `input` group, `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome`, `PrivateNetwork`, `RestrictAddressFamilies=AF_UNIX`, `DevicePolicy=closed` with read access to input devices only, `MemoryDenyWriteExecute`, an empty capability set, and a system call filter. Record the score of `systemd-analyze security`.
- If the service stops during a hold, the app cancels the recording.

## 7. Linux: the GNOME Shell extension

UUID `wordflow@mghhrn.github.io`, for GNOME Shell 50, `session-modes: ["user"]`. Plain JavaScript, no build step. It exports a D-Bus interface on the session bus.

**Who may call it.** The interface can insert text, so check each caller: the sender must own the bus name `io.github.mghhrn.wordflow`, and `/proc/<pid>/exe` must be the installed, root-owned program. Say in the README that this raises the bar but is not complete protection against malware already running as the user.

**What it offers**

| Call | Purpose |
|---|---|
| `GetFocus` | App ID of the focused window; whether a text field has focus; whether it is a password field (yes, no, unknown); the character before the cursor, or unknown |
| `Insert(text)` | Direct insertion. Reports `inserted`, `secure`, `ignored`, or `unconfirmed` |
| `PressPaste(key, shift)` | Presses Ctrl+V, or Ctrl+Shift+V, once no other modifier is held. Reports `sent`, `secure` or `ignored`. The app handles the clipboard itself (7.1) |
| `ShowPhase(phase, language)`, `ShowMessage(text)`, `SetLevel(level)` | The capsule |
| `CopyText(text)` | For Copy Last Transcript: on Wayland an app without focus cannot set the clipboard itself |
| `SetShortcut`, signal `ShortcutPressed` | The language shortcut |
| `SetRecording(bool, modifiers)` | While true, catch Escape so it does not also close a dialog |
| `GetVersion` | To notice an old extension still loaded after an update |

**How, in GNOME 50**

- `Main.inputMethod.commit(text)` puts text into the focused field through the normal input method path: no clipboard, any script, any layout. This is **direct insertion**.
- `Main.inputMethod.currentFocus` is null when no text field has announced itself.
- `Main.inputMethod._purpose` equals `IBus.InputPurpose.PASSWORD` in password fields. `_surroundingText` and `_surroundingTextCursor` give the character before the cursor in apps that share them. The cursor counts whole characters, not bytes (checked with Persian text and an emoji).
- These underscore names are private. Read them in one place, guard every access, and treat a missing one as "unknown".
- `Shell.WindowTracker` gives the focused app. `Clutter.VirtualInputDevice` sends the paste shortcut. The extension does not lend the clipboard for a paste: the app does (7.1). It uses `Meta.Selection` only for `CopyText`.
- Escape: grab it as an accelerator only while recording, in the form that matches the held key (with right Ctrl held it arrives as Ctrl+Escape). Always release the grab, also on errors and on `disable()`.
- `disable()` removes everything the extension added. An error here can disturb the whole desktop, so catch errors in every callback, and never block.

**Secure check.** Refuse when the purpose is password, when the sensitive-data hint is set, when a system dialog is open, or when the session is locked. If the focused app has not announced a text field, Word Flow asks the accessibility bus whether the focused element has the password role, with a 100 ms limit. If that is also unknown, allow dictation, and state this limit in the README.

### 7.1 Insertion methods

| Method in Settings > Apps | What it does |
|---|---|
| **Automatic** (default) | Direct if a text field has announced itself, otherwise paste |
| Direct | Direct only. Never touches the clipboard |
| Paste | Ctrl+V |
| Paste in terminal | Ctrl+Shift+V |
| Off | Turns dictation off in that app |

- Direct insertion has no receipt. If the app shares the text around the cursor, confirm by watching it change for up to 300 ms. Otherwise report `unconfirmed`, treat it as inserted, and keep the last transcript available. Never retry automatically, because that could insert the text twice.
- In Automatic, paste uses Ctrl+Shift+V for known terminals: Ptyxis (Ubuntu's default), GNOME Terminal, Console, kitty, Alacritty, foot, WezTerm, Ghostty, Konsole, Tilix.
- Find the key that types "v" on the current layout, and fall back to the physical V key for layouts without Latin letters.
- **Clipboard.** Settled in milestone 1: **the app owns the clipboard through XWayland**, not the extension. GNOME lets only the app in front use the Wayland clipboard, and its JavaScript cannot offer several formats at once. Through XWayland an app in the background can do both, and each read arrives as a request, which is the receipt that the text was pasted. The package therefore depends on `xwayland`.
  - Save every format, not only text, up to 64 MB in all. Then offer the text, give GNOME's own clipboard keeper up to 300 ms to read it, and only then press the paste shortcut. Timings are in section 4.6.
  - Afterwards the app goes on offering the restored contents until somebody copies something new. If something else was copied in the meantime, leave that alone.
  - If the contents are too large, take longer than 2 s to read, or cannot be read at all, do not touch the clipboard: skip the paste, keep the transcript, and say "Not inserted". A single format that its app announces but does not hand over is skipped and named in the self-test report.
- Mark dictated text with `x-kde-passwordManagerHint` = `secret`.

Chromium, Electron, GTK, Qt and Firefox differ in how well they announce text fields, and this changes between versions. The table in section 13 decides the built-in exceptions. Do not guess them.

## 8. Linux: microphone, tray, login, files

- **Microphone:** PipeWire's native API, sources only. Recognise the built-in microphone by its properties (an internal form factor, or a PCI or SoundWire device with an internal microphone port), not by its name. On many laptops the headset jack and the built-in microphone are two ports of one device, so check the port. Create the stream on key down and destroy it on release, so GNOME's microphone indicator is truthful.
- **Bluetooth:** opening a headset's microphone can switch it to call quality, which lowers music quality for a moment. Choosing the built-in microphone in Settings avoids that.
- **Permission:** Linux has no microphone permission for apps installed this way. Do not invent one.
- **Tray:** StatusNotifierItem. Ubuntu shows these through an extension it ships. If no tray exists, the app still works and Settings opens by launching it again.
- **Start at login:** `~/.config/autostart/io.github.mghhrn.wordflow.desktop`.
- **Sleep and lock:** logind's `PrepareForSleep` and the session's `LockedHint` and `Active`.
- **Files:** settings in `~/.config/word-flow/`, languages in `~/.local/share/word-flow/models/`. Respect `XDG_CONFIG_HOME` and `XDG_DATA_HOME`.
- **Logs:** the user journal. Durations and error kinds only: microphone on, sound arriving, text ready, text inserted.

## 9. Linux: first run

One window, in the style of the Mac setup:

1. Title: "Hold Right Ctrl, speak, then release."
2. **Keyboard service**: "Notices only the key you hold." Shows a tick, or "Restart…" with the system's password prompt.
3. **Desktop extension**: "Inserts the text and shows the capsule." Button "Turn On". A newly installed extension is usually found only after logging in again. If so: "Log out and back in once to finish", with a button that asks before logging out.
4. **Microphone**: the name of the one that will be used. Do not open it here: trying it with the key in step 5 is the test, so rule 2 in section 2 has no exception.
5. A text field: "Try it here".
6. "Your voice and text stay on this computer." and a Done button, enabled when 2 and 3 are ready.

Respect the system setting that turns all extensions off: explain it, do not change it silently.

After setup, the same problems appear as the warning row in the tray menu: "Turn On the Desktop Extension…", "Log Out to Finish Setup…" or "Restart the Keyboard Service…". A dictation attempted without the extension cannot be inserted, so do not start one.

## 10. Linux: package

- One `.deb` for amd64, built in an `ubuntu:26.04` container. Version from `Cargo.toml`. Declare the real dependencies, and limit GNOME Shell to version 50.
- Contents: the app, the service with its systemd unit, the extension in `/usr/share/gnome-shell/extensions/`, the bundled models, the desktop file, icons, and the licences.
- Installing enables and starts the service. It does not enable the extension for anyone: setup does that when the user clicks.
- Removing the package stops and removes the service. Purging also removes its system user. User files stay, and the README says where they are.
- Install: `sudo apt install ./word-flow_<version>_amd64.deb`. Publish on GitHub Releases with a SHA-256 file.
- No Flatpak or Snap: their sandboxes do not allow the service and the extension.
- KDE, Fedora and ARM come later. Keep insertion, overlay and keys behind traits so they can be added. On an unsupported desktop, say so clearly at startup.

## 11. Windows

It needs no service and no extension. The first plan was to build it after the Linux version works on the friend's laptop. The owner decided on 1 January 2027 to build it first, after Linux milestone 1.

| Part | How |
|---|---|
| Hold key | A `WH_KEYBOARD_LL` hook on its own high-priority thread that only forwards to the state machine. Windows allows a hook at most 1 s. Ignore our own events by a mark in `dwExtraInfo`. Check every 0.25 s during a hold that the key is still down, and reinstall the hook after resume and unlock |
| Swallowing keys | Swallow Escape during a hold. Swallow the hold key only if it is not a modifier |
| Right Alt | On layouts with AltGr, Windows sends a false left Ctrl first. Do not count it as another modifier |
| Insertion | Default Paste: Ctrl+V with `SendInput`. "Type": `SendInput` with `KEYEVENTF_UNICODE`, whole characters, never Return. Keep surrogate pairs together |
| Clipboard | Delayed rendering, where `WM_RENDERFORMAT` shows when the text is read. Add `ExcludeClipboardContentFromMonitorProcessing`, and `CanIncludeInClipboardHistory` and `CanUploadToCloudClipboard` set to 0. Save and restore every format that can be copied. If one cannot be, use Type instead of losing it |
| Password fields | UI Automation `IsPassword` on the focused element, 100 ms limit. Refuse on the secure desktop |
| Focused app | Executable path, or the package's app ID for Store apps |
| Apps run as administrator | A normal app cannot send input to them. Detect this and say "Not inserted. Copy it from the Word Flow menu". Never ask to run as administrator |
| Microphone | WASAPI, event-driven, shared mode. Identify devices by endpoint ID, and the built-in one by form factor and bus. If Windows privacy settings block microphones, offer a button to that page |
| Overlay | A layered, topmost, click-through, non-activating window, correct with mixed display scaling |
| Language shortcut | `RegisterHotKey` |
| Sleep and lock | `WM_POWERBROADCAST` and `WTSRegisterSessionNotification` |
| Start at login | The current user's `Run` key. Respect it if the user disables it in Task Manager |
| Files | Settings in `%APPDATA%\Word Flow`, languages in `%LOCALAPPDATA%\Word Flow` |
| Installer | Per user, no administrator rights, clean removal. Built in Docker with the GNU toolchain and NSIS, so it needs no Microsoft software. Unsigned at first, so explain the SmartScreen warning in the README |

Setup on Windows has only the microphone check and the "Try it here" field. Confirm in milestone 0 that the engine compiles with MSVC and gives the same text as on Linux.

## 12. Milestones

Stop after each one and report what works, what was tested, what could not be tested, and known problems. Do not call something working unless it was seen working.

**0. Foundation.** Workspace, CI on Ubuntu and Windows, engine and `core` with every ported test passing. `dev transcribe file.wav` gives the same text as the Mac's `wordflow-dev transcribe` on the same public test audio, apart from differences you can explain.

**1. Probe for the friend's laptop. The most important step.** A small `.deb` with `keywatch`, the extension and a bare test window. It must answer:

1. Does holding and releasing right Ctrl arrive reliably? Which other candidate keys does this keyboard have?
2. Does direct insertion work in each app of section 13? Does paste?
3. Is a password field recognised in Firefox, Chrome and GNOME's own apps?
4. Can the clipboard be restored with text, an image and files?
5. Does the capsule show over a full-screen app without taking focus?
6. Is the built-in microphone recognised, and how long until sound arrives?
7. How fast is the engine on this processor?

Change the design if the answers require it, before building the rest.

**2. Complete dictation in English** with tray, overlay, setup, and everything in section 4 except the Languages, Words and Apps tabs.

**3. Full settings:** languages on demand, words, per-app methods, language shortcut, start at login, sounds.

**4. Release 1.0 for Linux:** README, licences, accessibility check, release on GitHub.

**5. Windows,** in the same order: probe, complete dictation, settings, release. Approved by the owner to come before milestones 2 to 4.

## 13. Testing

**Before sending anything to the friend**

- Unit tests: port all Mac tests. They cover the hold-key machine, splitter, joiner, spacing, drafts, controller order, clipboard, catalogue, installer and resampling. Use fake microphone, engine and inserter for the controller.
- `keywatch`: virtual keyboards through `uinput` on a Linux machine that allows it. Assert that the output never contains an ordinary key's code.
- The extension: a headless GNOME Shell 50 session in an Ubuntu 26.04 virtual machine or container, with a GTK text field as the target.
- The package: install, upgrade, remove and purge in a clean Ubuntu 26.04 environment.
- On the owner's Mac, an Ubuntu 26.04 ARM virtual machine is useful for trying the desktop parts. Ask before installing a virtual machine app. It does not replace the friend's laptop.

**Self-test.** `word-flow --report` prints a report the friend can copy and send: system versions, desktop, keyboard layout, parts installed and running, microphones with built-in or not, engine speed on bundled test audio, and the timings (including time until sound arrived) and error kinds of the last dictations. It does not open the microphone. It must not contain dictated text, word hints, the user name, the computer name, or window titles. Show it on screen before it is copied. Never send it automatically.

**Test rounds.** Because replies are slow, every round has one `.deb`, one checklist of at most 15 minutes, and expected results next to empty boxes. Collect questions. Never send a build to learn only one thing.

**Apps to test, with direct insertion and paste:** Text Editor, Ptyxis, Firefox (address bar, a text area, Google Docs), Chrome, VS Code (editor and its terminal), LibreOffice Writer, Files (renaming), GNOME Settings search, Slack or Discord, and one app running through XWayland.

**Also test:** password fields, the lock screen, an image on the clipboard, two dictations in quick succession, holding the key again while text is being inserted, a one-minute dictation, a quick tap, right Ctrl+C as a shortcut, Escape in a dialog, unplugging a microphone, a Bluetooth headset, sleep during a recording, Persian text with an English layout, a second monitor with different scaling, and no network.

**Targets**

- After release, text within 0.5 s for a 10 s dictation is the aim. On the Mac (M1 Max) it was 0.08 to 0.29 s for dictations up to 11 s, and 0.21 s for 57 s. Report the real number for the friend's laptop. If it misses the aim, say so and say why.
- Accuracy reference from the Mac: 552 test words, 2 lost and 11 errors. That audio no longer exists, so make a new public set and compare both apps on it.
- When idle: no microphone, no network connection, practically no processor use.

## 14. Done means

- Every feature in section 4 works on the friend's laptop, or is listed as a known limit.
- The rules in section 2 were checked, not assumed: network traffic watched during a dictation, files and journal searched for a dictated test phrase, and `keywatch` output inspected.
- The README covers installing, the one logout, removing, privacy, what each of the three parts can see, and known limits.
- All licences are in the package: Word Flow (Apache 2.0), TinyASR (Apache 2.0), Silero VAD (MIT), the YODAS v3 training data notice (CC BY 3.0), and every Rust dependency. Take the first four from `Resources/Notices.txt` in the Mac repository.

## 15. Ask the owner before

- creating the GitHub repository, pushing, or publishing a release
- sending anything to the friend: the owner does that
- changing a rule in section 2 or the design in section 5
- installing software on the owner's Mac
- publishing the Windows version, which needs a tester first

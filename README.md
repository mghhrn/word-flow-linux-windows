# Word Flow for Linux and Windows

Hold a key, speak, release: the text appears where you are typing. Speech is recognized on your computer. This is the
sibling of the [Mac app](https://github.com/mghhrn/word-flow).

How the Mac app, where it all began, was made:
[How I built a free Wispr Flow alternative in two days](https://notesbymahdi.com/blog/building-word-flow/).

**Download**

- **[Windows 11](https://github.com/mghhrn/word-flow-linux-windows/releases/latest)**, Intel or AMD: `Word-Flow-Setup-0.1.0.exe`
- **[Mac](https://github.com/mghhrn/word-flow/releases/latest)**, Apple Silicon, macOS 26 or later
- **[Ubuntu 26.04](https://github.com/mghhrn/word-flow-linux-windows/releases/latest)**, Intel or AMD: `word-flow-linux-test_0.1.0_amd64.deb`, only a test app and not yet tried on a
  real computer

**State**

- **Windows:** the whole app, version 0.1.0, for Windows 11 on Intel and AMD computers. Automated tests have run it on
  Windows, and one person has tried it on [their own computer](#tested-on).
- **Linux:** milestone 1. There is no finished app yet, only a test app that finds out what works on a computer: Ubuntu
  26.04, GNOME 50, Wayland.

[The specification](specs/word-flow-linux-windows.md) says what to build and in which order.

## The parts

| Folder | What it is | What it can see |
|---|---|---|
| `crates/core` | The logic, the same on every system | Nothing by itself |
| `crates/engine` | Speech recognition with [TinyASR](https://github.com/dkaraush/tinyasr) | The sound of one dictation |
| `crates/packs` | The language downloader, the only network code. Not part of the Linux test app | The files it downloads |
| `crates/linux-keywatch` | A small system service that notices the hold key | Every key. It tells only the hold key's state, "another key", "Escape" and "something was typed", never which key |
| `crates/linux-app` | The Linux test app | The microphone while the key is held; the clipboard while it pastes |
| `crates/windows-app` | The Windows app | Every key, in the function that Windows calls for it. That function keeps and passes on only the hold key's state, "another key", "Escape" and "something was typed". Also the microphone while the key is held, the clipboard while it pastes, and the focused field with the character before the cursor |
| `gnome-extension` | The capsule, and insertion into the app in front | The focused app and field, including the text around the cursor |
| `crates/dev` | Developer tool, never shipped | |

The service reads keyboards as a user of its own without any other rights. It opens them only while the app is
connected, and answers only the user who is sitting at the computer.

The extension obeys only the installed program in `/usr/bin`. This raises the bar, but it is not complete protection
against malware that already runs as you.

## Windows

**Install.** Download `Word-Flow-Setup-0.1.0.exe` from the [latest release](https://github.com/mghhrn/word-flow-linux-windows/releases/latest) and
double-click it. It installs for you only, in `%LOCALAPPDATA%\Programs\Word Flow`,
and needs no administrator rights.

Windows will probably say **"Windows protected your PC"**. It says so about every new program without a paid certificate,
and this one has none yet. If you got the file from the release page, click **More info**, then **Run anyway**. To be
sure that the file is the right one, compare its SHA-256: `certutil -hashfile Word-Flow-Setup-0.1.0.exe SHA256`.

**Use.** Click where you want to type, hold **right Ctrl**, speak, release. Ctrl+Alt+L switches between your languages.
Everything else is behind the icon at the right end of the taskbar; Windows may hide it behind the small arrow. Starting
Word Flow a second time opens its settings too.

**Microphone.** Word Flow records from the one that Windows uses. Settings, General lets you choose another.

**Where things are.** Settings in `%APPDATA%\Word Flow`, downloaded languages in `%LOCALAPPDATA%\Word Flow`. "Start at
login" is an entry in your own `Run` key.

**Remove.** Windows Settings, Apps, Installed apps, Word Flow, Uninstall. It asks whether your settings and languages
should go too.

**Report.** Settings, About, Show Report. Or `word-flow --report > report.txt` in the program folder. It holds no
dictated text, word hints, window titles, and neither your name nor your computer's. Nothing sends it but you.

### Tested on

Computers on which a person, not only an automated test, has dictated with it:

| Computer | Windows | Processor | Memory | Microphone | Dictated into |
|---|---|---|---|---|---|
| HP Victus 15 (15-fb2xxx) | 11 Pro 25H2 | AMD Ryzen 5 8645HS | 16 GB | Headset, plugged in | Telegram |

### Known limits on Windows

- **Programs run as administrator** do not let an ordinary program see keys or send text. While one is in front, holding
  the key does nothing. Word Flow never asks for these rights.
- **Password fields** are refused where Windows or the app says that it is one. Browsers and Windows do. A terminal does
  not say that it hides what you type, so text can end up in a prompt such as the one of `ssh`.
- **Some terminals** (Git Bash's own window, PuTTY) do not paste with Ctrl+V. Give them the method **Type** in Settings,
  Apps. The same helps in remote desktops and virtual machines.
- **Pasting** counts as done when the app in front has read the clipboard. The text may still not appear, for example on
  the desktop itself. "Copy Last Transcript" in the menu brings it back.
- **The clipboard** is borrowed for up to 1.5 s and then restored. If it holds something that cannot be copied back, the
  text is typed instead.
- **Ctrl+Alt+L** is the same as AltGr+L for Windows. If your layout has a letter there, such as the Polish ł, change the
  shortcut or turn it off in Settings.
- **Full-screen games** that take over the screen completely may hide the capsule.
- **The settings window** is always light, also in dark mode. High contrast is followed.
- **Windows on ARM** runs it through emulation. It works, but recognizes several times
  more slowly. That was tried only by the automated tests.

## Languages

English and Persian are installed from the start, on Linux and on Windows. **Persian can be removed**, and then no longer
appears among your languages. Its file stays with the app (40 MB), so adding it back needs no download. English always
stays. Russian and Ukrainian share a file with English, so they need no download either.

For developers: `crates/core/src/catalogue.rs` holds the lists. An installer must contain the files of every pack in
`BUNDLED_PACKS`, as `packaging/build-deb.sh` and
`packaging/windows/build-installer.sh` do.

## Known limits on Linux

- **Password fields** are refused where the app announces them or the accessibility system knows them. An app that does
  neither, for example some apps running through XWayland, can still receive text in a password field. So can a hidden
  prompt in a terminal, such as the one of `sudo`: the terminal does not tell the system that it hides what is typed.
- **Pasting** counts as done when the app in front has read the clipboard. The text may still not appear, for example
  on the desktop itself.
- **Old terminals** such as xterm do not paste with Ctrl+Shift+V. There, nothing is inserted.
- **Restarting the desktop:** after installing, log out and in once. GNOME loads extensions only then.

## Building

    sh scripts/fetch-engine.sh          # once: the engine's source and the bundled models
    cargo test                          # the shared parts, on every system
    cargo run --release -p wordflow-dev -- same testdata
    cargo run --release -p wordflow-dev -- same testdata/fa fa

On Ubuntu 26.04, `cargo test --workspace` tests everything and `packaging/build-deb.sh` builds the package. The CI file
lists the packages it needs. The test with a virtual keyboard needs root:
`sudo -E cargo test -p wordflow-keywatch -- --ignored`.

The Windows installer is built in Docker, on any system, without Microsoft software:

    docker build -t wordflow-windows packaging/windows
    docker run --rm -v "$PWD":/src -w /src wordflow-windows packaging/windows/build-installer.sh

It ends up in `dist/` with its SHA-256. Two builds of one commit can differ, so hand out the file that CI built and
tested (artifact `windows-installer`). On Windows,
`cargo test -p wordflow-windows-app --test desktop -- --ignored --test-threads=1` tests the app with real windows, keys
and the real clipboard: keep your hands off while it runs. CI does that. It also installs, tries and removes the app
(`packaging/windows/try.ps1`), and plays recordings into a virtual microphone to dictate into Notepad, a terminal and
browsers (`try-dictation.ps1`).

Do not run `cargo fmt --all`: it also rewrites the engine in `vendor/`.

## Licence

Apache-2.0. `packaging/notices.txt` lists what others contributed.

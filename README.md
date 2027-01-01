# Word Flow for Linux and Windows

Hold a key, speak, release: the text appears where you are typing. Speech is recognized on your computer. This is the
sibling of the Mac app.

**State:** milestone 1. There is no finished app yet, only a test app that finds out what works on a computer: Ubuntu
26.04, GNOME 50, Wayland. Windows comes later; only the shared parts are built for it.

[The specification](specs/word-flow-linux-windows.md) says what to build and in which order.

## The parts

| Folder | What it is | What it can see |
|---|---|---|
| `crates/core` | The logic, the same on every system | Nothing by itself |
| `crates/engine` | Speech recognition with [TinyASR](https://github.com/dkaraush/tinyasr) | The sound of one dictation |
| `crates/packs` | The language downloader, the only network code. Not part of the test app | The files it downloads |
| `crates/linux-keywatch` | A small system service that notices the hold key | Every key. It tells only the hold key's state, "another key", "Escape" and "something was typed", never which key |
| `crates/linux-app` | The test app | The microphone while the key is held; the clipboard while it pastes |
| `gnome-extension` | The capsule, and insertion into the app in front | The focused app and field, including the text around the cursor |
| `crates/dev` | Developer tool, never shipped | |

The service reads keyboards as a user of its own without any other rights. It opens them only while the app is
connected, and answers only the user who is sitting at the computer.

The extension obeys only the installed program in `/usr/bin`. This raises the bar, but it is not complete protection
against malware that already runs as you.

## Languages

English and Persian are installed from the start, on Linux and on Windows. **Persian can be removed**, and then no longer
appears among your languages. Its file stays with the app (40 MB), so adding it back needs no download. English always
stays. Russian and Ukrainian share a file with English, so they need no download either.

For developers: `crates/core/src/catalogue.rs` holds the lists. An installer must contain the files of every pack in
`BUNDLED_PACKS`, as `packaging/build-deb.sh` does.

## Known limits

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

Do not run `cargo fmt --all`: it also rewrites the engine in `vendor/`.

## Licence

Apache-2.0. `packaging/notices.txt` lists what others contributed.

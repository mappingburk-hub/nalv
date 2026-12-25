# Nalv

A small, fast terminal for Windows, macOS and Linux, written in Rust, with
optional AI help that never runs anything on its own.

> **Status: 0.1.0, early release.** Developed and tested on Linux (X11).
> Windows and macOS builds are not yet tested by hand. Bug reports are welcome.

## Features

- GPU-rendered, idle when nothing changes
- Tabs: click, `+`, `×`, middle-click to close, keyboard shortcuts
- 24-bit color, wide (CJK) characters, scrollback, zoom, dark and light themes
- Mouse selection (double-click word, triple-click line), right-click copy/paste
- Mouse support for programs such as vim and htop (hold Shift to select instead)
- AI: explain an error, or turn a description into a command, using a local
  [Ollama](https://ollama.com) model or a cloud API with your own key

## Install

You need a recent stable [Rust](https://rustup.rs) toolchain and a C compiler.

On Debian/Ubuntu, also install:

```sh
sudo apt install build-essential pkg-config libxkbcommon-x11-0 libegl1 mesa-vulkan-drivers
```

Then, in the project folder:

```sh
cargo install --path .
nalv
```

On Windows, install the "Desktop development with C++" build tools first.
On macOS, run `xcode-select --install`.

## Shortcuts

| Action | Windows / Linux | macOS |
| --- | --- | --- |
| New / close tab | Ctrl+Shift+T / W | Cmd+T / W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab | same |
| Jump to tab | Alt+1..9 | Cmd+1..9 |
| Copy / paste | Ctrl+Shift+C / V | Cmd+C / V |
| Zoom in / out / reset | Ctrl + / - / 0 | Cmd + / - / 0 |
| Scroll history | Shift+PageUp / PageDown | same |
| Explain with AI | Ctrl+Shift+E | Cmd+Shift+E |
| Ask AI for a command | Ctrl+Shift+A | Cmd+Shift+A |
| Help | Ctrl+Shift+H or `?` | Cmd+/ or `?` |

On Windows, Ctrl+C (with a selection) and Ctrl+V also copy and paste.

## Configuration

Copy [`config.example.toml`](config.example.toml) to:

| OS | Path |
| --- | --- |
| Linux | `~/.config/nalv/config.toml` |
| macOS | `~/Library/Application Support/nalv/config.toml` |
| Windows | `%APPDATA%\nalv\config.toml` |

Command line: `nalv [--config <file>] [-e <program> [args...]]`.
Windows release builds have no console, so `--help` and `--version` print nothing there.

## AI setup

**Local:** install Ollama, run `ollama pull llama3.2`, then press the explain shortcut.

**Cloud:** set `ai.cloud.model` (and `url` / `api` if needed), put your key in the
`NALV_API_KEY` environment variable, and press Tab in the preview panel to switch.

### Privacy and safety

- Nothing is sent until you press Enter on a preview of the exact text.
- Common secrets are masked. Masking is **best effort**: read the preview.
- A suggested command is only typed at your prompt. You press Enter to run it.
- Warnings for risky commands are hints, not a guarantee of safety.
- Set `ai.enabled = false` to turn AI off.

## Limitations

No split panes, search, clickable links, ligatures or settings window yet.

## License

[MIT](LICENSE)

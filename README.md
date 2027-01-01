# sertty

A Windows terminal emulator in Rust. GPU rendered (wgpu + glyphon), VT emulation by `alacritty_terminal`, shell over ConPTY (`portable-pty`).

![sertty screenshot](docs/screenshot.png)

Current version: **0.1.0** — see [CHANGELOG.md](CHANGELOG.md).

## Features

- Native Windows window (winit), GPU text rendering with font fallback (CJK, emoji, box drawing)
- ConPTY shell: `pwsh.exe` (default), `powershell.exe`, `cmd.exe`, or any command
- 16/256 color and 24-bit truecolor, bold, italic, underline, double underline, strikeout, reverse, dim, hidden
- 9 built-in themes, scrollback, selection (mouse, double-click word, triple-click line), copy/paste, OSC 52
- Cursor shapes (block, beam, underline, hollow), blinking, block cursor inversion
- Mouse reporting (X10 + SGR), bracketed paste, focus events, OSC title/color queries
- Configurable font, size, line height, padding, scrollback, shell, working directory

## Build

Requirements: Windows 10 1809+ (ConPTY), Rust 1.85+ (edition 2024), a Vulkan/DX12 GPU driver.

```powershell
git clone https://github.com/spapas/sertty.git
cd sertty
cargo build --release
# binary: target\release\sertty.exe
```

## Usage

```powershell
sertty                      # default shell (pwsh.exe, else powershell.exe)
sertty cmd                  # cmd.exe
sertty cmd.exe /K "echo hi"
sertty pwsh -NoLogo
```

The first argument is the shell program; the rest are passed as arguments. Without arguments, `shell` from config is used.

## Configuration

`%APPDATA%\sertty\config.toml` is created on first run.

```toml
theme = "github-dark"        # github-dark, github-light, catppuccin-mocha, tokyo-night,
                             # dracula, gruvbox-dark, nord, solarized-dark, one-dark
font_family = "Cascadia Mono"
font_size = 14.0
line_height = 1.2
padding = 10.0
cursor_blink = true
scrollback = 10000
window_width = 1000
window_height = 640
# shell = "cmd.exe"          # default when unset: pwsh.exe, else powershell.exe
# shell_args = []
# working_dir = "C:\\Users\\you"
```

If `font_family` is not installed, sertty falls back to Cascadia Mono → Cascadia Code → Consolas → Courier New.

## Shortcuts

| Key | Action |
|---|---|
| Ctrl+Shift+C / Ctrl+Insert | Copy selection |
| Ctrl+Shift+V / Shift+Insert | Paste |
| Ctrl+Shift+T | Next theme |
| Ctrl+Shift+= / - / 0 | Font zoom in / out / reset |
| Shift+PageUp / PageDown | Scrollback |
| F11 | Fullscreen |
| Alt+F4 | Close |
| Right click | Copy selection, else paste |

Mouse wheel scrolls scrollback; Shift+wheel forces local scrollback while an app captures the mouse.

## Architecture

See [AGENTS.md](AGENTS.md) for the module map, data flow, and design invariants.

```
main.rs      entry + CLI shell override
config.rs    config file, themes, palettes, color mixing
pty.rs       ConPTY process, reader thread, shell resolution
terminal.rs  alacritty Term wrapper, VT processor, color resolution
input.rs     keyboard/mouse encoding, paste normalization
renderer.rs  wgpu quads (backgrounds, selection, cursor, decorations) + glyphon text
app.rs       winit event loop, shortcuts, selection, clipboard, mouse, scrollback
```

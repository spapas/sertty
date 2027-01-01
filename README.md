# sertty

A cross-platform terminal emulator in Rust (Windows, Linux, macOS). GPU rendered (wgpu + glyphon), VT emulation by `alacritty_terminal`, shells over ConPTY on Windows and PTY on Linux/macOS (`portable-pty`).

![sertty screenshot](docs/screenshot.png)

Current version: **0.8.0** — see [CHANGELOG.md](CHANGELOG.md).

## Features

- Native window (winit) on Windows, Linux and macOS, GPU text rendering with font fallback (CJK, emoji, box drawing)
- Low-footprint renderer: OpenGL preferred on Windows/Linux (Metal on macOS) with automatic fallback, LTO/stripped ~6 MB exe
- Tabs and split panes (binary split tree), one shell per pane, tab strip with titles, close buttons and new-tab button
- Resizable panes: drag split dividers with the mouse or use `Alt+Shift+Arrows`
- Scrollback search: `Ctrl+Shift+F`, case-insensitive substring across scrollback, highlighted matches, next/previous navigation
- Shell: `cmd.exe` on Windows, `$SHELL` (zsh/bash/sh fallback) on Linux/macOS; any command via CLI/config (`pwsh.exe`, `powershell.exe`, etc.)
- 16/256 color and 24-bit truecolor, bold, italic, underline, double underline, strikeout, reverse, dim, hidden
- 9 built-in themes, scrollback, selection (mouse, double-click word, triple-click line), copy/paste, OSC 52
- Cursor shapes (block, beam, underline, hollow), blinking, block cursor inversion
- Mouse reporting (X10 + SGR), bracketed paste, focus events, OSC title/color queries
- Configurable font, size, line height, padding, scrollback, shell, working directory

## Build

Requirements: Windows 10 1809+ (ConPTY) or Linux/macOS, Rust 1.85+ (edition 2024), a GPU driver (OpenGL/DX12/Vulkan/Metal).

```sh
git clone https://github.com/spapas/sertty.git
cd sertty
cargo build --release
# binary: target/release/sertty (sertty.exe on Windows)
```

Release archives for Windows x64, Linux x64, macOS arm64 and macOS x64 are built by GitHub Actions on every `v*` tag (`cargo test` runs on all three platforms).

## Usage

```powershell
sertty                      # default shell (cmd.exe on Windows, $SHELL on Linux/macOS)
sertty cmd                  # Windows: cmd.exe explicitly
sertty cmd.exe /K "echo hi"
sertty pwsh -NoLogo         # PowerShell 7
sertty powershell           # Windows PowerShell
```

```sh
sertty /bin/bash            # Linux/macOS: explicit shell
```

The first argument is the shell program; the rest are passed as arguments. Without arguments, `shell` from config is used.

## Configuration

Config file: `%APPDATA%\sertty\config.toml` on Windows, `$XDG_CONFIG_HOME/sertty/config.toml` or `~/.config/sertty/config.toml` on Linux/macOS. Created on first run.

```toml
theme = "github-dark"        # github-dark, github-light, catppuccin-mocha, tokyo-night,
                             # dracula, gruvbox-dark, nord, solarized-dark, one-dark
font_family = "Cascadia Mono"
font_size = 14.0
line_height = 1.2
padding = 10.0
cursor_blink = true
scrollback = 2000          # rows per pane (higher = more RAM); raise for longer history
window_width = 1000
window_height = 640
# shell = "pwsh.exe"         # default when unset: cmd.exe on Windows, $SHELL on Unix
# shell_args = []
# working_dir = "C:\\Users\\you"
```

If `font_family` is not installed, sertty falls back to Cascadia Mono → Cascadia Code → Consolas → Courier New.

### Key bindings

All shortcuts live in the `[keys]` table and can be remapped or disabled (`""`). Comma-separated combos add extra bindings.

```toml
[keys]
new_tab = "Ctrl+Shift+T"
close_pane = "Ctrl+Alt+Q"          # remap
next_theme = ""                     # disable
copy = "Ctrl+Shift+C, Ctrl+Insert"  # multiple combos
```

Combo syntax: `Modifiers+Key` with `Ctrl`, `Alt`, `Shift` (no Win/Super). Keys: letters/digits/Unicode chars, symbols (also `Plus`, `Minus`, `Equals`, `Comma`, `Period`, `Slash`, `Backslash`, `Semicolon`, `Quote`, `Backtick`, `BracketLeft`, `BracketRight`), `F1`–`F12`, `Enter`, `Tab`, `Esc`, `Space`, `Backspace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`, `PageDown`, `Left`, `Right`, `Up`, `Down`. Character keys need `Ctrl` or `Alt`. Invalid combos log a warning and fall back to the default.

| Action | Default |
|---|---|
| `new_tab` | Ctrl+Shift+T |
| `close_pane` | Ctrl+Shift+W |
| `split_right` / `split_down` | Ctrl+Shift+D / Ctrl+Shift+E |
| `next_tab` / `prev_tab` | Ctrl+Tab / Ctrl+Shift+Tab |
| `focus_left` / `focus_right` / `focus_up` / `focus_down` | Alt+Left / Right / Up / Down |
| `resize_left` / `resize_right` / `resize_up` / `resize_down` | Alt+Shift+Left / Right / Up / Down |
| `copy` / `paste` | Ctrl+Shift+C, Ctrl+Insert / Ctrl+Shift+V, Shift+Insert |
| `find` | Ctrl+Shift+F |
| `next_theme` | Ctrl+Shift+Y |
| `zoom_in` / `zoom_out` / `zoom_reset` | Ctrl+Shift+= / Ctrl+Shift+- / Ctrl+Shift+0 |
| `scroll_page_up` / `scroll_page_down` | Shift+PageUp / Shift+PageDown |
| `fullscreen` | F11 |
| `close_window` | Alt+F4 |

Right click (copy selection or paste) is not remappable.

## Search

`Ctrl+Shift+F` (toggle: `find`) opens the search bar above the active pane and searches its scrollback + screen case-insensitively.

- Type to search; all matches highlight, the current match is brighter (status shows `current/total`)
- `Enter` next match, `Shift+Enter` previous match (wraps around and scrolls to it)
- `Backspace` deletes, `Ctrl+V` pastes clipboard into the query
- `Esc` closes search; switching tabs/panes or closing the pane also closes it

## Shortcuts (defaults)

| Key | Action |
|---|---|
| Ctrl+Shift+T | New tab |
| Ctrl+Shift+W | Close pane (closes tab, then window when last) |
| Ctrl+Shift+D | Split right |
| Ctrl+Shift+E | Split down |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Alt+Arrows | Move focus between panes |
| Alt+Shift+Arrows | Resize active pane |
| Ctrl+Shift+C / Ctrl+Insert | Copy selection |
| Ctrl+Shift+V / Shift+Insert | Paste |
| Ctrl+Shift+F | Search scrollback (toggle) |
| Ctrl+Shift+Y | Next theme |
| Ctrl+Shift+= / - / 0 | Font zoom in / out / reset |
| Shift+PageUp / PageDown | Scrollback |
| F11 | Fullscreen |
| Alt+F4 | Close |
| Right click | Copy selection, else paste |

Tab strip supports mouse: click to switch, click `×` to close a tab, click `+` for a new tab. Clicking a pane focuses it; dragging a divider resizes adjacent panes (cursor changes on hover). Mouse wheel scrolls scrollback of the pane under the cursor; Shift+wheel forces local scrollback while an app captures the mouse.

## Architecture

See [AGENTS.md](AGENTS.md) for the module map, data flow, and design invariants.

```
main.rs      entry + CLI shell override
config.rs    config file, themes, palettes, color mixing
keybindings.rs configurable shortcuts: action table, parser, matcher (pure, tested)
layout.rs    pane split tree, pane geometry, neighbours, tab strip geometry (pure, tested)
search.rs    scrollback substring matcher over grid cells (pure, tested)
pty.rs       PTY process (ConPTY on Windows, PTY on Unix), reader thread, shell resolution
terminal.rs  alacritty Term wrapper, VT processor, color resolution
input.rs     keyboard/mouse encoding, paste normalization
renderer.rs  wgpu quads (backgrounds, selection, cursor, decorations, tab bar) + glyphon text
app.rs       winit event loop, tabs/panes, shortcuts, selection, clipboard, mouse, scrollback
```

# Changelog

All notable changes to sertty are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning follows [SemVer](https://semver.org/).

## [Unreleased]

## [0.8.0] - 2027-01-01

### Added

- Linux and macOS support: default shell `$SHELL` with zsh/bash/sh fallback, Unix config at `$XDG_CONFIG_HOME/sertty/config.toml` or `~/.config/sertty/config.toml`, home directory from `$HOME`, LF clipboard line endings on Unix.
- Per-platform `wgpu` backends: Windows `GL`→`DX12`, Linux/BSD `GL`→`Vulkan`, macOS `Metal` (`SERTTY_BACKEND` overrides).
- GitHub Actions CI: tests and release builds on Windows, Linux and macOS; on `v*` tags uploads `x86_64-pc-windows-msvc` zip, `x86_64-unknown-linux-gnu` tar.gz, `aarch64-apple-darwin` tar.gz and `x86_64-apple-darwin` tar.gz to the GitHub release.

### Changed

- Release profile, build configuration and docs updated for cross-platform builds.

## [0.7.0] - 2027-01-01

### Changed

- Prefer the OpenGL backend on Windows with automatic DX12 fallback (`SERTTY_BACKEND=gl|dx12` override). Working set dropped from ~305 MB to ~102 MB and private bytes from ~265 MB to ~49 MB on Intel UHD 770.
- Compile wgpu only with `gles`, `dx12`, `wgsl`, `std`, `parking_lot`; drop unused Vulkan/Metal/WebGPU backends.
- Device uses `MemoryHints::MemoryUsage`.
- Disable arboard `image-data` feature (text clipboard only, no image crate).
- Release profile: fat LTO, single codegen unit, `panic = "abort"`, symbol stripping; exe dropped from ~9.7 MB to ~6.0 MB.
- Default scrollback lowered from 10000 to 2000 rows per pane for lower RAM usage (still configurable).

## [0.6.0] - 2027-01-01

### Changed

- Default shell is now `cmd.exe` when no shell is given via CLI or `config.shell`. PowerShell remains available via `sertty pwsh`, `sertty powershell`, or config.
- Batched PTY output per pane: chunks are queued and fed once per event-loop wakeup, with a single redraw (or single search refresh) per batch.
- Removed per-cell string allocations in scene building; ASCII runs append directly into text runs.
- Cached chrome labels/buffers (tab titles, close/plus marks, search bar) and re-shape only when text/style/font changes.
- Lowered swapchain frame latency (`desired_maximum_frame_latency = 1`).

## [0.5.0] - 2027-01-01

### Added

- Scrollback search bar: open/toggle with `find` action (default `Ctrl+Shift+F`); searches active pane history + screen case-insensitively.
- Match highlighting on the terminal grid: all matches highlighted, current match brighter with contrasting text.
- Navigation: Enter next match, Shift+Enter previous with wrap-around and automatic scroll to match; status shows `current/total` or `no matches`.
- Search bar input: typing, Backspace, Ctrl+V paste, IME composition commit, Esc to close; search clears on tab/pane change.
- `search.rs` pure substring matcher over grid cells (wide chars, Unicode case folding) with unit tests.
- Layout integration: search strip shrinks content area while open and restores on close.
- `find` configurable action in `[keys]`; `next_theme` default moved to `Ctrl+Shift+Y`.

## [0.4.0] - 2027-01-01

### Added

- Configurable keyboard shortcuts via `[keys]` table in `config.toml`.
- Action table with defaults for tabs, panes, focus/resize, clipboard, theme, zoom, scrollback, fullscreen and close window.
- Combo parser: Ctrl/Alt/Shift modifiers, letters/digits/Unicode chars, symbol aliases, F1–F12, editing/navigation keys.
- Multiple bindings per action (comma-separated), disabling an action with `""`, invalid override warning with default fallback, unknown action warnings.
- Shifted-punctuation normalization so combos like `Ctrl+Shift+=` match both `=` and `+`.
- New `keybindings.rs` module with unit tests for parsing, matching, overrides and defaults.

## [0.3.0] - 2027-01-01

### Added

- Draggable split dividers: drag with left mouse to resize adjacent panes; hover changes cursor to column/row resize.
- Divider hit slop and ratio math in `layout::Divider` (`hit`, `ratio_at`), clamped to 8–92%.
- Keyboard pane resize with `Alt+Shift+Arrows`; resizes the nearest split boundary in that direction.
- Split nodes store stable paths for divider lookup (`PaneNode::set_ratio`, `PaneNode::resize_pane`).
- Unit tests for divider paths, drag ratio math and keyboard resize.

## [0.2.0] - 2027-01-01

### Added

- Tabs: multiple sessions in one window, tab strip with titles, close buttons, active accent and `+` button.
- Split panes: binary split tree with split right (`Ctrl+Shift+D`) and split down (`Ctrl+Shift+E`), resize on window resize.
- Pane focus navigation with `Alt+Arrows`; click a pane to focus it; active pane gets input, selection and cursor.
- Tab shortcuts: `Ctrl+Shift+T` new tab, `Ctrl+Shift+W` close pane/tab/window, `Ctrl+Tab` / `Ctrl+Shift+Tab` switch tabs.
- Theme cycle moved to `Ctrl+Shift+F`.
- Tab strip mouse interaction: click tab to switch, click `×` to close tab, click `+` to open tab.
- Per-pane title tracking from OSC title sequences: tab label and window title follow the active pane.
- Automatic pane close when its shell exits (last pane closes tab/window).
- `layout.rs` with unit-tested split tree, pane geometry, directional neighbour lookup and tab strip layout.
- Multi-pane renderer with per-pane buffer caches and GPU-drawn tab bar/dividers.

## [0.1.0] - 2027-01-01

First public release.

### Added

- Windows GUI terminal emulator built on winit, wgpu, glyphon, and alacritty_terminal.
- ConPTY shell spawning with shell override via CLI (`sertty cmd`) and config (`shell`, `shell_args`, `working_dir`).
- Default shell detection: `pwsh.exe`, falling back to `powershell.exe`; `cmd.exe` support.
- GPU-accelerated text and quad rendering with font fallback for CJK, emoji, and box drawing.
- Correct grid alignment for wide and fallback glyphs through per-column segment placement.
- 16/256 color and 24-bit truecolor support; bold, italic, underline styles, strikeout, reverse, dim, hidden.
- 9 built-in themes: github-dark, github-light, catppuccin-mocha, tokyo-night, dracula, gruvbox-dark, nord, solarized-dark, one-dark.
- Scrollback, selection (simple, word, line), copy/paste, OSC 52 clipboard.
- Keyboard shortcuts: copy/paste, theme cycle, font zoom, scrollback, fullscreen, Alt+F4.
- Cursor shapes, blinking, block cursor inversion, focus events.
- Mouse reporting (X10 and SGR), wheel scrolling, alternate scroll, bracketed paste.
- OSC title and color queries.
- Config file at `%APPDATA%\sertty\config.toml` with auto-generated template and fallback defaults.
- Unit tests for key encoding, mouse reports, paste normalization, indexed colors, and OSC color queries.

[Unreleased]: https://github.com/spapas/sertty/compare/v0.8.0...HEAD
[0.8.0]: https://github.com/spapas/sertty/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/spapas/sertty/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/spapas/sertty/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/spapas/sertty/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/spapas/sertty/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/spapas/sertty/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/spapas/sertty/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/spapas/sertty/releases/tag/v0.1.0

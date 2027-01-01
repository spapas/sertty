# Changelog

All notable changes to sertty are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning follows [SemVer](https://semver.org/).

## [Unreleased]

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

[Unreleased]: https://github.com/spapas/sertty/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/spapas/sertty/releases/tag/v0.1.0

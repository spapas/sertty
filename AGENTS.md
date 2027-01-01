# AGENTS.md — sertty architecture

Guidance for contributors and coding agents working on sertty.

## Stack

- Rust edition 2024, binary crate `sertty`
- `winit 0.30` — window + event loop (`ApplicationHandler`)
- `wgpu 30` — surfaces, render pipelines, quad rendering
- `glyphon 0.12` + `cosmic-text 0.19` — shaping, glyph atlas, text rendering
- `alacritty_terminal 0.26` — VT parser (`vte::ansi::Processor`) + grid/state (`Term`)
- `portable-pty 0.9` — Windows ConPTY shell process
- `arboard` — system clipboard
- `serde` + `toml` — config file

## Data flow

```
                  UI thread (winit event loop)                     PTY reader thread
  +------------------------------------------------------------+   +------------------+
  | App (app.rs)                                               |   | read() 64 KiB    |
  |   keyboard/mouse -> input.rs -> bytes                       |   | chunks           |
  |   bytes -> Pty::write() ------------------------------------+-->| shell (ConPTY)   |
  |                                                             |   +------------------+
  |   UserEvent::PtyOutput(Vec<u8>) <--------------------------- EventLoopProxy
  |   -> Terminal::feed()                                       |
  |      vte Processor -> alacritty Term<EventProxy> grid        |   UserEvent::Term(Event)
  |      (EventProxy -> EventLoopProxy -> app.rs handles OSC)   |<-- title, clipboard,
  |                                                             |    color queries...
  |   WindowEvent::RedrawRequested -> Renderer::render()        |
  |      build_scene(Term) -> quads + SegmentSpec per row        |
  |      sync_rows() -> cached cosmic-text Buffers               |
  |      wgpu pass: quads (bg/selection/cursor/underline) then  |
  |                 glyphon text                                 |
  +------------------------------------------------------------+
```

Single UI thread owns `App`, `Renderer`, `Terminal`. The PTY reader thread only reads bytes and posts `UserEvent`s; it never touches terminal state.

## Modules and boundaries

| File | Responsibility |
|---|---|
| `main.rs` | Load config, collect CLI shell override (`std::env::args().skip(1)`), run winit event loop. |
| `config.rs` | `Config` (serde, defaults, template at `%APPDATA%\sertty\config.toml`), `Palette`, `THEMES`, `mix`, `theme_index`, `palette`. No UI/GPU types. |
| `pty.rs` | `UserEvent` enum, `Pty` (spawn/resize/write/kill), `shell_command` resolution, `working_dir`, reader thread. Knows nothing about rendering. |
| `terminal.rs` | `EventProxy` (`EventListener` → `UserEvent::Term`), `Terminal` wrapper (`Term<EventProxy>` + `Processor`), `resolve_color`, `resolve_named`, `resolve_osc_color`. Owns color resolution rules. |
| `input.rs` | Pure functions: `encode_key(KeyEvent, ModifiersState, KeyModes)`, `mouse_report`, `mouse_modifier_bits`, `paste_bytes`. Unit tested. |
| `renderer.rs` | `Renderer` (wgpu device/surface/pipeline + glyphon atlas/renderer), `measure`, `resolve_family`, scene building (`build_scene`), row/segment buffer cache, quad shader. Reads `&Term` only. |
| `app.rs` | `App` state machine: window lifecycle, relayout, shortcuts, selection, mouse, wheel, clipboard, terminal event handling, cursor blink timer. Calls into the modules above; no raw wgpu calls. |

Layering: `app` → `terminal`, `input`, `pty`, `renderer`. Lower layers never call back into `app` except through `EventLoopProxy` user events.

## Key invariants and design decisions

### Row segmentation (important)

`cosmic-text` has no working fixed cell-width layout (`set_monospace_width` is a no-op in 0.19), and fallback fonts have different glyph advances (e.g. CJK ~14px, emoji ~19px, mono cell 8.2px). Rendering whole rows in one buffer causes cumulative column drift.

- ASCII cells are grouped into segments (`SegmentSpec { col, runs }`) starting at their column; base monospace advances stay aligned.
- Every non-ASCII cell is isolated into its own segment placed at `col * cell_w`.
- `Buffer` per segment in `CachedRow`; `sync_rows` reshapes only changed segments or moved columns.
- Do not merge non-ASCII cells back into shared segments without solving advance drift.

### Colors

- `resolve_color(Color, &term.colors(), palette)`:
  - `Spec` direct, `Indexed` from palette/ANSI/cube/grayscale with dynamic OSC 4 overrides,
  - `Named` from palette with OSC 10/11/12 overrides.
- SGR `INVERSE` swaps fg/bg; `DIM` mixes fg toward bg (0.66); bold does not brighten.
- Block cursor paints cell bg with cursor color and glyph with the cell's old bg.
- Selection bg is `palette.selection`; block cursor overrides it.
- Theme change does not clear glyph buffers: run color is part of `TextRun` equality, so changed runs re-shape.

### Coordinates

- Everything in the renderer is physical pixels. `scale_factor` multiplies font size and padding in `App::relayout`.
- Terminal grid points are absolute: visible row `r` ↔ `Line(r as i32 - display_offset)`.
- Cursor point from `renderable_content()` is compared with cell `Point` in grid coordinates.
- Mouse cell hit: `col = floor((x - pad_x) / cell_w)`, clamped; selection side `Left` if fractional x < 0.5 else `Right`.
- `SelectionRange::contains(point)` decides selection highlight; `Term::selection_to_string()` produces copy text (`\n` → `\r\n` on Windows clipboard).

### PTY and shells

- Reader thread sends `UserEvent::PtyOutput` up to 64 KiB; EOF sends `UserEvent::PtyClosed` which exits the event loop.
- `Pty::write` ignores errors (dead shell closes window on EOF).
- Shell resolution order in `pty.rs`:
  1. CLI override: first arg = program, rest = args (`sertty cmd` → `cmd.exe`).
  2. `config.shell` (+ `shell_args`, else `-NoLogo` only for pwsh/powershell).
  3. `pwsh.exe` if found in `PATH`, else `powershell.exe`.
- `normalize_shell` maps `cmd`→`cmd.exe`, `pwsh`→`pwsh.exe`, `powershell`→`powershell.exe`.
- Env set in child: `TERM=xterm-256color`, `COLORTERM=truecolor`. cwd: `working_dir` if valid dir, else `%USERPROFILE%`.

### Input encoding

- `encode_key`: named keys first (arrows/home/end tie to `APP_CURSOR` mode, tilde keys, F1–F12, Enter honors `LINE_FEED_NEW_LINE`, Ctrl+Backspace=0x08), then Ctrl+char → C0 byte, Alt as ESC prefix (AltGr = ctrl+alt is passed through as text), else `KeyEvent.text` (layout/dead-key aware).
- App shortcuts are handled in `App::handle_key` before `encode_key`: Ctrl+Shift+C/V/T, zoom, Shift+Insert, Ctrl+Insert, Alt+F4 (in `window_event`), F11, Shift+PageUp/PageDown.
- Typing scrolls to bottom and clears selection.
- Mouse reporting: SGR (`\x1b[<b;x;yM/m`) when `SGR_MOUSE`, else X10 (`\x1b[M` + 32-offset, 1-based). Shift bypasses reporting for local selection/scroll. Wheel reports 64/65 when app captures mouse, else alternate-scroll arrows in alt screen, else `Scroll::Delta(±3)`.
- Bracketed paste wraps normalized text in `ESC[200~ ... ESC[201~`.

### Rendering pipeline

- Quad pipeline: one vertex buffer of 6 vertices per rectangle (pixel coordinates), uniform resolution in vertex shader; sRGB→linear conversion done in shader when surface format is sRGB so both quads and glyphon colors match.
- Full-window background quad is drawn first; wgpu clear is black.
- Text pass uses `glyphon::TextRenderer` in the same render pass after quads. Glyphs are prepared before `get_current_texture()`; retry paths return without presenting.
- `FrameInfo` is the only input to `Renderer`: palette, cols/rows, metrics, padding, family, cursor visibility/focus.
- Font metrics: `Renderer::measure` shapes ten `M`s with `Metrics::new(font_size, cell_h)`; `cell_w = line_w / 10`; `cell_h = round(font_size * line_height)`.
- Row cache resets when font family/size/cell height changes (`MetricsKey`).

### Config

- `%APPDATA%\sertty\config.toml`; missing file writes template. Parse errors log to stderr and fall back to defaults.
- Defaults: github-dark, Cascadia Mono, 14.0, 1.2, padding 10.0, blink on, scrollback 10_000, 1000×640.
- `App` stores resolved `font_family` via `Renderer::resolve_family` (requested → Cascadia Mono → Cascadia Code → Consolas → Courier New).

### Cursor blink / timers

- `about_to_wait` sets `ControlFlow::WaitUntil(next_blink)` only when focused and cursor style blinks (term default cursor style uses `config.cursor_blink`); otherwise `Wait`.
- Input resets blink to visible for 530 ms.

## Commands

```powershell
cargo fmt
cargo check --all-targets
cargo test
cargo build --release
```

## Gotchas

- `pwsh` output encoding can be the OEM codepage (e.g. 737/437) inside ConPTY, turning non-ASCII output into `?`. That is the shell's `[Console]::OutputEncoding`, not a renderer bug. Set `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` in test scripts that print Unicode.
- wgpu 30 API: `surface.get_current_texture()` returns `CurrentSurfaceTexture` enum; `queue.present(frame)` after submit; `RenderPipelineDescriptor` uses `multiview_mask` and vertex `buffers: &[Option<VertexBufferLayout>]`; `PipelineLayoutDescriptor` uses `immediate_size`.
- winit 0.30: `KeyEvent.logical_key` matched by reference; modifiers come from `WindowEvent::ModifiersChanged`.
- `alacritty_terminal::event::WindowSize` lives in `alacritty_terminal::event`, `Colors` in `alacritty_terminal::term::color`, `Cell`/`Flags` in `alacritty_terminal::term::cell`, `Side` in `alacritty_terminal::index`.
- `TermDamage` is not used; redraw rebuilds scene from grid and re-shapes only changed segments.
- Console subsystem is hidden in release builds (`windows_subsystem = "windows"`); debug builds keep stderr visible.
- UTF-8 source files; keep comments short and only where they explain why.

## Conventions

- Short function names, early returns, no deep nesting.
- Braces on `if` even for one line.
- Enums instead of bool parameters; descriptive constants over magic values.
- Minimal, focused changes; leave unrelated blocks untouched.

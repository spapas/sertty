# AGENTS.md — sertty architecture

Guidance for contributors and coding agents working on sertty.

## Stack

- Rust edition 2024, binary crate `sertty`
- `winit 0.30` — window + event loop (`ApplicationHandler`)
- `wgpu 30` — surfaces, render pipelines, quad rendering
- `glyphon 0.12` + `cosmic-text 0.19` — shaping, glyph atlas, text rendering
- `alacritty_terminal 0.26` — VT parser (`vte::ansi::Processor`) + grid/state (`Term`)
- `portable-pty 0.9` — shell process: ConPTY on Windows, PTY on Linux/macOS
- `arboard` (default-features off, text clipboard only) — system clipboard
- `serde` + `toml` — config file

## Data flow

```
                  UI thread (winit event loop)                     PTY reader thread (one per pane)
  +------------------------------------------------------------+   +------------------+
  | App (app.rs)                                               |   | read() 64 KiB    |
  |   tabs: Vec<Tab> { root: PaneNode, active: PaneId }        |   | chunks           |
  |   panes: HashMap<PaneId, Pane { Terminal, Pty, grid }>     |   +------------------+
  |   keyboard/mouse -> input.rs -> bytes                       |         |
  |   bytes -> active/clicked pane Pty::write() ---------------+-->+------------------+
  |                                                             |   | shell (PTY)      |
  |   UserEvent::PtyOutput(pane_id, Vec<u8>) <------------------ EventLoopProxy
  |   -> pane.terminal.feed()                                   |
  |      vte Processor -> alacritty Term<EventProxy> grid        |   UserEvent::Term(pane_id, Event)
  |      (EventProxy carries pane_id -> app.rs handles OSC)     |<-- title, clipboard,
  |                                                             |    color queries...
  |   WindowEvent::RedrawRequested -> Renderer::render(chrome, panes) |
  |      layout_tree(tab) -> PaneRects + dividers                 |
  |      per visible pane: build_scene(Term) -> quads + SegmentSpec |
  |      sync_rows(pane_cache[pane_id]) -> cosmic-text Buffers   |
  |      chrome tab bar quads + label buffers                    |
  |      wgpu pass: quads (bg/selection/cursor/underline/chrome) |
  |                 then glyphon text                            |
  +------------------------------------------------------------+
```

Single UI thread owns `App`, `Renderer`, all `Pane`s and `Tab`s. Each pane has its own `Terminal` + `Pty` and a reader thread; threads only read bytes and post `UserEvent`s carrying `PaneId`; they never touch terminal state.

## Modules and boundaries

| File | Responsibility |
|---|---|
| `main.rs` | Load config, collect CLI shell override (`std::env::args().skip(1)`), run winit event loop. |
| `config.rs` | `Config` (serde, defaults, template at `%APPDATA%\sertty\config.toml`; Unix: `$XDG_CONFIG_HOME/sertty/config.toml` or `~/.config/sertty/config.toml`), `Palette`, `THEMES`, `mix`, `theme_index`, `palette`. No UI/GPU types. |
| `layout.rs` | Pure geometry/tree types: `PaneId`, `Rect`, `SplitAxis`, `PaneNode` (`split_leaf`, `without_leaf`, `leaves`, `set_ratio`, `resize_pane`), `Divider { rect, axis, bounds, path }` with `hit`/`ratio_at`, `split_rect`, `layout_tree` → `PaneRect`/dividers, `neighbor` focus movement, `ChromeLayout` tab strip geometry + hit zones, `truncate_title`. Unit tested. |
| `pty.rs` | `UserEvent` enum (`PtyOutput(PaneId, bytes)`, `PtyClosed(PaneId)`, `Term(PaneId, Event)`), `Pty` (spawn/resize/write/kill), `shell_command` resolution, `working_dir`, reader thread. Knows nothing about rendering. |
| `terminal.rs` | `EventProxy { proxy, pane_id }` (`EventListener` → `UserEvent::Term(pane_id, event)`), `Terminal` wrapper (`Term<EventProxy>` + `Processor`), `resolve_color`, `resolve_named`, `resolve_osc_color`. Owns color resolution rules. |
| `input.rs` | Pure functions: `encode_key(KeyEvent, ModifiersState, KeyModes)`, `mouse_report`, `mouse_modifier_bits`, `paste_bytes`. Unit tested. |
| `keybindings.rs` | Configurable shortcuts: `Action` enum + `ACTIONS` table (name, default combos, including `find` = Ctrl+Shift+F and `next_theme` = Ctrl+Shift+Y), `Combo` parser (`parse_combo`, `normalize_char`), `Bindings::from_config` overrides, `Combo::matches`/`matches_key`. Unit tested. |
| `search.rs` | Pure scrollback search: `SearchMatch { line, start_col, end_col }`, `lowercase_chars`, `find_line_matches(line, cells, query)` over `(char, start_col, width)` cell runs; case-insensitive, non-overlapping left-to-right. Unit tested. |
| `renderer.rs` | `Renderer` (wgpu device/surface/pipeline + glyphon atlas/renderer), `measure`, `resolve_family`, `render(&ChromeFrame, &[PaneFrame])`, per-pane scene building (`build_scene`), `PaneCache` per `PaneId` of row/segment buffers, chrome quads/labels, quad shader. Reads `&Term` only. |
| `app.rs` | `App` state machine: window lifecycle, tabs (`Vec<Tab>`) + panes (`HashMap<PaneId, Pane>`), relayout of all tabs, tab strip clicks, shortcuts, selection, mouse, wheel, clipboard, terminal event routing by `PaneId`, cursor blink timer. Calls into the modules above; no raw wgpu calls. |

Layering: `app` → `layout`, `terminal`, `input`, `pty`, `renderer`. Lower layers never call back into `app` except through `EventLoopProxy` user events.

## Key invariants and design decisions

### Row segmentation (important)

`cosmic-text` has no working fixed cell-width layout (`set_monospace_width` is a no-op in 0.19), and fallback fonts have different glyph advances (e.g. CJK ~14px, emoji ~19px, mono cell 8.2px). Rendering whole rows in one buffer causes cumulative column drift.

- ASCII cells are grouped into segments (`SegmentSpec { col, runs }`) starting at their column; base monospace advances stay aligned.
- Every non-ASCII cell is isolated into its own segment placed at `col * cell_w`.
- `Buffer` per segment in `CachedRow`; `sync_rows` reshapes only changed segments or moved columns.
- Caches are per pane (`Renderer::pane_cache: HashMap<PaneId, PaneCache>`), pruned to visible panes each frame.
- Do not merge non-ASCII cells back into shared segments without solving advance drift.

### Tabs and panes

- `Tab { root: PaneNode, active: PaneId }` holds a binary split tree of panes; `Pane` holds `Terminal`, `Pty`, `cols`, `rows`, `title`.
- New splits start at `ratio: 0.5` with `SplitAxis::LeftRight` (split right) or `TopBottom` (split down); `split_rect` reserves a `1px * scale` divider.
- `layout_tree` emits `Divider` entries with the split node's `path` (0 = first child, 1 = second) and `bounds`. Dragging a divider hit-tests within `DIVIDER_HIT_SLOP * scale`, computes `ratio_at` (clamped `MIN_RATIO..MAX_RATIO` = 8–92%) and calls `root.set_ratio(path, ratio)` + `relayout`. Hover switches cursor to `ColResize`/`RowResize`.
- Keyboard resize (`Alt+Shift+Arrows`) calls `root.resize_pane(active, dir, 0.03)`: deepest matching split first, else nearest ancestor split on that axis; grows the active pane toward the arrow.
- `relayout` computes layouts for every tab (including hidden ones), derives cols/rows from each pane rect minus padding, and resizes terminal + PTY only when grid size changes.
- `close_pane` removes the leaf via `PaneNode::without_leaf` (collapses single-child splits); if leaf was active, active becomes `first_leaf` of remaining tree. Empty tab is removed; empty tab list exits the app.
- Closing a tab removes all its panes and drops their PTYs. Dropping a pane kills its child; late `PtyClosed`/`Term` events for removed `PaneId`s are ignored.
- Pane titles come from `Event::Title(pane_id, title)` (empty → `sertty`); tab label shows the tab's active pane title; window title shows the active tab's title.
- Tab strip geometry is `ChromeLayout::compute` shared by renderer and hit testing; tabs shrink equally to fit beside the `+` button, labels truncate with `…`.
- Clicking a pane focuses it; selection state (`selection_pane`) and mouse-report state (`report_pane`) remember their pane across drag/release.
- Focus movement (`Alt+Arrows`) uses `layout::neighbor`: candidates must sit beyond the corresponding edge, tie-broken by center alignment.

### Colors

- `resolve_color(Color, &term.colors(), palette)`:
  - `Spec` direct, `Indexed` from palette/ANSI/cube/grayscale with dynamic OSC 4 overrides,
  - `Named` from palette with OSC 10/11/12 overrides.
- SGR `INVERSE` swaps fg/bg; `DIM` mixes fg toward bg (0.66); bold does not brighten.
- Block cursor paints cell bg with cursor color and glyph with the cell's old bg.
- Selection bg is `palette.selection`; block cursor overrides it.
- Theme change does not clear glyph buffers: run color is part of `TextRun` equality, so changed runs re-shape.

### Coordinates

- Everything in the renderer is physical pixels. `scale_factor` multiplies font size, padding and tab bar height in `App::recompute_metrics`.
- Terminal grid points are absolute: visible row `r` ↔ `Line(r as i32 - display_offset)`.
- Each pane has an outer `Rect`; cell origin is `rect.x + padding_x`, `rect.y + padding_y` (`FrameInfo.origin_x/y` + padding). Tab bar occupies `0..tab_bar_height` above the content area.
- Cursor point from `renderable_content()` is compared with cell `Point` in grid coordinates.
- Mouse cell hit: `col = floor((x - (rect.x + pad_x)) / cell_w)`, clamped to pane cols/rows; selection side `Left` if fractional x < 0.5 else `Right`.
- `SelectionRange::contains(point)` decides selection highlight; `Term::selection_to_string()` produces copy text (`\n` → `\r\n` on Windows clipboard only).

### PTY and shells

- One PTY per pane; reader thread sends `UserEvent::PtyOutput(pane_id, bytes)` up to 64 KiB; EOF sends `UserEvent::PtyClosed(pane_id)` which closes that pane (or exits when it was the last one).
- `Pty::write` ignores errors (dead shell closes its pane on EOF).
- Shell resolution order in `pty.rs`:
  1. CLI override: first arg = program, rest = args (`sertty pwsh` → `pwsh.exe`).
  2. `config.shell` (+ `shell_args`, else `-NoLogo` only for pwsh/powershell).
  3. Platform default: `cmd.exe` on Windows; `$SHELL` on Unix, else `/bin/zsh` (macOS), `/bin/bash`, `/bin/sh`.
- `normalize_shell` (Windows only) maps `cmd`→`cmd.exe`, `pwsh`→`pwsh.exe`, `powershell`→`powershell.exe`; Unix returns the name unchanged.
- Env set in child: `TERM=xterm-256color`, `COLORTERM=truecolor`. cwd: `working_dir` if valid dir, else `%USERPROFILE%` (Windows) / `$HOME` (Unix).

### Input encoding

- `encode_key`: named keys first (arrows/home/end tie to `APP_CURSOR` mode, tilde keys, F1–F12, Enter honors `LINE_FEED_NEW_LINE`, Ctrl+Backspace=0x08), then Ctrl+char → C0 byte, Alt as ESC prefix (AltGr = ctrl+alt is passed through as text), else `KeyEvent.text` (layout/dead-key aware).
- Shortcuts are configurable via `Config.keys` (`[keys]` table, action name → combo spec string). `App::new` builds `Bindings::from_config`; `App::handle_key` first asks `bindings.action_for(event, mods)` and dispatches `run_action(action)` → `ActionOutcome::{Consumed, Ignored, Exit}`, else falls through to `encode_key`. `handle_key` returns `true` only on exit (last pane closed / `close_window`).
- Defaults live in `keybindings::ACTIONS` and mirror the config template. Overrides replace defaults; empty string disables an action; comma-separated combos allowed; invalid specs log and fall back to default; unknown action names warn.
- Combo parsing: modifiers `Ctrl`/`Alt`/`Shift` exact match (Super/Win unsupported); character keys require Ctrl or Alt; named keys `F1`–`F12`, arrows, paging, editing keys; symbols may use aliases (`Plus`, `Minus`, `Equals`, ...). `normalize_char` folds case and shifted punctuation (`+`→`=`, `_`→`-`, `)`→`0`, ...) so `Ctrl+Shift+=` matches both `=` and `+`.
- `focus_*` actions return `Ignored` when the active tab has a single pane so Alt+Arrows still reach the shell; `resize_*` always consume. `close_window` returns `Exit`. Copy/paste/find/theme/zoom/scroll/fullscreen dispatch to their App methods. `find` toggles the search bar (`open_search`/`cancel_search`).
- While `App.search.open`, `handle_key` calls `handle_search_key` first: Esc closes, Enter/Shift+Enter cycle matches, Backspace edits, Ctrl+V pastes into the query (returns consumed), printable `KeyEvent.text` appends. Ctrl/Alt combos other than Ctrl+V return false so global shortcuts still work (and changing tab/pane closes search). `Ime::Commit` appends to the search query instead of the shell.

### Scrollback search

- `SearchState { open, pane_id, query, matches: Vec<SearchMatch>, current: Option<usize> }` lives in `App`; search belongs to one pane at a time and is cancelled on tab/pane switch, split, close, new tab, or mouse focus change.
- Opening search adds a `SEARCH_BAR_HEIGHT` strip below the tab bar (`App::search_bar_height`, included in `content_rect`), shrinking panes via relayout; closing removes it.
- `collect_matches` walks every grid line from `topmost_line` to `bottommost_line`, skips wide spacers (`WIDE_CHAR_SPACER` / `LEADING_WIDE_CHAR_SPACER`), records `(char, col, width)` with width 2 for `Flags::WIDE_CHAR`, and calls `search::find_line_matches`. Matches are sorted by line then column.
- After typing, `current` selects the last (bottom-most) match and `scroll_to_current_match` centers it (`desired_offset = -(line - rows/3)`, clamped to history). Enter/Shift+Enter wrap with `rem_euclid`. PTY output on the searched pane and relayout both refresh matches without changing scroll.
- Renderer: `FrameInfo.search_matches/search_current` carry matches only for the searched pane. `build_scene` walks matches by increasing line, highlights matched cells (`highlight_normal = mix(bg, ansi[3], 0.42)`), current match uses `mix(ansi[3], fg, 0.18)` with background-colored text; selection is applied before search highlight, cursor overrides both.
- Chrome: `ChromeFrame.search: Option<SearchFrame { rect, label, status }>`; App builds `label = "Find: query_"` and status (`no matches` or `current/total`), renderer draws the bar background/border and label/status text (status right-aligned via `char_w`).
- Divider drag is checked in `handle_mouse_press` before pane hit testing; `MouseState.divider_drag` holds the divider across `CursorMoved`/`MouseButton::Released`.
- Typing goes only to the active pane; it scrolls that pane to bottom and clears its selection.
- Mouse reporting: SGR (`\x1b[<b;x;yM/m`) when `SGR_MOUSE`, else X10 (`\x1b[M` + 32-offset, 1-based). Shift bypasses reporting for local selection/scroll. Wheel reports 64/65 when app captures mouse, else alternate-scroll arrows in alt screen, else `Scroll::Delta(±3)`.
- Bracketed paste wraps normalized text in `ESC[200~ ... ESC[201~`.

### Performance

- Graphics backend order in `Renderer::new` (`backend_order`/`default_backends`): Windows `GL` → `DX12`; Linux/BSD `GL` → `VULKAN`; macOS `METAL`. `SERTTY_BACKEND=gl|dx12|vulkan|metal` overrides for debugging. On Windows/Intel GL keeps private bytes near ~50 MB vs ~220–290 MB for Vulkan/DX12. `Cargo.toml` enables per-target wgpu features: Windows `gles+dx12`, macOS `metal`, other Unix `gles+vulkan` (plus `wgsl`, `std`, `parking_lot`); `MemoryHints::MemoryUsage` is set on the device.
- Release profile in `Cargo.toml`: `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"` (~6 MB exe).
- Default scrollback is 2000 rows per pane (10_000 rows costs tens of MB per pane); configurable via `scrollback`.
- PTY output chunks are accumulated per pane in `App::pending_output` (`UserEvent::PtyOutput` only appends bytes); `about_to_wait` feeds each pane once per event-loop wakeup and requests a single redraw (or refreshes search matches once).
- Scene building avoids per-cell `String` allocation: ASCII runs append directly into the active `TextRun`, only non-ASCII cells allocate isolated strings.
- Chrome labels (tab titles, close/plus marks, search label/status) are cached in `Renderer.chrome_labels/chrome_buffers/chrome_positions`; buffers are re-shaped only when label text/style/font changes, positions update every frame.
- Pane row buffers are cached per `PaneId` and only changed segments are re-shaped (`sync_rows`).
- Surface uses `desired_maximum_frame_latency = 1` with `PresentMode::Fifo` to keep input latency low.
- Search active + PTY output refreshes matches per output batch (scrollback scan can be costly with huge history while output floods).

### Rendering pipeline

- Quad pipeline: one vertex buffer of 6 vertices per rectangle (pixel coordinates), uniform resolution in vertex shader; sRGB→linear conversion done in shader when surface format is sRGB so both quads and glyphon colors match.
- Full-window background quad is drawn first, then chrome quads (tab bar, active tab, accent underline), pane scenes, pane dividers; wgpu clear is black.
- Text pass uses `glyphon::TextRenderer` in the same render pass after quads. Glyphs are prepared before `get_current_texture()`; retry paths return without presenting.
- `Renderer::render(&ChromeFrame, &[PaneFrame])`: `ChromeFrame` holds tab layout, labels, dividers, optional search bar, palette, tab font size/char width; `PaneFrame` holds `pane_id`, `&Term`, and `FrameInfo` (palette, cols/rows, metrics, padding, origin, family, cursor/focus, search matches/current).
- Chrome labels/close marks/`+`/search text are cached `Buffer`s; see Performance. Pane row buffers stay cached per `PaneId`.
- Only the active pane gets a visible cursor (`cursor_visible = is_active && App::cursor_visible()`); inactive panes render with `focused=false` and no cursor. When the window is unfocused the active pane draws a hollow block cursor.
- Font metrics: `Renderer::measure` shapes ten `M`s with `Metrics::new(font_size, cell_h)`; `cell_w = line_w / 10`; `cell_h = round(font_size * line_height)`. Tab label font is `font_size * TAB_FONT_SCALE`, `char_w` scales `cell_w` by the same ratio.
- Per-pane row cache resets when font family/size/cell height changes (`MetricsKey`).

### Config

- Config path: `%APPDATA%\sertty\config.toml` on Windows; `$XDG_CONFIG_HOME/sertty/config.toml` or `~/.config/sertty/config.toml` on Unix. Missing file writes template (including a full `[keys]` section with default shortcuts). Parse errors log to stderr and fall back to defaults. Configs without `[keys]` use built-in defaults; missing actions fall back to defaults. Older configs that still set `next_theme = "Ctrl+Shift+F"` conflict with the `find` default; users should update to `Ctrl+Shift+Y`.
- Defaults: github-dark, Cascadia Mono, 14.0, 1.2, padding 10.0, blink on, scrollback 2000, 1000×640.
- `App` stores resolved `font_family` via `Renderer::resolve_family` (requested → Cascadia Mono → Cascadia Code → Consolas → Courier New).

### Cursor blink / timers

- `about_to_wait` sets `ControlFlow::WaitUntil(next_blink)` only when focused and cursor style blinks (term default cursor style uses `config.cursor_blink`); otherwise `Wait`.
- Input resets blink to visible for 530 ms.

## Commands

```sh
cargo fmt
cargo check --all-targets
cargo test
cargo build --release
```

## CI and releases

- `.github/workflows/ci.yml`: on pushes to `main`, PRs and `v*` tags runs `cargo test --locked` + release build on `windows-latest`, `ubuntu-latest`, `macos-latest`.
- On `v*` tags it also builds per-target binaries and uploads them to the GitHub release: `x86_64-pc-windows-msvc` (zip), `x86_64-unknown-linux-gnu` (tar.gz), `aarch64-apple-darwin` (tar.gz), `x86_64-apple-darwin` (tar.gz, cross-compiled on the arm64 runner).
- Release flow: bump version in `Cargo.toml`/README/CHANGELOG, commit, push `main`, push tag `vX.Y.Z`, then update the release body from the CHANGELOG section (`gh release edit`).

## Gotchas

- `pwsh` output encoding can be the OEM codepage (e.g. 737/437) inside ConPTY, turning non-ASCII output into `?`. That is the shell's `[Console]::OutputEncoding`, not a renderer bug. Set `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` in test scripts that print Unicode.
- wgpu 30 API: `surface.get_current_texture()` returns `CurrentSurfaceTexture` enum; `queue.present(frame)` after submit; `RenderPipelineDescriptor` uses `multiview_mask` and vertex `buffers: &[Option<VertexBufferLayout>]`; `PipelineLayoutDescriptor` uses `immediate_size`.
- winit 0.30: `KeyEvent.logical_key` matched by reference; modifiers come from `WindowEvent::ModifiersChanged`.
- `alacritty_terminal::event::WindowSize` lives in `alacritty_terminal::event`, `Colors` in `alacritty_terminal::term::color`, `Cell`/`Flags` in `alacritty_terminal::term::cell`, `Side` in `alacritty_terminal::index`.
- `TermDamage` is not used; redraw rebuilds scene from grid and re-shapes only changed segments.
- Console subsystem is hidden in Windows release builds (`cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")`); debug builds and Unix keep stderr visible.
- UTF-8 source files; keep comments short and only where they explain why.

## Conventions

- Short function names, early returns, no deep nesting.
- Braces on `if` even for one line.
- Enums instead of bool parameters; descriptive constants over magic values.
- Minimal, focused changes; leave unrelated blocks untouched.

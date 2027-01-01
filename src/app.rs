use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::color::Colors;
use arboard::Clipboard;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Window, WindowId};

use crate::config::{Config, Palette, THEMES, palette, theme_index};
use crate::input::{self, KeyModes, mouse_modifier_bits};
use crate::pty::{Pty, UserEvent};
use crate::renderer::{FrameInfo, LayoutMetrics, Renderer};
use crate::terminal::{Terminal, resolve_osc_color};

const DEFAULT_TITLE: &str = "sertty";
const CURSOR_BLINK_MS: u64 = 530;
const MULTI_CLICK_MS: u64 = 400;
const MULTI_CLICK_SLOP_PX: f64 = 6.0;
const WHEEL_LINES_PER_NOTCH: f64 = 3.0;
const FONT_SIZE_MIN: f32 = 6.0;
const FONT_SIZE_MAX: f32 = 48.0;

const FOCUS_IN: &[u8] = b"\x1b[I";
const FOCUS_OUT: &[u8] = b"\x1b[O";

/// Selection and mouse-reporting state.
#[derive(Default)]
struct MouseState {
    cursor_pos: (f64, f64),
    button_down: Option<MouseButton>,
    selecting: bool,
    last_click_time: Option<Instant>,
    last_click_pos: (f64, f64),
    click_count: u8,
    last_reported_cell: Option<(usize, usize)>,
    text_cursor_set: bool,
}

#[derive(Clone, Copy)]
struct CellHit {
    col: usize,
    row: usize,
    side: Side,
    point: Point,
}

pub struct App {
    config: Config,
    shell: Vec<String>,
    theme_idx: usize,
    proxy: EventLoopProxy<UserEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    terminal: Option<Terminal>,
    pty: Option<Pty>,
    metrics: LayoutMetrics,
    font_family: String,
    font_size: f32,
    cols: usize,
    rows: usize,
    padding_x: f32,
    padding_y: f32,
    modifiers: ModifiersState,
    focused: bool,
    blink_on: bool,
    next_blink: Instant,
    mouse: MouseState,
    title: String,
}

impl App {
    pub fn new(config: Config, proxy: EventLoopProxy<UserEvent>, shell: Vec<String>) -> Self {
        let theme_idx = theme_index(&config.theme);
        let font_size = config.font_size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
        let font_family = config.font_family.clone();
        Self {
            config,
            shell,
            theme_idx,
            proxy,
            window: None,
            renderer: None,
            terminal: None,
            pty: None,
            metrics: LayoutMetrics {
                font_size: 14.0,
                cell_w: 8.0,
                cell_h: 17.0,
            },
            font_family,
            font_size,
            cols: 80,
            rows: 24,
            padding_x: 0.0,
            padding_y: 0.0,
            modifiers: ModifiersState::empty(),
            focused: true,
            blink_on: true,
            next_blink: Instant::now(),
            mouse: MouseState::default(),
            title: DEFAULT_TITLE.to_string(),
        }
    }

    fn palette(&self) -> &'static Palette {
        palette(self.theme_idx)
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn reset_blink(&mut self) {
        self.blink_on = true;
        self.next_blink = Instant::now() + Duration::from_millis(CURSOR_BLINK_MS);
    }

    fn is_blinking(&self) -> bool {
        if !self.focused {
            return false;
        }
        self.terminal
            .as_ref()
            .is_some_and(|t| t.term().cursor_style().blinking)
    }

    fn cursor_visible(&self) -> bool {
        if self.is_blinking() {
            self.blink_on
        } else {
            true
        }
    }

    fn write_pty(&mut self, bytes: &[u8]) {
        if let Some(pty) = self.pty.as_mut() {
            pty.write(bytes);
        }
    }

    fn scroll(&mut self, scroll: Scroll) {
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.scroll(scroll);
        }
        self.request_redraw();
    }

    fn scroll_to_bottom(&mut self) {
        if let Some(terminal) = self.terminal.as_mut() {
            if terminal.term().grid().display_offset() > 0 {
                terminal.scroll(Scroll::Bottom);
            }
        }
    }

    /// Recompute cell metrics after a font/window change and resize terminal + PTY.
    fn relayout(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let scale = window.scale_factor() as f32;
        let physical_font = self.font_size * scale;

        // Measure with the current renderer, then release the borrow before touching state.
        let metrics = match self.renderer.as_mut() {
            Some(renderer) => {
                renderer.measure(&self.font_family, physical_font, self.config.line_height)
            }
            None => return,
        };
        self.metrics = metrics;
        self.padding_x = self.config.padding * scale;
        self.padding_y = self.config.padding * scale;

        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let cols = (((size.width as f32 - 2.0 * self.padding_x) / metrics.cell_w).floor() as isize)
            .max(1) as usize;
        let rows = (((size.height as f32 - 2.0 * self.padding_y) / metrics.cell_h).floor() as isize)
            .max(1) as usize;
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.resize(cols, rows);
        }
        if let Some(pty) = self.pty.as_ref() {
            let pw = size.width.min(u16::MAX as u32) as u16;
            let ph = size.height.min(u16::MAX as u32) as u16;
            pty.resize(rows, cols, pw, ph);
        }
    }

    fn toggle_fullscreen(&self) {
        if let Some(window) = &self.window {
            let target = if window.fullscreen().is_some() {
                None
            } else {
                Some(Fullscreen::Borderless(None))
            };
            window.set_fullscreen(target);
        }
    }

    fn zoom(&mut self, delta: f32) {
        let next = if delta == 0.0 {
            self.config.font_size
        } else {
            (self.font_size + delta).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX)
        };
        if (next - self.font_size).abs() < f32::EPSILON {
            return;
        }
        self.font_size = next;
        self.relayout();
        self.request_redraw();
    }

    fn cycle_theme(&mut self) {
        self.theme_idx = (self.theme_idx + 1) % THEMES.len();
        self.request_redraw();
    }

    fn copy_selection(&mut self) {
        let Some(terminal) = self.terminal.as_mut() else {
            return;
        };
        let Some(text) = terminal.term().selection_to_string() else {
            return;
        };
        let text = text.replace('\n', "\r\n");
        if let Ok(mut clipboard) = Clipboard::new() {
            let _ = clipboard.set_text(text);
        }
        terminal.term_mut().selection = None;
        self.request_redraw();
    }

    fn paste_clipboard(&mut self) {
        let Some(text) = Clipboard::new().ok().and_then(|mut cb| cb.get_text().ok()) else {
            return;
        };
        let bracketed = self
            .terminal
            .as_ref()
            .is_some_and(|t| t.term().mode().contains(TermMode::BRACKETED_PASTE));
        let bytes = input::paste_bytes(&text, bracketed);
        self.scroll_to_bottom();
        self.write_pty(&bytes);
        self.reset_blink();
        self.request_redraw();
    }

    fn cell_at(&self, pos: (f64, f64)) -> Option<CellHit> {
        let terminal = self.terminal.as_ref()?;
        let cw = self.metrics.cell_w;
        let ch = self.metrics.cell_h;
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        let x = pos.0 as f32 - self.padding_x;
        let y = pos.1 as f32 - self.padding_y;
        let raw_col = (x / cw).floor();
        let raw_row = (y / ch).floor();
        let frac = x / cw - raw_col;
        let max_col = self.cols.max(1) as f32 - 1.0;
        let max_row = self.rows.max(1) as f32 - 1.0;
        let col = raw_col.clamp(0.0, max_col) as usize;
        let row = raw_row.clamp(0.0, max_row) as usize;
        let side = if frac < 0.5 { Side::Left } else { Side::Right };
        let display_offset = terminal.term().grid().display_offset() as i32;
        let point = Point::new(Line(row as i32 - display_offset), Column(col));
        Some(CellHit {
            col,
            row,
            side,
            point,
        })
    }

    fn terminal_mode(&self) -> TermMode {
        self.terminal
            .as_ref()
            .map(|t| *t.term().mode())
            .unwrap_or(TermMode::empty())
    }

    fn handle_key(&mut self, event: &KeyEvent) {
        let mods = self.modifiers;
        let ctrl = mods.control_key();
        let shift = mods.shift_key();

        match &event.logical_key {
            Key::Named(NamedKey::F11) => {
                self.toggle_fullscreen();
                return;
            }
            Key::Named(NamedKey::Insert) if shift => {
                self.paste_clipboard();
                return;
            }
            Key::Named(NamedKey::Insert) if ctrl => {
                self.copy_selection();
                return;
            }
            Key::Named(NamedKey::PageUp) if shift => {
                self.scroll(Scroll::PageUp);
                return;
            }
            Key::Named(NamedKey::PageDown) if shift => {
                self.scroll(Scroll::PageDown);
                return;
            }
            Key::Character(chars) if ctrl && shift => {
                let key = chars.to_ascii_lowercase();
                match key.as_str() {
                    "c" => {
                        self.copy_selection();
                        return;
                    }
                    "v" => {
                        self.paste_clipboard();
                        return;
                    }
                    "t" => {
                        self.cycle_theme();
                        return;
                    }
                    "=" | "+" => {
                        self.zoom(1.0);
                        return;
                    }
                    "-" | "_" => {
                        self.zoom(-1.0);
                        return;
                    }
                    "0" | ")" => {
                        self.zoom(0.0);
                        return;
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        let bytes = {
            let Some(terminal) = self.terminal.as_mut() else {
                return;
            };
            let mode = *terminal.term().mode();
            let modes = KeyModes {
                app_cursor: mode.contains(TermMode::APP_CURSOR),
                newline: mode.contains(TermMode::LINE_FEED_NEW_LINE),
            };
            let Some(bytes) = input::encode_key(event, mods, modes) else {
                return;
            };
            if terminal.term().grid().display_offset() > 0 {
                terminal.scroll(Scroll::Bottom);
            }
            bytes
        };
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.term_mut().selection = None;
        }
        self.reset_blink();
        self.write_pty(&bytes);
        self.request_redraw();
    }

    fn handle_mouse_press(&mut self, button: MouseButton) {
        let pos = self.mouse.cursor_pos;
        let Some(hit) = self.cell_at(pos) else { return };
        let mode = self.terminal_mode();
        let mods = self.modifiers;
        let reporting = mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        );

        if reporting && !mods.shift_key() {
            let base = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            let report = input::mouse_report(
                base + mouse_modifier_bits(mods),
                hit.col,
                hit.row,
                true,
                mode.contains(TermMode::SGR_MOUSE),
            );
            self.write_pty(&report);
            self.mouse.button_down = Some(button);
            self.mouse.selecting = false;
            self.mouse.last_reported_cell = Some((hit.col, hit.row));
            self.reset_blink();
            return;
        }

        match button {
            MouseButton::Right => {
                // Local right click: copy a selection, otherwise paste.
                let has_selection = self
                    .terminal
                    .as_ref()
                    .is_some_and(|t| t.term().selection_to_string().is_some());
                if has_selection {
                    self.copy_selection();
                } else {
                    self.paste_clipboard();
                }
                return;
            }
            MouseButton::Left => {}
            _ => return,
        }

        // Count repeated clicks for word (2) and line (3) selection.
        let now = Instant::now();
        let repeated = self.mouse.last_click_time.is_some_and(|t| {
            now.duration_since(t) < Duration::from_millis(MULTI_CLICK_MS)
                && (self.mouse.last_click_pos.0 - pos.0).abs() <= MULTI_CLICK_SLOP_PX
                && (self.mouse.last_click_pos.1 - pos.1).abs() <= MULTI_CLICK_SLOP_PX
        });
        self.mouse.click_count = if repeated {
            (self.mouse.click_count % 3) + 1
        } else {
            1
        };
        self.mouse.last_click_time = Some(now);
        self.mouse.last_click_pos = pos;

        let kind = match self.mouse.click_count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        if let Some(terminal) = self.terminal.as_mut() {
            terminal.term_mut().selection = Some(Selection::new(kind, hit.point, hit.side));
        }
        self.mouse.button_down = Some(button);
        self.mouse.selecting = true;
        self.reset_blink();
        self.request_redraw();
    }

    fn handle_mouse_release(&mut self, button: MouseButton) {
        if self.mouse.button_down != Some(button) {
            return;
        }
        self.mouse.button_down = None;
        self.mouse.last_reported_cell = None;

        if self.mouse.selecting {
            self.mouse.selecting = false;
            // Drop zero-width selections created by a plain click.
            if let Some(terminal) = self.terminal.as_mut() {
                if terminal.term().selection_to_string().is_none() {
                    terminal.term_mut().selection = None;
                }
            }
            self.request_redraw();
            return;
        }

        let mode = self.terminal_mode();
        if mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        ) {
            let Some(hit) = self.cell_at(self.mouse.cursor_pos) else {
                return;
            };
            let base = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            let report = input::mouse_report(
                base + mouse_modifier_bits(self.modifiers),
                hit.col,
                hit.row,
                false,
                mode.contains(TermMode::SGR_MOUSE),
            );
            self.write_pty(&report);
        }
    }

    fn handle_cursor_moved(&mut self, pos: (f64, f64)) {
        self.mouse.cursor_pos = pos;
        if let Some(window) = &self.window {
            if !self.mouse.text_cursor_set {
                window.set_cursor(CursorIcon::Text);
                self.mouse.text_cursor_set = true;
            }
        }

        let Some(hit) = self.cell_at(pos) else { return };
        if self.mouse.selecting && self.mouse.button_down == Some(MouseButton::Left) {
            if let Some(terminal) = self.terminal.as_mut() {
                if let Some(selection) = terminal.term_mut().selection.as_mut() {
                    selection.update(hit.point, hit.side);
                }
            }
            self.request_redraw();
            return;
        }

        let mode = self.terminal_mode();
        let reporting = mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        );
        let drag_reporting = (self.mouse.button_down.is_some()
            && mode.contains(TermMode::MOUSE_DRAG))
            || mode.contains(TermMode::MOUSE_MOTION);
        if !reporting || !drag_reporting {
            return;
        }
        if self.mouse.last_reported_cell == Some((hit.col, hit.row)) {
            return;
        }
        self.mouse.last_reported_cell = Some((hit.col, hit.row));
        let base = match self.mouse.button_down {
            Some(MouseButton::Left) => 0,
            Some(MouseButton::Middle) => 1,
            Some(MouseButton::Right) => 2,
            _ => 3,
        };
        let code = 32 + base + mouse_modifier_bits(self.modifiers);
        let report = input::mouse_report(
            code,
            hit.col,
            hit.row,
            true,
            mode.contains(TermMode::SGR_MOUSE),
        );
        self.write_pty(&report);
    }

    fn handle_wheel(&mut self, delta: MouseScrollDelta) {
        let dy = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64,
            MouseScrollDelta::PixelDelta(PhysicalPosition { y, .. }) => {
                y / self.metrics.cell_h.max(1.0) as f64
            }
        };
        if dy == 0.0 {
            return;
        }
        let steps = ((dy.abs() * WHEEL_LINES_PER_NOTCH).round() as i64).max(1) as i32;
        let up = dy > 0.0;
        let mods = self.modifiers;
        let mode = self.terminal_mode();
        let reporting = mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        );

        if reporting && !mods.shift_key() {
            let Some(hit) = self.cell_at(self.mouse.cursor_pos) else {
                return;
            };
            let code = (if up { 64 } else { 65 }) + mouse_modifier_bits(mods);
            let sgr = mode.contains(TermMode::SGR_MOUSE);
            for _ in 0..steps {
                let report = input::mouse_report(code, hit.col, hit.row, true, sgr);
                self.write_pty(&report);
            }
            return;
        }

        if mode.contains(TermMode::ALT_SCREEN)
            && mode.contains(TermMode::ALTERNATE_SCROLL)
            && !mods.shift_key()
        {
            let app_cursor = mode.contains(TermMode::APP_CURSOR);
            let seq: &[u8] = match (up, app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            for _ in 0..steps {
                self.write_pty(seq);
            }
            return;
        }

        self.scroll(Scroll::Delta(if up { steps } else { -steps }));
    }

    fn handle_term_event(&mut self, event: Event, event_loop: &ActiveEventLoop) {
        match event {
            Event::Title(title) => {
                self.title = if title.is_empty() {
                    DEFAULT_TITLE.to_string()
                } else {
                    title
                };
                if let Some(window) = &self.window {
                    window.set_title(&self.title);
                }
            }
            Event::ResetTitle => {
                self.title = DEFAULT_TITLE.to_string();
                if let Some(window) = &self.window {
                    window.set_title(&self.title);
                }
            }
            Event::PtyWrite(text) => self.write_pty(text.as_bytes()),
            Event::ClipboardStore(_, text) => {
                if let Ok(mut clipboard) = Clipboard::new() {
                    let _ = clipboard.set_text(text);
                }
            }
            Event::ClipboardLoad(_, formatter) => {
                let text = Clipboard::new()
                    .ok()
                    .and_then(|mut cb| cb.get_text().ok())
                    .unwrap_or_default();
                let bytes = formatter(&text);
                self.write_pty(bytes.as_bytes());
            }
            Event::ColorRequest(index, formatter) => {
                let bytes = {
                    let Some(terminal) = self.terminal.as_ref() else {
                        return;
                    };
                    let dynamic: Colors = *terminal.term().colors();
                    let rgb = resolve_osc_color(index, &dynamic, self.palette());
                    formatter(rgb)
                };
                self.write_pty(bytes.as_bytes());
            }
            Event::TextAreaSizeRequest(formatter) => {
                let size = WindowSize {
                    num_lines: self.rows.min(u16::MAX as usize) as u16,
                    num_cols: self.cols.min(u16::MAX as usize) as u16,
                    cell_width: self.metrics.cell_w.round().max(1.0) as u16,
                    cell_height: self.metrics.cell_h.round().max(1.0) as u16,
                };
                let bytes = formatter(size);
                self.write_pty(bytes.as_bytes());
            }
            Event::CursorBlinkingChange => {
                self.reset_blink();
                self.request_redraw();
            }
            Event::Wakeup | Event::MouseCursorDirty | Event::Bell => self.request_redraw(),
            Event::Exit | Event::ChildExit(_) => event_loop.exit(),
        }
    }

    fn render(&mut self) {
        let focused = self.focused;
        let cursor_visible = self.cursor_visible();
        let cols = self.cols;
        let rows = self.rows;
        if cols == 0 || rows == 0 {
            return;
        }
        let palette = self.palette();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let Some(terminal) = self.terminal.as_ref() else {
            return;
        };
        let info = FrameInfo {
            palette,
            cols,
            rows,
            metrics: self.metrics,
            padding_x: self.padding_x,
            padding_y: self.padding_y,
            font_family: &self.font_family,
            cursor_visible,
            focused,
        };
        if let Err(err) = renderer.render(terminal.term(), &info) {
            eprintln!("sertty: render error: {err:#}");
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attributes = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(LogicalSize::new(
                self.config.window_width as f64,
                self.config.window_height as f64,
            ))
            .with_min_inner_size(LogicalSize::new(240.0, 120.0));
        let window = Arc::new(event_loop.create_window(attributes).expect("create window"));
        window.set_ime_allowed(true);
        window.set_theme(Some(winit::window::Theme::Dark));

        let renderer = Renderer::new(window.clone(), event_loop.owned_display_handle())
            .expect("initialize graphics");
        self.font_family = renderer.resolve_family(&self.config.font_family);
        self.renderer = Some(renderer);
        self.window = Some(window.clone());
        self.relayout();

        let terminal = Terminal::new(
            self.cols,
            self.rows,
            self.config.scrollback,
            self.config.cursor_blink,
            self.proxy.clone(),
        );
        self.terminal = Some(terminal);

        let size = window.inner_size();
        let pixel_w = size.width.min(u16::MAX as u32) as u16;
        let pixel_h = size.height.min(u16::MAX as u32) as u16;
        match Pty::spawn(
            self.rows.min(u16::MAX as usize) as u16,
            self.cols.min(u16::MAX as usize) as u16,
            pixel_w,
            pixel_h,
            &self.config,
            if self.shell.is_empty() {
                None
            } else {
                Some(self.shell.as_slice())
            },
            self.proxy.clone(),
        ) {
            Ok(pty) => self.pty = Some(pty),
            Err(err) => eprintln!("sertty: failed to start shell: {err:#}"),
        }
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size);
                }
                self.relayout();
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.relayout();
                self.request_redraw();
            }
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.reset_blink();
                if self
                    .terminal
                    .as_ref()
                    .is_some_and(|t| t.term().mode().contains(TermMode::FOCUS_IN_OUT))
                {
                    self.write_pty(if focused { FOCUS_IN } else { FOCUS_OUT });
                }
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                // Alt+F4 closes even though every key would otherwise go to the shell.
                if self.modifiers.alt_key()
                    && matches!(&event.logical_key, Key::Named(NamedKey::F4))
                {
                    event_loop.exit();
                    return;
                }
                self.handle_key(&event);
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.scroll_to_bottom();
                self.reset_blink();
                self.write_pty(text.as_bytes());
                self.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_cursor_moved((position.x, position.y));
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(window) = &self.window {
                    window.set_cursor(CursorIcon::Default);
                    self.mouse.text_cursor_set = false;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => self.handle_mouse_press(button),
                ElementState::Released => self.handle_mouse_release(button),
            },
            WindowEvent::MouseWheel { delta, .. } => self.handle_wheel(delta),
            WindowEvent::RedrawRequested => self.render(),
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::PtyOutput(bytes) => {
                if let Some(terminal) = self.terminal.as_mut() {
                    terminal.feed(&bytes);
                }
                self.request_redraw();
            }
            UserEvent::PtyClosed => event_loop.exit(),
            UserEvent::Term(event) => self.handle_term_event(event, event_loop),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() || !self.is_blinking() {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        if now >= self.next_blink {
            self.blink_on = !self.blink_on;
            self.next_blink = now + Duration::from_millis(CURSOR_BLINK_MS);
            self.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_blink));
    }
}

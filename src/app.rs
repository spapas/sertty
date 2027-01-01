use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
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
use crate::keybindings::{Action, Bindings};
use crate::layout::{
    ChromeLayout, DIVIDER_WIDTH, Direction, Divider, PaneId, PaneNode, PaneRect, Rect,
    SEARCH_BAR_HEIGHT, SplitAxis, TAB_BAR_HEIGHT, TAB_FONT_SCALE, layout_tree, neighbor,
    split_rect,
};
use crate::pty::{Pty, UserEvent};
use crate::renderer::{
    ChromeFrame, ChromeTab, FrameInfo, LayoutMetrics, PaneFrame, Renderer, SearchFrame,
};
use crate::search::{SearchMatch, find_line_matches, lowercase_chars};
use crate::terminal::{Terminal, resolve_osc_color};

const DEFAULT_TITLE: &str = "sertty";
const CURSOR_BLINK_MS: u64 = 530;
const MULTI_CLICK_MS: u64 = 400;
const MULTI_CLICK_SLOP_PX: f64 = 6.0;
const WHEEL_LINES_PER_NOTCH: f64 = 3.0;
const FONT_SIZE_MIN: f32 = 6.0;
const FONT_SIZE_MAX: f32 = 48.0;
const DIVIDER_HIT_SLOP: f32 = 5.0;
const KEYBOARD_RESIZE_STEP: f32 = 0.03;

const FOCUS_IN: &[u8] = b"\x1b[I";
const FOCUS_OUT: &[u8] = b"\x1b[O";

struct Pane {
    terminal: Terminal,
    pty: Option<Pty>,
    cols: usize,
    rows: usize,
    title: String,
}

struct Tab {
    root: PaneNode,
    active: PaneId,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverKind {
    Default,
    Text,
    ColResize,
    RowResize,
}

impl Default for HoverKind {
    fn default() -> Self {
        Self::Default
    }
}

enum ActionOutcome {
    Consumed,
    Ignored,
    Exit,
}

struct DividerDrag {
    divider: Divider,
}

#[derive(Default)]
struct SearchState {
    open: bool,
    pane_id: Option<PaneId>,
    query: String,
    matches: Vec<SearchMatch>,
    current: Option<usize>,
}

/// Selection and mouse-reporting state.
#[derive(Default)]
struct MouseState {
    cursor_pos: (f64, f64),
    button_down: Option<MouseButton>,
    selecting: bool,
    selection_pane: Option<PaneId>,
    report_pane: Option<PaneId>,
    divider_drag: Option<DividerDrag>,
    last_click_time: Option<Instant>,
    last_click_pos: (f64, f64),
    click_count: u8,
    last_reported_cell: Option<(PaneId, usize, usize)>,
    hover: HoverKind,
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
    bindings: Bindings,
    shell: Vec<String>,
    theme_idx: usize,
    proxy: EventLoopProxy<UserEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    panes: HashMap<PaneId, Pane>,
    tabs: Vec<Tab>,
    active_tab: usize,
    next_id: PaneId,
    metrics: LayoutMetrics,
    font_family: String,
    font_size: f32,
    padding_x: f32,
    padding_y: f32,
    scale: f32,
    tab_bar_height: f32,
    modifiers: ModifiersState,
    focused: bool,
    blink_on: bool,
    next_blink: Instant,
    mouse: MouseState,
    title: String,
    search: SearchState,
    pending_output: HashMap<PaneId, Vec<u8>>,
}

impl App {
    pub fn new(config: Config, proxy: EventLoopProxy<UserEvent>, shell: Vec<String>) -> Self {
        let theme_idx = theme_index(&config.theme);
        let font_size = config.font_size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
        let font_family = config.font_family.clone();
        let bindings = Bindings::from_config(&config.keys);
        Self {
            config,
            bindings,
            shell,
            theme_idx,
            proxy,
            window: None,
            renderer: None,
            panes: HashMap::new(),
            tabs: Vec::new(),
            active_tab: 0,
            next_id: 1,
            metrics: LayoutMetrics {
                font_size: 14.0,
                cell_w: 8.0,
                cell_h: 17.0,
            },
            font_family,
            font_size,
            padding_x: 0.0,
            padding_y: 0.0,
            scale: 1.0,
            tab_bar_height: 0.0,
            modifiers: ModifiersState::empty(),
            focused: true,
            blink_on: true,
            next_blink: Instant::now(),
            mouse: MouseState::default(),
            title: DEFAULT_TITLE.to_string(),
            search: SearchState::default(),
            pending_output: HashMap::new(),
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

    fn active_pane_id(&self) -> Option<PaneId> {
        self.tabs.get(self.active_tab).map(|tab| tab.active)
    }

    fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.get(&id)
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.get_mut(&id)
    }

    fn is_blinking(&self) -> bool {
        if !self.focused {
            return false;
        }
        self.active_pane_id()
            .and_then(|id| self.pane(id))
            .is_some_and(|pane| pane.terminal.term().cursor_style().blinking)
    }

    fn cursor_visible(&self) -> bool {
        if self.is_blinking() {
            self.blink_on
        } else {
            true
        }
    }

    fn tab_titles(&self) -> Vec<String> {
        self.tabs
            .iter()
            .map(|tab| {
                self.pane(tab.active)
                    .map(|pane| pane.title.trim().to_string())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| DEFAULT_TITLE.to_string())
            })
            .collect()
    }

    fn update_window_title(&mut self) {
        let title = self
            .active_pane_id()
            .and_then(|id| self.pane(id))
            .map(|pane| pane.title.trim().to_string())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| DEFAULT_TITLE.to_string());
        self.title = title;
        if let Some(window) = &self.window {
            window.set_title(&self.title);
        }
    }

    fn write_pty(&mut self, pane_id: PaneId, bytes: &[u8]) {
        if let Some(pty) = self.pane_mut(pane_id).and_then(|pane| pane.pty.as_mut()) {
            pty.write(bytes);
        }
    }

    fn scroll_pane(&mut self, pane_id: PaneId, scroll: Scroll) {
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.terminal.scroll(scroll);
        }
        self.request_redraw();
    }

    fn scroll_active(&mut self, scroll: Scroll) {
        if let Some(id) = self.active_pane_id() {
            self.scroll_pane(id, scroll);
        }
    }

    fn scroll_to_bottom(&mut self, pane_id: PaneId) {
        if let Some(pane) = self.pane_mut(pane_id) {
            if pane.terminal.term().grid().display_offset() > 0 {
                pane.terminal.scroll(Scroll::Bottom);
            }
        }
    }

    fn content_rect(&self) -> Rect {
        let Some(window) = &self.window else {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        };
        let size = window.inner_size();
        let w = size.width as f32;
        let h = size.height as f32;
        let top = self.tab_bar_height + self.search_bar_height();
        Rect::new(0.0, top, w, (h - top).max(0.0))
    }

    fn search_bar_height(&self) -> f32 {
        if !self.search.open {
            return 0.0;
        }
        let Some(window) = &self.window else {
            return 0.0;
        };
        let avail = (window.inner_size().height as f32 - self.tab_bar_height).max(0.0);
        (SEARCH_BAR_HEIGHT * self.scale).min(avail)
    }

    fn open_search(&mut self) {
        let Some(pane_id) = self.active_pane_id() else {
            return;
        };
        self.search = SearchState {
            open: true,
            pane_id: Some(pane_id),
            query: String::new(),
            matches: Vec::new(),
            current: None,
        };
        self.relayout();
        self.request_redraw();
    }

    /// Close the search bar and clear highlights, restoring pane sizes.
    fn cancel_search(&mut self) {
        if !self.search.open {
            return;
        }
        self.search = SearchState::default();
        self.relayout();
        self.request_redraw();
    }

    fn collect_matches(pane: &Pane, query: &str) -> Vec<SearchMatch> {
        let query_chars = lowercase_chars(query);
        if query_chars.is_empty() {
            return Vec::new();
        }
        let term = pane.terminal.term();
        let grid = term.grid();
        let cols = grid.columns();
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        let mut cells: Vec<(char, usize, usize)> = Vec::with_capacity(cols);
        let mut matches = Vec::new();
        for line in top..=bottom {
            cells.clear();
            for col in 0..cols {
                let cell = &grid[Point::new(Line(line), Column(col))];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                    2
                } else {
                    1
                };
                cells.push((cell.c, col, width));
            }
            matches.extend(find_line_matches(line, &cells, &query_chars));
        }
        matches
    }

    fn refresh_search_matches(&mut self, typed: bool) {
        if !self.search.open {
            return;
        }
        if self.search.query.is_empty() {
            self.search.matches.clear();
            self.search.current = None;
            self.request_redraw();
            return;
        }
        let Some(pane_id) = self.search.pane_id else {
            return;
        };
        let query = self.search.query.clone();
        let matches = self
            .pane(pane_id)
            .map(|pane| Self::collect_matches(pane, &query))
            .unwrap_or_default();
        let len = matches.len();
        self.search.matches = matches;
        if typed {
            self.search.current = len.checked_sub(1);
            if len > 0 {
                self.scroll_to_current_match();
            }
        } else if len == 0 {
            self.search.current = None;
        } else {
            self.search.current = Some(self.search.current.unwrap_or(len - 1).min(len - 1));
        }
        self.request_redraw();
    }

    fn scroll_to_current_match(&mut self) {
        let Some(pane_id) = self.search.pane_id else {
            return;
        };
        let Some(index) = self.search.current else {
            return;
        };
        let Some(found) = self.search.matches.get(index).copied() else {
            return;
        };
        let Some(pane) = self.pane_mut(pane_id) else {
            return;
        };
        let rows = pane.rows.max(1) as i32;
        let target_top = found.line - rows / 3;
        let desired =
            ((-target_top).max(0) as usize).min(pane.terminal.term().grid().history_size());
        let current = pane.terminal.term().grid().display_offset();
        let delta = desired as i32 - current as i32;
        if delta != 0 {
            pane.terminal.scroll(Scroll::Delta(delta));
        }
    }

    fn search_step(&mut self, delta: isize) {
        let len = self.search.matches.len();
        if len == 0 {
            return;
        }
        let current = self.search.current.unwrap_or(len - 1);
        let next = (current as isize + delta).rem_euclid(len as isize) as usize;
        self.search.current = Some(next);
        self.scroll_to_current_match();
        self.request_redraw();
    }

    fn search_append(&mut self, text: &str) {
        for ch in text.chars() {
            if !ch.is_control() {
                self.search.query.push(ch);
            }
        }
        self.refresh_search_matches(true);
    }

    fn handle_search_key(&mut self, event: &KeyEvent) -> bool {
        let mods = self.modifiers;
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.cancel_search();
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                self.search_step(if mods.shift_key() { -1 } else { 1 });
                return true;
            }
            Key::Named(NamedKey::Backspace) => {
                self.search.query.pop();
                self.refresh_search_matches(true);
                return true;
            }
            _ => {}
        }
        if mods.control_key() && !mods.alt_key() {
            if let Key::Character(chars) = &event.logical_key {
                if chars.eq_ignore_ascii_case("v") {
                    if let Some(text) = Clipboard::new()
                        .ok()
                        .and_then(|mut clipboard| clipboard.get_text().ok())
                    {
                        self.search_append(&text);
                    }
                }
            }
            return false;
        }
        if mods.alt_key() {
            return false;
        }
        if let Some(text) = event.text.as_ref() {
            if !text.chars().any(char::is_control) {
                self.search_append(text);
                return true;
            }
        }
        matches!(&event.logical_key, Key::Character(_) | Key::Named(_))
    }

    fn divider_width(&self) -> f32 {
        (DIVIDER_WIDTH * self.scale).max(1.0)
    }

    fn pane_layouts(&self, tab_index: usize) -> (Vec<PaneRect>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        let bounds = self.content_rect();
        if let Some(tab) = self.tabs.get(tab_index) {
            if bounds.w > 0.0 && bounds.h > 0.0 {
                layout_tree(
                    &tab.root,
                    bounds,
                    self.divider_width(),
                    &mut panes,
                    &mut dividers,
                );
            }
        }
        (panes, dividers)
    }

    fn active_layout(&self) -> (Vec<PaneRect>, Vec<Divider>) {
        self.pane_layouts(self.active_tab)
    }

    fn active_layout_pane(&self, pane_id: PaneId) -> Option<(PaneId, Rect)> {
        self.active_layout()
            .0
            .into_iter()
            .find(|pane| pane.id == pane_id)
            .map(|pane| (pane.id, pane.rect))
    }

    fn divider_at(&self, pos: (f64, f64)) -> Option<Divider> {
        if pos.1 < self.tab_bar_height as f64 {
            return None;
        }
        let slop = DIVIDER_HIT_SLOP * self.scale;
        self.active_layout()
            .1
            .into_iter()
            .find(|divider| divider.hit(pos.0 as f32, pos.1 as f32, slop))
    }

    fn set_hover(&mut self, kind: HoverKind) {
        if self.mouse.hover == kind {
            return;
        }
        self.mouse.hover = kind;
        if let Some(window) = &self.window {
            window.set_cursor(match kind {
                HoverKind::Default => CursorIcon::Default,
                HoverKind::Text => CursorIcon::Text,
                HoverKind::ColResize => CursorIcon::ColResize,
                HoverKind::RowResize => CursorIcon::RowResize,
            });
        }
    }

    fn resize_active_pane(&mut self, dir: Direction) {
        let Some(tab_index) = self.tabs.get(self.active_tab).map(|_| self.active_tab) else {
            return;
        };
        let active = self.tabs[tab_index].active;
        let changed = self.tabs[tab_index]
            .root
            .resize_pane(active, dir, KEYBOARD_RESIZE_STEP);
        if !changed {
            return;
        }
        self.relayout();
        self.request_redraw();
    }

    fn chrome_layout(&self, titles: &[String]) -> ChromeLayout {
        let (width, height) = match &self.window {
            Some(window) => {
                let size = window.inner_size();
                (size.width as f32, size.height as f32)
            }
            None => (0.0, 0.0),
        };
        let tab_font_size = (self.metrics.font_size * TAB_FONT_SCALE).max(8.0);
        let char_w = self.metrics.cell_w * (tab_font_size / self.metrics.font_size.max(1.0));
        ChromeLayout::compute(width, height, titles, self.active_tab, self.scale, char_w)
    }

    /// Recompute font metrics, padding and tab bar height for the current scale.
    fn recompute_metrics(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let scale = window.scale_factor() as f32;
        self.scale = scale;
        let physical_font = self.font_size * scale;
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        self.metrics = renderer.measure(&self.font_family, physical_font, self.config.line_height);
        self.padding_x = self.config.padding * scale;
        self.padding_y = self.config.padding * scale;
        self.tab_bar_height = (TAB_BAR_HEIGHT * scale).min(window.inner_size().height as f32);
    }

    /// Compute every pane's grid size across all tabs and resize terminals + PTYs.
    fn relayout(&mut self) {
        self.recompute_metrics();
        let bounds = self.content_rect();
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let mut sizes = Vec::new();
        for tab_index in 0..self.tabs.len() {
            let (layouts, _) = self.pane_layouts(tab_index);
            for layout_pane in layouts {
                let content_w = (layout_pane.rect.w - 2.0 * self.padding_x).max(1.0);
                let content_h = (layout_pane.rect.h - 2.0 * self.padding_y).max(1.0);
                let cols = ((content_w / self.metrics.cell_w).floor() as isize).max(1) as usize;
                let rows = ((content_h / self.metrics.cell_h).floor() as isize).max(1) as usize;
                let pixel_w = layout_pane.rect.w.min(u16::MAX as f32) as u16;
                let pixel_h = layout_pane.rect.h.min(u16::MAX as f32) as u16;
                sizes.push((layout_pane.id, cols, rows, pixel_w, pixel_h));
            }
        }

        for (pane_id, cols, rows, pixel_w, pixel_h) in sizes {
            let Some(pane) = self.panes.get_mut(&pane_id) else {
                continue;
            };
            if pane.cols == cols && pane.rows == rows {
                continue;
            }
            pane.cols = cols;
            pane.rows = rows;
            pane.terminal.resize(cols, rows);
            if let Some(pty) = pane.pty.as_ref() {
                pty.resize(rows, cols, pixel_w, pixel_h);
            }
        }

        if self.search.open && !self.search.query.is_empty() {
            self.refresh_search_matches(false);
        }
    }

    fn spawn_pane_in_rect(&mut self, rect: Rect) -> Option<PaneId> {
        let id = self.next_id;
        self.next_id += 1;

        let content_w = (rect.w - 2.0 * self.padding_x).max(1.0);
        let content_h = (rect.h - 2.0 * self.padding_y).max(1.0);
        let cols = ((content_w / self.metrics.cell_w).floor() as isize).max(1) as usize;
        let rows = ((content_h / self.metrics.cell_h).floor() as isize).max(1) as usize;
        let pixel_w = rect.w.min(u16::MAX as f32) as u16;
        let pixel_h = rect.h.min(u16::MAX as f32) as u16;

        let terminal = Terminal::new(
            id,
            cols,
            rows,
            self.config.scrollback,
            self.config.cursor_blink,
            self.proxy.clone(),
        );
        let shell_override = if self.shell.is_empty() {
            None
        } else {
            Some(self.shell.as_slice())
        };
        let pty = match Pty::spawn(
            id,
            rows.min(u16::MAX as usize) as u16,
            cols.min(u16::MAX as usize) as u16,
            pixel_w,
            pixel_h,
            &self.config,
            shell_override,
            self.proxy.clone(),
        ) {
            Ok(pty) => Some(pty),
            Err(err) => {
                eprintln!("sertty: failed to start shell: {err:#}");
                None
            }
        };

        self.panes.insert(
            id,
            Pane {
                terminal,
                pty,
                cols,
                rows,
                title: String::new(),
            },
        );
        Some(id)
    }

    fn new_tab(&mut self) {
        self.cancel_search();
        let rect = self.content_rect();
        let Some(id) = self.spawn_pane_in_rect(rect) else {
            return;
        };
        self.tabs.push(Tab {
            root: PaneNode::leaf(id),
            active: id,
        });
        self.active_tab = self.tabs.len() - 1;
        self.relayout();
        self.reset_blink();
        self.update_window_title();
        self.request_redraw();
    }

    fn split_active(&mut self, axis: SplitAxis) {
        self.cancel_search();
        let Some(tab_index) = self.tabs.get(self.active_tab).map(|_| self.active_tab) else {
            return;
        };
        let active = self.tabs[tab_index].active;
        let Some(rect) = self
            .active_layout()
            .0
            .into_iter()
            .find(|pane| pane.id == active)
            .map(|pane| pane.rect)
        else {
            return;
        };
        let (_, second_rect, _) = split_rect(rect, axis, 0.5, self.divider_width());
        let Some(new_id) = self.spawn_pane_in_rect(second_rect) else {
            return;
        };
        let tab = &mut self.tabs[tab_index];
        if tab.root.split_leaf(active, axis, new_id) {
            tab.active = new_id;
        } else {
            self.panes.remove(&new_id);
            return;
        }
        self.relayout();
        self.reset_blink();
        self.update_window_title();
        self.request_redraw();
    }

    /// Close one pane. Returns true when the last pane/tab was closed (exit app).
    fn close_pane(&mut self, pane_id: PaneId) -> bool {
        self.cancel_search();
        let Some(tab_index) = self.tabs.iter().position(|tab| tab.root.contains(pane_id)) else {
            return false;
        };

        let tab = &mut self.tabs[tab_index];
        let was_active_pane = tab.active == pane_id;
        let root = PaneNode::take_root(&mut tab.root);
        let (new_root, found) = match root.without_leaf(pane_id) {
            Ok(new_root) => (new_root, true),
            Err(old_root) => (Some(old_root), false),
        };
        if !found {
            if let Some(old_root) = new_root {
                tab.root = old_root;
            }
            return false;
        }
        let tab_empty = new_root.is_none();
        if let Some(new_root) = new_root {
            if was_active_pane {
                tab.active = new_root.first_leaf();
            }
            tab.root = new_root;
        }
        self.panes.remove(&pane_id);

        if tab_empty {
            self.tabs.remove(tab_index);
            if self.tabs.is_empty() {
                return true;
            }
            if tab_index < self.active_tab {
                self.active_tab -= 1;
            } else if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
        }

        self.relayout();
        self.reset_blink();
        self.update_window_title();
        self.request_redraw();
        false
    }

    /// Close a whole tab. Returns true when it was the last tab (exit app).
    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.cancel_search();
        let leaves = self.tabs[index].root.leaves();
        for pane_id in leaves {
            self.panes.remove(&pane_id);
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            return true;
        }
        if index < self.active_tab {
            self.active_tab -= 1;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.relayout();
        self.reset_blink();
        self.update_window_title();
        self.request_redraw();
        false
    }

    fn close_active_pane(&mut self) -> bool {
        match self.active_pane_id() {
            Some(id) => self.close_pane(id),
            None => false,
        }
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        self.cancel_search();
        self.active_tab = index;
        self.reset_blink();
        self.update_window_title();
        self.request_redraw();
    }

    fn cycle_tab(&mut self, delta: isize) {
        let count = self.tabs.len() as isize;
        if count < 2 {
            return;
        }
        let next = (self.active_tab as isize + delta).rem_euclid(count) as usize;
        self.switch_tab(next);
    }

    fn focus_direction(&mut self, dir: Direction) {
        let Some(active) = self.tabs.get(self.active_tab).map(|tab| tab.active) else {
            return;
        };
        let panes = self.pane_layouts(self.active_tab).0;
        let Some(next) = neighbor(&panes, active, dir) else {
            return;
        };
        if active == next {
            return;
        }
        self.cancel_search();
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.active = next;
        }
        self.reset_blink();
        self.update_window_title();
        self.request_redraw();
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
        let Some(pane_id) = self.active_pane_id() else {
            return;
        };
        let Some(text) = self
            .pane_mut(pane_id)
            .and_then(|pane| pane.terminal.term().selection_to_string())
        else {
            return;
        };
        #[cfg(windows)]
        let text = text.replace('\n', "\r\n");
        if let Ok(mut clipboard) = Clipboard::new() {
            let _ = clipboard.set_text(text);
        }
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.terminal.term_mut().selection = None;
        }
        self.request_redraw();
    }

    fn paste_clipboard(&mut self) {
        let Some(text) = Clipboard::new()
            .ok()
            .and_then(|mut clipboard| clipboard.get_text().ok())
        else {
            return;
        };
        let Some(pane_id) = self.active_pane_id() else {
            return;
        };
        let bracketed = self.pane(pane_id).is_some_and(|pane| {
            pane.terminal
                .term()
                .mode()
                .contains(TermMode::BRACKETED_PASTE)
        });
        let bytes = input::paste_bytes(&text, bracketed);
        self.scroll_to_bottom(pane_id);
        self.write_pty(pane_id, &bytes);
        self.reset_blink();
        self.request_redraw();
    }

    fn cell_at_in_pane(&self, pane_id: PaneId, rect: Rect, pos: (f64, f64)) -> Option<CellHit> {
        let pane = self.pane(pane_id)?;
        let cw = self.metrics.cell_w;
        let ch = self.metrics.cell_h;
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        let x = pos.0 as f32 - (rect.x + self.padding_x);
        let y = pos.1 as f32 - (rect.y + self.padding_y);
        let raw_col = (x / cw).floor();
        let raw_row = (y / ch).floor();
        let frac = x / cw - raw_col;
        let max_col = pane.cols.max(1) as f32 - 1.0;
        let max_row = pane.rows.max(1) as f32 - 1.0;
        let col = raw_col.clamp(0.0, max_col) as usize;
        let row = raw_row.clamp(0.0, max_row) as usize;
        let side = if frac < 0.5 { Side::Left } else { Side::Right };
        let display_offset = pane.terminal.term().grid().display_offset() as i32;
        let point = Point::new(Line(row as i32 - display_offset), Column(col));
        Some(CellHit {
            col,
            row,
            side,
            point,
        })
    }

    fn hit_pane(&self, pos: (f64, f64)) -> Option<(PaneId, Rect)> {
        self.active_layout()
            .0
            .into_iter()
            .find(|pane| pane.rect.contains(pos.0 as f32, pos.1 as f32))
            .map(|pane| (pane.id, pane.rect))
    }

    fn handle_key(&mut self, event: &KeyEvent) -> bool {
        let mods = self.modifiers;
        if self.search.open && self.handle_search_key(event) {
            return false;
        }
        if let Some(action) = self.bindings.action_for(event, mods) {
            match self.run_action(action) {
                ActionOutcome::Exit => return true,
                ActionOutcome::Consumed => return false,
                ActionOutcome::Ignored => {}
            }
        }

        let Some(pane_id) = self.active_pane_id() else {
            return false;
        };
        let bytes = {
            let Some(pane) = self.pane_mut(pane_id) else {
                return false;
            };
            let mode = *pane.terminal.term().mode();
            let modes = KeyModes {
                app_cursor: mode.contains(TermMode::APP_CURSOR),
                newline: mode.contains(TermMode::LINE_FEED_NEW_LINE),
            };
            let Some(bytes) = input::encode_key(event, mods, modes) else {
                return false;
            };
            if pane.terminal.term().grid().display_offset() > 0 {
                pane.terminal.scroll(Scroll::Bottom);
            }
            pane.terminal.term_mut().selection = None;
            bytes
        };
        self.reset_blink();
        self.write_pty(pane_id, &bytes);
        self.request_redraw();
        false
    }

    fn focus_action(&mut self, dir: Direction) -> ActionOutcome {
        let split = self
            .tabs
            .get(self.active_tab)
            .is_some_and(|tab| tab.root.leaves().len() > 1);
        if !split {
            // Single pane: let the key reach the shell (e.g. Alt+Left word move).
            return ActionOutcome::Ignored;
        }
        self.focus_direction(dir);
        ActionOutcome::Consumed
    }

    fn run_action(&mut self, action: Action) -> ActionOutcome {
        match action {
            Action::NewTab => {
                self.new_tab();
                ActionOutcome::Consumed
            }
            Action::ClosePane => {
                if self.close_active_pane() {
                    ActionOutcome::Exit
                } else {
                    ActionOutcome::Consumed
                }
            }
            Action::SplitRight => {
                self.split_active(SplitAxis::LeftRight);
                ActionOutcome::Consumed
            }
            Action::SplitDown => {
                self.split_active(SplitAxis::TopBottom);
                ActionOutcome::Consumed
            }
            Action::NextTab => {
                self.cycle_tab(1);
                ActionOutcome::Consumed
            }
            Action::PrevTab => {
                self.cycle_tab(-1);
                ActionOutcome::Consumed
            }
            Action::FocusLeft => self.focus_action(Direction::Left),
            Action::FocusRight => self.focus_action(Direction::Right),
            Action::FocusUp => self.focus_action(Direction::Up),
            Action::FocusDown => self.focus_action(Direction::Down),
            Action::ResizeLeft => {
                self.resize_active_pane(Direction::Left);
                ActionOutcome::Consumed
            }
            Action::ResizeRight => {
                self.resize_active_pane(Direction::Right);
                ActionOutcome::Consumed
            }
            Action::ResizeUp => {
                self.resize_active_pane(Direction::Up);
                ActionOutcome::Consumed
            }
            Action::ResizeDown => {
                self.resize_active_pane(Direction::Down);
                ActionOutcome::Consumed
            }
            Action::Copy => {
                self.copy_selection();
                ActionOutcome::Consumed
            }
            Action::Paste => {
                self.paste_clipboard();
                ActionOutcome::Consumed
            }
            Action::Find => {
                self.open_search();
                ActionOutcome::Consumed
            }
            Action::NextTheme => {
                self.cycle_theme();
                ActionOutcome::Consumed
            }
            Action::ZoomIn => {
                self.zoom(1.0);
                ActionOutcome::Consumed
            }
            Action::ZoomOut => {
                self.zoom(-1.0);
                ActionOutcome::Consumed
            }
            Action::ZoomReset => {
                self.zoom(0.0);
                ActionOutcome::Consumed
            }
            Action::ScrollPageUp => {
                self.scroll_active(Scroll::PageUp);
                ActionOutcome::Consumed
            }
            Action::ScrollPageDown => {
                self.scroll_active(Scroll::PageDown);
                ActionOutcome::Consumed
            }
            Action::Fullscreen => {
                self.toggle_fullscreen();
                ActionOutcome::Consumed
            }
            Action::CloseWindow => ActionOutcome::Exit,
        }
    }

    fn handle_mouse_press(&mut self, button: MouseButton) -> bool {
        let pos = self.mouse.cursor_pos;

        // Tab strip first.
        if pos.1 < self.tab_bar_height as f64 {
            let titles = self.tab_titles();
            let layout = self.chrome_layout(&titles);
            let (x, y) = (pos.0 as f32, pos.1 as f32);
            if let Some(index) = layout.close_at(x, y) {
                return self.close_tab(index);
            }
            if layout.plus_hit(x, y) {
                self.new_tab();
                return false;
            }
            if let Some(index) = layout.tab_at(x, y) {
                self.switch_tab(index);
            }
            return false;
        }

        if button == MouseButton::Left {
            if let Some(divider) = self.divider_at(pos) {
                self.mouse.divider_drag = Some(DividerDrag { divider });
                self.mouse.button_down = Some(button);
                self.mouse.selecting = false;
                self.mouse.selection_pane = None;
                self.mouse.report_pane = None;
                self.mouse.last_reported_cell = None;
                self.reset_blink();
                return false;
            }
        }

        let Some((pane_id, rect)) = self.hit_pane(pos) else {
            return false;
        };
        if self.active_pane_id() != Some(pane_id) {
            self.cancel_search();
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.active = pane_id;
            }
            self.reset_blink();
            self.update_window_title();
            self.request_redraw();
        }
        let Some(hit) = self.cell_at_in_pane(pane_id, rect, pos) else {
            return false;
        };

        let mods = self.modifiers;
        let mode = self
            .pane(pane_id)
            .map(|pane| *pane.terminal.term().mode())
            .unwrap_or(TermMode::empty());
        let reporting = mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        );
        if reporting && !mods.shift_key() {
            let base = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return false,
            };
            let report = input::mouse_report(
                base + mouse_modifier_bits(mods),
                hit.col,
                hit.row,
                true,
                mode.contains(TermMode::SGR_MOUSE),
            );
            self.write_pty(pane_id, &report);
            self.mouse.button_down = Some(button);
            self.mouse.selecting = false;
            self.mouse.selection_pane = None;
            self.mouse.report_pane = Some(pane_id);
            self.mouse.last_reported_cell = Some((pane_id, hit.col, hit.row));
            self.reset_blink();
            return false;
        }

        match button {
            MouseButton::Right => {
                let has_selection = self
                    .pane(pane_id)
                    .is_some_and(|pane| pane.terminal.term().selection_to_string().is_some());
                if has_selection {
                    self.copy_selection();
                } else {
                    self.paste_clipboard();
                }
                return false;
            }
            MouseButton::Left => {}
            _ => return false,
        }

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
        if let Some(pane) = self.pane_mut(pane_id) {
            pane.terminal.term_mut().selection = Some(Selection::new(kind, hit.point, hit.side));
        }
        self.mouse.button_down = Some(button);
        self.mouse.selecting = true;
        self.mouse.selection_pane = Some(pane_id);
        self.mouse.report_pane = None;
        self.reset_blink();
        self.request_redraw();
        false
    }

    fn handle_mouse_release(&mut self, button: MouseButton) {
        if self.mouse.button_down != Some(button) {
            return;
        }
        if self.mouse.divider_drag.take().is_some() {
            self.mouse.button_down = None;
            self.mouse.last_reported_cell = None;
            return;
        }
        self.mouse.button_down = None;
        self.mouse.last_reported_cell = None;

        if self.mouse.selecting {
            self.mouse.selecting = false;
            if let Some(pane_id) = self.mouse.selection_pane.take() {
                if let Some(pane) = self.pane_mut(pane_id) {
                    if pane.terminal.term().selection_to_string().is_none() {
                        pane.terminal.term_mut().selection = None;
                    }
                }
            }
            self.request_redraw();
            return;
        }

        let Some(pane_id) = self.mouse.report_pane.take() else {
            return;
        };
        let Some((_, rect)) = self.active_layout_pane(pane_id) else {
            return;
        };
        let Some(hit) = self.cell_at_in_pane(pane_id, rect, self.mouse.cursor_pos) else {
            return;
        };
        let mode = self
            .pane(pane_id)
            .map(|pane| *pane.terminal.term().mode())
            .unwrap_or(TermMode::empty());
        if !mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        ) {
            return;
        }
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
        self.write_pty(pane_id, &report);
    }

    fn handle_cursor_moved(&mut self, pos: (f64, f64)) {
        self.mouse.cursor_pos = pos;

        if self.mouse.divider_drag.is_some() && self.mouse.button_down == Some(MouseButton::Left) {
            let Some(drag) = self.mouse.divider_drag.as_ref() else {
                return;
            };
            let ratio = drag
                .divider
                .ratio_at(pos.0 as f32, pos.1 as f32, self.divider_width());
            let path = drag.divider.path.clone();
            let changed = self
                .tabs
                .get_mut(self.active_tab)
                .is_some_and(|tab| tab.root.set_ratio(&path, ratio));
            if changed {
                self.relayout();
                self.request_redraw();
            }
            return;
        }

        let hover = if pos.1 < self.tab_bar_height as f64 {
            HoverKind::Default
        } else if let Some(divider) = self.divider_at(pos) {
            match divider.axis {
                SplitAxis::LeftRight => HoverKind::ColResize,
                SplitAxis::TopBottom => HoverKind::RowResize,
            }
        } else {
            HoverKind::Text
        };
        self.set_hover(hover);

        if self.mouse.selecting && self.mouse.button_down == Some(MouseButton::Left) {
            if let Some(pane_id) = self.mouse.selection_pane {
                if let Some((_, rect)) = self.active_layout_pane(pane_id) {
                    if let Some(hit) = self.cell_at_in_pane(pane_id, rect, pos) {
                        if let Some(pane) = self.pane_mut(pane_id) {
                            if let Some(selection) = pane.terminal.term_mut().selection.as_mut() {
                                selection.update(hit.point, hit.side);
                            }
                        }
                        self.request_redraw();
                    }
                }
            }
            return;
        }

        let Some((pane_id, rect)) = self.hit_pane(pos) else {
            return;
        };
        let Some(hit) = self.cell_at_in_pane(pane_id, rect, pos) else {
            return;
        };
        let Some(pane) = self.pane(pane_id) else {
            return;
        };
        let mode = *pane.terminal.term().mode();
        let reporting = mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        );
        let drag_reporting = (self.mouse.button_down.is_some()
            && mode.contains(TermMode::MOUSE_DRAG))
            || mode.contains(TermMode::MOUSE_MOTION);
        if !reporting || !drag_reporting {
            return;
        }
        if self.mouse.last_reported_cell == Some((pane_id, hit.col, hit.row)) {
            return;
        }
        self.mouse.last_reported_cell = Some((pane_id, hit.col, hit.row));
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
        self.write_pty(pane_id, &report);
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

        let Some((pane_id, rect)) = self.hit_pane(self.mouse.cursor_pos).or_else(|| {
            let id = self.active_pane_id()?;
            let rect = self.active_layout_pane(id)?.1;
            Some((id, rect))
        }) else {
            return;
        };
        let mode = self
            .pane(pane_id)
            .map(|pane| *pane.terminal.term().mode())
            .unwrap_or(TermMode::empty());
        let reporting = mode.intersects(
            TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION,
        );

        if reporting && !mods.shift_key() {
            let Some(hit) = self.cell_at_in_pane(pane_id, rect, self.mouse.cursor_pos) else {
                return;
            };
            let code = (if up { 64 } else { 65 }) + mouse_modifier_bits(mods);
            let sgr = mode.contains(TermMode::SGR_MOUSE);
            for _ in 0..steps {
                let report = input::mouse_report(code, hit.col, hit.row, true, sgr);
                self.write_pty(pane_id, &report);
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
                self.write_pty(pane_id, seq);
            }
            return;
        }

        self.scroll_pane(pane_id, Scroll::Delta(if up { steps } else { -steps }));
    }

    fn handle_term_event(&mut self, pane_id: PaneId, event: Event, event_loop: &ActiveEventLoop) {
        match event {
            Event::Title(title) => {
                if let Some(pane) = self.pane_mut(pane_id) {
                    pane.title = title;
                }
                if self.active_pane_id() == Some(pane_id) {
                    self.update_window_title();
                }
                self.request_redraw();
            }
            Event::ResetTitle => {
                if let Some(pane) = self.pane_mut(pane_id) {
                    pane.title.clear();
                }
                if self.active_pane_id() == Some(pane_id) {
                    self.update_window_title();
                }
                self.request_redraw();
            }
            Event::PtyWrite(text) => self.write_pty(pane_id, text.as_bytes()),
            Event::ClipboardStore(_, text) => {
                if let Ok(mut clipboard) = Clipboard::new() {
                    let _ = clipboard.set_text(text);
                }
            }
            Event::ClipboardLoad(_, formatter) => {
                let text = Clipboard::new()
                    .ok()
                    .and_then(|mut clipboard| clipboard.get_text().ok())
                    .unwrap_or_default();
                let bytes = formatter(&text);
                self.write_pty(pane_id, bytes.as_bytes());
            }
            Event::ColorRequest(index, formatter) => {
                let bytes = {
                    let Some(pane) = self.pane(pane_id) else {
                        return;
                    };
                    let dynamic: Colors = *pane.terminal.term().colors();
                    formatter(resolve_osc_color(index, &dynamic, self.palette()))
                };
                self.write_pty(pane_id, bytes.as_bytes());
            }
            Event::TextAreaSizeRequest(formatter) => {
                let bytes = {
                    let Some(pane) = self.pane(pane_id) else {
                        return;
                    };
                    let size = WindowSize {
                        num_lines: pane.rows.min(u16::MAX as usize) as u16,
                        num_cols: pane.cols.min(u16::MAX as usize) as u16,
                        cell_width: self.metrics.cell_w.round().max(1.0) as u16,
                        cell_height: self.metrics.cell_h.round().max(1.0) as u16,
                    };
                    formatter(size)
                };
                self.write_pty(pane_id, bytes.as_bytes());
            }
            Event::CursorBlinkingChange => {
                if self.active_pane_id() == Some(pane_id) {
                    self.reset_blink();
                }
                self.request_redraw();
            }
            Event::Wakeup | Event::MouseCursorDirty | Event::Bell => self.request_redraw(),
            Event::Exit | Event::ChildExit(_) => {
                if self.close_pane(pane_id) {
                    event_loop.exit();
                }
            }
        }
    }

    fn render(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let titles = self.tab_titles();
        let layout = self.chrome_layout(&titles);
        let (pane_rects, dividers) = self.active_layout();
        let active_id = self.active_pane_id();
        let focused_window = self.focused;
        let cursor_on = self.cursor_visible();
        let palette = self.palette();
        let tab_font_size = (self.metrics.font_size * TAB_FONT_SCALE).max(8.0);
        let char_w = self.metrics.cell_w * (tab_font_size / self.metrics.font_size.max(1.0));
        let chrome_tabs: Vec<ChromeTab<'_>> = titles
            .iter()
            .enumerate()
            .map(|(index, title)| ChromeTab {
                title: title.as_str(),
                active: index == self.active_tab,
            })
            .collect();

        let search_info = if self.search.open {
            let status = if self.search.query.is_empty() {
                String::new()
            } else if self.search.matches.is_empty() {
                "no matches".to_string()
            } else {
                format!(
                    "{}/{}",
                    self.search.current.map(|i| i + 1).unwrap_or(0),
                    self.search.matches.len()
                )
            };
            let label = format!("Find: {}_", self.search.query);
            let rect = Rect::new(
                0.0,
                self.tab_bar_height,
                size.width as f32,
                self.search_bar_height(),
            );
            Some((rect, label, status))
        } else {
            None
        };
        let search_frame = search_info
            .as_ref()
            .map(|(rect, label, status)| SearchFrame {
                rect: *rect,
                label: label.as_str(),
                status: status.as_str(),
            });

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let chrome = ChromeFrame {
            layout: &layout,
            tabs: &chrome_tabs,
            dividers: &dividers,
            search: search_frame,
            palette,
            font_family: &self.font_family,
            font_size: tab_font_size,
            char_w,
        };

        let empty_matches: &[SearchMatch] = &[];
        let mut pane_frames: Vec<PaneFrame<'_>> = Vec::with_capacity(pane_rects.len());
        for layout_pane in &pane_rects {
            let Some(pane) = self.panes.get(&layout_pane.id) else {
                continue;
            };
            let is_active = Some(layout_pane.id) == active_id;
            let (search_matches, search_current) =
                if self.search.open && self.search.pane_id == Some(layout_pane.id) {
                    (self.search.matches.as_slice(), self.search.current)
                } else {
                    (empty_matches, None)
                };
            let info = FrameInfo {
                palette,
                cols: pane.cols,
                rows: pane.rows,
                metrics: self.metrics,
                padding_x: self.padding_x,
                padding_y: self.padding_y,
                origin_x: layout_pane.rect.x,
                origin_y: layout_pane.rect.y,
                font_family: &self.font_family,
                cursor_visible: is_active && cursor_on,
                focused: is_active && focused_window,
                search_matches,
                search_current,
            };
            pane_frames.push(PaneFrame {
                pane_id: layout_pane.id,
                term: pane.terminal.term(),
                info,
            });
        }

        if let Err(err) = renderer.render(&chrome, &pane_frames) {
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
        self.recompute_metrics();
        self.new_tab();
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
                if let Some(pane_id) = self.active_pane_id() {
                    let wants_focus = self.pane(pane_id).is_some_and(|pane| {
                        pane.terminal.term().mode().contains(TermMode::FOCUS_IN_OUT)
                    });
                    if wants_focus {
                        self.write_pty(pane_id, if focused { FOCUS_IN } else { FOCUS_OUT });
                    }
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
                if self.handle_key(&event) {
                    event_loop.exit();
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if self.search.open {
                    self.search_append(&text);
                } else if let Some(pane_id) = self.active_pane_id() {
                    self.scroll_to_bottom(pane_id);
                    self.reset_blink();
                    self.write_pty(pane_id, text.as_bytes());
                    self.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_cursor_moved((position.x, position.y));
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(window) = &self.window {
                    window.set_cursor(CursorIcon::Default);
                    self.mouse.hover = HoverKind::Default;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => {
                    if self.handle_mouse_press(button) {
                        event_loop.exit();
                    }
                }
                ElementState::Released => self.handle_mouse_release(button),
            },
            WindowEvent::MouseWheel { delta, .. } => self.handle_wheel(delta),
            WindowEvent::RedrawRequested => self.render(),
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::PtyOutput(pane_id, bytes) => {
                // Batch chunks and feed/draw once per event-loop wakeup in about_to_wait.
                self.pending_output
                    .entry(pane_id)
                    .or_default()
                    .extend_from_slice(&bytes);
            }
            UserEvent::PtyClosed(pane_id) => {
                if self.panes.contains_key(&pane_id) && self.close_pane(pane_id) {
                    event_loop.exit();
                }
            }
            UserEvent::Term(pane_id, event) => self.handle_term_event(pane_id, event, event_loop),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if !self.pending_output.is_empty() {
            let pending = std::mem::take(&mut self.pending_output);
            let mut search_touched = false;
            for (pane_id, bytes) in pending {
                if self.search.open
                    && self.search.pane_id == Some(pane_id)
                    && !self.search.query.is_empty()
                {
                    search_touched = true;
                }
                if let Some(pane) = self.pane_mut(pane_id) {
                    pane.terminal.feed(&bytes);
                }
            }
            if search_touched {
                self.refresh_search_matches(false);
            } else {
                self.request_redraw();
            }
        }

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

use std::collections::HashMap;
use std::path::PathBuf;

use alacritty_terminal::vte::ansi::Rgb;
use serde::Deserialize;

const CONFIG_DIR: &str = "sertty";
const CONFIG_FILE: &str = "config.toml";

const DEFAULT_THEME: &str = "github-dark";
const DEFAULT_FONT: &str = "Cascadia Mono";
const DEFAULT_FONT_SIZE: f32 = 14.0;
const DEFAULT_LINE_HEIGHT: f32 = 1.2;
const DEFAULT_PADDING: f32 = 10.0;
const DEFAULT_SCROLLBACK: usize = 2_000;
const DEFAULT_WINDOW_W: u32 = 1000;
const DEFAULT_WINDOW_H: u32 = 640;

const CONFIG_TEMPLATE: &str = r#"# sertty configuration
# Built-in themes: github-dark, github-light, catppuccin-mocha, tokyo-night,
# dracula, gruvbox-dark, nord, solarized-dark, one-dark
theme = "github-dark"
font_family = "Cascadia Mono"
font_size = 14.0
line_height = 1.2
padding = 10.0
cursor_blink = true
scrollback = 2000
window_width = 1000
window_height = 640
# shell = "cmd.exe"          # default on Windows; Unix uses $SHELL (zsh/bash/sh)
# shell_args = []
# working_dir = "C:\\Users\\you"

[keys]
# Combo syntax: Modifiers+Key. Multiple bindings separated by commas.
# Modifiers: Ctrl, Alt, Shift (Win/Super not supported).
# Keys: letters/digits/symbols (Plus, Minus, Equals, Comma, Period, Slash,
# Backslash, Semicolon, Quote, Backtick, BracketLeft, BracketRight),
# F1-F12, Enter, Tab, Esc, Space, Backspace, Delete, Insert, Home, End,
# PageUp, PageDown, Left, Right, Up, Down. Empty string disables an action.
new_tab = "Ctrl+Shift+T"
close_pane = "Ctrl+Shift+W"
split_right = "Ctrl+Shift+D"
split_down = "Ctrl+Shift+E"
next_tab = "Ctrl+Tab"
prev_tab = "Ctrl+Shift+Tab"
focus_left = "Alt+Left"
focus_right = "Alt+Right"
focus_up = "Alt+Up"
focus_down = "Alt+Down"
resize_left = "Alt+Shift+Left"
resize_right = "Alt+Shift+Right"
resize_up = "Alt+Shift+Up"
resize_down = "Alt+Shift+Down"
copy = "Ctrl+Shift+C, Ctrl+Insert"
paste = "Ctrl+Shift+V, Shift+Insert"
find = "Ctrl+Shift+F"
next_theme = "Ctrl+Shift+Y"
zoom_in = "Ctrl+Shift+="
zoom_out = "Ctrl+Shift+-"
zoom_reset = "Ctrl+Shift+0"
scroll_page_up = "Shift+PageUp"
scroll_page_down = "Shift+PageDown"
fullscreen = "F11"
close_window = "Alt+F4"
"#;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: String,
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub padding: f32,
    pub cursor_blink: bool,
    pub scrollback: usize,
    pub window_width: u32,
    pub window_height: u32,
    pub shell: Option<String>,
    pub shell_args: Vec<String>,
    pub working_dir: Option<String>,
    pub keys: HashMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME.to_string(),
            font_family: DEFAULT_FONT.to_string(),
            font_size: DEFAULT_FONT_SIZE,
            line_height: DEFAULT_LINE_HEIGHT,
            padding: DEFAULT_PADDING,
            cursor_blink: true,
            scrollback: DEFAULT_SCROLLBACK,
            window_width: DEFAULT_WINDOW_W,
            window_height: DEFAULT_WINDOW_H,
            shell: None,
            shell_args: Vec::new(),
            working_dir: None,
            keys: HashMap::new(),
        }
    }
}

impl Config {
    /// Load the platform config file (`%APPDATA%\sertty\config.toml` on Windows,
    /// `$XDG_CONFIG_HOME/sertty/config.toml` or `~/.config/sertty/config.toml` elsewhere),
    /// writing a template when missing.
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };

        if !path.exists() {
            write_template(&path);
            return Self::default();
        }

        // Parse errors fall back to defaults so the terminal still opens.
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| toml::from_str::<Config>(&s).map_err(|e| e.to_string()))
        {
            Ok(config) => config,
            Err(err) => {
                eprintln!("sertty: bad config at {}: {err}", path.display());
                Self::default()
            }
        }
    }
}

#[cfg(windows)]
fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join(CONFIG_DIR).join(CONFIG_FILE))
}

#[cfg(not(windows))]
fn config_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(xdg).join(CONFIG_DIR).join(CONFIG_FILE));
    }
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join(".config")
            .join(CONFIG_DIR)
            .join(CONFIG_FILE),
    )
}

fn write_template(path: &PathBuf) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = std::fs::write(path, CONFIG_TEMPLATE);
}

/// A color scheme: base colors plus the 16 ANSI entries.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub ansi: [Rgb; 16],
}

impl Palette {
    const fn new(bg: u32, fg: u32, cursor: u32, ansi: [u32; 16]) -> Self {
        let background = hex(bg);
        let foreground = hex(fg);
        let mut colors = [Rgb { r: 0, g: 0, b: 0 }; 16];
        let mut i = 0;
        while i < 16 {
            colors[i] = hex(ansi[i]);
            i += 1;
        }
        Self {
            background,
            foreground,
            cursor: hex(cursor),
            selection: mix_percent(background, foreground, 28),
            ansi: colors,
        }
    }
}

const fn mix_percent(a: Rgb, b: Rgb, percent: u32) -> Rgb {
    Rgb {
        r: lerp_u8(a.r, b.r, percent),
        g: lerp_u8(a.g, b.g, percent),
        b: lerp_u8(a.b, b.b, percent),
    }
}

const fn lerp_u8(a: u8, b: u8, percent: u32) -> u8 {
    ((a as u32 * (100 - percent) + b as u32 * percent + 50) / 100) as u8
}

const fn hex(v: u32) -> Rgb {
    Rgb {
        r: ((v >> 16) & 0xff) as u8,
        g: ((v >> 8) & 0xff) as u8,
        b: (v & 0xff) as u8,
    }
}

/// Linear blend of two colors, `t = 0` returns `a`, `t = 1` returns `b`.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let lerp = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
    }
}

/// Built-in themes. Order defines the Ctrl+Shift+T cycle.
pub const THEMES: &[(&str, Palette)] = &[
    (
        "github-dark",
        Palette::new(
            0x0d1117,
            0xc9d1d9,
            0x58a6ff,
            [
                0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xb1bac4,
                0x6e7681, 0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xf0f6fc,
            ],
        ),
    ),
    (
        "github-light",
        Palette::new(
            0xffffff,
            0x1f2328,
            0x0969da,
            [
                0x24292f, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781,
                0x57606a, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f,
            ],
        ),
    ),
    (
        "catppuccin-mocha",
        Palette::new(
            0x1e1e2e,
            0xcdd6f4,
            0xf5e0dc,
            [
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
            ],
        ),
    ),
    (
        "tokyo-night",
        Palette::new(
            0x1a1b26,
            0xc0caf5,
            0xc0caf5,
            [
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            ],
        ),
    ),
    (
        "dracula",
        Palette::new(
            0x282a36,
            0xf8f8f2,
            0xf8f8f2,
            [
                0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
                0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
            ],
        ),
    ),
    (
        "gruvbox-dark",
        Palette::new(
            0x282828,
            0xebdbb2,
            0xebdbb2,
            [
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        ),
    ),
    (
        "nord",
        Palette::new(
            0x2e3440,
            0xd8dee9,
            0xd8dee9,
            [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
            ],
        ),
    ),
    (
        "solarized-dark",
        Palette::new(
            0x002b36,
            0x839496,
            0x93a1a1,
            [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ],
        ),
    ),
    (
        "one-dark",
        Palette::new(
            0x282c34,
            0xabb2bf,
            0x528bff,
            [
                0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
            ],
        ),
    ),
];

pub fn theme_index(name: &str) -> usize {
    THEMES
        .iter()
        .position(|(n, _)| n.eq_ignore_ascii_case(name))
        .unwrap_or(0)
}

pub fn palette(index: usize) -> &'static Palette {
    &THEMES[index % THEMES.len()].1
}

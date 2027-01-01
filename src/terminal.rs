use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config as TermConfig, Term};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb};
use winit::event_loop::EventLoopProxy;

use crate::config::{Palette, mix};
use crate::layout::PaneId;
use crate::pty::UserEvent;

/// Forwards terminal core events (title changes, clipboard, color queries) to the UI loop.
#[derive(Clone)]
pub struct EventProxy {
    proxy: EventLoopProxy<UserEvent>,
    pane_id: PaneId,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let _ = self.proxy.send_event(UserEvent::Term(self.pane_id, event));
    }
}

/// Screen dimensions handed to the terminal core.
struct Dims {
    cols: usize,
    rows: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Terminal emulation state: alacritty core plus the VT parser.
pub struct Terminal {
    term: Term<EventProxy>,
    processor: Processor,
}

impl Terminal {
    pub fn new(
        pane_id: PaneId,
        cols: usize,
        rows: usize,
        scrollback: usize,
        cursor_blink: bool,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Self {
        let config = TermConfig {
            scrolling_history: scrollback,
            default_cursor_style: CursorStyle {
                shape: CursorShape::Block,
                blinking: cursor_blink,
            },
            ..TermConfig::default()
        };
        let dims = Dims { cols, rows };
        let term = Term::new(config, &dims, EventProxy { proxy, pane_id });
        Self {
            term,
            processor: Processor::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        self.term.resize(Dims { cols, rows });
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        self.term.scroll_display(scroll);
    }

    pub fn term(&self) -> &Term<EventProxy> {
        &self.term
    }

    pub fn term_mut(&mut self) -> &mut Term<EventProxy> {
        &mut self.term
    }
}

/// Resolve a cell color against the active palette and any OSC overrides (OSC 4/10/11/12).
pub fn resolve_color(color: Color, dynamic: &Colors, palette: &Palette) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => indexed_color(index, dynamic, palette),
        Color::Named(named) => resolve_named(named, dynamic, palette),
    }
}

fn indexed_color(index: u8, dynamic: &Colors, palette: &Palette) -> Rgb {
    if let Some(overridden) = dynamic[index as usize] {
        return overridden;
    }

    match index {
        0..=15 => palette.ansi[index as usize],
        16..=231 => {
            const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
            let value = index - 16;
            Rgb {
                r: LEVELS[(value / 36) as usize],
                g: LEVELS[((value % 36) / 6) as usize],
                b: LEVELS[(value % 6) as usize],
            }
        }
        232..=255 => {
            let gray = 8 + 10 * (index - 232);
            Rgb {
                r: gray,
                g: gray,
                b: gray,
            }
        }
    }
}

pub fn resolve_named(named: NamedColor, dynamic: &Colors, palette: &Palette) -> Rgb {
    if let Some(overridden) = dynamic[named] {
        return overridden;
    }

    match named {
        NamedColor::Black
        | NamedColor::Red
        | NamedColor::Green
        | NamedColor::Yellow
        | NamedColor::Blue
        | NamedColor::Magenta
        | NamedColor::Cyan
        | NamedColor::White
        | NamedColor::BrightBlack
        | NamedColor::BrightRed
        | NamedColor::BrightGreen
        | NamedColor::BrightYellow
        | NamedColor::BrightBlue
        | NamedColor::BrightMagenta
        | NamedColor::BrightCyan
        | NamedColor::BrightWhite => palette.ansi[named as usize],
        NamedColor::Foreground | NamedColor::BrightForeground => palette.foreground,
        NamedColor::Background => palette.background,
        NamedColor::Cursor => palette.cursor,
        NamedColor::DimBlack
        | NamedColor::DimRed
        | NamedColor::DimGreen
        | NamedColor::DimYellow
        | NamedColor::DimBlue
        | NamedColor::DimMagenta
        | NamedColor::DimCyan
        | NamedColor::DimWhite => {
            let ansi_index = named as usize - NamedColor::DimBlack as usize;
            mix(palette.background, palette.ansi[ansi_index], 0.66)
        }
        NamedColor::DimForeground => mix(palette.background, palette.foreground, 0.66),
    }
}

/// Resolve an OSC color query index (0..=268), matching alacritty's color table.
pub fn resolve_osc_color(index: usize, dynamic: &Colors, palette: &Palette) -> Rgb {
    if index < 256 {
        return indexed_color(index as u8, dynamic, palette);
    }
    if let Some(overridden) = dynamic[index] {
        return overridden;
    }

    let named = match index {
        256 => NamedColor::Foreground,
        257 => NamedColor::Background,
        258 => NamedColor::Cursor,
        259..=266 => [
            NamedColor::DimBlack,
            NamedColor::DimRed,
            NamedColor::DimGreen,
            NamedColor::DimYellow,
            NamedColor::DimBlue,
            NamedColor::DimMagenta,
            NamedColor::DimCyan,
            NamedColor::DimWhite,
        ][index - 259],
        267 => NamedColor::BrightForeground,
        _ => NamedColor::DimForeground,
    };
    resolve_named(named, &Colors::default(), palette)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::theme_index;

    #[test]
    fn indexed_cube_and_grayscale() {
        let palette = crate::config::palette(theme_index("github-dark"));
        let dynamic = Colors::default();
        assert_eq!(
            resolve_color(Color::Indexed(16), &dynamic, palette),
            Rgb { r: 0, g: 0, b: 0 }
        );
        assert_eq!(
            resolve_color(Color::Indexed(196), &dynamic, palette),
            Rgb { r: 255, g: 0, b: 0 }
        );
        assert_eq!(
            resolve_color(Color::Indexed(232), &dynamic, palette),
            Rgb { r: 8, g: 8, b: 8 }
        );
        assert_eq!(
            resolve_color(Color::Indexed(255), &dynamic, palette),
            Rgb {
                r: 238,
                g: 238,
                b: 238
            }
        );
    }

    #[test]
    fn osc_override_wins() {
        let palette = crate::config::palette(0);
        let mut dynamic = Colors::default();
        dynamic[NamedColor::Background] = Some(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(
            resolve_osc_color(257, &dynamic, palette),
            Rgb { r: 1, g: 2, b: 3 }
        );
    }
}

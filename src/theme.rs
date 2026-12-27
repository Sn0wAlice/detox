//! One look for every full-screen view: colours, bars, key hints, filtering.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding};

/// 256-colour indices: Terminal.app has no truecolor.
pub const PALETTE: [u8; 9] = [75, 141, 114, 211, 215, 222, 80, 180, 203];
pub const BLUE: u8 = PALETTE[0];
pub const GREEN: u8 = PALETTE[2];
pub const ORANGE: u8 = PALETTE[4];
pub const RED: u8 = PALETTE[8];
pub const GREY: u8 = 244;
pub const FAINT: u8 = 238;
pub const BRIGHT: u8 = 252;
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Styles, with or without colour.
#[derive(Clone, Copy)]
pub struct Theme(pub bool);

impl Theme {
    pub fn fg(self, color: u8) -> Style {
        if self.0 {
            Style::new().fg(Color::Indexed(color))
        } else if color == GREY || color == FAINT {
            Style::new().add_modifier(Modifier::DIM)
        } else {
            Style::new()
        }
    }

    /// The row under the cursor.
    pub fn picked(self, on: bool) -> Style {
        match (on, self.0) {
            (false, _) => Style::new(),
            (true, true) => Style::new().bg(Color::Indexed(236)),
            (true, false) => Style::new().add_modifier(Modifier::REVERSED),
        }
    }

    /// A bar in eighths of a cell, so small differences still show.
    pub fn bar(self, fraction: Option<f64>, width: usize, color: u8) -> Vec<Span<'static>> {
        const EIGHTHS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
        let eighths = fraction.map_or(0, |f| (f * width as f64 * 8.0).round() as usize);
        let full = (eighths / 8).min(width);
        let part = if full < width {
            EIGHTHS[eighths % 8]
        } else {
            ""
        };
        let used = full + usize::from(!part.is_empty());
        vec![
            Span::styled(format!("{}{part}", "█".repeat(full)), self.fg(color)),
            Span::styled("·".repeat(width - used), self.fg(FAINT)),
        ]
    }

    /// A rounded card around a part of the screen.
    pub fn card(self, title: Line<'static>) -> Block<'static> {
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(self.fg(FAINT + 2))
            .padding(Padding::horizontal(1))
            .title(title)
    }

    /// A share as squares, filled column by column.
    pub fn squares(self, share: f64, width: usize, rows: usize, color: u8) -> Vec<Line<'static>> {
        let cols = width / 2;
        let filled = (share.clamp(0.0, 1.0) * (cols * rows) as f64).round() as usize;
        (0..rows)
            .map(|row| {
                let on = (filled + rows - 1 - row) / rows;
                Line::from(vec![
                    Span::styled("■ ".repeat(on), self.fg(color)),
                    Span::styled("· ".repeat(cols - on), self.fg(FAINT + 2)),
                ])
            })
            .collect()
    }

    /// `detox` in the palette, one colour per letter, then what this is.
    pub fn title(self, what: &str) -> Vec<Span<'static>> {
        let mut spans: Vec<Span> = "detox"
            .chars()
            .enumerate()
            .map(|(i, c)| Span::styled(c.to_string(), bold().patch(self.fg(PALETTE[i]))))
            .collect();
        spans.push(Span::styled(format!("  {what}"), self.fg(GREY)));
        spans
    }

    /// The footer: each key, and what it does.
    pub fn keys(self, keys: &[(&'static str, &'static str)]) -> Vec<Span<'static>> {
        keys.iter()
            .flat_map(|(key, what)| {
                [
                    Span::styled(*key, bold()),
                    Span::styled(format!(" {what}   "), self.fg(GREY)),
                ]
            })
            .collect()
    }

    /// The filter being typed, or an invitation to type one.
    pub fn filter(self, filter: &str, matches: usize) -> Line<'static> {
        if filter.is_empty() {
            return Line::styled("type to filter", self.fg(FAINT + 4));
        }
        Line::from(vec![
            Span::styled("filter ", self.fg(GREY)),
            Span::styled(format!("{filter}▏"), bold().patch(self.fg(BLUE))),
            Span::styled(
                format!("  {matches} match{}", if matches == 1 { "" } else { "es" }),
                self.fg(GREY),
            ),
        ])
    }

    /// `text` with the characters at `marks` lit, padded to `width`.
    pub fn lit(self, text: &str, marks: &[usize], width: usize, base: Style) -> Vec<Span<'static>> {
        let text = crate::format::truncate(text, width);
        let pad = width.saturating_sub(text.chars().count());
        let lit = bold()
            .patch(self.fg(BLUE))
            .add_modifier(Modifier::UNDERLINED);
        text.chars()
            .enumerate()
            .map(|(i, c)| Span::styled(c.to_string(), if marks.contains(&i) { lit } else { base }))
            .chain([Span::raw(" ".repeat(pad))])
            .collect()
    }
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn spinner(tick: usize) -> &'static str {
    SPINNER[(tick / 2) % SPINNER.len()]
}

/// Green, orange, red as something fills up.
pub fn level(percent: u64) -> u8 {
    match percent {
        90.. => RED,
        75.. => ORANGE,
        _ => GREEN,
    }
}

/// The last values (0 to 1) as a dithered area of braille dots, the newest on
/// the right: two values per cell, four dots per cell and row.
pub fn dots(values: &[f64], width: usize, rows: usize) -> Vec<String> {
    // Bit of each dot, by column then from the top.
    const BITS: [[u32; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    let (cols, height) = (width * 2, rows * 4);
    let shown = &values[values.len().saturating_sub(cols)..];
    let blank = cols - shown.len();
    let mut cells = vec![vec![0u32; width]; rows];
    for (i, value) in shown.iter().enumerate() {
        let x = blank + i;
        let level = ((value.clamp(0.0, 1.0) * height as f64).round() as usize).max(1);
        for up in 0..level {
            // The edge is solid, what is under it is every other dot.
            if up + 1 == level || (x + up).is_multiple_of(2) {
                let y = height - 1 - up;
                cells[y / 4][x / 2] |= BITS[x % 2][y % 4];
            }
        }
    }
    cells
        .iter()
        .map(|row| {
            row.iter()
                .map(|bits| char::from_u32(0x2800 + bits).unwrap_or(' '))
                .collect()
        })
        .collect()
}

/// Vertical bars, one per value, in eighths of a cell. The first line is the
/// top; anything above zero shows.
pub fn columns(values: &[u64], bar: usize, rows: usize) -> Vec<String> {
    const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let biggest = values.iter().copied().max().unwrap_or(0).max(1) as f64;
    (0..rows)
        .rev()
        .map(|row| {
            values
                .iter()
                .map(|&v| {
                    let full = (v as f64 / biggest * (rows * 8) as f64).round() as usize;
                    let full = full.max(usize::from(v > 0));
                    let glyph = EIGHTHS[full.saturating_sub(row * 8).min(8)];
                    format!("{} ", glyph.repeat(bar))
                })
                .collect()
        })
        .collect()
}

/// First visible row, so that `at` stays on a screen of `height` rows.
pub fn scroll(offset: usize, at: usize, height: usize) -> usize {
    if at < offset {
        at
    } else if height > 0 && at >= offset + height {
        at + 1 - height
    } else {
        offset
    }
}

/// Line `row` of `area`, for the mouse. Empty when it falls outside.
pub fn row_of(area: Rect, row: usize) -> Rect {
    if row >= area.height as usize {
        return Rect::default();
    }
    Rect::new(area.x, area.y + row as u16, area.width, 1)
}

/// Where `query` matches `name` as a subsequence, ignoring case: every typed
/// character in order, gaps allowed. Positions are in characters.
pub fn fuzzy(name: &str, query: &str) -> Option<Vec<usize>> {
    let mut want = query.chars();
    let mut next = want.next();
    let mut at = Vec::new();
    for (i, c) in name.chars().enumerate() {
        let Some(w) = next else { break };
        if c.to_lowercase().eq(w.to_lowercase()) {
            at.push(i);
            next = want.next();
        }
    }
    next.is_none().then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_stays_on_screen() {
        assert_eq!(scroll(0, 4, 5), 0);
        assert_eq!(scroll(0, 5, 5), 1);
        assert_eq!(scroll(7, 2, 5), 2);
        assert_eq!(dots(&[1.0, 0.0], 2, 1), ["\u{2800}\u{28c3}"]);
        assert_eq!(columns(&[0, 1, 1000], 1, 2), ["    █ ", "  ▁ █ "]);
    }
}

//! Tiny interactive widgets: a checklist, a menu and a yes / no switch.
//!
//! No dependency: raw mode comes from `stty`, keys are read from `/dev/tty`
//! and frames are drawn on stderr, so stdout stays clean for pipes.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, Stdio};

use crate::format::truncate;

/// Whether a widget can be shown at all.
pub fn available() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// One line of a list: what it is, and a dimmed detail on the right.
#[derive(Clone)]
pub struct Row {
    pub label: String,
    pub detail: String,
}

impl Row {
    pub fn new(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Key {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Space,
    Tab,
    Cancel,
    Char(char),
    Other,
}

impl Key {
    fn parse(bytes: &[u8]) -> Self {
        match bytes {
            [b'\r' | b'\n'] => Key::Enter,
            [b' '] => Key::Space,
            [b'\t'] => Key::Tab,
            // Esc alone, Ctrl-C, Ctrl-D: raw mode turns them into bytes.
            [0x1b] | [0x03] | [0x04] => Key::Cancel,
            [0x1b, b'[' | b'O', rest @ ..] => match rest {
                [b'A'] => Key::Up,
                [b'B'] => Key::Down,
                [b'C'] => Key::Right,
                [b'D'] => Key::Left,
                [b'H'] | [b'1', b'~'] => Key::Home,
                [b'F'] | [b'4', b'~'] => Key::End,
                [b'5', b'~'] => Key::PageUp,
                [b'6', b'~'] => Key::PageDown,
                _ => Key::Other,
            },
            [byte] if byte.is_ascii_graphic() => Key::Char(*byte as char),
            _ => Key::Other,
        }
    }
}

/// The terminal in raw mode, restored when dropped.
struct Raw {
    tty: File,
    saved: String,
    drawn: usize,
}

impl Raw {
    fn enter() -> Option<Self> {
        let tty = File::options()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()?;
        let saved = stty(&tty, &["-g"])?.trim().to_string();
        stty(&tty, &["raw", "-echo"])?;
        eprint!("\x1b[?25l");
        Some(Self {
            tty,
            saved,
            drawn: 0,
        })
    }

    fn key(&mut self) -> Key {
        let mut buf = [0u8; 8];
        match self.tty.read(&mut buf) {
            Ok(0) | Err(_) => Key::Cancel,
            Ok(n) => Key::parse(&buf[..n]),
        }
    }

    /// A key, or `None` once `tenths` of a second passed without one.
    fn poll(&mut self, tenths: u8) -> Option<Key> {
        stty(&self.tty, &["min", "0", "time", &tenths.to_string()])?;
        let mut buf = [0u8; 8];
        let key = match self.tty.read(&mut buf) {
            Ok(0) => None,
            Err(_) => Some(Key::Cancel),
            Ok(n) => Some(Key::parse(&buf[..n])),
        };
        stty(&self.tty, &["min", "1", "time", "0"]);
        key
    }

    /// Rows and columns, with a sane fallback.
    fn size(&self) -> (usize, usize) {
        stty(&self.tty, &["size"])
            .and_then(|out| {
                let mut it = out.split_whitespace().map(|n| n.parse().ok());
                Some((it.next()??, it.next()??))
            })
            .filter(|&(rows, cols)| rows > 0 && cols > 0)
            .unwrap_or((24, 80))
    }

    /// Replaces the previous frame with `lines`.
    fn draw(&mut self, lines: &[String]) {
        let mut out = String::from("\r");
        if self.drawn > 1 {
            out.push_str(&format!("\x1b[{}A", self.drawn - 1));
        }
        out.push_str("\x1b[J");
        out.push_str(&lines.join("\r\n"));
        eprint!("{out}");
        let _ = io::stderr().flush();
        self.drawn = lines.len();
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // Leave no frame behind: the caller prints what was chosen.
        self.draw(&[]);
        let _ = stty(&self.tty, &[&self.saved]);
        eprint!("\x1b[?25h");
        let _ = io::stderr().flush();
    }
}

fn stty(tty: &File, args: &[&str]) -> Option<String> {
    let out = Command::new("/bin/stty")
        .args(args)
        .stdin(tty.try_clone().ok()?)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

struct Style(bool);

impl Style {
    fn paint(&self, code: &str, text: &str) -> String {
        if self.0 {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
    fn bold(&self, t: &str) -> String {
        self.paint("1", t)
    }
    fn dim(&self, t: &str) -> String {
        self.paint("2", t)
    }
    fn accent(&self, t: &str) -> String {
        self.paint("36", t)
    }
    fn green(&self, t: &str) -> String {
        self.paint("32", t)
    }
    fn mark(&self) -> String {
        self.paint("33", "?")
    }
}

/// Prints the settled question so it stays in the scrollback.
fn settle(style: &Style, title: &str, answer: &str) {
    eprintln!(
        "{} {} {}",
        style.mark(),
        style.bold(title),
        style.accent(answer)
    );
}

/// Checkboxes. Returns the new state, or `None` when cancelled.
pub fn checklist(title: &str, rows: &[Row], checked: Vec<bool>, color: bool) -> Option<Vec<bool>> {
    let style = Style(color);
    let result = list(
        title,
        Vec::new(),
        rows.to_vec(),
        Some(checked),
        &style,
        None,
    )
    .map(|(_, state)| state);
    let answer = match &result {
        None => "cancelled".to_string(),
        Some(state) => format!(
            "{} of {} selected",
            state.iter().filter(|c| **c).count(),
            rows.len()
        ),
    };
    settle(&style, title, &answer);
    result
}

/// A menu. Returns the chosen position, or `None` when cancelled.
pub fn menu(title: &str, rows: &[Row], color: bool) -> Option<usize> {
    let style = Style(color);
    let result =
        list(title, Vec::new(), rows.to_vec(), None, &style, None).map(|(cursor, _)| cursor);
    let answer = result.map_or("cancelled", |i| rows[i].label.as_str());
    settle(&style, title, answer);
    result
}

/// A menu that redraws itself every two seconds from `refresh`: header
/// lines, then rows. Enter returns the row under the cursor, `q` or Esc `None`.
pub fn live(
    title: &str,
    mut refresh: impl FnMut() -> (Vec<String>, Vec<Row>),
    color: bool,
) -> Option<usize> {
    let style = Style(color);
    let (header, rows) = refresh();
    list(title, header, rows, None, &style, Some(&mut refresh)).map(|(cursor, _)| cursor)
}

type Refresh<'a> = &'a mut dyn FnMut() -> (Vec<String>, Vec<Row>);

fn list(
    title: &str,
    mut header: Vec<String>,
    mut rows: Vec<Row>,
    checked: Option<Vec<bool>>,
    style: &Style,
    mut refresh: Option<Refresh>,
) -> Option<(usize, Vec<bool>)> {
    if rows.is_empty() && refresh.is_none() {
        return None;
    }
    let mut raw = Raw::enter()?;
    let boxes = checked.is_some();
    let mut state = checked.unwrap_or_else(|| vec![false; rows.len()]);
    let mut cursor = 0usize;
    let mut offset = 0usize;

    loop {
        let (term_rows, cols) = raw.size();
        cursor = cursor.min(rows.len().saturating_sub(1));
        let height = rows
            .len()
            .min(term_rows.saturating_sub(5 + header.len()).max(3))
            .max(1);
        if cursor < offset {
            offset = cursor;
        }
        if cursor >= offset + height {
            offset = cursor + 1 - height;
        }

        let budget = cols.saturating_sub(if boxes { 9 } else { 5 });
        let widest = rows
            .iter()
            .map(|r| r.label.chars().count())
            .max()
            .unwrap_or(0);
        let label_width = widest.min(budget * 3 / 5).max(1);
        let detail_width = budget.saturating_sub(label_width + 2);

        let help = if boxes {
            "↑↓ move · space toggle · a all/none · enter confirm · esc cancel"
        } else if refresh.is_some() {
            "live · ↑↓ move · enter act on it · q quit"
        } else {
            "↑↓ move · enter choose · esc cancel"
        };
        let mut lines = vec![format!("{} {}", style.mark(), style.bold(title))];
        lines.extend(
            header
                .iter()
                .map(|line| format!("  {}", truncate(line, cols.saturating_sub(3)))),
        );
        lines.push(style.dim(&format!("  {}", truncate(help, cols.saturating_sub(3)))));

        for (i, row) in rows.iter().enumerate().skip(offset).take(height) {
            let here = i == cursor;
            let pointer = if here {
                style.accent("❯")
            } else {
                " ".into()
            };
            let check = match (boxes, state[i]) {
                (false, _) => String::new(),
                (true, true) => format!("{} ", style.green("[x]")),
                (true, false) => format!("{} ", style.dim("[ ]")),
            };
            let label = format!("{:<label_width$}", truncate(&row.label, label_width));
            let label = if here { style.bold(&label) } else { label };
            lines.push(format!(
                " {pointer} {check}{label}  {}",
                style.dim(&truncate(&row.detail, detail_width))
            ));
        }

        let mut footer = Vec::new();
        if offset > 0 || offset + height < rows.len() {
            footer.push(format!(
                "{}–{} of {}",
                offset + 1,
                offset + height,
                rows.len()
            ));
        }
        if boxes {
            footer.push(format!("{} selected", state.iter().filter(|c| **c).count()));
        }
        if !footer.is_empty() {
            lines.push(style.dim(&format!("  {}", footer.join(" · "))));
        }
        raw.draw(&lines);

        let key = match refresh.as_mut() {
            Some(source) => match raw.poll(20) {
                Some(key) => key,
                None => {
                    (header, rows) = source();
                    continue;
                }
            },
            None => raw.key(),
        };
        if rows.is_empty() {
            if matches!(key, Key::Cancel | Key::Char('q')) {
                return None;
            }
            continue;
        }
        let last = rows.len() - 1;
        match key {
            Key::Up | Key::Char('k') => cursor = if cursor == 0 { last } else { cursor - 1 },
            Key::Down | Key::Char('j') | Key::Tab => {
                cursor = if cursor == last { 0 } else { cursor + 1 }
            }
            Key::PageUp => cursor = cursor.saturating_sub(height),
            Key::PageDown => cursor = (cursor + height).min(last),
            Key::Home | Key::Char('g') => cursor = 0,
            Key::End | Key::Char('G') => cursor = last,
            Key::Space | Key::Char('x') if boxes => state[cursor] = !state[cursor],
            Key::Char('a') if boxes => {
                let all = state.iter().all(|c| *c);
                state.iter_mut().for_each(|c| *c = !all);
            }
            Key::Right if boxes => state[cursor] = true,
            Key::Left if boxes => state[cursor] = false,
            Key::Enter => return Some((cursor, state)),
            Key::Cancel | Key::Char('q') => return None,
            _ => {}
        }
    }
}

/// A yes / no switch, `no` highlighted by default.
///
/// With `shortcuts`, `y` and `n` answer at once. Without, the user has to
/// move onto the yes and press Enter: a stray key cannot get through.
pub fn confirm(question: &str, yes: &str, no: &str, shortcuts: bool, color: bool) -> bool {
    let style = Style(color);
    let Some(mut raw) = Raw::enter() else {
        return false;
    };
    let mut on_yes = false;

    let answer = loop {
        let pick = |label: &str, active: bool| {
            if active {
                style.paint("7", &format!(" {label} "))
            } else {
                style.dim(&format!(" {label} "))
            }
        };
        let hint = if shortcuts {
            "y/n · ←→ · enter"
        } else {
            "←→ then enter"
        };
        raw.draw(&[format!(
            "{} {}  {} {}  {}",
            style.mark(),
            style.bold(question),
            pick(no, !on_yes),
            pick(yes, on_yes),
            style.dim(hint)
        )]);

        match raw.key() {
            Key::Left | Key::Right | Key::Tab | Key::Char('h' | 'l') => on_yes = !on_yes,
            Key::Char('y' | 'Y') if shortcuts => break true,
            Key::Char('n' | 'N') if shortcuts => break false,
            Key::Enter => break on_yes,
            Key::Cancel | Key::Char('q') => break false,
            _ => {}
        }
    };
    drop(raw);
    settle(&style, question, if answer { yes } else { no });
    answer
}

/// Puts the terminal back after a crash mid-widget: raw mode and a hidden
/// cursor would otherwise outlive the process.
pub fn restore() {
    if let Ok(tty) = File::options().read(true).write(true).open("/dev/tty") {
        let _ = stty(&tty, &["sane"]);
    }
    eprint!("\x1b[?25h");
}

/// Waits for any key. Used between two actions of the menu.
pub fn pause(color: bool) {
    let style = Style(color);
    if let Some(mut raw) = Raw::enter() {
        raw.draw(&[style.dim("  press any key to go back to the menu")]);
        let _ = raw.key();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_keys_terminals_send() {
        assert_eq!(Key::parse(b"\x1b[A"), Key::Up);
        assert_eq!(Key::parse(b"\x1bOB"), Key::Down);
        assert_eq!(Key::parse(b"\x1b[6~"), Key::PageDown);
        assert_eq!(Key::parse(b"\r"), Key::Enter);
        assert_eq!(Key::parse(b" "), Key::Space);
        assert_eq!(Key::parse(b"\x1b"), Key::Cancel);
        assert_eq!(Key::parse(b"\x03"), Key::Cancel);
        assert_eq!(Key::parse(b"a"), Key::Char('a'));
        assert_eq!(Key::parse(b"\x1b[Z"), Key::Other);
    }
}

//! Interactive widgets: a full-screen checklist, and a yes / no switch that
//! stays in the flow of what was just printed. Also who holds the terminal.
//!
//! Everything is drawn on stderr, so stdout stays clean for pipes.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Stderr, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::prelude::CrosstermBackend;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{Frame, Terminal};

use crate::format;
use crate::page;
use crate::theme::{self, BLUE, GREEN, GREY, Theme, bold, fuzzy};

pub type Screen = Terminal<CrosstermBackend<Stderr>>;

/// How many screens are stacked: the first takes the terminal, the last to go
/// gives it back.
static DEPTH: AtomicUsize = AtomicUsize::new(0);
/// Held by whoever reads the keys.
static KEYBOARD: Mutex<()> = Mutex::new(());
/// Screens waiting for it.
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// Set when a screen on top went away: what is on display is not ours.
static STALE: AtomicBool = AtomicBool::new(false);

type Keyboard = MutexGuard<'static, ()>;

fn keyboard() -> Keyboard {
    WAITING.fetch_add(1, Ordering::SeqCst);
    let keys = KEYBOARD.lock().unwrap_or_else(PoisonError::into_inner);
    WAITING.fetch_sub(1, Ordering::SeqCst);
    keys
}

/// For the page behind the others: stands aside for any screen that waits.
pub fn keyboard_if_free() -> Option<Keyboard> {
    if WAITING.load(Ordering::SeqCst) > 0 {
        return None;
    }
    KEYBOARD.try_lock().ok()
}

/// The whole terminal, given back when dropped.
pub struct Full {
    pub screen: Screen,
    _keys: Option<Keyboard>,
}

impl Full {
    /// Opens a screen, on top of the others, that reads the keys.
    pub fn enter() -> io::Result<Self> {
        let keys = keyboard();
        Self::open(Some(keys))
    }

    /// Opens a screen others can go on top of. It has to ask for the keyboard.
    pub fn beneath() -> io::Result<Self> {
        Self::open(None)
    }

    fn open(keys: Option<Keyboard>) -> io::Result<Self> {
        // From here on, dropping it undoes whatever was set.
        let mut full = Self {
            screen: Terminal::new(CrosstermBackend::new(io::stderr()))?,
            _keys: keys,
        };
        if DEPTH.fetch_add(1, Ordering::SeqCst) == 0 {
            take_over()?;
        }
        full.screen.clear()?;
        Ok(full)
    }

    /// Starts from a blank screen if another one was drawn over this one.
    pub fn refresh(&mut self) -> io::Result<()> {
        if STALE.swap(false, Ordering::SeqCst) {
            self.screen.clear()?;
        }
        Ok(())
    }
}

impl Drop for Full {
    fn drop(&mut self) {
        STALE.store(true, Ordering::SeqCst);
        if DEPTH.fetch_sub(1, Ordering::SeqCst) == 1 {
            give_back();
            let _ = self.screen.show_cursor();
        }
    }
}

fn take_over() -> io::Result<()> {
    enable_raw_mode()?;
    execute!(io::stderr(), EnterAlternateScreen, EnableMouseCapture)
}

fn give_back() {
    let _ = execute!(
        io::stderr(),
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let _ = disable_raw_mode();
}

/// Runs `work` in the normal terminal, for what has to talk to it (`sudo`).
pub fn outside<T>(work: impl FnOnce() -> T) -> T {
    let _keys = keyboard();
    give_back();
    let result = work();
    let _ = take_over();
    STALE.store(true, Ordering::SeqCst);
    result
}

/// What `^C` does outside raw mode, which swallows it: stops this process and
/// the commands it started.
pub fn interrupt() -> ! {
    give_back();
    let _ = Command::new("/bin/sh").args(["-c", "kill -INT 0"]).status();
    std::process::exit(130);
}

/// Whether a widget can be shown at all.
pub fn available() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// One line of a list: what it is, and a dimmed detail on the right.
#[derive(Clone)]
pub struct Row {
    pub label: String,
    pub detail: String,
    /// What the line weighs: drawn as a bar, and added up when ticked.
    pub bytes: Option<u64>,
}

impl Row {
    pub fn new(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            bytes: None,
        }
    }

    pub fn sized(self, bytes: u64) -> Self {
        Self {
            bytes: Some(bytes),
            ..self
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Key {
    Left,
    Right,
    Enter,
    Tab,
    Cancel,
    Char(char),
    Other,
}

impl Key {
    fn parse(bytes: &[u8]) -> Self {
        match bytes {
            [b'\r' | b'\n'] => Key::Enter,
            [b'\t'] => Key::Tab,
            // Esc alone, Ctrl-C, Ctrl-D: raw mode turns them into bytes.
            [0x1b] | [0x03] | [0x04] => Key::Cancel,
            [0x1b, b'[' | b'O', rest @ ..] => match rest {
                [b'C'] => Key::Right,
                [b'D'] => Key::Left,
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
    fn mark(&self) -> String {
        self.paint("33", "?")
    }
}

/// Prints the settled question so it stays in the scrollback.
fn settle(style: &Style, title: &str, answer: &str) {
    let line = format!(
        "{} {} {}",
        style.mark(),
        style.bold(title),
        style.accent(answer)
    );
    if !page::print(&line) {
        eprintln!("{line}");
    }
}

/// Checkboxes. Returns the new state, or `None` when cancelled.
pub fn checklist(title: &str, rows: &[Row], checked: Vec<bool>, color: bool) -> Option<Vec<bool>> {
    if rows.is_empty() {
        return None;
    }
    let mut list = Checklist {
        title,
        rows,
        state: checked,
        filter: String::new(),
        cursor: 0,
        offset: 0,
        area: Rect::default(),
        theme: Theme(color),
    };
    let confirmed = Full::enter()
        .and_then(|mut full| list.run(&mut full.screen))
        .unwrap_or(false);
    let answer = if confirmed {
        list.summary()
    } else {
        "cancelled".to_string()
    };
    settle(&Style(color), title, &answer);
    confirmed.then_some(list.state)
}

struct Checklist<'a> {
    title: &'a str,
    rows: &'a [Row],
    state: Vec<bool>,
    filter: String,
    /// Position among the rows the filter kept.
    cursor: usize,
    offset: usize,
    area: Rect,
    theme: Theme,
}

impl Checklist<'_> {
    fn run(&mut self, screen: &mut Screen) -> io::Result<bool> {
        loop {
            screen.draw(|frame| self.draw(frame))?;
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if let Some(confirmed) = self.key(key.code, key.modifiers) {
                        return Ok(confirmed);
                    }
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollDown => self.step(3),
                    MouseEventKind::ScrollUp => self.step(-3),
                    MouseEventKind::Down(MouseButton::Left)
                        if self.area.contains(Position::new(mouse.column, mouse.row)) =>
                    {
                        let at = self.offset + usize::from(mouse.row - self.area.y);
                        if let Some((i, _)) = self.shown().get(at) {
                            self.state[*i] = !self.state[*i];
                            self.cursor = at;
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    /// The rows the filter kept, with what matched in their label.
    fn shown(&self) -> Vec<(usize, Vec<usize>)> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| fuzzy(&row.label, &self.filter).map(|marks| (i, marks)))
            .collect()
    }

    fn step(&mut self, by: isize) {
        let last = self.shown().len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(by).min(last);
    }

    /// Handles one key. `Some` ends the list: confirmed, or cancelled.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<bool> {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('c' | 'd') if ctrl => return Some(false),
            KeyCode::Esc if self.filter.is_empty() => return Some(false),
            KeyCode::Esc => self.refilter(String::new()),
            KeyCode::Enter => return Some(true),
            KeyCode::Char('a') if ctrl => {
                let shown = self.shown();
                let all = shown.iter().all(|(i, _)| self.state[*i]);
                for (i, _) in shown {
                    self.state[i] = !all;
                }
            }
            KeyCode::Char('u') if ctrl => self.refilter(String::new()),
            KeyCode::Char(' ') => {
                if let Some((i, _)) = self.shown().get(self.cursor) {
                    self.state[*i] = !self.state[*i];
                    self.step(1);
                }
            }
            KeyCode::Char(c) if !ctrl && !mods.contains(KeyModifiers::ALT) => {
                self.refilter(format!("{}{c}", self.filter));
            }
            KeyCode::Backspace => {
                let mut filter = self.filter.clone();
                filter.pop();
                self.refilter(filter);
            }
            KeyCode::Up => self.step(-1),
            KeyCode::Down | KeyCode::Tab => self.step(1),
            KeyCode::PageUp => self.step(-10),
            KeyCode::PageDown => self.step(10),
            KeyCode::Home => self.step(-isize::MAX),
            KeyCode::End => self.step(isize::MAX),
            _ => {}
        }
        None
    }

    fn refilter(&mut self, filter: String) {
        self.filter = filter;
        self.cursor = 0;
        self.offset = 0;
    }

    /// Counts every ticked row, those the filter hides included.
    fn summary(&self) -> String {
        let ticked: Vec<&Row> = self
            .rows
            .iter()
            .zip(&self.state)
            .filter_map(|(row, on)| on.then_some(row))
            .collect();
        let count = format!("{} of {} selected", ticked.len(), self.rows.len());
        if self.rows.iter().all(|row| row.bytes.is_none()) {
            return count;
        }
        // A row nobody measured makes the total a floor.
        let floor = if ticked.iter().any(|row| row.bytes.is_none()) {
            "≥"
        } else {
            ""
        };
        let bytes: u64 = ticked.iter().filter_map(|row| row.bytes).sum();
        format!("{count} · {floor}{}", format::size(bytes))
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [head, filter, _, body, _, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(frame.area());
        let t = self.theme;
        let shown = self.shown();
        self.area = body;
        self.offset = theme::scroll(self.offset, self.cursor, body.height as usize);

        frame.render_widget(
            Paragraph::new(vec![
                Line::from(t.title("")),
                Line::styled(self.title.to_string(), bold()),
            ]),
            head,
        );
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw(""),
                Line::styled(self.summary(), bold().patch(t.fg(GREEN))),
            ])
            .alignment(Alignment::Right),
            head,
        );
        frame.render_widget(Paragraph::new(t.filter(&self.filter, shown.len())), filter);

        let widest = |rows: &mut dyn Iterator<Item = &String>| {
            rows.map(|text| text.chars().count()).max().unwrap_or(0)
        };
        let biggest = self.rows.iter().filter_map(|row| row.bytes).max();
        let bar = if biggest.is_some() { 10 } else { 0 };
        let label = widest(&mut self.rows.iter().map(|r| &r.label))
            .min((body.width as usize).saturating_sub(8 + bar) * 3 / 5);

        let lines: Vec<Line> = shown
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(body.height as usize)
            .map(|(at, (i, marks))| {
                let (row, on, here) = (&self.rows[*i], self.state[*i], at == self.cursor);
                let mut spans = vec![
                    Span::styled(if here { "▌ " } else { "  " }, t.fg(BLUE)),
                    Span::styled(
                        if on { "● " } else { "○ " },
                        t.fg(if on { GREEN } else { GREY }),
                    ),
                ];
                let base = if on { bold() } else { Default::default() };
                spans.extend(t.lit(&row.label, marks, label, base));
                spans.push(Span::raw("  "));
                if let Some(biggest) = biggest {
                    let share = row.bytes.map(|b| b as f64 / biggest.max(1) as f64);
                    spans.extend(t.bar(share, bar, if on { GREEN } else { GREY }));
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(row.detail.clone(), t.fg(GREY)));
                Line::from(spans).style(t.picked(here))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);

        frame.render_widget(
            Paragraph::new(Line::from(t.keys(&[
                ("space", "toggle"),
                ("^A", "all / none"),
                ("type", "filter"),
                ("enter", "confirm"),
                (
                    "esc",
                    if self.filter.is_empty() {
                        "cancel"
                    } else {
                        "clear filter"
                    },
                ),
            ]))),
            foot,
        );
    }
}

/// A yes / no switch, `no` highlighted by default.
///
/// With `shortcuts`, `y` and `n` answer at once. Without, the user has to
/// move onto the yes and press Enter: a stray key cannot get through.
pub fn confirm(question: &str, yes: &str, no: &str, shortcuts: bool, color: bool) -> bool {
    if let Some(answer) = page::ask(question, yes, no, shortcuts) {
        return answer;
    }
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
    let _ = disable_raw_mode();
    let _ = execute!(io::stderr(), DisableMouseCapture, LeaveAlternateScreen);
    eprint!("\x1b[?25h");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_keys_terminals_send() {
        assert_eq!(Key::parse(b"\x1b[C"), Key::Right);
        assert_eq!(Key::parse(b"\x1bOD"), Key::Left);
        assert_eq!(Key::parse(b"\r"), Key::Enter);
        assert_eq!(Key::parse(b"\x1b"), Key::Cancel);
        assert_eq!(Key::parse(b"\x03"), Key::Cancel);
        assert_eq!(Key::parse(b"a"), Key::Char('a'));
        assert_eq!(Key::parse(b"\x1b[Z"), Key::Other);
    }

    #[test]
    fn a_filter_narrows_what_all_and_space_reach_but_not_the_total() {
        let rows = [
            Row::new("Docker", "").sized(1024),
            Row::new("Xcode", "").sized(2048),
            Row::new("Trash", ""),
        ];
        let mut list = Checklist {
            title: "t",
            rows: &rows,
            state: vec![true, false, false],
            filter: String::new(),
            cursor: 0,
            offset: 0,
            area: Rect::default(),
            theme: Theme(false),
        };
        for c in "xc".chars() {
            assert_eq!(list.key(KeyCode::Char(c), KeyModifiers::NONE), None);
        }
        list.key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(list.state, [true, true, false]);
        assert!(list.summary().starts_with("2 of 3"));
        // Esc clears the filter first, and only then cancels.
        assert_eq!(list.key(KeyCode::Esc, KeyModifiers::NONE), None);
        assert_eq!(list.key(KeyCode::Esc, KeyModifiers::NONE), Some(false));
        // An unmeasured row turns the total into a floor.
        list.state[2] = true;
        assert!(list.summary().contains('≥'));
    }
}

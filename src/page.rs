//! The full screen a command launched from the menu runs in.
//!
//! The command works on a thread of its own and prints as usual: while a page
//! is open, `ui` hands it the lines, the progress and the questions instead of
//! writing to the terminal.

use std::io;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::{self, BLUE, FAINT, GREEN, GREY, ORANGE, RED, Theme, bold};
use crate::tui;

/// What the command said so far.
#[derive(Default)]
struct Output {
    entries: Vec<Entry>,
    progress: Option<String>,
    ask: Option<Ask>,
}

#[derive(Clone)]
enum Entry {
    Heading(String),
    /// May carry the colour codes `ui` writes.
    Text(String),
}

struct Ask {
    question: String,
    yes: String,
    no: String,
    /// Whether `y` and `n` answer at once.
    shortcuts: bool,
    reply: Sender<bool>,
}

static OUTPUT: Mutex<Option<Output>> = Mutex::new(None);

fn output() -> MutexGuard<'static, Option<Output>> {
    OUTPUT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn is_open() -> bool {
    output().is_some()
}

/// Adds to the page. `false` when there is none, and the text is still to print.
pub fn print(text: &str) -> bool {
    let mut output = output();
    let Some(output) = output.as_mut() else {
        return false;
    };
    let lines = text.split('\n').map(|l| Entry::Text(l.to_string()));
    output.entries.extend(lines);
    true
}

pub fn heading(text: &str) -> bool {
    let mut output = output();
    let Some(output) = output.as_mut() else {
        return false;
    };
    output.entries.push(Entry::Heading(text.to_string()));
    true
}

/// Replaces the progress line, or takes it away.
pub fn progress(line: Option<String>) -> bool {
    let mut output = output();
    let Some(output) = output.as_mut() else {
        return false;
    };
    output.progress = line;
    true
}

/// Asks on the page, and waits. `None` when there is no page.
pub fn ask(question: &str, yes: &str, no: &str, shortcuts: bool) -> Option<bool> {
    let (reply, answer) = mpsc::channel();
    output().as_mut()?.ask = Some(Ask {
        question: question.to_string(),
        yes: yes.to_string(),
        no: no.to_string(),
        shortcuts,
        reply,
    });
    // No answer is never a yes.
    Some(answer.recv().unwrap_or(false))
}

/// Runs `work` behind a page named `title`, then lets its output be read.
pub fn run(title: &str, color: bool, work: impl FnOnce() -> bool + Send) -> io::Result<bool> {
    let mut full = tui::Full::beneath()?;
    *output() = Some(Output::default());
    let mut view = View::new(title, Theme(color));

    let result = std::thread::scope(|scope| {
        let worker = scope.spawn(work);
        let shown = view.follow(&mut full, || worker.is_finished());
        if shown.is_err() {
            // Nobody can answer any more: a pending question becomes a no.
            *output() = None;
        }
        let ok = worker.join().unwrap_or(false);
        shown.map(|()| ok)
    });
    let ok = match result {
        // A view of its own (`top`, `storage`) leaves nothing to read.
        Ok(ok) if ok && output().as_ref().is_none_or(|o| o.entries.is_empty()) => Ok(true),
        Ok(ok) => {
            view.end(ok);
            view.read(&mut full).map(|()| ok)
        }
        Err(err) => Err(err),
    };
    *output() = None;
    ok
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Working,
    Done,
    Failed,
}

struct View {
    title: String,
    theme: Theme,
    stage: Stage,
    filter: String,
    offset: usize,
    /// Furthest the page scrolls, and its height, as last drawn.
    last: usize,
    height: usize,
    /// Sticks to the newest line.
    tail: bool,
    /// Whether the question on screen was drawn, so a key can answer it.
    asked: bool,
    ever_asked: bool,
    on_yes: bool,
    tick: usize,
}

impl View {
    fn new(title: &str, theme: Theme) -> Self {
        Self {
            title: title.to_string(),
            theme,
            stage: Stage::Working,
            filter: String::new(),
            offset: 0,
            last: 0,
            height: 0,
            tail: true,
            asked: false,
            ever_asked: false,
            on_yes: false,
            tick: 0,
        }
    }

    /// Shows the work until `finished`.
    fn follow(&mut self, full: &mut tui::Full, finished: impl Fn() -> bool) -> io::Result<()> {
        while !finished() {
            // A checklist or a live view of the command has the screen.
            let Some(_keys) = tui::keyboard_if_free() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            full.refresh()?;
            full.screen.draw(|frame| self.draw(frame))?;
            self.tick += 1;
            if event::poll(Duration::from_millis(50))? {
                self.event(&event::read()?);
            }
        }
        Ok(())
    }

    fn end(&mut self, ok: bool) {
        self.stage = if ok { Stage::Done } else { Stage::Failed };
        // A report reads from the top; after a question, the end is the news.
        if !self.ever_asked {
            self.tail = false;
            self.offset = 0;
        }
    }

    /// Lets the finished output be read, until the user leaves.
    fn read(&mut self, full: &mut tui::Full) -> io::Result<()> {
        full.refresh()?;
        loop {
            full.screen.draw(|frame| self.draw(frame))?;
            if self.event(&event::read()?) {
                return Ok(());
            }
        }
    }

    fn scroll(&mut self, by: isize) {
        self.offset = self.offset.saturating_add_signed(by).min(self.last);
        self.tail = self.offset == self.last;
    }

    /// Handles one event. `true` leaves the page.
    fn event(&mut self, event: &Event) -> bool {
        let key = match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => key,
            Event::Mouse(mouse) => {
                match mouse.kind {
                    MouseEventKind::ScrollDown => self.scroll(3),
                    MouseEventKind::ScrollUp => self.scroll(-3),
                    _ => {}
                }
                return false;
            }
            _ => return false,
        };
        let page = self.height.saturating_sub(1).max(1) as isize;
        match key.code {
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-page),
            KeyCode::PageDown => self.scroll(page),
            KeyCode::Home => self.scroll(-isize::MAX),
            KeyCode::End => self.scroll(isize::MAX),
            _ if self.asked => {
                self.answer(key.code, key.modifiers);
                return false;
            }
            _ if self.stage == Stage::Working => {
                if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                    tui::interrupt();
                }
            }
            code => return self.browse(code, key.modifiers),
        }
        false
    }

    fn answer(&mut self, code: KeyCode, mods: KeyModifiers) {
        let mut output = output();
        let Some(output) = output.as_mut() else {
            return;
        };
        let Some(ask) = &output.ask else { return };
        let control = mods.contains(KeyModifiers::CONTROL);
        let answer = match code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                self.on_yes = !self.on_yes;
                return;
            }
            KeyCode::Enter => self.on_yes,
            KeyCode::Esc => false,
            KeyCode::Char('c' | 'd') if control => false,
            KeyCode::Char('y' | 'Y') if ask.shortcuts && !control => true,
            KeyCode::Char('n' | 'N') if ask.shortcuts && !control => false,
            _ => return,
        };
        let Some(ask) = output.ask.take() else { return };
        let word = if answer { &ask.yes } else { &ask.no };
        output.entries.push(Entry::Text(String::new()));
        output
            .entries
            .push(Entry::Text(format!("? {} › {word}", ask.question)));
        self.asked = false;
        self.on_yes = false;
        let _ = ask.reply.send(answer);
    }

    fn browse(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        let control = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Enter => return true,
            KeyCode::Char('c' | 'd') if control => return true,
            KeyCode::Esc if self.filter.is_empty() => return true,
            KeyCode::Esc => self.filter.clear(),
            KeyCode::Backspace => {
                self.filter.pop();
            }
            KeyCode::Char(c) if !control => self.filter.push(c),
            _ => return false,
        }
        self.tail = false;
        self.offset = 0;
        false
    }

    fn draw(&mut self, frame: &mut Frame) {
        let output = output();
        let empty = Output::default();
        let output = output.as_ref().unwrap_or(&empty);
        let t = self.theme;
        let area = frame.area();

        if output.ask.is_some() && !self.asked {
            // New: it is about what was just said, so show the end of it.
            self.tail = true;
            self.ever_asked = true;
            self.on_yes = false;
        }
        self.asked = output.ask.is_some();

        // Room for the question in full, however long the list in it is.
        let inside = area.width.saturating_sub(6).max(1) as usize;
        let question: Vec<Line> = output.ask.as_ref().map_or(Vec::new(), |a| {
            wrap(&[Span::styled(a.question.clone(), bold())], inside)
        });
        let asking = if self.asked {
            (question.len() as u16 + 4).min(area.height / 2)
        } else {
            0
        };
        let [head, body, status, ask, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(u16::from(self.stage == Stage::Working && !self.asked)),
            Constraint::Length(asking),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(area);

        frame.render_widget(Paragraph::new(Line::from(t.title(&self.title))), head);
        let (word, color) = match self.stage {
            _ if self.asked => ("? your call".to_string(), ORANGE),
            Stage::Working => (format!("{} working", theme::spinner(self.tick)), BLUE),
            Stage::Done => ("✓ done".to_string(), GREEN),
            Stage::Failed => ("✗ not completed".to_string(), RED),
        };
        frame.render_widget(
            Paragraph::new(Line::styled(word, t.fg(color))).alignment(Alignment::Right),
            head,
        );

        let width = body.width.saturating_sub(4).max(1) as usize;
        let (lines, matches) = render(&output.entries, &self.filter, width, t);
        self.height = body.height.saturating_sub(2) as usize;
        self.last = lines.len().saturating_sub(self.height);
        self.offset = if self.tail {
            self.last
        } else {
            self.offset.min(self.last)
        };
        let mut card = t.card(match self.filter.is_empty() {
            true => Line::raw(""),
            false => Line::from(
                [Span::raw(" ")]
                    .into_iter()
                    .chain(t.filter(&self.filter, matches).spans)
                    .chain([Span::raw(" ")])
                    .collect::<Vec<_>>(),
            ),
        });
        if self.last > 0 {
            let seen = (self.offset + self.height).min(lines.len());
            card = card.title_bottom(
                Line::styled(format!(" {seen} of {} lines ", lines.len()), t.fg(GREY))
                    .right_aligned(),
            );
        }
        let visible: Vec<Line> = lines
            .into_iter()
            .skip(self.offset)
            .take(self.height)
            .collect();
        frame.render_widget(Paragraph::new(visible).block(card), body);

        if let Some(line) = &output.progress {
            frame.render_widget(Paragraph::new(Line::from(spans(line, t))), status);
        }

        if let Some(a) = &output.ask {
            let button = |label: &str, on: bool| {
                let style = if on {
                    bold().add_modifier(Modifier::REVERSED)
                } else {
                    t.fg(GREY)
                };
                Span::styled(format!(" {label} "), style)
            };
            let card = t
                .card(Line::styled(" confirm ", bold().patch(t.fg(ORANGE))))
                .border_style(t.fg(ORANGE));
            let inner = card.inner(ask);
            frame.render_widget(card, ask);
            // The buttons keep their line even when the question is cut.
            let [text, _, buttons] = Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(inner);
            frame.render_widget(Paragraph::new(question).wrap(Wrap { trim: false }), text);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    button(&a.no, !self.on_yes),
                    Span::raw("  "),
                    button(&a.yes, self.on_yes),
                ])),
                buttons,
            );
        }

        let mut keys: Vec<(&str, &str)> = Vec::new();
        match self.stage {
            _ if self.asked => {
                if output.ask.as_ref().is_some_and(|a| a.shortcuts) {
                    keys.push(("y/n", "answer"));
                }
                keys.extend([("←→", "choose"), ("enter", "confirm"), ("esc", "no")]);
            }
            Stage::Working => keys.push(("^C", "stop detox")),
            _ if self.filter.is_empty() => {
                keys.extend([("enter", "back to the menu"), ("type", "filter")]);
            }
            _ => keys.extend([("enter", "back to the menu"), ("esc", "clear filter")]),
        }
        if self.last > 0 {
            keys.push(("↑↓", "scroll"));
        }
        frame.render_widget(Paragraph::new(Line::from(t.keys(&keys))), foot);
    }
}

/// The lines the filter keeps, cut to `width`, and how many matched.
fn render(entries: &[Entry], filter: &str, width: usize, t: Theme) -> (Vec<Line<'static>>, usize) {
    let filter = filter.to_lowercase();
    let mut lines: Vec<Line> = Vec::new();
    let mut matches = 0;
    for entry in entries {
        let (text, title) = match entry {
            Entry::Heading(text) => (text, true),
            Entry::Text(text) => (text, false),
        };
        let spans = spans(text, t);
        if !filter.is_empty() {
            let plain: String = spans.iter().map(|s| s.content.as_ref()).collect();
            if !plain.to_lowercase().contains(&filter) {
                continue;
            }
            matches += 1;
        }
        if title {
            if !lines.is_empty() {
                lines.push(Line::raw(""));
            }
            let used = text.chars().count() + 1;
            lines.push(Line::from(vec![
                Span::styled(format!("{text} "), bold().patch(t.fg(BLUE))),
                Span::styled("─".repeat(width.saturating_sub(used)), t.fg(FAINT)),
            ]));
        } else if !(lines.is_empty() && text.is_empty()) {
            lines.extend(wrap(&spans, width));
        }
    }
    (lines, matches)
}

/// Text with the colour codes of `ui`, as styled spans.
fn spans(text: &str, t: Theme) -> Vec<Span<'static>> {
    let mut parts = text.split("\x1b[");
    let mut spans = vec![Span::raw(parts.next().unwrap_or("").to_string())];
    let mut style = Style::new();
    for part in parts {
        // `2K` and the like move the cursor: nothing to show for them.
        let Some(end) = part.find(|c: char| c.is_ascii_alphabetic()) else {
            continue;
        };
        let (code, rest) = part.split_at(end);
        if rest.starts_with('m') {
            style = match code {
                "1" => style.patch(bold()),
                "2" => style.patch(t.fg(GREY)),
                "31" => style.patch(t.fg(RED)),
                "32" => style.patch(t.fg(GREEN)),
                "33" => style.patch(t.fg(ORANGE)),
                "34" | "36" => style.patch(t.fg(BLUE)),
                _ => Style::new(),
            };
        }
        spans.push(Span::styled(rest[1..].to_string(), style));
    }
    spans.retain(|s| !s.content.is_empty());
    spans
}

/// Cuts at a space when one is near, and keeps the indent.
fn wrap(spans: &[Span], width: usize) -> Vec<Line<'static>> {
    let cells: Vec<(char, usize, Style)> = spans
        .iter()
        .flat_map(|span| {
            span.content.chars().map(|c| {
                let wide = if c.is_ascii() {
                    1
                } else {
                    Span::raw(c.to_string()).width()
                };
                (c, wide, span.style)
            })
        })
        .collect();
    let indent = cells.iter().take_while(|c| c.0 == ' ').count();
    let indent = if indent * 2 < width { indent } else { 0 };

    let mut lines = Vec::new();
    let mut from = 0;
    loop {
        let pad = if from == 0 { 0 } else { indent };
        let mut used = pad;
        let mut to = from;
        while to < cells.len() && (used + cells[to].1 <= width || to == from) {
            used += cells[to].1;
            to += 1;
        }
        if to < cells.len() {
            let near = from + (to - from) / 2;
            if let Some(space) = (near..to).rev().find(|&i| cells[i].0 == ' ') {
                to = space + 1;
            }
        }
        let mut line: Vec<Span> = vec![Span::raw(" ".repeat(pad))];
        for run in cells[from..to].chunk_by(|a, b| a.2 == b.2) {
            line.push(Span::styled(
                run.iter().map(|c| c.0).collect::<String>(),
                run[0].2,
            ));
        }
        lines.push(Line::from(line));
        from = to;
        if from >= cells.len() {
            return lines;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyEvent;

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn long_lines_wrap_and_lose_nothing() {
        let spans = spans(
            "  \x1b[2mgrant access\x1b[0m to /a/very/long/path/日本",
            Theme(true),
        );
        assert_eq!(spans[1].content, "grant access");
        for width in 1..40 {
            let lines = wrap(&spans, width);
            let all: String = lines.iter().map(text).collect();
            let kept = |s: &str| s.replace(' ', "");
            assert_eq!(kept(&all), kept("grantaccessto/a/very/long/path/日本"));
            assert!(
                width < 2 || lines.iter().all(|l| l.width() <= width),
                "{width}"
            );
        }
        assert_eq!(wrap(&[], 10).len(), 1);
    }

    /// The one test that opens a page: the output is shared by the process.
    #[test]
    fn only_a_question_on_screen_can_be_answered() {
        let (reply, answer) = mpsc::channel();
        let press = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let mut view = View::new("clean", Theme(true));
        *output() = Some(Output::default());
        output().as_mut().unwrap().ask = Some(Ask {
            question: "Clean: cache?".to_string(),
            yes: "delete forever".to_string(),
            no: "Cancel".to_string(),
            shortcuts: false,
            reply,
        });

        // Typed before the question was drawn.
        view.event(&press(KeyCode::Char('y')));
        view.event(&press(KeyCode::Enter));
        assert!(answer.try_recv().is_err());

        for (w, h) in [(1, 1), (20, 6), (120, 30)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| view.draw(frame)).unwrap();
        }
        // No shortcut on what cannot be undone, and enter alone is a no.
        view.event(&press(KeyCode::Char('y')));
        assert!(answer.try_recv().is_err());
        view.event(&press(KeyCode::Enter));
        assert_eq!(answer.try_recv(), Ok(false));
        *output() = None;
    }
}

//! `detox top`: memory and CPU by application, as they move.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::*;
use crate::sys::machine::Pressure;
use crate::theme::{self, BLUE, BRIGHT, GREEN, GREY, ORANGE, RED, Theme, bold, fuzzy};
use crate::tui::Screen;

enum Msg {
    Snapshot(Box<ram::Snapshot>, String),
    Quit(ram::Killed),
}

struct Top {
    theme: Theme,
    dry_run: bool,
    snapshot: Option<ram::Snapshot>,
    load: String,
    /// Processes above this one: stopping them would stop detox.
    ancestors: HashSet<u32>,
    used: Vec<f64>,
    by_cpu: bool,
    filter: String,
    /// The application in hand, by name: the order changes under it.
    picked: Option<String>,
    offset: usize,
    list: Rect,
    /// Asked about: exactly this one gets stopped, whatever moved since.
    confirm: Option<ram::Group>,
    status: Option<String>,
    tick: usize,
    tx: Sender<Msg>,
}

pub(super) fn top(ctx: &Ctx) -> bool {
    if ctx.json || !ctx.printer.interactive() {
        return memory(ctx, 15, false, false, 0);
    }
    let (tx, rx) = mpsc::channel();
    // Dropped on the way out, which is what stops the collector.
    let (_stop, stopped) = mpsc::channel::<()>();
    let feed = tx.clone();
    std::thread::spawn(move || {
        loop {
            // System processes too: the way up to this one goes through them.
            let snapshot = Box::new(ram::snapshot(true));
            if feed.send(Msg::Snapshot(snapshot, cmd_load())).is_err()
                || stopped.recv_timeout(Duration::from_secs(2)) != Err(RecvTimeoutError::Timeout)
            {
                return;
            }
        }
    });

    let mut top = Top::new(ctx.printer.colored(), ctx.dry_run, tx);
    let result = tui::Full::enter().and_then(|mut full| top.run(&mut full.screen, &rx));
    if let Err(err) = &result {
        ctx.printer.error(format!("terminal: {err}"));
    }
    result.is_ok()
}

#[cfg(target_os = "linux")]
fn cmd_load() -> String {
    let load = crate::sys::linux::read("/proc/loadavg");
    load.split(' ').next().unwrap_or_default().to_string()
}

/// Windows keeps no load average: nothing is shown rather than a zero.
#[cfg(windows)]
fn cmd_load() -> String {
    String::new()
}

#[cfg(target_os = "macos")]
fn cmd_load() -> String {
    crate::sys::cmd::sysctl("vm.loadavg")
        .and_then(|raw| {
            raw.trim_matches(['{', '}', ' '])
                .split_whitespace()
                .next()
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn cpu(group: &ram::Group) -> f64 {
    group.processes.iter().map(|p| p.cpu).sum()
}

impl Top {
    fn new(color: bool, dry_run: bool, tx: Sender<Msg>) -> Self {
        Self {
            theme: Theme(color),
            dry_run,
            snapshot: None,
            load: String::new(),
            ancestors: HashSet::new(),
            used: Vec::new(),
            by_cpu: false,
            filter: String::new(),
            picked: None,
            offset: 0,
            list: Rect::default(),
            confirm: None,
            status: None,
            tick: 0,
            tx,
        }
    }

    fn run(&mut self, screen: &mut Screen, rx: &Receiver<Msg>) -> std::io::Result<()> {
        loop {
            while let Ok(msg) = rx.try_recv() {
                self.apply(msg);
            }
            screen.draw(|frame| self.draw(frame))?;
            self.tick = self.tick.wrapping_add(1);
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            match event::read()? {
                Event::Key(key)
                    if key.kind == KeyEventKind::Press && !self.key(key.code, key.modifiers) =>
                {
                    return Ok(());
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollDown => self.step(3),
                    MouseEventKind::ScrollUp => self.step(-3),
                    MouseEventKind::Down(MouseButton::Left)
                        if self.list.contains(Position::new(mouse.column, mouse.row)) =>
                    {
                        let at = self.offset + usize::from(mouse.row - self.list.y);
                        if let Some((group, _)) = self.shown().get(at) {
                            self.picked = Some(group.name.clone());
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn apply(&mut self, msg: Msg) {
        match msg {
            Msg::Snapshot(snapshot, load) => {
                self.ancestors = ram::own_ancestors(&snapshot.groups);
                let memory = &snapshot.memory;
                if memory.total > 0 {
                    self.used.push(memory.used as f64 / memory.total as f64);
                    let extra = self.used.len().saturating_sub(240);
                    self.used.drain(..extra);
                }
                self.load = load;
                self.snapshot = Some(*snapshot);
            }
            Msg::Quit(report) => {
                let name = &report.group;
                self.status = Some(if self.dry_run {
                    format!("Dry run: {name} would be asked to quit")
                } else if report.survived.is_empty() && report.errors.is_empty() {
                    format!("✓ {name} quit, it held {}", format::size(report.bytes))
                } else {
                    format!("{name} is still running: detox kill {name} --force")
                });
            }
        }
    }

    /// Applications the filter kept, in the chosen order.
    fn shown(&self) -> Vec<(&ram::Group, Vec<usize>)> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        let mut shown: Vec<_> = snapshot
            .groups
            .iter()
            .filter(|g| !g.system)
            .filter_map(|g| fuzzy(&g.name, &self.filter).map(|marks| (g, marks)))
            .collect();
        if self.by_cpu {
            shown.sort_by(|(a, _), (b, _)| cpu(b).total_cmp(&cpu(a)));
        }
        shown
    }

    /// Where the cursor is: on the picked application, else on the first.
    fn at(&self, shown: &[(&ram::Group, Vec<usize>)]) -> usize {
        shown
            .iter()
            .position(|(g, _)| Some(&g.name) == self.picked.as_ref())
            .unwrap_or(0)
    }

    fn step(&mut self, by: isize) {
        let shown = self.shown();
        let at = self.at(&shown).saturating_add_signed(by);
        let name = shown
            .get(at.min(shown.len().saturating_sub(1)))
            .map(|(g, _)| g.name.clone());
        self.picked = name;
    }

    fn refilter(&mut self, filter: String) {
        self.filter = filter;
        self.picked = None;
        self.offset = 0;
    }

    /// Handles one key. Returns `false` to leave.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if let Some(group) = self.confirm.take() {
            if matches!(code, KeyCode::Char('y' | 'Y')) {
                self.status = Some(format!("quitting {}…", group.name));
                let (tx, dry_run) = (self.tx.clone(), self.dry_run);
                // Quitting politely takes seconds; the screen keeps moving.
                std::thread::spawn(move || tx.send(Msg::Quit(ram::quit(&group, dry_run))));
            } else {
                self.status = Some("Left running.".to_string());
            }
            return true;
        }
        self.status = None;

        let ctrl = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('c') if ctrl => return false,
            KeyCode::Char('s') if ctrl => {
                self.by_cpu = !self.by_cpu;
                self.offset = 0;
            }
            KeyCode::Char('u') if ctrl => self.refilter(String::new()),
            KeyCode::Esc if self.filter.is_empty() => return false,
            KeyCode::Esc => self.refilter(String::new()),
            KeyCode::Enter | KeyCode::Delete => {
                let shown = self.shown();
                self.confirm = shown.get(self.at(&shown)).map(|(g, _)| (*g).clone());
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
        true
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [head, _, filter, _, body, _, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(frame.area());
        // The processes only when there is room for them.
        let side = if body.width >= 100 { 40 } else { 0 };
        let [table, _, detail] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(if side > 0 { 3 } else { 0 }),
            Constraint::Length(side),
        ])
        .areas(body);
        let [columns, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(table);
        self.list = list;
        let at = self.at(&self.shown());
        self.offset = theme::scroll(self.offset, at, list.height as usize);

        self.draw_head(frame, head);
        let shown = self.shown();
        let t = self.theme;
        frame.render_widget(Paragraph::new(t.filter(&self.filter, shown.len())), filter);
        self.draw_list(frame, columns, list, &shown, at);
        if side > 0
            && let Some((group, _)) = shown.get(at)
        {
            self.draw_detail(frame, detail, group);
        }
        self.draw_foot(frame, foot);
    }

    fn draw_head(&self, frame: &mut Frame, area: Rect) {
        let t = self.theme;
        let Some(snapshot) = &self.snapshot else {
            let wait = format!("{} reading processes", theme::spinner(self.tick));
            let lines = vec![Line::from(t.title("top")), Line::styled(wait, t.fg(GREY))];
            frame.render_widget(Paragraph::new(lines), area);
            return;
        };
        let memory = &snapshot.memory;
        let (word, color) = match memory.pressure {
            Pressure::Normal => ("normal", GREEN),
            Pressure::Warn => ("high", ORANGE),
            Pressure::Critical => ("critical", RED),
            Pressure::Unknown => ("unknown", GREY),
        };
        let grey = |text: String| Span::styled(text, t.fg(GREY));
        let line = Line::from(vec![
            Span::styled(format::size(memory.used), bold()),
            grey(format!(
                " used of {}   pressure ",
                format::size(memory.total)
            )),
            Span::styled(word, bold().patch(t.fg(color))),
            grey("   swap ".to_string()),
            Span::styled(format::size(snapshot.swap.used), bold()),
            grey(if self.load.is_empty() { "" } else { "   load " }.to_string()),
            Span::styled(self.load.clone(), bold()),
        ]);
        frame.render_widget(Paragraph::new(vec![Line::from(t.title("top")), line]), area);
        let chart: Vec<Line> = theme::dots(&self.used, (area.width as usize / 3).min(40), 2)
            .into_iter()
            .map(|row| Line::styled(row, t.fg(color)))
            .collect();
        frame.render_widget(Paragraph::new(chart).alignment(Alignment::Right), area);
    }

    fn draw_list(
        &self,
        frame: &mut Frame,
        columns: Rect,
        list: Rect,
        shown: &[(&ram::Group, Vec<usize>)],
        at: usize,
    ) {
        const RIGHT: usize = 10 + 2 + 14 + 9;
        let t = self.theme;
        let width = (list.width as usize).saturating_sub(RIGHT + 2);
        let on = |yes: bool| if yes { bold() } else { t.fg(GREY) };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("  {:<width$}", "application"), t.fg(GREY)),
                Span::styled(format!("{:>10}  ", "memory"), on(!self.by_cpu)),
                Span::raw(" ".repeat(14)),
                Span::styled(format!("{:>9}", "cpu"), on(self.by_cpu)),
            ])),
            columns,
        );
        if shown.is_empty() && self.snapshot.is_some() {
            let note = Line::styled("  no application matches", t.fg(GREY));
            frame.render_widget(Paragraph::new(note), list);
            return;
        }

        // The bar follows the column the list is sorted by.
        let weight = |g: &ram::Group| if self.by_cpu { cpu(g) } else { g.bytes as f64 };
        let biggest = shown.iter().map(|(g, _)| weight(g)).fold(1.0, f64::max);
        let lines: Vec<Line> = shown
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(list.height as usize)
            .map(|(i, (group, marks))| {
                let here = i == at;
                let base = if here { bold() } else { Style::new() };
                let mut spans = vec![Span::styled(if here { "▌ " } else { "  " }, t.fg(BLUE))];
                spans.extend(t.lit(&group.name, marks, width, base));
                spans.push(Span::styled(
                    format!("{:>10}  ", format::size(group.bytes)),
                    t.fg(BRIGHT),
                ));
                spans.extend(t.bar(Some(weight(group) / biggest), 14, BLUE));
                let load = cpu(group);
                let color = match load {
                    80.0.. => RED,
                    25.0.. => ORANGE,
                    _ => GREY,
                };
                spans.push(Span::styled(format!("{load:>8.1}%"), t.fg(color)));
                Line::from(spans).style(t.picked(here))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), list);
    }

    fn draw_detail(&self, frame: &mut Frame, area: Rect, group: &ram::Group) {
        let t = self.theme;
        let width = area.width as usize;
        let count = group.processes.len();
        let mut lines = vec![
            Line::styled(
                format::truncate(&group.name, width),
                bold().patch(t.fg(BLUE)),
            ),
            Line::styled(
                format!(
                    "{count} process{}{}",
                    if count == 1 { "" } else { "es" },
                    if group.autostart {
                        " · starts at login"
                    } else {
                        ""
                    }
                ),
                t.fg(GREY),
            ),
            Line::raw(""),
        ];
        let name = width.saturating_sub(10 + 8);
        lines.extend(group.processes.iter().map(|p| {
            Line::from(vec![
                Span::raw(format!("{:<name$}", format::truncate(&p.name, name))),
                Span::styled(format!("{:>8}", p.pid), t.fg(GREY)),
                Span::styled(format!("{:>10}", format::size(p.bytes)), t.fg(BRIGHT)),
            ])
        }));
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn draw_foot(&self, frame: &mut Frame, area: Rect) {
        let t = self.theme;
        let line = if let Some(group) = &self.confirm {
            let ours = group
                .processes
                .iter()
                .any(|p| self.ancestors.contains(&p.pid));
            Line::from(vec![
                Span::styled(
                    format!(
                        "Quit {} ({})?{}{} ",
                        group.name,
                        format::size(group.bytes),
                        if ours { " It runs this terminal." } else { "" },
                        if self.dry_run { " (dry run)" } else { "" }
                    ),
                    bold().patch(t.fg(if ours { RED } else { ORANGE })),
                ),
                Span::styled("y / n", t.fg(GREY)),
            ])
        } else if let Some(status) = &self.status {
            Line::raw(status.clone())
        } else {
            Line::from(t.keys(&[
                ("enter", "quit the app"),
                ("type", "filter"),
                ("^S", if self.by_cpu { "by memory" } else { "by cpu" }),
                (
                    "esc",
                    if self.filter.is_empty() {
                        "leave"
                    } else {
                        "clear filter"
                    },
                ),
            ]))
        };
        frame.render_widget(Paragraph::new(line), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn group(name: &str, bytes: u64, cpu: f64) -> ram::Group {
        ram::Group {
            name: name.to_string(),
            bundle: None,
            bytes,
            system: name == "launchd",
            autostart: false,
            agents: Vec::new(),
            processes: vec![ram::Process {
                pid: 999_999,
                ppid: 1,
                user: String::new(),
                name: name.to_string(),
                path: String::new(),
                bytes,
                cpu,
                elapsed: String::new(),
                args: None,
            }],
        }
    }

    fn feed(top: &mut Top, groups: Vec<ram::Group>) {
        let snapshot = ram::Snapshot {
            memory: Default::default(),
            swap: Default::default(),
            free_percent: None,
            groups,
            hidden_groups: 0,
            hidden_bytes: 0,
        };
        top.apply(Msg::Snapshot(Box::new(snapshot), "1.0".to_string()));
    }

    #[test]
    fn the_cursor_and_the_question_stay_on_their_application() {
        let mut top = Top::new(true, true, mpsc::channel().0);
        let old = vec![
            group("launchd", 99, 0.0),
            group("Big", 50, 1.0),
            group("Busy", 10, 90.0),
        ];
        feed(&mut top, old);
        // macOS itself is not something one quits from here.
        assert_eq!(top.shown().len(), 2);
        top.key(KeyCode::Down, KeyModifiers::NONE);
        top.key(KeyCode::Enter, KeyModifiers::NONE);
        feed(
            &mut top,
            vec![group("Busy", 80, 90.0), group("Big", 50, 1.0)],
        );
        assert_eq!(top.picked.as_deref(), Some("Busy"));
        assert_eq!(top.confirm.as_ref().unwrap().name, "Busy");
        // Any key but `y` leaves it running.
        assert!(top.key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(top.confirm.is_none());

        for (w, h) in [(1, 1), (40, 10), (140, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| top.draw(frame)).unwrap();
        }
    }
}

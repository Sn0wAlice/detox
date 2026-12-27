//! What `detox` alone opens: the machine's vital signs on top, every task on
//! the left, and on the right what the task in hand would be looking at.
//!
//! Picking a task leaves the screen, so its output lands in the scrollback;
//! the menu comes back where it was.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use super::*;
use crate::sys::machine::{Disk, Memory, Pressure, Swap};
use crate::task::health::{Finding, Level};
use crate::task::watch;
use crate::theme::{self, BLUE, BRIGHT, FAINT, GREEN, GREY, ORANGE, RED, Theme, bold, fuzzy};
use crate::tui::Screen;

/// What the right pane shows for a task.
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Findings,
    Apps,
    DevTools,
    Targets,
    Runs,
    Watchdog,
    None,
}

struct Task {
    section: &'static str,
    name: &'static str,
    what: &'static str,
    args: &'static [&'static str],
    panel: Panel,
}

const fn task(
    section: &'static str,
    name: &'static str,
    what: &'static str,
    args: &'static [&'static str],
    panel: Panel,
) -> Task {
    Task {
        section,
        name,
        what,
        args,
        panel,
    }
}

/// How far back the journal chart goes.
const DAYS: usize = 30;

const NOW: &str = "Right now";
const SPACE: &str = "Disk space";
const STARTUP: &str = "Startup";
const BACK: &str = "Journal";
const SYSTEM: &str = "System";

/// Each system shows what it can do, and nothing else.
#[cfg(windows)]
#[rustfmt::skip]
const TASKS: &[Task] = &[
    task(NOW, "Doctor", "What is wrong right now, and the fix for each.", &["doctor"], Panel::Findings),
    task(NOW, "Live view", "Memory and CPU by application, as they move.", &["top"], Panel::Apps),
    task(NOW, "Quit apps", "Tick the memory hogs: they get to save first.", &["ram", "--quit"], Panel::Apps),
    task(NOW, "Developer tools", "Language servers and dev servers left running.", &["ram", "--dev"], Panel::DevTools),
    task(NOW, "Memory", "What is using the RAM, as a report.", &["ram"], Panel::Apps),
    task(NOW, "Overview", "Disk, memory, and what can be reclaimed.", &["info"], Panel::None),
    task(SPACE, "Clean", "Pick the targets to clean.", &["clean"], Panel::Targets),
    task(SPACE, "Storage", "What fills the disk: browse it, recycle what you pick.", &["storage"], Panel::None),
    task(SPACE, "Scan", "Measure every target, delete nothing.", &["scan", "all"], Panel::Targets),
    task(SPACE, "Build residue", "node_modules, target/, .venv… per project.", &["files", "clean"], Panel::None),
    task(SPACE, "Old downloads", "Installers nobody opened in 6 months.", &["files", "downloads", "--clean"], Panel::None),
    task(SPACE, "Large files", "The biggest files in your profile.", &["files", "large"], Panel::None),
    task(SPACE, "Applications", "Installed applications, by size.", &["apps"], Panel::None),
    task(SPACE, "App leftovers", "Data of Store applications that are gone.", &["orphans", "--clean"], Panel::None),
    task(BACK, "History", "What detox did, and when.", &["history"], Panel::Runs),
    task(BACK, "Undo", "Put back what the last run moved to the bin.", &["undo"], Panel::Runs),
    task(STARTUP, "Login items", "Programs that open with your session.", &["agents", "login"], Panel::None),
    task(STARTUP, "Disable agents", "Stop third-party programs from starting.", &["agents", "disable"], Panel::None),
    task(STARTUP, "Enable agents", "Let them start again.", &["agents", "enable"], Panel::None),
    task(STARTUP, "Watchdog", "A notification before the disk or memory runs out.", &["watch"], Panel::Watchdog),
    task(SYSTEM, "Flush DNS cache", "Forget resolved names.", &["sys", "dns"], Panel::None),
    task(SYSTEM, "Windows updates", "List them, install nothing.", &["sys", "updates"], Panel::None),
];

#[cfg(target_os = "macos")]
#[rustfmt::skip]
const TASKS: &[Task] = &[
    task(NOW, "Doctor", "What is wrong right now, and the fix for each.", &["doctor"], Panel::Findings),
    task(NOW, "Live view", "Memory and CPU by application, as they move.", &["top"], Panel::Apps),
    task(NOW, "Quit apps", "Tick the memory hogs: they get to save first.", &["ram", "--quit"], Panel::Apps),
    task(NOW, "Developer tools", "Language servers and dev servers left running.", &["ram", "--dev"], Panel::DevTools),
    task(NOW, "Memory", "What is using the RAM, as a report.", &["ram"], Panel::Apps),
    task(NOW, "Overview", "Disk, memory, and what can be reclaimed.", &["info"], Panel::None),
    task(SPACE, "Clean", "Pick the targets to clean.", &["clean"], Panel::Targets),
    task(SPACE, "Storage", "What fills the disk: browse it, trash what you pick.", &["storage"], Panel::None),
    task(SPACE, "Scan", "Measure every target, delete nothing.", &["scan", "all"], Panel::Targets),
    task(SPACE, "Build residue", "node_modules, target/, .venv… per project.", &["files", "clean"], Panel::None),
    task(SPACE, "Old downloads", "Installers nobody opened in 6 months.", &["files", "downloads", "--clean"], Panel::None),
    task(SPACE, "Large files", "The biggest files in your home.", &["files", "large"], Panel::None),
    task(SPACE, "Applications", "Installed applications, by size.", &["apps"], Panel::None),
    task(SPACE, "App leftovers", "Files of applications that are gone.", &["orphans", "--clean"], Panel::None),
    task(BACK, "History", "What detox did, and when.", &["history"], Panel::Runs),
    task(BACK, "Undo", "Put back what the last run moved to the trash.", &["undo"], Panel::Runs),
    task(STARTUP, "Login items", "Applications that open with your session.", &["agents", "login"], Panel::None),
    task(STARTUP, "Disable agents", "Stop third-party agents from starting.", &["agents", "disable"], Panel::None),
    task(STARTUP, "Enable agents", "Let them start again.", &["agents", "enable"], Panel::None),
    task(STARTUP, "Watchdog", "A notification before the disk or memory runs out.", &["watch"], Panel::Watchdog),
    task(SYSTEM, "Flush DNS cache", "Forget resolved names. Asks for sudo.", &["sys", "dns"], Panel::None),
    task(SYSTEM, "Rebuild Spotlight", "Index the disk again. Asks for sudo.", &["sys", "spotlight"], Panel::None),
    task(SYSTEM, "Free memory", "Purge inactive memory. Asks for sudo.", &["sys", "memory"], Panel::None),
    task(SYSTEM, "Purge snapshots", "Local Time Machine snapshots only.", &["sys", "snapshots"], Panel::None),
    task(SYSTEM, "Exclude builds", "Keep target, node_modules… out of Time Machine.", &["sys", "exclude-builds"], Panel::None),
    task(SYSTEM, "Prune simulators", "Devices whose runtime is gone.", &["sys", "simulators"], Panel::None),
    task(SYSTEM, "macOS updates", "List them, install nothing.", &["sys", "updates"], Panel::None),
];

#[cfg(target_os = "linux")]
#[rustfmt::skip]
const TASKS: &[Task] = &[
    task(NOW, "Doctor", "What is wrong right now, and the fix for each.", &["doctor"], Panel::Findings),
    task(NOW, "Live view", "Memory and CPU by application, as they move.", &["top"], Panel::Apps),
    task(NOW, "Quit apps", "Tick the memory hogs: they get to save first.", &["ram", "--quit"], Panel::Apps),
    task(NOW, "Developer tools", "Language servers and dev servers left running.", &["ram", "--dev"], Panel::DevTools),
    task(NOW, "Memory", "What is using the RAM, as a report.", &["ram"], Panel::Apps),
    task(NOW, "Overview", "Disk, memory, and what can be reclaimed.", &["info"], Panel::None),
    task(SPACE, "Clean", "Pick the targets to clean.", &["clean"], Panel::Targets),
    task(SPACE, "Storage", "What fills the disk: browse it, trash what you pick.", &["storage"], Panel::None),
    task(SPACE, "Scan", "Measure every target, delete nothing.", &["scan", "all"], Panel::Targets),
    task(SPACE, "Build residue", "node_modules, target/, .venv… per project.", &["files", "clean"], Panel::None),
    task(SPACE, "Old downloads", "Installers nobody opened in 6 months.", &["files", "downloads", "--clean"], Panel::None),
    task(SPACE, "Large files", "The biggest files in your home.", &["files", "large"], Panel::None),
    task(SPACE, "Applications", "Installed applications, by size.", &["apps"], Panel::None),
    task(SPACE, "App leftovers", "Data of Flatpak and Snap applications that are gone.", &["orphans", "--clean"], Panel::None),
    task(BACK, "History", "What detox did, and when.", &["history"], Panel::Runs),
    task(BACK, "Undo", "Put back what the last run moved to the trash.", &["undo"], Panel::Runs),
    task(STARTUP, "Login items", "Applications that open with your session.", &["agents", "login"], Panel::None),
    task(STARTUP, "Disable agents", "Stop systemd units you added from starting.", &["agents", "disable"], Panel::None),
    task(STARTUP, "Enable agents", "Let them start again.", &["agents", "enable"], Panel::None),
    task(STARTUP, "Watchdog", "A notification before the disk or memory runs out.", &["watch"], Panel::Watchdog),
    task(SYSTEM, "Flush DNS cache", "Forget resolved names. Asks for sudo.", &["sys", "dns"], Panel::None),
    task(SYSTEM, "Free memory", "Drop the files kept in memory. Asks for sudo.", &["sys", "memory"], Panel::None),
    task(SYSTEM, "Updates", "List them, install nothing.", &["sys", "updates"], Panel::None),
];

enum Msg {
    Vitals(Memory, Swap, Option<Disk>),
    Health(Box<Health>),
}

struct Health {
    machine: Machine,
    groups: Vec<ram::Group>,
    dev: Vec<ram::DevProcess>,
    findings: Vec<Finding>,
}

/// A line of the menu: a section title, or a task and what matched in it.
enum Entry {
    Section(&'static str),
    Task(usize, Vec<usize>),
}

/// Kept from one task to the next, so coming back shows figures at once.
pub(super) struct Home {
    theme: Theme,
    dry_run: bool,
    vitals: Option<(Memory, Swap, Option<Disk>)>,
    used: Vec<f64>,
    health: Option<Health>,
    totals: Vec<(&'static str, Option<u64>)>,
    runs: Vec<(String, String, String, String)>,
    /// Bytes removed on each of the last `DAYS` days, today last.
    days: Vec<u64>,
    watchdog: bool,
    filter: String,
    /// Index in `TASKS`.
    at: usize,
    offset: usize,
    hits: Vec<(Rect, usize)>,
    tick: usize,
}

impl Home {
    pub fn new(ctx: &Ctx) -> Self {
        Self {
            theme: Theme(ctx.printer.colored()),
            dry_run: ctx.dry_run,
            vitals: None,
            used: Vec::new(),
            health: None,
            totals: Vec::new(),
            runs: Vec::new(),
            days: vec![0; DAYS],
            watchdog: false,
            filter: String::new(),
            at: 0,
            offset: 0,
            hits: Vec::new(),
            tick: 0,
        }
    }

    /// Shows the screen until a task is picked. `None` means leaving.
    pub fn pick(&mut self) -> std::io::Result<Option<Vec<&'static str>>> {
        self.refilter(String::new());
        self.reload();
        let (tx, rx) = mpsc::channel();
        // Dropped on the way out, which is what stops the collector.
        let (_stop, stopped) = mpsc::channel();
        std::thread::spawn(move || collect(&tx, &stopped));

        let mut full = tui::Full::enter()?;
        let chosen = self.run(&mut full.screen, &rx)?;
        Ok(chosen.map(|i| match TASKS[i].name {
            "Watchdog" => vec!["watch", if self.watchdog { "off" } else { "on" }],
            _ => TASKS[i].args.to_vec(),
        }))
    }

    /// What the last task may have changed.
    fn reload(&mut self) {
        let totals = sizes::load_totals();
        self.totals = Target::EVERY
            .iter()
            .map(|t| (t.label(), totals.get(t.slug()).copied()))
            .collect();
        self.totals.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
        let runs = journal::list();
        // What the run moved or freed, the way `history` counts it.
        let size = |run: &journal::Run| {
            if run.trashed > 0 {
                run.trashed
            } else {
                run.freed
            }
        };
        let today = format::day(format::epoch_now());
        self.days = vec![0; DAYS];
        for run in &runs {
            if let Ok(ago) = usize::try_from(today - format::day(run.epoch))
                && ago < DAYS
            {
                self.days[DAYS - 1 - ago] += size(run);
            }
        }
        self.runs = runs
            .iter()
            .take(30)
            .map(|run| {
                (
                    format::datetime(run.epoch),
                    format::size(size(run)),
                    run.command.clone(),
                    undo_state(run),
                )
            })
            .collect();
        self.watchdog = watch::installed();
    }

    fn run(&mut self, screen: &mut Screen, rx: &Receiver<Msg>) -> std::io::Result<Option<usize>> {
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
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    match self.key(key.code, key.modifiers) {
                        Step::Stay => {}
                        Step::Leave => return Ok(None),
                        Step::Open => return Ok(Some(self.at)),
                    }
                }
                Event::Mouse(mouse) if self.mouse(mouse) => return Ok(Some(self.at)),
                _ => {}
            }
        }
    }

    fn apply(&mut self, msg: Msg) {
        match msg {
            Msg::Vitals(memory, swap, disk) => {
                if memory.total > 0 {
                    self.used.push(memory.used as f64 / memory.total as f64);
                    let extra = self.used.len().saturating_sub(120);
                    self.used.drain(..extra);
                }
                self.vitals = Some((memory, swap, disk));
            }
            Msg::Health(health) => self.health = Some(*health),
        }
    }

    // ── input ──────────────────────────────────────────────────────────────

    /// The tasks the filter kept, under their sections.
    fn entries(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut section = "";
        for (i, task) in TASKS.iter().enumerate() {
            let Some(marks) = fuzzy(task.name, &self.filter) else {
                continue;
            };
            if task.section != section {
                section = task.section;
                out.push(Entry::Section(section));
            }
            out.push(Entry::Task(i, marks));
        }
        out
    }

    fn shown(&self) -> Vec<usize> {
        self.entries()
            .iter()
            .filter_map(|entry| match entry {
                Entry::Task(i, _) => Some(*i),
                Entry::Section(_) => None,
            })
            .collect()
    }

    fn step(&mut self, by: isize) {
        let shown = self.shown();
        if let Some(pos) = shown.iter().position(|&i| i == self.at) {
            self.at = shown[pos.saturating_add_signed(by).min(shown.len() - 1)];
        }
    }

    /// Jumps to the first task of the next (or previous) section.
    fn section(&mut self, forward: bool) {
        let shown = self.shown();
        let here = TASKS[self.at].section;
        let mut heads: Vec<usize> = Vec::new();
        for i in shown {
            if heads
                .last()
                .is_none_or(|&h| TASKS[h].section != TASKS[i].section)
            {
                heads.push(i);
            }
        }
        if let Some(pos) = heads.iter().position(|&h| TASKS[h].section == here) {
            let by = if forward { 1 } else { heads.len() - 1 };
            self.at = heads[(pos + by) % heads.len()];
        }
    }

    fn refilter(&mut self, filter: String) {
        self.filter = filter;
        self.offset = 0;
        let shown = self.shown();
        // `dns` means Flush DNS, not the letters scattered in "Old downloads".
        let word = self.filter.to_lowercase();
        let exact = |i: &usize| TASKS[*i].name.to_lowercase().contains(&word);
        let best = shown.iter().find(|i| exact(i)).or(shown.first());
        if !(shown.contains(&self.at) && exact(&self.at))
            && let Some(&best) = best
        {
            self.at = best;
        }
    }

    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> Step {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('c' | 'd') if ctrl => return Step::Leave,
            KeyCode::Char('u') if ctrl => self.refilter(String::new()),
            KeyCode::Esc if self.filter.is_empty() => return Step::Leave,
            KeyCode::Esc => self.refilter(String::new()),
            // With nothing left to pick, the task in hand is not on screen.
            KeyCode::Enter | KeyCode::Right if self.shown().contains(&self.at) => {
                return Step::Open;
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
            KeyCode::Down => self.step(1),
            KeyCode::PageUp | KeyCode::BackTab => self.section(false),
            KeyCode::PageDown | KeyCode::Tab => self.section(true),
            KeyCode::Home => self.step(-isize::MAX),
            KeyCode::End => self.step(isize::MAX),
            _ => {}
        }
        Step::Stay
    }

    /// Returns `true` when a click opens the task already in hand.
    fn mouse(&mut self, mouse: MouseEvent) -> bool {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.step(1),
            MouseEventKind::ScrollUp => self.step(-1),
            MouseEventKind::Down(MouseButton::Left) => {
                let at = Position::new(mouse.column, mouse.row);
                if let Some((_, i)) = self.hits.iter().find(|(rect, _)| rect.contains(at)) {
                    let again = self.at == *i;
                    self.at = *i;
                    return again;
                }
            }
            _ => {}
        }
        false
    }

    // ── drawing ────────────────────────────────────────────────────────────

    fn draw(&mut self, frame: &mut Frame) {
        let [head, vitals, body, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(6),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(frame.area());
        let [left, right] =
            Layout::horizontal([Constraint::Length(30), Constraint::Fill(1)]).areas(body);

        self.draw_head(frame, head);
        self.draw_vitals(frame, vitals);
        self.draw_menu(frame, left);
        self.draw_panel(frame, right);
        let keys = self.theme.keys(&[
            ("enter", "run"),
            ("type", "filter"),
            ("tab", "next section"),
            (
                "esc",
                if self.filter.is_empty() {
                    "quit"
                } else {
                    "clear filter"
                },
            ),
        ]);
        frame.render_widget(Paragraph::new(Line::from(keys)), foot);
    }

    fn draw_head(&self, frame: &mut Frame, area: Rect) {
        let t = self.theme;
        let mut title = t.title(env!("CARGO_PKG_VERSION"));
        if self.dry_run {
            title.push(Span::styled(
                "  dry run: nothing will change",
                bold().patch(t.fg(ORANGE)),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(title)), area);

        let verdict = match &self.health {
            None => Line::styled(
                format!("{} examining", theme::spinner(self.tick)),
                t.fg(GREY),
            ),
            Some(h) => match h.findings.iter().filter(|f| f.level != Level::Info).count() {
                0 => Line::styled("✓ nothing to worry about", t.fg(GREEN)),
                n => {
                    let bad = h.findings.iter().any(|f| f.level == Level::Bad);
                    Line::styled(
                        format!("● {n} thing{} to look at", if n == 1 { "" } else { "s" }),
                        bold().patch(t.fg(if bad { RED } else { ORANGE })),
                    )
                }
            },
        };
        frame.render_widget(Paragraph::new(verdict).alignment(Alignment::Right), area);
    }

    fn draw_vitals(&self, frame: &mut Frame, area: Rect) {
        let t = self.theme;
        let Some((memory, swap, disk)) = &self.vitals else {
            let line = format!("{} reading the machine", theme::spinner(self.tick));
            frame.render_widget(Paragraph::new(Line::styled(line, t.fg(GREY))), area);
            return;
        };
        let cards: [Rect; 3] = Layout::horizontal([Constraint::Fill(1); 3]).areas(area);
        // Borders and padding take two cells on each side.
        let width = (cards[0].width as usize).saturating_sub(4);

        let figures = |used: u64, total: u64| {
            let whole = format!(" of {}", format::size(total));
            // Too narrow for both figures: a cut one would be a wrong one.
            let fits = format::size(used).len() + whole.len() <= width;
            Line::from(vec![
                Span::styled(format::size(used), bold()),
                Span::styled(if fits { whole } else { String::new() }, t.fg(GREY)),
            ])
        };
        let gauge = |used: u64, total: u64, color: u8, note: String| {
            let share = used as f64 / total.max(1) as f64;
            let mut lines = vec![figures(used, total)];
            lines.extend(t.squares(share, width, 2, color));
            lines.push(Line::styled(note, t.fg(GREY)));
            lines
        };
        let grey = |text: String| Line::styled(text, t.fg(GREY));

        let disk = match disk {
            Some(d) => gauge(
                d.used,
                d.total,
                theme::level(u64::from(d.used_percent)),
                format!("{} free", format::size(d.free)),
            ),
            None => vec![grey("disk size unavailable".to_string())],
        };

        // The kernel's verdict, not the percentage: full memory is normal.
        let (word, color) = match memory.pressure {
            Pressure::Normal => ("normal", GREEN),
            Pressure::Warn => ("high", ORANGE),
            Pressure::Critical => ("critical", RED),
            Pressure::Unknown => ("unknown", GREY),
        };
        let mut chart = vec![figures(memory.used, memory.total)];
        chart.extend(
            theme::dots(&self.used, width, 2)
                .into_iter()
                .map(|row| Line::styled(row, t.fg(color))),
        );
        chart.push(if cfg!(windows) {
            grey(format!("{} available", format::size(memory.free)))
        } else {
            Line::from(vec![
                Span::styled("pressure ", t.fg(GREY)),
                Span::styled(word, t.fg(color)),
            ])
        });

        let up = match &self.health {
            None => String::new(),
            Some(h) => {
                let battery = h.machine.battery.as_ref().map_or(String::new(), |b| {
                    format!(
                        " · battery {}%{}",
                        b.charge_percent,
                        if b.plugged { " ⚡" } else { "" }
                    )
                });
                format!("up {}d{battery}", h.machine.uptime_days)
            }
        };
        let swap = match (swap.used * 100).checked_div(swap.total) {
            None => vec![
                grey("none in use".to_string()),
                Line::raw(""),
                Line::raw(""),
                grey(up),
            ],
            Some(percent) => gauge(swap.used, swap.total, theme::level(percent), up),
        };

        let paging = if cfg!(windows) { "page file" } else { "swap" };
        let named = [("disk", disk), ("memory", chart), (paging, swap)];
        for ((name, lines), card) in named.into_iter().zip(cards) {
            let title = Line::styled(format!(" {name} "), t.fg(GREY));
            frame.render_widget(Paragraph::new(lines).block(t.card(title)), card);
        }
    }

    fn draw_menu(&mut self, frame: &mut Frame, area: Rect) {
        let t = self.theme;
        let card = t.card(Line::styled(" tasks ", t.fg(GREY)));
        let inner = card.inner(area);
        frame.render_widget(card, area);
        let area = inner;
        let [top, _, list] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(area);
        let entries = self.entries();
        let count = self.shown().len();
        frame.render_widget(Paragraph::new(t.filter(&self.filter, count)), top);

        let at = entries
            .iter()
            .position(|e| matches!(e, Entry::Task(i, _) if *i == self.at))
            .unwrap_or(0);
        // The section title comes along with its first task.
        let first = matches!(entries.get(at.wrapping_sub(1)), Some(Entry::Section(_)));
        self.offset = theme::scroll(self.offset, at, list.height as usize);
        self.offset = self.offset.min(at - usize::from(first));

        self.hits.clear();
        let mut lines = Vec::new();
        let height = list.height as usize;
        for (row, entry) in entries.iter().skip(self.offset).take(height).enumerate() {
            lines.push(match entry {
                Entry::Section(name) => Line::styled(*name, t.fg(GREY)),
                Entry::Task(i, marks) => {
                    self.hits.push((theme::row_of(list, row), *i));
                    let here = *i == self.at;
                    let base = if here { bold() } else { Style::new() };
                    let mut spans = vec![Span::styled(if here { "▌ " } else { "  " }, t.fg(BLUE))];
                    let width = (list.width as usize).saturating_sub(2);
                    spans.extend(t.lit(TASKS[*i].name, marks, width, base));
                    Line::from(spans).style(t.picked(here))
                }
            });
        }
        frame.render_widget(Paragraph::new(lines), list);
    }

    fn draw_panel(&self, frame: &mut Frame, area: Rect) {
        if self.shown().is_empty() {
            return;
        }
        let t = self.theme;
        let task = &TASKS[self.at];
        let title = format!(" {} ", task.name);
        let card = t.card(Line::styled(title, bold().patch(t.fg(BLUE))));
        let inner = card.inner(area);
        frame.render_widget(card, area);
        let width = inner.width as usize;
        let [top, body] =
            Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(inner);
        let args = if task.panel == Panel::Watchdog {
            format!("watch {}", if self.watchdog { "off" } else { "on" })
        } else {
            task.args.join(" ")
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw(task.what),
                Line::styled(format!("$ detox {args}"), t.fg(FAINT + 4)),
            ]),
            top,
        );

        let waiting = || {
            vec![Line::styled(
                format!("{} looking", theme::spinner(self.tick)),
                t.fg(GREY),
            )]
        };
        let lines = match (task.panel, &self.health) {
            (Panel::None, _) => Vec::new(),
            (Panel::Findings, Some(h)) => self.findings(h),
            (Panel::Apps, Some(h)) => self.weights(
                width,
                h.groups
                    .iter()
                    .filter(|g| !g.system)
                    .map(|g| (g.name.as_str(), Some(g.bytes))),
            ),
            (Panel::DevTools, Some(h)) if h.dev.is_empty() => {
                vec![Line::styled("none running", t.fg(GREY))]
            }
            (Panel::DevTools, Some(h)) => {
                self.weights(width, h.dev.iter().map(|d| (d.what, Some(d.process.bytes))))
            }
            (Panel::Findings | Panel::Apps | Panel::DevTools, None) => waiting(),
            (Panel::Targets, _) if self.totals.iter().all(|(_, b)| b.is_none()) => {
                vec![Line::styled(
                    "nothing measured in the last day: Scan fills this in",
                    t.fg(GREY),
                )]
            }
            (Panel::Targets, _) => {
                let mut lines = vec![
                    Line::styled("as last measured, less than a day ago", t.fg(GREY)),
                    Line::raw(""),
                ];
                lines.extend(self.weights(width, self.totals.iter().copied()));
                lines
            }
            (Panel::Runs, _) if self.runs.is_empty() => {
                vec![Line::styled("nothing has been removed yet", t.fg(GREY))]
            }
            (Panel::Runs, _) => {
                let mut lines = self.activity(width);
                lines.extend(self.runs.iter().map(|(when, size, command, state)| {
                    let color = if state == "undoable" { GREEN } else { GREY };
                    Line::from(vec![
                        Span::styled(format!("{when}  "), t.fg(GREY)),
                        Span::styled(format!("{size:>9}  "), t.fg(BRIGHT)),
                        Span::styled(format!("{state:<13}  "), t.fg(color)),
                        Span::raw(command.clone()),
                    ])
                }));
                lines
            }
            (Panel::Watchdog, _) => vec![if self.watchdog {
                Line::styled("● on, checks every 15 min", t.fg(GREEN))
            } else {
                Line::styled("○ off", t.fg(GREY))
            }],
        };
        let mut panel = Paragraph::new(lines);
        if task.panel == Panel::Findings {
            panel = panel.wrap(Wrap { trim: false });
        }
        frame.render_widget(panel, body);
    }

    /// What was removed day by day.
    fn activity(&self, width: usize) -> Vec<Line<'static>> {
        let t = self.theme;
        // Narrower screens go back less far, and say so.
        let bar = if width >= DAYS * 3 { 2 } else { 1 };
        let count = DAYS.min(width / (bar + 1));
        let days = &self.days[DAYS - count..];
        let peak = days.iter().copied().max().unwrap_or(0);
        if peak == 0 || count < 10 {
            return Vec::new();
        }
        let mut lines: Vec<Line> = theme::columns(days, bar, 4)
            .into_iter()
            .map(|row| Line::styled(row, t.fg(ORANGE)))
            .collect();
        let edge = format!("{count} days");
        let gap = (count * (bar + 1)).saturating_sub(edge.len() + "today".len() + 1);
        lines.push(Line::styled(
            format!("{edge}{}today", " ".repeat(gap)),
            t.fg(GREY),
        ));
        lines.push(Line::from(vec![
            Span::styled(format::size(days.iter().sum()), bold()),
            Span::styled(
                format!(" removed, {} at most in a day", format::size(peak)),
                t.fg(GREY),
            ),
        ]));
        lines.push(Line::raw(""));
        lines
    }

    fn findings(&self, health: &Health) -> Vec<Line<'static>> {
        let t = self.theme;
        if health.findings.is_empty() {
            return vec![Line::styled("✓ nothing to worry about", t.fg(GREEN))];
        }
        let mut lines = Vec::new();
        for finding in &health.findings {
            let (mark, color) = match finding.level {
                Level::Bad => ("✗ ", RED),
                Level::Warn => ("! ", ORANGE),
                Level::Info => ("· ", GREY),
            };
            lines.push(Line::from(vec![
                Span::styled(mark, bold().patch(t.fg(color))),
                Span::raw(finding.text.clone()),
            ]));
            if let Some(fix) = &finding.fix {
                lines.push(Line::styled(format!("  → {fix}"), t.fg(GREY)));
            }
        }
        lines
    }

    /// Names, sizes and bars. What was not measured says so: it is not zero.
    fn weights<'a>(
        &self,
        width: usize,
        rows: impl Iterator<Item = (&'a str, Option<u64>)>,
    ) -> Vec<Line<'static>> {
        let t = self.theme;
        let rows: Vec<_> = rows.take(40).collect();
        let biggest = rows
            .iter()
            .filter_map(|(_, b)| *b)
            .max()
            .unwrap_or(0)
            .max(1);
        let bar = width.saturating_sub(28 + 14).min(30);
        rows.into_iter()
            .map(|(name, bytes)| {
                let size = bytes.map_or_else(|| "not measured".to_string(), format::size);
                let mut spans = vec![
                    Span::raw(format!("{:<26}", format::truncate(name, 26))),
                    Span::styled(
                        format!("{size:>13} "),
                        t.fg(if bytes.is_some() { BRIGHT } else { FAINT + 4 }),
                    ),
                ];
                if let Some(bytes) = bytes {
                    spans.extend(t.bar(Some(bytes as f64 / biggest as f64), bar, BLUE));
                }
                Line::from(spans)
            })
            .collect()
    }
}

enum Step {
    Stay,
    Leave,
    Open,
}

/// Reads the vital signs every two seconds, until the other end of `stopped`
/// goes away. A second thread looks deeper, every ten: it takes seconds, and
/// the figures should not freeze meanwhile.
fn collect(tx: &Sender<Msg>, stopped: &Receiver<()>) {
    std::thread::scope(|scope| {
        let (_stop, deep_stopped) = mpsc::channel::<()>();
        let deep = tx.clone();
        scope.spawn(move || {
            loop {
                let machine = Machine::collect();
                let snapshot = ram::snapshot(false);
                let dev = ram::dev_processes();
                let findings = health::check(&machine, &snapshot, &dev);
                let health = Health {
                    machine,
                    groups: snapshot.groups,
                    dev,
                    findings,
                };
                if deep.send(Msg::Health(Box::new(health))).is_err()
                    || deep_stopped.recv_timeout(Duration::from_secs(10))
                        != Err(RecvTimeoutError::Timeout)
                {
                    return;
                }
            }
        });
        loop {
            let disk = Disk::main();
            let vitals = Msg::Vitals(Memory::collect(), Swap::collect(), disk);
            if tx.send(vitals).is_err()
                || stopped.recv_timeout(Duration::from_secs(2)) != Err(RecvTimeoutError::Timeout)
            {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn home() -> Home {
        Home {
            theme: Theme(true),
            dry_run: true,
            vitals: Some((Memory::default(), Swap::default(), None)),
            used: vec![0.5; 200],
            health: Some(Health {
                machine: Machine::default(),
                groups: Vec::new(),
                dev: Vec::new(),
                findings: Vec::new(),
            }),
            totals: vec![("Trash", None), ("User caches", Some(2048))],
            runs: Vec::new(),
            days: vec![0; DAYS],
            watchdog: false,
            filter: String::new(),
            at: 0,
            offset: 0,
            hits: Vec::new(),
            tick: 0,
        }
    }

    #[test]
    fn every_task_is_a_command_detox_understands() {
        for task in TASKS {
            let args = std::iter::once("detox").chain(task.args.iter().copied());
            let cli = <Cli as clap::Parser>::try_parse_from(args);
            assert!(cli.is_ok_and(|c| c.command.is_some()), "{}", task.name);
        }
    }

    #[test]
    fn every_task_draws_at_any_size_with_the_cursor_on_screen() {
        for (w, h) in [(1, 1), (20, 6), (80, 24), (200, 60)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut home = home();
            for at in 0..TASKS.len() {
                home.at = at;
                terminal.draw(|frame| home.draw(frame)).unwrap();
                if h >= 24 {
                    assert!(home.hits.iter().any(|(_, i)| *i == at), "{w}x{h} {at}");
                }
            }
        }
    }

    #[test]
    fn enter_never_runs_a_task_the_filter_hid() {
        let mut home = home();
        for c in "undo".chars() {
            home.key(KeyCode::Char(c), KeyModifiers::NONE);
        }
        assert_eq!(TASKS[home.at].name, "Undo");
        for c in "zzz".chars() {
            home.key(KeyCode::Char(c), KeyModifiers::NONE);
        }
        assert!(home.shown().is_empty());
        home.refilter("dns".to_string());
        assert_eq!(TASKS[home.at].name, "Flush DNS cache");
        home.refilter("zzz".to_string());
        assert!(matches!(
            home.key(KeyCode::Enter, KeyModifiers::NONE),
            Step::Stay
        ));
    }
}

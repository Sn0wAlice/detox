//! Measuring, as it happens: one lane per target on a shared clock, so what
//! runs side by side, and what everything waits for, can be seen.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyModifiers};
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::*;
use crate::theme::{self, BLUE, BRIGHT, FAINT, GREEN, GREY, ORANGE, PALETTE, Theme, bold};

/// Quicker than this, a full screen would only flash.
const PATIENCE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq)]
enum State {
    Waiting,
    Running { from: f64 },
    Done { from: f64, to: f64, found: Found },
}

/// What a finished lane may claim: a refused folder is not an empty one.
#[derive(Clone, Copy, PartialEq)]
enum Found {
    All(u64),
    /// Some folders refused: a floor.
    AtLeast(u64),
    Unreadable,
    /// Docker is off, Homebrew is not installed…
    Unavailable,
}

impl Found {
    fn of(measure: &clean::Measure) -> Self {
        match (&measure.unavailable, measure.denied) {
            (Some(_), 0) => Self::Unavailable,
            (None, 0) => Self::All(measure.bytes),
            (None, _) if measure.bytes > 0 => Self::AtLeast(measure.bytes),
            _ => Self::Unreadable,
        }
    }

    fn bytes(self) -> u64 {
        match self {
            Self::All(bytes) | Self::AtLeast(bytes) => bytes,
            _ => 0,
        }
    }

    fn label(self) -> String {
        match self {
            Self::All(bytes) => format::size(bytes),
            Self::AtLeast(bytes) => format!("≥{}", format::size(bytes)),
            Self::Unreadable => "unreadable".to_string(),
            Self::Unavailable => "n/a".to_string(),
        }
    }

    /// The square, the bullet, and their colour.
    fn mark(self) -> (&'static str, &'static str, u8) {
        match self {
            Self::All(_) | Self::AtLeast(_) => ("■ ", "●", GREEN),
            Self::Unreadable => ("▨ ", "!", ORANGE),
            Self::Unavailable => ("· ", "·", GREY),
        }
    }
}

/// Measures the targets behind the live screen.
pub(super) fn measure_live(ctx: &Ctx, targets: &[Target]) -> Vec<clean::Measure> {
    let start = Instant::now();
    let lanes = Mutex::new(vec![State::Waiting; targets.len()]);
    let finished = AtomicBool::new(false);
    let set = |target: Target, state: State| {
        if let (Ok(mut lanes), Some(i)) = (lanes.lock(), targets.iter().position(|t| *t == target))
        {
            lanes[i] = state;
        }
    };

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let measures = par::map(
                targets,
                |&target| {
                    let from = start.elapsed().as_secs_f64();
                    set(target, State::Running { from });
                    let measure = clean::measure(target, ctx.min_age_days);
                    let found = Found::of(&measure);
                    let to = start.elapsed().as_secs_f64();
                    set(target, State::Done { from, to, found });
                    measure
                },
                |_, _| {},
            );
            finished.store(true, Ordering::Release);
            measures
        });

        while !finished.load(Ordering::Acquire) && start.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !finished.load(Ordering::Acquire)
            && let Ok(mut full) = tui::Full::enter()
        {
            let theme = Theme(ctx.printer.colored());
            let mut tick = 0;
            while !finished.load(Ordering::Acquire) {
                let now = lanes.lock().map(|l| l.clone()).unwrap_or_default();
                let clock = start.elapsed().as_secs_f64();
                let _ = full
                    .screen
                    .draw(|frame| draw(frame, theme, targets, &now, clock, tick));
                tick += 1;
                if event::poll(Duration::from_millis(60)).unwrap_or(false)
                    && let Ok(Event::Key(key)) = event::read()
                    && key.code == KeyCode::Char('c')
                    && key.modifiers.contains(KeyModifiers::CONTROL)
                {
                    // Raw mode swallows the signal: do what it would have done.
                    drop(full);
                    std::process::exit(130);
                }
            }
        }
        worker.join().unwrap_or_default()
    })
}

fn draw(frame: &mut Frame, t: Theme, targets: &[Target], lanes: &[State], clock: f64, tick: usize) {
    let [head, cells, _, body, foot] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .horizontal_margin(1)
    .areas(frame.area());

    let done = lanes
        .iter()
        .filter(|s| matches!(s, State::Done { .. }))
        .count();
    let found: u64 = lanes
        .iter()
        .filter_map(|s| match s {
            State::Done { found, .. } => Some(found.bytes()),
            _ => None,
        })
        .sum();
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(t.title("measuring")),
            Line::from(vec![
                Span::styled(format!("{done} of {} targets", lanes.len()), bold()),
                Span::styled("   nothing is deleted here", t.fg(GREY)),
            ]),
        ]),
        head,
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(format!("{clock:.0} s"), t.fg(GREY)),
            Line::from(vec![
                Span::styled(format::size(found), bold().patch(t.fg(GREEN))),
                Span::styled(" found so far", t.fg(GREY)),
            ]),
        ])
        .alignment(Alignment::Right),
        head,
    );

    // One square per target, in order: the whole run at a glance.
    let squares: Vec<Span> = lanes
        .iter()
        .map(|state| match state {
            State::Waiting => Span::styled("□ ", t.fg(FAINT + 4)),
            State::Running { .. } if tick / 6 % 2 == 0 => Span::styled("▣ ", t.fg(BLUE)),
            State::Running { .. } => Span::styled("□ ", t.fg(BLUE)),
            State::Done { found, .. } => {
                let (square, _, color) = found.mark();
                Span::styled(square, t.fg(color))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(squares)), cells);

    const LEFT: usize = 2 + 26 + 11 + 2;
    let track = (body.width as usize).saturating_sub(LEFT + 8);
    // The clock stretches: a short run still fills some of the lane.
    let span = clock.max(3.0);
    let at = |seconds: f64| ((seconds / span * track as f64) as usize).min(track);
    let lines: Vec<Line> = targets
        .iter()
        .zip(lanes)
        .enumerate()
        .map(|(i, (target, state))| {
            let color = PALETTE[i % PALETTE.len()];
            let (mark, mark_color, size, lane) = match *state {
                State::Waiting => ("○", FAINT + 4, String::new(), None),
                State::Running { from } => (
                    theme::spinner(tick),
                    BLUE,
                    String::new(),
                    Some((from, clock, true)),
                ),
                State::Done { from, to, found } => {
                    let (_, bullet, color) = found.mark();
                    (bullet, color, found.label(), Some((from, to, false)))
                }
            };
            let mut spans = vec![
                Span::styled(format!("{mark} "), t.fg(mark_color)),
                Span::styled(
                    format!("{:<26}", format::truncate(target.label(), 26)),
                    if *state == State::Waiting {
                        t.fg(GREY)
                    } else {
                        ratatui::style::Style::new()
                    },
                ),
                Span::styled(format!("{size:>11}  "), t.fg(BRIGHT)),
            ];
            match lane {
                None => spans.push(Span::styled("·".repeat(track), t.fg(FAINT))),
                Some((from, to, live)) => {
                    let (a, b) = (at(from), at(to));
                    let len = b.saturating_sub(a).max(1).min(track.saturating_sub(a));
                    // A running lane frays at its end, a finished one is cut.
                    let bar: String = (0..len)
                        .map(|k| match (live, len - k) {
                            (true, 1) => '░',
                            (true, 2) => '▒',
                            (true, 3) => '▓',
                            _ => '█',
                        })
                        .collect();
                    spans.push(Span::styled("·".repeat(a), t.fg(FAINT)));
                    spans.push(Span::styled(bar, t.fg(color)));
                    spans.push(Span::styled("·".repeat(track - a - len), t.fg(FAINT)));
                    spans.push(Span::styled(format!(" {:>5.1}s", to - from), t.fg(GREY)));
                }
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    frame.render_widget(Paragraph::new(Line::from(t.keys(&[("^C", "stop")]))), foot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn lanes_draw_at_any_size_and_any_moment() {
        let lanes = [
            State::Waiting,
            State::Running { from: 9.99 },
            State::Done {
                from: 0.0,
                to: 10.0,
                found: Found::AtLeast(1024),
            },
            State::Done {
                from: 10.0,
                to: 10.0,
                found: Found::Unreadable,
            },
        ];
        for (w, h) in [(1, 1), (45, 8), (120, 30)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            for clock in [0.0, 10.0] {
                terminal
                    .draw(|frame| draw(frame, Theme(true), &Target::EVERY[..4], &lanes, clock, 0))
                    .unwrap();
            }
        }
    }

    #[test]
    fn a_refused_folder_is_never_called_empty() {
        let mut measure = clean::Measure {
            target: Target::Trash,
            label: "",
            risk: Target::Trash.risk(),
            bytes: 0,
            items: 0,
            denied: 1,
            unavailable: None,
            entries: Vec::new(),
        };
        assert_eq!(Found::of(&measure).label(), "unreadable");
        measure.unavailable = Some("unreadable".to_string());
        assert_eq!(Found::of(&measure).label(), "unreadable");
        measure.bytes = 1024;
        measure.unavailable = None;
        assert!(Found::of(&measure).label().starts_with('≥'));
        measure.denied = 0;
        measure.unavailable = Some("docker is not running".to_string());
        assert_eq!(Found::of(&measure).label(), "n/a");
    }
}

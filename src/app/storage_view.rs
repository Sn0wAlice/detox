//! `detox storage`: what fills the disk, in one screen you can browse.
//!
//! A background thread walks one category after the other and sends what it
//! finds; the screen draws whatever has arrived. Opening a folder starts a
//! walk of its own, so the screen never waits on the disk.
//!
//! Letters always go to the filter; actions sit on Ctrl, Space and the named
//! keys. The right pane is a list or a treemap (Ctrl-T) of the same rows.

use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::format;
#[cfg(target_os = "macos")]
use crate::sys::cmd;
use crate::sys::fsx::{self, Disposal};
use crate::sys::machine::Disk;
use crate::task::{Ctx, journal, storage};
use crate::theme::{self, BRIGHT, FAINT, GREY, PALETTE, Theme, bold, fuzzy};
use crate::tui::{self, Screen};

const INK: u8 = 16;
const PAPER: u8 = 255;
/// Categories whose content is safe to clear, with the `clean` target for it.
/// One per category.
const COLORS: [u8; 11] = [75, 141, 80, 114, 211, 215, 222, 180, 168, 103, 203];
const SAFE: [(&str, &str); 2] = [("Caches", "cache"), ("Trash", "trash")];

struct Item {
    path: PathBuf,
    dir: bool,
    bytes: Option<u64>,
    open: bool,
    /// `None` until the folder has been listed.
    children: Option<Vec<Item>>,
}

struct Cat {
    name: &'static str,
    roots: Vec<PathBuf>,
    color: u8,
    items: Option<Vec<Item>>,
    total: Option<u64>,
    /// What the screen shows: eases toward `total`, so figures count up.
    shown: f64,
    /// Folders that could not be read: the total is a floor, not a figure.
    denied: usize,
}

impl Cat {
    /// What its measured entries add up to.
    fn known(&self) -> u64 {
        let items = self.items.iter().flatten();
        items.filter_map(|item| item.bytes).sum()
    }

    /// The figure to show: nothing before something was found.
    fn figure(&self) -> Option<u64> {
        (self.total.is_some() || self.shown > 0.0).then_some(self.shown as u64)
    }

    /// Still being measured, or partly refused.
    fn at_least(&self) -> bool {
        self.total.is_none() || self.denied > 0
    }
}

enum Msg {
    Listed {
        cat: usize,
        parent: Option<PathBuf>,
        items: Vec<Item>,
        denied: usize,
    },
    /// One entry of a listing is measured.
    Sized {
        cat: usize,
        parent: Option<PathBuf>,
        path: PathBuf,
        bytes: u64,
    },
    /// All of them are.
    Measured {
        cat: usize,
        parent: Option<PathBuf>,
        denied: usize,
    },
    Done,
}

#[derive(PartialEq)]
enum Focus {
    Categories,
    Items,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    List,
    Map,
}

/// What sits under a screen cell, for the mouse.
#[derive(Clone, Copy)]
enum Hit {
    Cat(usize),
    Row(usize),
}

/// One row of the right pane.
struct Shown<'a> {
    depth: usize,
    item: &'a Item,
    /// Matched the filter itself, rather than being shown for what it holds.
    hit: bool,
    /// Character positions of the name that matched, to highlight.
    marks: Vec<usize>,
}

struct App<'a> {
    ctx: &'a Ctx,
    disk: Option<Disk>,
    cats: Vec<Cat>,
    cat: usize,
    sel: usize,
    offset: usize,
    focus: Focus,
    view: View,
    /// What was typed: narrows the list as it grows.
    filter: String,
    /// Picked with Space, trashed together: (category, path).
    marked: Vec<(usize, PathBuf)>,
    /// A folder the treemap is entering, waiting for its listing.
    zoom: Option<PathBuf>,
    hits: Vec<(Rect, Hit)>,
    left: Rect,
    scanning: bool,
    tick: usize,
    confirm: Option<Vec<(usize, PathBuf)>>,
    status: Option<String>,
    tx: Sender<Msg>,
    /// Sizes received and not on screen yet, by listing.
    sized: HashMap<(usize, Option<PathBuf>), HashMap<PathBuf, u64>>,
    theme: Theme,
}

/// Opens the view. Returns `false` when it could not be shown.
pub fn storage(ctx: &Ctx) -> bool {
    if ctx.json || !ctx.printer.interactive() {
        ctx.printer.error(
            "`detox storage` is a full-screen view: run it in a terminal. \
             For a report, try `detox info` or `detox files large`.",
        );
        return false;
    }

    let (tx, rx) = mpsc::channel();
    let cats: Vec<Cat> = storage::categories()
        .into_iter()
        .enumerate()
        .map(|(i, c)| Cat {
            name: c.name,
            roots: c.roots,
            color: COLORS[i % COLORS.len()],
            items: None,
            total: None,
            shown: 0.0,
            denied: 0,
        })
        .collect();

    // One category at a time: `measure_each` already keeps every core busy.
    let stop = Arc::new(AtomicBool::new(false));
    let jobs: Vec<Vec<PathBuf>> = cats.iter().map(|c| c.roots.clone()).collect();
    let claimed = storage::claimed();
    let (scan, halt) = (tx.clone(), Arc::clone(&stop));
    std::thread::spawn(move || {
        for (cat, roots) in jobs.iter().enumerate() {
            if halt.load(Ordering::Relaxed) {
                return;
            }
            explore(&scan, cat, None, roots, &claimed);
        }
        let _ = scan.send(Msg::Done);
    });

    let mut app = App {
        ctx,
        #[cfg(target_os = "linux")]
        disk: Disk::whole().or_else(Disk::main),
        #[cfg(not(target_os = "linux"))]
        disk: Disk::main(),
        cats,
        cat: 0,
        sel: 0,
        offset: 0,
        focus: Focus::Categories,
        view: View::List,
        filter: String::new(),
        marked: Vec::new(),
        zoom: None,
        hits: Vec::new(),
        left: Rect::default(),
        scanning: true,
        tick: 0,
        confirm: None,
        status: None,
        tx,
        sized: HashMap::new(),
        theme: Theme(ctx.printer.colored()),
    };

    let result = tui::Full::enter().and_then(|mut full| app.run(&mut full.screen, &rx));
    stop.store(true, Ordering::Relaxed);

    match result {
        Ok(()) => true,
        Err(err) => {
            ctx.printer.error(format!("terminal: {err}"));
            false
        }
    }
}

/// Lists some folders, sends the listing, then measures each entry and sends
/// its size: the names show up at once, each figure as soon as it is known.
fn explore(
    tx: &Sender<Msg>,
    cat: usize,
    parent: Option<PathBuf>,
    roots: &[PathBuf],
    claimed: &[PathBuf],
) {
    let (kids, denied) = storage::children(roots, claimed);
    let paths: Vec<PathBuf> = kids.iter().map(|k| k.path.clone()).collect();
    let items = kids
        .into_iter()
        .map(|k| Item {
            path: k.path,
            dir: k.dir,
            bytes: None,
            open: false,
            children: None,
        })
        .collect();
    let _ = tx.send(Msg::Listed {
        cat,
        parent: parent.clone(),
        items,
        denied,
    });
    let (_, sizer) = fsx::measure_each_with(&paths, &|index, bytes| {
        let _ = tx.send(Msg::Sized {
            cat,
            parent: parent.clone(),
            path: paths[index].clone(),
            bytes,
        });
    });
    let _ = tx.send(Msg::Measured {
        cat,
        parent,
        denied: sizer.denied,
    });
}

fn find<'a>(items: &'a mut [Item], path: &Path) -> Option<&'a mut Item> {
    for item in items {
        if item.path == path {
            return Some(item);
        }
        if path.starts_with(&item.path) {
            return item.children.as_deref_mut().and_then(|c| find(c, path));
        }
    }
    None
}

fn find_ref<'a>(items: &'a [Item], path: &Path) -> Option<&'a Item> {
    for item in items {
        if item.path == path {
            return Some(item);
        }
        if path.starts_with(&item.path) {
            return item.children.as_deref().and_then(|c| find_ref(c, path));
        }
    }
    None
}

fn list_mut<'a>(cat: &'a mut Cat, parent: Option<&Path>) -> Option<&'a mut Vec<Item>> {
    match parent {
        None => cat.items.as_mut(),
        Some(p) => find(cat.items.as_deref_mut()?, p)?.children.as_mut(),
    }
}

/// Drops an entry from the tree and takes its size off every folder above it.
fn prune(items: &mut Vec<Item>, path: &Path, bytes: u64) -> bool {
    if let Some(i) = items.iter().position(|i| i.path == path) {
        items.remove(i);
        return true;
    }
    for item in items.iter_mut() {
        if path.starts_with(&item.path)
            && let Some(children) = &mut item.children
            && prune(children, path, bytes)
        {
            item.bytes = item.bytes.map(|b| b.saturating_sub(bytes));
            return true;
        }
    }
    false
}

/// The rows the right pane shows: open folders unfold in place.
///
/// With a filter, a row stays when its name matches, or when it is an open
/// folder holding a match; a match shows all it holds.
fn visible<'a>(items: &'a [Item], depth: usize, filter: &str, out: &mut Vec<Shown<'a>>) {
    for item in items {
        let matched = fuzzy(&name_of(&item.path), filter);
        let hit = matched.is_some();
        let at = out.len();
        out.push(Shown {
            depth,
            item,
            hit,
            marks: matched.unwrap_or_default(),
        });
        if item.open
            && let Some(children) = &item.children
        {
            visible(children, depth + 1, if hit { "" } else { filter }, out);
        }
        if !hit && out.len() == at + 1 {
            out.pop();
        }
    }
}

/// Indices of the rows on the same level as `at`: same depth, same folder.
fn siblings(rows: &[Shown], at: usize) -> Vec<usize> {
    let Some(here) = rows.get(at) else {
        return Vec::new();
    };
    let parent = here.item.path.parent();
    rows.iter()
        .enumerate()
        .filter(|(_, r)| {
            r.depth == here.depth && (here.depth == 0 || r.item.path.parent() == parent)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Paths without a marked ancestor: trashing a folder takes what it holds.
fn outermost(marked: &[(usize, PathBuf)]) -> Vec<(usize, PathBuf)> {
    marked
        .iter()
        .filter(|(_, p)| !marked.iter().any(|(_, q)| q != p && p.starts_with(q)))
        .cloned()
        .collect()
}

/// A squarified treemap: one rectangle per weight (largest first), kept as
/// close to square as the area allows. Zero weights get an empty rectangle.
fn squarify(weights: &[f64], area: Rect) -> Vec<Rect> {
    let total: f64 = weights.iter().sum();
    if total <= 0.0 || area.is_empty() {
        return vec![Rect::default(); weights.len()];
    }
    // A cell is about twice as tall as it is wide: lay out in square units.
    let (mut x, mut y) = (0.0, 0.0);
    let (mut w, mut h) = (f64::from(area.width), f64::from(area.height) * 2.0);
    let scale = w * h / total;
    let areas: Vec<f64> = weights.iter().map(|v| v * scale).collect();
    let worst = |row: &[f64], side: f64| {
        let sum: f64 = row.iter().sum();
        let max = row.iter().copied().fold(0.0, f64::max);
        let min = row.iter().copied().fold(f64::INFINITY, f64::min);
        (side * side * max / (sum * sum)).max(sum * sum / (side * side * min))
    };

    let mut out = Vec::with_capacity(areas.len());
    let mut i = 0;
    while i < areas.len() {
        let side = w.min(h);
        let mut j = i + 1;
        while j < areas.len() && worst(&areas[i..=j], side) <= worst(&areas[i..j], side) {
            j += 1;
        }
        let row = &areas[i..j];
        let sum: f64 = row.iter().sum();
        if w >= h {
            let cw = if h > 0.0 { sum / h } else { 0.0 };
            let mut cy = y;
            for a in row {
                let ch = if cw > 0.0 { a / cw } else { 0.0 };
                out.push((x, cy, cw, ch));
                cy += ch;
            }
            x += cw;
            w -= cw;
        } else {
            let rh = if w > 0.0 { sum / w } else { 0.0 };
            let mut cx = x;
            for a in row {
                let cw = if rh > 0.0 { a / rh } else { 0.0 };
                out.push((cx, y, cw, rh));
                cx += cw;
            }
            y += rh;
            h -= rh;
        }
        i = j;
    }

    // Round the edges, not the sizes, so neighbours share them: no gaps.
    out.into_iter()
        .map(|(fx, fy, fw, fh)| {
            let (x0, x1) = (fx.round() as u16, (fx + fw).round() as u16);
            let (y0, y1) = ((fy / 2.0).round() as u16, ((fy + fh) / 2.0).round() as u16);
            Rect::new(
                area.x + x0,
                area.y + y0,
                x1.saturating_sub(x0),
                y1.saturating_sub(y0),
            )
            .intersection(area)
        })
        .collect()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Share of a whole, for display; `None` when the whole is still unknown.
fn share(part: u64, whole: Option<u64>) -> Option<f64> {
    whole
        .filter(|w| *w > 0)
        .map(|w| (part as f64 / w as f64).min(1.0))
}

impl App<'_> {
    fn run(&mut self, terminal: &mut Screen, rx: &Receiver<Msg>) -> std::io::Result<()> {
        loop {
            // Sizes arriving re-sort the list: keep the cursor on its entry.
            let kept = self.selected().map(|(path, _)| path);
            let mut changed = false;
            while let Ok(msg) = rx.try_recv() {
                self.apply(msg);
                changed = true;
            }
            if changed {
                self.settle();
                if let Some(path) = kept
                    && let Some(i) = self.rows().iter().position(|r| r.item.path == path)
                {
                    self.sel = i;
                }
                self.enter_zoom();
            }
            self.clamp();
            self.animate();

            terminal.draw(|frame| self.draw(frame))?;
            if event::poll(Duration::from_millis(40))? {
                match event::read()? {
                    Event::Key(key)
                        if key.kind == KeyEventKind::Press
                            && !self.key(key.code, key.modifiers) =>
                    {
                        return Ok(());
                    }
                    Event::Mouse(mouse) => self.mouse(mouse),
                    _ => {}
                }
            }
            self.tick = self.tick.wrapping_add(1);
        }
    }

    fn apply(&mut self, msg: Msg) {
        match msg {
            Msg::Done => self.scanning = false,
            Msg::Listed {
                cat,
                parent,
                items,
                denied,
            } => {
                let c = &mut self.cats[cat];
                match &parent {
                    None => {
                        c.items = Some(items);
                        c.denied += denied;
                    }
                    Some(p) => {
                        if denied > 0 {
                            self.status = Some(format!(
                                "cannot read {} — {}",
                                format::tilde(p),
                                fsx::full_disk_access_hint()
                            ));
                        }
                        if let Some(item) = c.items.as_deref_mut().and_then(|i| find(i, p)) {
                            item.children = Some(items);
                        }
                    }
                }
            }
            Msg::Sized {
                cat,
                parent,
                path,
                bytes,
            } => {
                let sizes = self.sized.entry((cat, parent)).or_default();
                sizes.insert(path, bytes);
            }
            Msg::Measured {
                cat,
                parent,
                denied,
            } => {
                self.settle();
                if parent.is_none() {
                    let c = &mut self.cats[cat];
                    c.denied += denied;
                    // What went to the trash meanwhile is off the list.
                    c.total = Some(c.known());
                }
            }
        }
    }

    /// Puts the sizes received on their rows, the largest first. Once for all
    /// of them: a folder of thousands of files sends as many.
    fn settle(&mut self) {
        for ((cat, parent), sizes) in self.sized.drain() {
            if let Some(list) = list_mut(&mut self.cats[cat], parent.as_deref()) {
                for item in list.iter_mut() {
                    if let Some(bytes) = sizes.get(&item.path) {
                        item.bytes = Some(*bytes);
                    }
                }
                list.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
            }
        }
    }

    /// Eases every shown figure toward its real value: totals count up as
    /// they arrive, and down when something goes to the trash.
    fn animate(&mut self) {
        for cat in &mut self.cats {
            let target = cat.total.unwrap_or_else(|| cat.known()) as f64;
            let gap = target - cat.shown;
            cat.shown = if gap.abs() < 1e6 {
                target
            } else {
                cat.shown + gap * 0.22
            };
        }
    }

    fn rows(&self) -> Vec<Shown<'_>> {
        let mut out = Vec::new();
        if let Some(items) = &self.cats[self.cat].items {
            visible(items, 0, &self.filter, &mut out);
        }
        out
    }

    fn selected(&self) -> Option<(PathBuf, Option<u64>)> {
        if self.focus != Focus::Items {
            return None;
        }
        self.rows()
            .get(self.sel)
            .map(|r| (r.item.path.clone(), r.item.bytes))
    }

    fn clamp(&mut self) {
        let count = self.rows().len();
        self.sel = self.sel.min(count.saturating_sub(1));
    }

    fn bytes_of(&self, cat: usize, path: &Path) -> Option<u64> {
        self.cats[cat]
            .items
            .as_deref()
            .and_then(|items| find_ref(items, path))
            .and_then(|item| item.bytes)
    }

    fn is_marked(&self, path: &Path) -> bool {
        self.marked.iter().any(|(_, p)| p == path)
    }

    /// Size of what is marked, and whether some of it is still unmeasured.
    fn marked_size(&self) -> (u64, bool) {
        let sizes: Vec<Option<u64>> = outermost(&self.marked)
            .iter()
            .map(|(c, p)| self.bytes_of(*c, p))
            .collect();
        (
            sizes.iter().flatten().sum(),
            sizes.iter().any(Option::is_none),
        )
    }

    // ── input ──────────────────────────────────────────────────────────────

    /// Handles one key. Returns `false` to leave.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if let Some(targets) = self.confirm.take() {
            if matches!(code, KeyCode::Char('y' | 'Y')) {
                self.trash(targets);
            } else {
                self.status = Some("Kept.".to_string());
            }
            return true;
        }
        self.status = None;

        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let page = 10;
        match code {
            KeyCode::Char('c') if ctrl => return false,
            KeyCode::Char('o') if ctrl => self.reveal(),
            KeyCode::Char('d') if ctrl => self.ask(),
            KeyCode::Char('a') if ctrl => self.mark_all(),
            KeyCode::Char('u') if ctrl => self.refilter(String::new()),
            KeyCode::Char('t') if ctrl => {
                self.view = match self.view {
                    View::List => View::Map,
                    View::Map => View::List,
                };
            }
            KeyCode::Char(' ') => self.mark(),
            KeyCode::Char(c) if !ctrl && !mods.contains(KeyModifiers::ALT) => {
                let mut filter = std::mem::take(&mut self.filter);
                filter.push(c);
                self.refilter(filter);
            }
            KeyCode::Backspace => {
                let mut filter = std::mem::take(&mut self.filter);
                filter.pop();
                self.refilter(filter);
            }
            // Esc peels one layer at a time: filter, marks, then the view.
            KeyCode::Esc if !self.filter.is_empty() => self.refilter(String::new()),
            KeyCode::Esc if !self.marked.is_empty() => self.marked.clear(),
            KeyCode::Esc => return false,
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Categories => Focus::Items,
                    Focus::Items => Focus::Categories,
                };
            }
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::PageUp => self.step(-page),
            KeyCode::PageDown => self.step(page),
            KeyCode::Home => self.step(-isize::MAX),
            KeyCode::End => self.step(isize::MAX),
            KeyCode::Right => match self.focus {
                Focus::Categories => self.focus = Focus::Items,
                Focus::Items => self.open(),
            },
            KeyCode::Enter => match (&self.focus, self.view) {
                (Focus::Categories, _) => self.focus = Focus::Items,
                (Focus::Items, View::Map) => self.open(),
                (Focus::Items, View::List) => self.unfold(None),
            },
            KeyCode::Left => self.back(),
            KeyCode::Delete => self.ask(),
            _ => {}
        }
        true
    }

    fn mouse(&mut self, mouse: MouseEvent) {
        let at = Position::new(mouse.column, mouse.row);
        let over_left = self.left.contains(at);
        match mouse.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = mouse.kind == MouseEventKind::ScrollDown;
                self.focus = if over_left {
                    Focus::Categories
                } else {
                    Focus::Items
                };
                let by = if over_left { 1 } else { 3 };
                self.step(if down { by } else { -by });
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = self
                    .hits
                    .iter()
                    .find(|(rect, _)| rect.contains(at))
                    .map(|(_, hit)| *hit);
                match hit {
                    Some(Hit::Cat(i)) => {
                        self.focus = Focus::Categories;
                        self.goto_cat(i);
                    }
                    Some(Hit::Row(i)) => {
                        // A click on the row already picked opens it.
                        let again = self.focus == Focus::Items && self.sel == i;
                        self.focus = Focus::Items;
                        self.sel = i;
                        if again {
                            match self.view {
                                View::Map => self.open(),
                                View::List => self.unfold(None),
                            }
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    /// Typing goes to the list, whichever pane had the focus.
    fn refilter(&mut self, filter: String) {
        self.filter = filter;
        self.focus = Focus::Items;
        self.sel = 0;
        self.offset = 0;
    }

    fn goto_cat(&mut self, cat: usize) {
        if cat != self.cat {
            self.cat = cat;
            self.sel = 0;
            self.offset = 0;
            self.filter.clear();
            self.zoom = None;
        }
    }

    fn step(&mut self, by: isize) {
        match (&self.focus, self.view) {
            (Focus::Categories, _) => {
                let last = self.cats.len() - 1;
                self.goto_cat(self.cat.saturating_add_signed(by).min(last));
            }
            // The treemap shows one level: moving stays on it.
            (Focus::Items, View::Map) => {
                let level = siblings(&self.rows(), self.sel);
                if let Some(pos) = level.iter().position(|&i| i == self.sel) {
                    let next = pos.saturating_add_signed(by).min(level.len() - 1);
                    self.sel = level[next];
                }
            }
            (Focus::Items, View::List) => {
                self.sel = self.sel.saturating_add_signed(by);
                self.clamp();
            }
        }
    }

    /// Opens (`Some(true)`) or toggles (`None`) the folder under the cursor,
    /// listing it the first time.
    fn unfold(&mut self, open: Option<bool>) {
        let Some((path, _)) = self.selected() else {
            return;
        };
        let cat = self.cat;
        let Some(item) = self.cats[cat]
            .items
            .as_deref_mut()
            .and_then(|i| find(i, &path))
        else {
            return;
        };
        if !item.dir {
            return;
        }
        let first = item.children.is_none() && !item.open;
        item.open = open.unwrap_or(!item.open);
        if first && item.open {
            let tx = self.tx.clone();
            std::thread::spawn(move || explore(&tx, cat, Some(path.clone()), &[path], &[]));
        }
    }

    /// Right: unfold in the list; step inside the folder in the treemap.
    fn open(&mut self) {
        self.unfold(Some(true));
        if self.view == View::Map
            && let Some((path, _)) = self.selected()
        {
            self.zoom = Some(path);
            self.enter_zoom();
        }
    }

    /// Moves the cursor into the folder being entered, once it is listed.
    fn enter_zoom(&mut self) {
        let Some(path) = self.zoom.clone() else {
            return;
        };
        // Wait for the sizes: before them the order is the disk's, and the
        // cursor would land on whatever came first, not the biggest.
        let state = self.cats[self.cat]
            .items
            .as_deref()
            .and_then(|items| find_ref(items, &path))
            .map(|item| match &item.children {
                _ if !item.dir => None,
                Some(kids) if kids.is_empty() => None,
                Some(kids) if kids.iter().all(|k| k.bytes.is_some()) => Some(true),
                _ => Some(false),
            });
        match state {
            Some(Some(true)) => {
                if let Some(i) = self
                    .rows()
                    .iter()
                    .position(|r| r.item.path.parent() == Some(path.as_path()))
                {
                    self.sel = i;
                }
                self.zoom = None;
            }
            Some(Some(false)) => {}
            // Gone, a file, or an empty folder: nothing to enter.
            _ => self.zoom = None,
        }
    }

    /// Left: close the folder (list), or climb to its parent, or back to the
    /// categories.
    fn back(&mut self) {
        if self.focus == Focus::Categories {
            return;
        }
        let rows = self.rows();
        let Some(row) = rows.get(self.sel) else {
            self.focus = Focus::Categories;
            return;
        };
        let depth = row.depth;
        if row.item.open && self.view == View::List {
            drop(rows);
            self.unfold(Some(false));
            return;
        }
        if depth == 0 {
            self.focus = Focus::Categories;
            return;
        }
        if let Some(i) = rows[..self.sel].iter().rposition(|r| r.depth < depth) {
            self.sel = i;
        }
    }

    fn mark(&mut self) {
        let Some((path, _)) = self.selected() else {
            return;
        };
        match self.marked.iter().position(|(_, p)| *p == path) {
            Some(i) => {
                self.marked.remove(i);
            }
            None => self.marked.push((self.cat, path)),
        }
        self.step(1);
    }

    /// Marks every row the filter matched, or unmarks them if all already are.
    fn mark_all(&mut self) {
        let paths: Vec<PathBuf> = self
            .rows()
            .iter()
            .filter(|r| r.hit)
            .map(|r| r.item.path.clone())
            .collect();
        if paths.iter().all(|p| self.is_marked(p)) {
            self.marked.retain(|(_, p)| !paths.contains(p));
        } else {
            for path in paths {
                if !self.is_marked(&path) {
                    self.marked.push((self.cat, path));
                }
            }
        }
        self.focus = Focus::Items;
    }

    fn reveal(&mut self) {
        if let Some((path, _)) = self.selected() {
            #[cfg(windows)]
            let shown = crate::sys::win::reveal(&path);
            #[cfg(target_os = "linux")]
            let shown = crate::sys::linux::reveal(&path);
            #[cfg(target_os = "macos")]
            let shown = cmd::run("open", &[OsStr::new("-R"), path.as_os_str()]);
            if let Err(err) = shown {
                self.status = Some(err);
            }
        }
    }

    fn ask(&mut self) {
        if cfg!(windows) {
            self.status = Some("Nothing can be removed on Windows for now.".to_string());
            return;
        }
        if self.ctx.disposal() == Disposal::Purge {
            // A permanent delete deserves the typed confirmation of `clean`.
            self.status = Some(
                "This view only moves to the trash: run it without --purge \
                 (or set disposal to trash)."
                    .to_string(),
            );
            return;
        }
        let targets = if self.marked.is_empty() {
            match self.selected() {
                Some((path, _)) => vec![(self.cat, path)],
                None => return,
            }
        } else {
            outermost(&self.marked)
        };
        // All or nothing: half of a selection is not what was asked.
        for (_, path) in &targets {
            if let Some(why) = storage::keep(path) {
                self.status = Some(format!("{} stays: {why}.", format::tilde(path)));
                return;
            }
        }
        self.confirm = Some(targets);
    }

    fn trash(&mut self, targets: Vec<(usize, PathBuf)>) {
        let paths: Vec<PathBuf> = targets.iter().map(|(_, p)| p.clone()).collect();
        let known: Vec<Option<u64>> = targets.iter().map(|(c, p)| self.bytes_of(*c, p)).collect();
        let removal = fsx::remove_measured(&paths, &known, &self.ctx.policy());

        let what = match removal.moves.as_slice() {
            [one] => name_of(&one.from),
            many => format!("{} items", many.len()),
        };
        let size = format::size(removal.trashed);
        let mut notes = Vec::new();
        if removal.excluded > 0 {
            notes.push(format!("{} protected by your exclusions", removal.excluded));
        }
        match removal.errors.as_slice() {
            [] => {}
            [one] => notes.push(one.clone()),
            [first, rest @ ..] => notes.push(format!("{} failed, first: {first}", rest.len() + 1)),
        }

        if self.ctx.dry_run {
            if removal.removed > 0 {
                notes.insert(0, format!("Dry run: {what} ({size}) would go to the trash"));
            }
        } else if removal.removed > 0 {
            let journal = match journal::record("storage", Disposal::Trash, &removal) {
                Ok(_) => "detox undo puts it back",
                Err(_) if cfg!(target_os = "linux") => {
                    "not journaled, restore it from your file manager"
                }
                Err(_) => "not journaled, restore it from the Finder",
            };
            let trash = self.cats.iter().position(|c| c.name == "Trash");
            for moved in &removal.moves {
                let cat = targets
                    .iter()
                    .find(|(_, p)| *p == moved.from)
                    .map_or(self.cat, |(c, _)| *c);
                let c = &mut self.cats[cat];
                if let Some(items) = &mut c.items {
                    prune(items, &moved.from, moved.bytes);
                }
                if let Some(total) = &mut c.total {
                    *total = total.saturating_sub(moved.bytes);
                }
                // Still on the disk, now in the trash: the figures follow it.
                if let Some(t) = trash
                    && t != cat
                {
                    *self.cats[t].total.get_or_insert(0) += moved.bytes;
                }
                self.marked.retain(|(_, p)| !p.starts_with(&moved.from));
            }
            notes.insert(0, format!("{what} ({size}) moved to the trash · {journal}"));
        }
        self.clamp();
        self.status = Some(if notes.is_empty() {
            "Nothing moved.".to_string()
        } else {
            notes.join(" · ")
        });
    }

    // ── drawing ────────────────────────────────────────────────────────────

    fn fg(&self, color: u8) -> Style {
        self.theme.fg(color)
    }

    fn spinner(&self) -> &'static str {
        theme::spinner(self.tick)
    }

    /// What the categories account for.
    fn known(&self) -> u64 {
        self.cats.iter().filter_map(|c| c.total).sum()
    }

    fn size_label(&self, bytes: Option<u64>, floor: bool) -> String {
        match bytes {
            None => self.spinner().to_string(),
            Some(0) if floor => "no access".to_string(),
            Some(b) if floor => format!("≥{}", format::size(b)),
            Some(b) => format::size(b),
        }
    }

    /// A name with the filter's matches lit, cut to `width` characters.
    fn name_spans(
        &self,
        parts: [(&str, Style); 3],
        marks: &[usize],
        lit: Style,
        width: usize,
    ) -> (Vec<Span<'static>>, usize) {
        // Characters with their style; the middle part is the name proper.
        let mut cells: Vec<(char, Style)> = Vec::new();
        for (index, (text, style)) in parts.iter().enumerate() {
            for (i, c) in text.chars().enumerate() {
                let on = index == 1 && marks.contains(&i);
                cells.push((c, if on { lit } else { *style }));
            }
        }
        if cells.len() > width {
            cells.truncate(width.saturating_sub(1));
            cells.push(('…', parts[2].1));
        }
        let used = cells.len();
        let mut spans: Vec<Span<'static>> = Vec::new();
        for (c, style) in cells {
            match spans.last_mut() {
                Some(last) if last.style == style => last.content.to_mut().push(c),
                _ => spans.push(Span::styled(c.to_string(), style)),
            }
        }
        (spans, used)
    }

    fn draw(&mut self, frame: &mut Frame) {
        self.hits.clear();
        let [head, grid, _, body, _, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(frame.area());
        let [left, _, right] = Layout::horizontal([
            Constraint::Length(38),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .areas(body);
        self.left = left;

        self.draw_head(frame, head);
        self.draw_grid(frame, grid);
        self.draw_categories(frame, left);
        match self.view {
            View::List => self.draw_list(frame, right),
            View::Map => self.draw_map(frame, right),
        }
        self.draw_foot(frame, foot);
    }

    fn draw_head(&self, frame: &mut Frame, area: Rect) {
        let title = self.theme.title("storage");
        let usage = match &self.disk {
            Some(d) => Line::from(vec![
                Span::styled(format::size(d.used), bold()),
                Span::styled(format!(" used of {}", format::size(d.total)), self.fg(GREY)),
                Span::raw("   "),
                Span::styled(format::size(d.free), bold()),
                Span::styled(" free", self.fg(GREY)),
                Span::raw("   "),
                Span::styled(
                    format!("{}%", d.used_percent),
                    bold().patch(self.fg(match d.used_percent {
                        90.. => PALETTE[8],
                        75.. => PALETTE[4],
                        _ => PALETTE[2],
                    })),
                ),
                Span::styled(" full", self.fg(GREY)),
            ]),
            None => Line::styled("disk size unavailable", self.fg(GREY)),
        };
        frame.render_widget(Paragraph::new(vec![Line::from(title), usage]), area);

        let state = if self.scanning {
            Line::from(vec![
                Span::styled(self.spinner(), self.fg(PALETTE[0])),
                Span::styled(" measuring", self.fg(GREY)),
            ])
        } else {
            Line::styled("✓ measured", self.fg(GREY))
        };
        // What can go without a second thought, once it is known.
        let safe: Vec<&Cat> = self
            .cats
            .iter()
            .filter(|c| SAFE.iter().any(|(name, _)| *name == c.name))
            .collect();
        let safe_bytes: u64 = safe.iter().filter_map(|c| c.total).sum();
        let hint = if !self.scanning && safe_bytes > 0 {
            let floor = if safe.iter().any(|c| c.denied > 0) {
                "≥"
            } else {
                ""
            };
            let targets: Vec<&str> = SAFE.iter().map(|(_, slug)| *slug).collect();
            Line::from(vec![
                Span::styled("safe to clear ", self.fg(GREY)),
                Span::styled(
                    format!("{floor}{}", format::size(safe_bytes)),
                    bold().patch(self.fg(PALETTE[2])),
                ),
                Span::styled(
                    format!("  detox clean {}", targets.join(" ")),
                    self.fg(GREY),
                ),
            ])
        } else {
            Line::raw("")
        };
        frame.render_widget(
            Paragraph::new(vec![state, hint]).alignment(Alignment::Right),
            area,
        );
    }

    /// The disk as a waffle: one square per slice, coloured by what holds it;
    /// the category in hand stands out.
    fn draw_grid(&self, frame: &mut Frame, area: Rect) {
        let Some(disk) = &self.disk else { return };
        let cols = (area.width as usize / 2).min(64);
        let cells = cols * area.height as usize;
        if cells == 0 || disk.total == 0 {
            return;
        }
        let per = disk.total as f64 / cells as f64;
        let count = |bytes: f64| ((bytes / per).round() as usize).max(usize::from(bytes >= 1.0));

        let mut squares: Vec<(&str, Style)> = Vec::with_capacity(cells);
        for (i, cat) in self.cats.iter().enumerate() {
            let style = if i == self.cat {
                self.fg(cat.color)
            } else {
                self.fg(cat.color).add_modifier(Modifier::DIM)
            };
            squares.extend(std::iter::repeat_n(("■", style), count(cat.shown)));
        }
        let shown: f64 = self.cats.iter().map(|c| c.shown).sum();
        let other = (disk.used as f64 - shown).max(0.0);
        squares.extend(std::iter::repeat_n(("■", self.fg(FAINT + 2)), count(other)));
        squares.truncate(cells);
        squares.resize(cells, ("·", self.fg(FAINT)));

        let lines: Vec<Line> = squares
            .chunks(cols)
            .map(|row| {
                Line::from(
                    row.iter()
                        .map(|(glyph, style)| Span::styled(format!("{glyph} "), *style))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn draw_categories(&mut self, frame: &mut Frame, area: Rect) {
        let largest = self.cats.iter().map(|c| c.shown).fold(0.0, f64::max);
        let mut lines = vec![Line::styled("categories", self.fg(GREY)), Line::raw("")];

        for (i, cat) in self.cats.iter().enumerate() {
            let here = i == self.cat;
            let marked = self.marked.iter().filter(|(c, _)| *c == i).count();
            let mut spans = vec![
                Span::styled(if here { "▌ " } else { "  " }, self.fg(cat.color)),
                Span::styled("■ ", self.fg(cat.color)),
                Span::styled(
                    format!("{:<16}", cat.name),
                    if here { bold() } else { Style::new() },
                ),
                Span::styled(
                    format!("{:>10} ", self.size_label(cat.figure(), cat.at_least())),
                    self.fg(if cat.total.is_some() { BRIGHT } else { GREY }),
                ),
            ];
            let fraction = (largest > 0.0 && cat.figure().is_some()).then_some(cat.shown / largest);
            spans.extend(self.theme.bar(fraction, 6, cat.color));
            if marked > 0 {
                spans.push(Span::styled(format!(" ●{marked}"), self.fg(cat.color)));
            }
            let line = Line::from(spans);
            lines.push(if here && self.focus == Focus::Categories {
                line.style(self.theme.picked(true))
            } else {
                line
            });
            self.hits.push((
                Rect::new(area.x, area.y + 2 + i as u16, area.width, 1).intersection(area),
                Hit::Cat(i),
            ));
        }

        // Only once every category is in, or "other" would just be "not yet".
        lines.push(Line::raw(""));
        if let Some(disk) = self.disk.as_ref().filter(|_| !self.scanning) {
            let other = disk.used.saturating_sub(self.known());
            // Whatever a refused folder holds lands here: a ceiling.
            let ceiling = if self.cats.iter().any(|c| c.denied > 0) {
                "≤"
            } else {
                ""
            };
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled("■ ", self.fg(FAINT + 2)),
                Span::styled(format!("{:<16}", "System & hidden"), self.fg(GREY)),
                Span::styled(
                    format!("{:>10}", format!("{ceiling}{}", format::size(other))),
                    self.fg(GREY),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled("· ", self.fg(FAINT)),
                Span::styled(format!("{:<16}", "Free"), self.fg(GREY)),
                Span::styled(format!("{:>10}", format::size(disk.free)), self.fg(GREY)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// Category name, size, and the line under it: the filter being typed,
    /// or where the cursor is.
    fn pane_head(&self, width: usize) -> Vec<Line<'static>> {
        let cat = &self.cats[self.cat];
        let mut head = vec![
            Span::styled(cat.name, self.fg(cat.color).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::raw(self.size_label(cat.figure(), cat.at_least())),
        ];
        if let (Some(t), Some(d)) = (cat.total, &self.disk)
            && let Some(f) = share(t, Some(d.total))
        {
            head.push(Span::styled(
                format!(" · {:.0}% of disk", f * 100.0),
                self.fg(GREY),
            ));
        }
        let mode = match self.view {
            View::List => "list",
            View::Map => "map",
        };
        head.push(Span::styled(format!("   [{mode}]"), self.fg(FAINT + 4)));

        let under = if !self.filter.is_empty() {
            let count = self.rows().iter().filter(|r| r.hit).count();
            Line::from(vec![
                Span::styled("filter ", self.fg(GREY)),
                Span::styled(
                    format!("{}▏", self.filter),
                    self.fg(cat.color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        "  {count} match{} · esc clears",
                        if count == 1 { "" } else { "es" }
                    ),
                    self.fg(GREY),
                ),
            ])
        } else if let Some((path, _)) = self.selected() {
            Line::styled(
                format::truncate_start(&format::tilde(&path), width),
                self.fg(GREY),
            )
        } else {
            let roots = cat
                .roots
                .iter()
                .filter(|r| r.exists())
                .map(|r| format::tilde(r))
                .collect::<Vec<_>>()
                .join("  ");
            Line::styled(format::truncate(&roots, width), self.fg(GREY))
        };

        let mut lines = vec![Line::from(head), under];
        if cat.denied > 0 {
            lines.push(Line::styled(
                format::truncate(
                    &format!("some folders refused: {}", fsx::full_disk_access_hint()),
                    width,
                ),
                self.fg(PALETTE[4]),
            ));
        }
        lines.push(Line::raw(""));
        lines
    }

    /// A line for an empty pane, if it is empty.
    fn empty_note(&self, rows: usize) -> Option<Line<'static>> {
        match &self.cats[self.cat].items {
            None => Some(Line::styled(
                format!("{} listing…", self.spinner()),
                self.fg(GREY),
            )),
            Some(items) if items.is_empty() => Some(Line::styled("nothing here", self.fg(GREY))),
            Some(_) if rows == 0 => Some(Line::styled(
                format!("nothing matches “{}”", self.filter),
                self.fg(GREY),
            )),
            Some(_) => None,
        }
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        let width = area.width as usize;
        let mut lines = self.pane_head(width);

        const RIGHT: usize = 10 + 1 + 10 + 1 + 5;
        let name_width = width.saturating_sub(RIGHT + 1);
        lines.push(Line::styled(
            format!(
                "{:<name_width$} {:>10} {:<10} {:>5}",
                "  name", "size", "", "share"
            ),
            self.fg(GREY),
        ));

        let top = lines.len();
        let height = (area.height as usize).saturating_sub(top);
        if self.sel < self.offset {
            self.offset = self.sel;
        } else if height > 0 && self.sel >= self.offset + height {
            self.offset = self.sel + 1 - height;
        }

        let cat = &self.cats[self.cat];
        let rows = self.rows();
        lines.extend(self.empty_note(rows.len()));
        let several_roots = cat.roots.len() > 1;
        // Bars against the biggest row, so the small ones still read; the
        // percentage stays a share of the category.
        let biggest = rows.iter().filter_map(|r| r.item.bytes).max();
        let lit = self
            .fg(cat.color)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        let mut hits = Vec::new();

        for (i, row) in rows.iter().enumerate().skip(self.offset).take(height) {
            let item = row.item;
            let marked = self.is_marked(&item.path);
            let marker = match (item.dir, item.open) {
                (false, _) => "  ",
                (true, false) => "▸ ",
                (true, true) => "▾ ",
            };
            let prefix = format!(
                "{}{}{marker}",
                if marked { "● " } else { "  " },
                "  ".repeat(row.depth)
            );
            let mut suffix = String::from(if item.dir { "/" } else { "" });
            if item.open && item.children.is_none() {
                suffix.push(' ');
                suffix.push_str(self.spinner());
            }
            let name = name_of(&item.path);
            let base = if row.hit { Style::new() } else { self.fg(GREY) };
            let (mut spans, used) = self.name_spans(
                [
                    (&prefix, self.fg(cat.color)),
                    (&name, base),
                    (&suffix, self.fg(GREY)),
                ],
                &row.marks,
                lit,
                name_width,
            );

            let mut where_ = String::new();
            if row.depth == 0
                && several_roots
                && let Some(parent) = item.path.parent()
            {
                where_ = format!("  {}", format::tilde(parent));
            }
            let room = name_width.saturating_sub(used);
            let where_ = format::truncate(&where_, room);
            let pad = room - where_.chars().count();

            spans.push(Span::styled(where_, self.fg(FAINT + 4)));
            spans.push(Span::raw(" ".repeat(pad + 1)));
            spans.push(Span::styled(
                format!("{:>10} ", self.size_label(item.bytes, false)),
                self.fg(if item.bytes.is_some() { BRIGHT } else { GREY }),
            ));
            spans.extend(
                self.theme
                    .bar(item.bytes.and_then(|b| share(b, biggest)), 10, cat.color),
            );
            spans.push(Span::styled(
                match item.bytes.and_then(|b| share(b, cat.total)) {
                    Some(f) => format!(" {:>4.0}%", f * 100.0),
                    None => String::from("      "),
                },
                self.fg(GREY),
            ));
            let y = area.y + lines.len() as u16;
            hits.push((
                Rect::new(area.x, y, area.width, 1).intersection(area),
                Hit::Row(i),
            ));
            let on = i == self.sel && self.focus == Focus::Items;
            lines.push(Line::from(spans).style(self.theme.picked(on)));
        }
        drop(rows);
        self.hits.extend(hits);
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// The level under the cursor as a treemap: area is size.
    fn draw_map(&mut self, frame: &mut Frame, area: Rect) {
        let head = self.pane_head(area.width as usize);
        let [top, map] =
            Layout::vertical([Constraint::Length(head.len() as u16), Constraint::Fill(1)])
                .areas(area);
        frame.render_widget(Paragraph::new(head), top);

        let rows = self.rows();
        if let Some(note) = self.empty_note(rows.len()) {
            frame.render_widget(Paragraph::new(note), map);
            return;
        }
        let picked = (self.focus == Focus::Items).then_some(self.sel);
        let mut level: Vec<(usize, u64)> = siblings(&rows, picked.unwrap_or(0))
            .into_iter()
            .filter_map(|i| rows[i].item.bytes.filter(|b| *b > 0).map(|b| (i, b)))
            .collect();
        level.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        let whole: u64 = level.iter().map(|(_, b)| b).sum();
        let weights: Vec<f64> = level.iter().map(|(_, b)| *b as f64).collect();
        let rects = squarify(&weights, map);

        let cat = &self.cats[self.cat];
        let start = PALETTE.iter().position(|c| *c == cat.color).unwrap_or(0);
        let mut hits = Vec::new();
        for (k, ((i, bytes), rect)) in level.iter().zip(rects).enumerate() {
            if rect.is_empty() {
                continue;
            }
            hits.push((rect, Hit::Row(*i)));
            let item = rows[*i].item;
            let on = picked == Some(*i);
            let marked = self.is_marked(&item.path);
            // A one-column gutter on the right keeps neighbours apart.
            let inner = if rect.width > 2 {
                Rect {
                    width: rect.width - 1,
                    ..rect
                }
            } else {
                rect
            };
            let w = inner.width as usize;
            let mut name = format!(
                "{}{}{}",
                if marked { "● " } else { "" },
                name_of(&item.path),
                if item.dir { "/" } else { "" }
            );
            name = format::truncate(&name, w);
            let mut lines = vec![Line::styled(name, bold())];
            if inner.height >= 2 {
                lines.push(Line::raw(format::truncate(&format::size(*bytes), w)));
            }
            if inner.height >= 3
                && let Some(f) = share(*bytes, Some(whole))
            {
                lines.push(Line::raw(format!("{:.0}%", f * 100.0)));
            }
            let style = match (self.theme.0, on) {
                (true, true) => Style::new()
                    .bg(Color::Indexed(PAPER))
                    .fg(Color::Indexed(INK)),
                (true, false) => Style::new()
                    .bg(Color::Indexed(PALETTE[(start + k) % PALETTE.len()]))
                    .fg(Color::Indexed(INK)),
                (false, true) => Style::new().add_modifier(Modifier::REVERSED),
                (false, false) => Style::new(),
            };
            frame.render_widget(Paragraph::new(lines).style(style), inner);
        }
        drop(rows);
        self.hits.extend(hits);
    }

    fn draw_foot(&self, frame: &mut Frame, area: Rect) {
        let line = if let Some(targets) = &self.confirm {
            let what = match targets.as_slice() {
                [(_, one)] => name_of(one),
                many => format!("{} items", many.len()),
            };
            let sizes: Vec<Option<u64>> =
                targets.iter().map(|(c, p)| self.bytes_of(*c, p)).collect();
            let floor = if sizes.iter().any(Option::is_none) {
                "≥"
            } else {
                ""
            };
            let size = format::size(sizes.iter().flatten().sum());
            let dry = if self.ctx.dry_run { " (dry run)" } else { "" };
            Line::from(vec![
                Span::styled(
                    format!("Move {what} ({floor}{size}) to the trash{dry}? "),
                    self.fg(PALETTE[4]).add_modifier(Modifier::BOLD),
                ),
                Span::styled("y / n", self.fg(GREY)),
            ])
        } else if let Some(status) = &self.status {
            Line::raw(status.clone())
        } else if !self.marked.is_empty() {
            let (bytes, unsure) = self.marked_size();
            let mut spans = vec![Span::styled(
                format!(
                    "● {} marked · {}{}   ",
                    outermost(&self.marked).len(),
                    if unsure { "≥" } else { "" },
                    format::size(bytes)
                ),
                self.fg(self.cats[self.cat].color)
                    .add_modifier(Modifier::BOLD),
            )];
            if !cfg!(windows) {
                spans.extend(self.theme.keys(&[("^D", "trash them")]));
            }
            spans.extend(self.theme.keys(&[
                ("space", "toggle"),
                ("^A", "all / none"),
                ("esc", "unmark"),
            ]));
            Line::from(spans)
        } else {
            let mut keys = vec![
                ("type", "filter"),
                ("space", "mark"),
                ("←→", "open"),
                ("^T", "map / list"),
            ];
            if cfg!(windows) {
                keys.push(("^O", "Explorer"));
            } else {
                keys.extend([(
                    "^O",
                    if cfg!(target_os = "linux") {
                        "show folder"
                    } else {
                        "Finder"
                    },
                )]);
                keys.push(("^D", "trash"));
            }
            keys.push(("esc", "quit"));
            Line::from(self.theme.keys(&keys))
        };
        frame.render_widget(Paragraph::new(line), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, bytes: u64, children: Option<Vec<Item>>) -> Item {
        Item {
            path: PathBuf::from(path),
            dir: children.is_some(),
            bytes: Some(bytes),
            open: true,
            children,
        }
    }

    fn names(tree: &[Item], filter: &str) -> Vec<String> {
        let mut rows = Vec::new();
        visible(tree, 0, filter, &mut rows);
        rows.iter().map(|r| name_of(&r.item.path)).collect()
    }

    #[test]
    fn pruning_takes_the_size_off_every_folder_above() {
        let mut tree = vec![item(
            "/a",
            100,
            Some(vec![item("/a/b", 60, Some(vec![item("/a/b/c", 40, None)]))]),
        )];
        assert!(prune(&mut tree, Path::new("/a/b/c"), 40));
        assert_eq!(tree[0].bytes, Some(60));
        let b = &tree[0].children.as_ref().unwrap()[0];
        assert_eq!(b.bytes, Some(20));
        assert!(b.children.as_ref().unwrap().is_empty());
        assert_eq!(names(&tree, "").len(), 2);
        assert!(!prune(&mut tree, Path::new("/elsewhere"), 1));
    }

    #[test]
    fn filtering_keeps_matches_and_the_folders_that_hold_them() {
        let tree = vec![
            item(
                "/Lib",
                9,
                Some(vec![item(
                    "/Lib/Docker",
                    5,
                    Some(vec![item("/Lib/Docker/x", 1, None)]),
                )]),
            ),
            item("/Other", 1, None),
        ];
        // The match, its parent folder, and everything inside the match.
        assert_eq!(names(&tree, "dock"), ["Lib", "Docker", "x"]);
        assert_eq!(names(&tree, "other"), ["Other"]);
        assert!(names(&tree, "zzz").is_empty());
        assert_eq!(names(&tree, "").len(), 4);
        // Fuzzy: letters in order, gaps allowed, any case.
        assert_eq!(names(&tree, "dkr"), ["Lib", "Docker", "x"]);
        assert_eq!(fuzzy("Visual Studio Code", "vsc"), Some(vec![0, 2, 14]));
        assert_eq!(fuzzy("abc", "cab"), None);
    }

    #[test]
    fn a_marked_folder_swallows_what_it_holds() {
        let marked = vec![
            (0, PathBuf::from("/a/b")),
            (0, PathBuf::from("/a")),
            (1, PathBuf::from("/c")),
        ];
        let kept: Vec<PathBuf> = outermost(&marked).into_iter().map(|(_, p)| p).collect();
        assert_eq!(kept, [PathBuf::from("/a"), PathBuf::from("/c")]);
    }

    #[test]
    fn the_treemap_tiles_the_area_without_overlap() {
        let area = Rect::new(3, 2, 80, 24);
        let weights = [500.0, 250.0, 120.0, 60.0, 40.0, 20.0, 10.0];
        let rects = squarify(&weights, area);
        assert_eq!(rects.len(), weights.len());
        let covered: u32 = rects
            .iter()
            .map(|r| u32::from(r.width) * u32::from(r.height))
            .sum();
        assert_eq!(covered, u32::from(area.width) * u32::from(area.height));
        for (i, a) in rects.iter().enumerate() {
            assert!(area.contains(a.as_position()) || a.is_empty());
            for b in &rects[i + 1..] {
                assert!(a.intersection(*b).is_empty(), "{a:?} overlaps {b:?}");
            }
        }
        // The biggest weight gets the biggest tile.
        let size = |r: &Rect| u32::from(r.width) * u32::from(r.height);
        assert!(rects.iter().all(|r| size(r) <= size(&rects[0])));
    }
}

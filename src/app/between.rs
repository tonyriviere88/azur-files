//! Tabs between windows: a drag that leaves the window, and one that arrives.
//!
//! A drag of tabs belongs to the window it began in until the pointer leaves it, and from there it is
//! one of three things, decided by what is under the pointer **on the desktop** and not by what the
//! window can see of it:
//!
//! - **another window of this program** — which is told, thirty times a second, that the tabs are
//!   over it, and draws the same compass a drag of its own would; and on release is handed the tabs
//!   and says whether it took them. Only then do they leave this window.
//! - **anything else**, which is the desktop as far as a tab is concerned — a new window, started
//!   as a new process, at the pointer, holding the tabs *and the panes they were in*. Unless the
//!   tabs are everything this window has: a new window with the same contents is the same window
//!   somewhere else, so the window is moved there instead.
//! - **nothing at all**: Escape, which puts everything back — and is *used up* doing it, so the
//!   listing under the drag does not also clear its selection.
//!
//! The pointer is asked of the system and not of egui. While a button is down winit holds the
//! mouse for the window, so the events keep coming from outside it, but where they say the pointer
//! is is in this window's coordinates and says nothing about what is *there*.
//!
//! The wire is [`crate::handover::sys`]; what travels is a [`Handover`]: where each tab points and
//! the trail behind it, the arrangement of panes when a whole window is being made, and nothing
//! else. The window that receives them reads the folders again.
//!
//! # What does not happen
//!
//! **A tab is never in neither window.** The sender removes its tabs after the other side has said it
//! has them: for a window that is already open, its reply to the drop; for a new one, the new
//! process showing a window of its own, which is looked for each frame ([`Pending`]) and given up on
//! when the process ends or [`OPENING`] seconds pass — with the tabs still here and the file the
//! process was to read taken back. The cost of a failure between the two is a tab in two places.
//!
//! **Every tab a window has does not go to another one while a copy is running**, because the
//! window closing behind them is held off until the copy is answered for — see
//! `App::mind_the_close` — and a close that does not happen leaves the same tabs in both.
//!
//! **A diff does not travel.** A folder comparison is two panes and a question, and a handover has one
//! path per tab. It stays where it is, and a drag of nothing but diffs leaves with nothing.

use super::*;
use egui::{pos2, Pos2};
use crate::handover::{self, sys, Handover};

/// A drag from another window that is over this one, while it is.
pub(super) struct Foreign {
    /// Where the pointer is, in screen pixels.
    at: [i32; 2],
    /// What the ghost says.
    title: String,
    /// When the other window last said so, by this window's clock. A drag that goes quiet — the
    /// other window closed, or hung — is a drag that ended.
    seen: f64,
}

/// A new window that was started with tabs from this one, and has not shown itself yet.
pub(super) struct Pending {
    /// The tabs it was given, which leave this window when it is there.
    pub(super) uids: Vec<u64>,
    pub(super) spawned: sys::Spawned,
    /// When it was started, by this window's clock.
    pub(super) since: f64,
}

/// How long a new window has to show itself before it is taken to have failed. A cold start of a
/// debug build on a slow disk is a few seconds; a process that is going to open has opened by this.
const OPENING: f64 = 20.0;
/// How often the window under a drag is told it is there.
const HOVER_EVERY: f64 = 1.0 / 30.0;
/// How long without being told before a drag over this window is taken to be over.
const STALE: f64 = 0.5;
/// Where a new window's top-left goes, back from the pointer, in points: far enough that the pointer
/// is over the tabs, which is where it was.
const WINDOW_BACK: f32 = 110.0;
const WINDOW_UP: f32 = 18.0;

impl App {
    /// The tabs `uids` as a handover — the panes they were in, in layout order, with the tree
    /// trimmed to those panes — and which of them it carries: every one but a folder diff.
    pub(super) fn handover_of(&self, uids: &[u64]) -> Option<(Handover, Vec<u64>)> {
        let mut order = Vec::new();
        self.layout.panes(&mut order);
        let keyed = self.outer(self.focused);

        let mut panes = Vec::new();
        let mut kept = Vec::new();
        let mut sent = Vec::new();
        let mut focus = 0;
        for id in &order {
            let Some(pane) = self.pane_ref(*id) else {
                continue;
            };
            let mut tabs = Vec::new();
            let mut active = 0;
            for (at, tab) in pane.tabs.iter().enumerate() {
                if !uids.contains(&tab.uid) || tab.diff.is_some() {
                    continue;
                }
                if at == pane.active {
                    active = tabs.len();
                }
                tabs.push(handover::Tab {
                    history: tab.history.clone(),
                    at: tab.at.min(tab.history.len().saturating_sub(1)),
                });
                sent.push(tab.uid);
            }
            if tabs.is_empty() {
                continue;
            }
            if *id == keyed {
                focus = panes.len();
            }
            kept.push(*id);
            panes.push(handover::Pane { tabs, active });
        }
        if panes.is_empty() {
            return None;
        }

        // The tree, less every pane that carries nothing: written, read back as a copy, and the
        // empty panes removed from that, which is what closing them would do to the real one.
        let layout = if panes.len() > 1 {
            dock::Node::decode(&self.layout.encode(), &order).map(|mut copy| {
                for id in order.iter().filter(|id| !kept.contains(id)) {
                    copy.remove(*id);
                }
                copy.encode()
            })
        } else {
            None
        };
        Some((
            Handover {
                panes,
                layout,
                focus,
                at: None,
            },
            sent,
        ))
    }

    /// A tab as a handover describes it: showing what this window shows, and with the trail behind it.
    fn tab_from(&self, theirs: &handover::Tab) -> Tab {
        let mut tab = Tab::showing(theirs.path(), self.show_hidden, self.sort);
        tab.history = theirs.history.clone();
        tab.at = theirs.at;
        tab
    }

    /// Put the trails of a handover this window was **opened with** back on its tabs. The panes
    /// came through the settings, which hold a folder per tab and not the folders behind it.
    pub(crate) fn adopt_trails(&mut self, handover: &Handover) {
        let theirs = handover.panes.iter().flat_map(|pane| pane.tabs.iter());
        let ours = self.panes.iter_mut().flat_map(|pane| pane.tabs.iter_mut());
        for (theirs, tab) in theirs.zip(ours) {
            if theirs.path() == tab.path {
                tab.history = theirs.history.clone();
                tab.at = theirs.at;
            }
        }
    }

    /// Put tabs another window handed over where the drop said: into a strip, onto a pane, or into
    /// a pane of their own. A drop that said nowhere goes into the pane the keyboard is in, because
    /// the other window has already counted them as taken.
    pub(super) fn adopt_tabs(&mut self, handover: Handover, to: chrome::Drop) {
        let mut tabs: Vec<Tab> = handover
            .flattened()
            .panes
            .iter()
            .flat_map(|pane| pane.tabs.iter())
            .map(|tab| self.tab_from(tab))
            .collect();
        if tabs.is_empty() {
            return;
        }
        let exists = |app: &Self, id: PaneId| app.pane_ref(id).is_some();
        match to {
            chrome::Drop::Split { pane, side } if exists(self, pane) => {
                let mut rest = tabs.drain(..);
                let first = rest.next().expect("checked above");
                let rest: Vec<Tab> = rest.collect();
                let id = self.spawn_pane(first);
                if let Some(fresh) = self.pane_mut(id) {
                    fresh.tabs.extend(rest);
                }
                if !self.layout.split(pane, side, id) {
                    let anchor = self.focused;
                    self.layout.split(anchor, Side::Right, id);
                }
                self.focused = id;
            }
            chrome::Drop::Strip { pane, index } if exists(self, pane) => {
                self.insert_tabs(pane, index, tabs);
            }
            chrome::Drop::Into { pane } if exists(self, pane) => {
                self.insert_tabs(pane, usize::MAX, tabs);
            }
            _ => {
                let pane = self.outer(self.focused);
                self.insert_tabs(pane, usize::MAX, tabs);
            }
        }
        self.config_dirty = true;
    }

    /// `tabs` into `pane`'s strip at `at`, the first of them in front.
    fn insert_tabs(&mut self, pane: PaneId, at: usize, tabs: Vec<Tab>) {
        let Some(target) = self.pane_mut(pane) else {
            return;
        };
        let first = at.min(target.tabs.len());
        for (offset, tab) in tabs.into_iter().enumerate() {
            target.tabs.insert(first + offset, tab);
        }
        target.show_tab(first);
        self.focused = pane;
    }

    // ---------------------------------------------------------------------
    // Every frame
    // ---------------------------------------------------------------------

    /// What a frame does about other windows, between drawing the panes and resolving a drag.
    /// Returns whether this window's own drag, if there is one, is still its own to resolve: it is
    /// not once the pointer has left, because from there the drag is the desktop's.
    pub(super) fn between_windows(&mut self, ui: &mut Ui, theme: &Theme) -> bool {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.hear_other_windows(ui, theme, now);
        if !self.pending.is_empty() {
            let up: Vec<u32> = sys::others().iter().map(|other| other.process).collect();
            self.settle(&ctx, now, &up);
        }

        let Some(drag) = self.drag.as_ref().filter(|d| d.live) else {
            self.stop_hovering();
            return self.drag.is_some();
        };
        // Back out of it, from anywhere.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.drag = None;
            self.stop_hovering();
            return false;
        }
        let title = drag.title.clone();
        let window = self.owner.0;
        // No window handle is a window nobody can leave: a test, or a capture.
        let Some(at) = (window != 0).then(sys::cursor).flatten() else {
            return true;
        };
        if sys::inside(window, at) {
            self.stop_hovering();
            return true;
        }

        let target = sys::window_at(at);
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if ctx.input(|i| i.pointer.any_down()) {
            match target {
                Some(other) => {
                    if self.over != Some(other.window) {
                        self.stop_hovering();
                    }
                    if now - self.hover_sent >= HOVER_EVERY {
                        self.hover_sent = now;
                        self.over = Some(other.window);
                        sys::hover(other.window, at, &title);
                    }
                }
                None => self.stop_hovering(),
            }
            // The other window forgets a drag it has not heard of for half a second, and a pointer
            // held still sends no events of its own.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return false;
        }
        self.let_go_outside(&ctx, at, target.map(|other| other.window));
        false
    }

    /// Tell the window this drag was over that it is not any more.
    fn stop_hovering(&mut self) {
        if let Some(window) = self.over.take() {
            sys::leave(window, [0, 0]);
        }
    }

    /// The button came up outside this window: into another one, or into a new one.
    pub(super) fn let_go_outside(&mut self, ctx: &egui::Context, at: [i32; 2], over: Option<isize>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        // The window the drag was over is about to be given the tabs, which is what ends its preview.
        self.over = None;
        // Tabs already on their way to a window that is still opening are not sent twice.
        let carried: Vec<u64> = drag
            .tabs
            .iter()
            .copied()
            .filter(|uid| !self.pending.iter().any(|opening| opening.uids.contains(uid)))
            .collect();
        if carried.is_empty() {
            return;
        }
        let Some((mut tabs, sent)) = self.handover_of(&carried) else {
            self.report("A folder comparison cannot be moved to another window".to_owned());
            return;
        };
        let all = self.tabs().all(|tab| sent.contains(&tab.uid));

        if let Some(window) = over {
            if all && self.ops.copying() {
                self.report("Finish or stop the copy before moving every tab away".to_owned());
                return;
            }
            if sys::give(window, at, &tabs) {
                sys::raise(window);
                self.sent_away(ctx, &sent, all);
            } else {
                self.report("The other window did not take the tabs".to_owned());
            }
            return;
        }

        let scale = ctx.pixels_per_point();
        let place = [
            at[0] - (WINDOW_BACK * scale) as i32,
            at[1] - (WINDOW_UP * scale) as i32,
        ];
        if all {
            // Every tab the window has, dropped on the desktop: the window itself is what moved. A
            // maximised one has nowhere to go.
            if !self.maximized {
                sys::move_window(self.owner.0, place);
            }
            return;
        }
        tabs.at = Some(place);
        match sys::open_window(&tabs, None) {
            // The tabs stay until the window is there to have them: see [`Pending`].
            Some(spawned) => {
                self.pending.push(Pending {
                    uids: sent,
                    spawned,
                    since: ctx.input(|i| i.time),
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            None => self.report("Could not open a new window".to_owned()),
        }
    }

    /// Let the tabs go to the new windows that have shown themselves, and give up on the ones that
    /// will not: a process that has ended, or one that has been starting for [`OPENING`] seconds.
    /// `up` is the process of every other window of this program that is open.
    pub(super) fn settle(&mut self, ctx: &egui::Context, now: f64, up: &[u32]) {
        for mut opening in std::mem::take(&mut self.pending) {
            if up.contains(&opening.spawned.process) {
                self.sent_away(ctx, &opening.uids, false);
            } else if opening.spawned.ended() || now - opening.since > OPENING {
                opening.spawned.discard();
                self.report("The new window did not open, so its tabs stay here".to_owned());
            } else {
                self.pending.push(opening);
            }
        }
        if !self.pending.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Start `exe` holding every tab this window has, when other windows are open and the saved
    /// session is therefore theirs. Whether it was started.
    pub(super) fn relaunch_with_tabs(&self, exe: &std::path::Path) -> bool {
        if sys::others().is_empty() {
            return false;
        }
        let all: Vec<u64> = self.tabs().map(|tab| tab.uid).collect();
        self.handover_of(&all)
            .is_some_and(|(tabs, _)| sys::open_window(&tabs, Some(exe)).is_some())
    }

    /// The tabs `sent` are somebody else's now: gone from here, and the window with them when they
    /// were everything it had.
    pub(super) fn sent_away(&mut self, ctx: &egui::Context, sent: &[u64], all: bool) {
        if all {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.take_tabs(sent, None);
        self.picked.retain(|uid| !sent.contains(uid));
        self.config_dirty = true;
    }

    /// What other windows have said: a drag is over this one, is not, or has let go.
    fn hear_other_windows(&mut self, ui: &mut Ui, theme: &Theme, now: f64) {
        for message in sys::take_messages() {
            match message {
                sys::Message::Hover { at, title } => {
                    self.foreign = Some(Foreign {
                        at,
                        title,
                        seen: now,
                    });
                }
                sys::Message::Leave => self.foreign = None,
                sys::Message::Drop { at, tabs } => {
                    self.foreign = None;
                    let state = chrome::foreign_drag(String::new());
                    let to = match self.foreign_pointer(ui, at) {
                        Some(pointer) => chrome::land_foreign(&self.panes, &self.tab_slots, &state, pointer),
                        None => chrome::Drop::Nowhere,
                    };
                    self.actions.push(Action::AdoptTabs { tabs, to });
                }
            }
        }

        let Some(foreign) = &self.foreign else {
            return;
        };
        if now - foreign.seen > STALE {
            self.foreign = None;
            return;
        }
        let state = chrome::foreign_drag(foreign.title.clone());
        if let Some(pointer) = self.foreign_pointer(ui, foreign.at) {
            chrome::show_foreign(ui, theme, &self.panes, &self.tab_slots, &state, pointer);
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Where a screen position is in this window, in points.
    fn foreign_pointer(&self, ui: &Ui, at: [i32; 2]) -> Option<Pos2> {
        let [x, y] = sys::to_client(self.owner.0, at)?;
        let scale = ui.ctx().pixels_per_point();
        Some(pos2(x / scale, y / scale))
    }
}

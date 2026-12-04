//! The title bar: the tab strips, the window buttons, and the drag that docks a
//! tab into a split.
//!
//! The window asks the platform not to draw its own caption
//! (`with_decorations(false)`), so everything a title bar does is done here —
//! including the resize borders, which come free with a decorated window and have
//! to be built by hand without one.
//!
//! # Where the tabs are
//!
//! **Above the pane they belong to.** A strip is laid out at its pane's own x-range rather
//! than packed along the bar, so a tab is directly over the listing it governs and there is
//! nothing to work out about which is which.
//!
//! For the top row of panes that place is the title bar, which is the strip of window
//! immediately above them. A pane in any row below has nothing above it but another pane,
//! so its row gets a band of its own — painted like the title bar, because for that row
//! that is exactly what it is — and the band's height comes off the top of the panes under
//! it. [`plan_strips`] decides all of this before anything is drawn, which is why the panes
//! are laid out before the bar rather than after.
//!
//! [`tab_strip`] draws a strip at any rect and every strip goes through it, so a tab
//! behaves identically wherever it ends up.
//!
//! # Why the whole drag gesture lives in this file
//!
//! [`resolve_drag`] runs after the panes have been drawn, so the rects it tests the
//! pointer against are this frame's. It paints its preview into a foreground layer,
//! which is ordered above the panes regardless of when it was added to. One place owns
//! the gesture, and nothing has to be threaded through the rest of the frame.

use azur_egui_theme::icons as azur_icons;
use azur_egui_theme::tokens::{radius, row, space};
use egui::{
    pos2, vec2, Color32, CornerRadius, Id, LayerId, Order, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
};

use crate::app::{Action, WindowAction};
use crate::dock::{self, Zone};
use crate::icons;
use crate::pane::{Pane, PaneId};
use crate::theme::Theme;
use crate::ui::{icon_rect, truncated, TOOL_ICON, TOOL_SIZE};

/// `tokens::row::TITLE_BAR`.
pub const HEIGHT: f32 = row::TITLE_BAR;

/// How far down the top edge belongs to the window-resize band rather than to the
/// title bar.
///
/// Everything in the title bar takes its input from below this line, so the two
/// never compete: Windows' own top edge is four pixels, and it is reliably hittable.
pub const TOP_BAND: f32 = 4.0;

/// How far along each edge a corner claims.
const CORNER: f32 = 16.0;

/// How far in from each edge the window-resize bands reach.
///
/// This used to be [`crate::ui::GUTTER`], and the bands' whole claim to never stealing a click
/// was that the panels stopped short of it. They no longer do — the panels reach the window's
/// edges — so these four points are taken *out of* the panels, which is what every window with
/// chrome of its own does on this platform: the frame is inside the client area or there is no
/// frame to grab.
///
/// What that costs, measured rather than assumed: the listing's scrollbar is `10` points wide at
/// the right edge, so `6` of it stays grabbable, which
/// `the_scrollbar_survives_the_window_resize_band` holds. The other three edges give up a row's
/// left padding, the status line's bottom, and nothing respectively. A maximised window skips
/// the bands entirely, because there is nothing to resize.
const RESIZE_BAND: f32 = space::S2;

/// How much of a strip a tab leaves above itself, and the only air around one.
///
/// The same four points the window's top resize edge claims, so a tab in the title bar starts
/// below that edge rather than racing it for the pointer — and a tab in a band of its own keeps
/// the same shoulder, so it looks the same wherever it is.
const TAB_TOP: f32 = TOP_BAND;
/// A tab's height in a band of its own. In the title bar it takes the bar's height instead;
/// either way it reaches the bottom edge, which is what makes it read as a browser tab rather
/// than as a chip floating in a strip.
const TAB_HEIGHT: f32 = TOOL_SIZE;
/// Only the top corners, and only just.
///
/// A browser tab is a shape with a bottom edge welded to the content below it, so rounding that
/// edge would be rounding a join that is not there.
const TAB_CORNER: CornerRadius = CornerRadius {
    nw: radius::SMALL,
    ne: radius::SMALL,
    sw: 0,
    se: 0,
};
/// The same tab in a Fluent palette: WinUI's `TabView`, whose top corners take the overlay radius.
const FLUENT_TAB_CORNER: CornerRadius = CornerRadius {
    nw: radius::LARGE,
    ne: radius::LARGE,
    sw: 0,
    se: 0,
};
const TAB_MIN: f32 = 52.0;
const TAB_MAX: f32 = 220.0;
/// Two points off the top of a tab's name, and of every other name on this bar.
///
/// The third time this program has needed the same two points — see
/// [`crate::ui::filelist::CELL_LIFT`] and the breadcrumb's `TEXT_LIFT`, which say it at length.
/// A line of text centred in a box is centred on its *line box*, which reserves room under the
/// baseline for descenders, so a name beside a 14px glyph centred on its own ink sits low. Every
/// name in a tab is x-height and ascenders; the room being reserved is for descenders most of
/// them do not have.
const TEXT_LIFT: f32 = 2.0;
/// Where a tab's glyph starts, in from its left edge — the dragged tab's ghost too, so the two are
/// laid out alike.
const GLYPH_X: f32 = 8.0;
/// Everything in a tab that is not its label: two 14px glyphs, the gaps around
/// them, and the padding at each end.
const TAB_FURNITURE: f32 = GLYPH_X + TOOL_ICON + space::S2 + space::S2 + TOOL_ICON + space::S2;

/// A tab being dragged.
pub struct TabDrag {
    pub pane: PaneId,
    pub tab: usize,
    /// Where in the tab the pointer took hold, so the ghost does not jump.
    pub grab_dx: f32,
    pub title: String,
    /// Every tab the drag carries, by [`crate::pane::Tab::uid`] and in the order they sit in the
    /// window — the grabbed one among them. One entry is the ordinary drag of one tab.
    pub tabs: Vec<u64>,
    /// Whether the pointer has moved far enough for this to be a drag rather than
    /// a click that has not finished yet.
    pub live: bool,
}

impl TabDrag {
    /// How many of the carried tabs are in `pane`, and where in its strip.
    fn carried_in(&self, pane: &Pane) -> Vec<usize> {
        pane.tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| self.tabs.contains(&tab.uid))
            .map(|(at, _)| at)
            .collect()
    }
}

/// Where a dragged tab would land.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drop {
    /// Into a pane's own strip, at this position.
    Strip { pane: PaneId, index: usize },
    /// Onto a pane, splitting it.
    Split { pane: PaneId, side: crate::pane::Side },
    /// Onto a pane's centre: move the tab there.
    Into { pane: PaneId },
    Nowhere,
}

/// One tab's place on screen, resolved for this frame.
pub struct Slot {
    pub pane: PaneId,
    pub tab: usize,
    pub rect: Rect,
}

/// A caption button's width. The platform's are 46×32, and matching that is what makes
/// this window read as a window.
const CAPTION_WIDTH: f32 = 46.0;

/// The title bar's own rect, given the window.
pub fn bar_rect(screen: Rect) -> Rect {
    Rect::from_min_size(screen.min, vec2(screen.width(), HEIGHT))
}

/// Where the title bar's content begins: past the application mark.
pub fn content_left(bar: Rect) -> f32 {
    bar.left() + space::S2 + TOOL_SIZE + space::S2
}

/// Where it has to stop: the left edge of the caption buttons.
pub fn controls_left(bar: Rect) -> f32 {
    bar.right() - CAPTION_WIDTH * 3.0
}

/// The room a row of tab strips needs when it is not in the title bar.
pub const STRIP_ROW: f32 = TAB_HEIGHT + space::S2 * 2.0;

/// Below this a strip is not worth putting in the title bar: one tab shrunk to its
/// glyphs, plus the `+`.
const MIN_STRIP: f32 = TAB_MIN + TOOL_SIZE + space::S2 * 2.0;

/// One row of panes' tab strips, drawn on a band of its own.
pub struct StripRow {
    /// The band to fill. Painted like the title bar, because that is what it is.
    pub band: Rect,
    /// Where each pane's strip goes inside it.
    pub strips: Vec<(PaneId, Rect)>,
}

/// Where every pane's tab strip goes.
pub struct StripPlan {
    /// Strips that fit in the title bar — the top row of panes.
    pub in_bar: Vec<(PaneId, Rect)>,
    /// A band per row of panes that could not use the title bar: every row below the
    /// first, and the first as well when the caption buttons leave it too little room.
    pub rows: Vec<StripRow>,
}

/// Decide where each pane's tabs go, and take the room they need out of the panes.
///
/// A tab belongs directly above the pane it governs, so a strip is laid out at that pane's
/// own x-range rather than packed from the left. The top row of panes can use the title bar
/// for that — it is the strip of window directly above them. A pane in any row below has
/// nothing above it but another pane, so its row gets a band of its own, painted like the
/// title bar and taking [`STRIP_ROW`] off the top of the panes in that row.
///
/// `panes` is adjusted in place, which is why this runs before anything is drawn.
///
/// The first row falls back to a band too when the caption buttons would leave one of its
/// strips under [`MIN_STRIP`] — all of it or none of it, because a window with one pane's
/// tabs in the bar and another's in a band below reads as a bug rather than as a rule.
///
/// `left` is where the title bar's tabs may begin: [`content_left`], or further right while the
/// update badge is beside the mark — see [`badge_room`].
pub fn plan_strips(panes: &mut [(PaneId, Rect)], bar: Rect, left: f32) -> StripPlan {
    let mut plan = StripPlan {
        in_bar: Vec::new(),
        rows: Vec::new(),
    };
    if panes.is_empty() {
        return plan;
    }

    // Rows, by top edge. Panes in one row share a top because that is what a row *is*
    // in a tree of splits; rounding absorbs the half-point a ratio can land on.
    let mut tops: Vec<i32> = panes.iter().map(|(_, r)| r.top().round() as i32).collect();
    tops.sort_unstable();
    tops.dedup();

    let row_of = |top: i32, panes: &[(PaneId, Rect)]| -> Vec<(PaneId, Rect)> {
        let mut row: Vec<(PaneId, Rect)> = panes
            .iter()
            .filter(|(_, r)| r.top().round() as i32 == top)
            .copied()
            .collect();
        row.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        row
    };

    // ---- The top row, if the title bar can hold it ----------------------
    let right = controls_left(bar) - space::S3;
    let first = row_of(tops[0], panes);
    let candidates: Vec<(PaneId, Rect)> = first
        .iter()
        .map(|(id, rect)| {
            let strip = Rect::from_min_max(
                pos2(rect.left().max(left), bar.top()),
                pos2(rect.right().min(right), bar.bottom()),
            );
            (*id, strip)
        })
        .collect();
    let fits = right > left
        && candidates
            .iter()
            .all(|(_, strip)| strip.width() >= MIN_STRIP.min(right - left));

    let banded: &[i32] = if fits {
        plan.in_bar = candidates;
        &tops[1..]
    } else {
        &tops[..]
    };

    // ---- A band for every other row -------------------------------------
    //
    // **Membership is decided against the tops the panes came in with**, not against `panes`, which
    // this loop is in the middle of moving. Taking a band's height off a pane (below) pushes its top
    // down by `STRIP_ROW`; ask `panes` again afterwards and that pane answers to the *next* row down
    // whenever the two rows are `STRIP_ROW` apart. It then gets a strip in both, so its tabs are laid
    // out twice under one `Id::new(("tab", pane, index))` — egui's duplicate-id warning, in red, over
    // two stacked copies of the same tab bar.
    //
    // Which is reachable by dragging: with the window split in four and the left divider moving, the
    // left column's bottom top sweeps continuously past the right column's, and one of the pixels it
    // crosses is exactly `STRIP_ROW` below the row above. A glitch that appears for one frame of a
    // drag and leaves nothing behind.
    let arrived: Vec<(PaneId, Rect)> = panes.to_vec();
    for &top in banded {
        let row = row_of(top, &arrived);
        let (from, to) = row.iter().fold((f32::MAX, f32::MIN), |(from, to), (_, r)| {
            (from.min(r.left()), to.max(r.right()))
        });
        plan.rows.push(StripRow {
            band: Rect::from_min_max(pos2(from, top as f32), pos2(to, top as f32 + STRIP_ROW)),
            strips: row
                .iter()
                .map(|(id, rect)| {
                    (
                        *id,
                        Rect::from_min_max(
                            pos2(rect.left(), top as f32),
                            pos2(rect.right(), top as f32 + STRIP_ROW),
                        ),
                    )
                })
                .collect(),
        });
        // The band's room comes out of the panes under it. A pane squeezed shorter than
        // its own strip keeps the strip — losing the tabs would lose the way out.
        for (id, rect) in panes.iter_mut() {
            if row.iter().any(|(row_id, _)| row_id == id) {
                rect.min.y = (rect.top() + STRIP_ROW).min(rect.bottom());
            }
        }
    }

    plan
}

/// Draw the title bar. Everything it resolves goes into `out`.
///
/// Returns where every tab in the window ended up, which the drag resolution needs.
#[allow(clippy::too_many_arguments)]
pub fn title_bar(
    ui: &mut Ui,
    t: &Theme,
    panes: &[Pane],
    strips: &[(PaneId, Rect)],
    focused: PaneId,
    maximized: bool,
    // Whether the panel down the left is showing, for the entry in the menu under the mark.
    sidebar: bool,
    // Whether `Win+E` opens this build, for the tick beside it in that same menu. A copy of what
    // the registry said — see `crate::shell::winkey`, which is where the answer lives.
    win_key: bool,
    // The update setting's tick, and the badge beside the mark when there is one to show.
    update: Update<'_>,
    drag: &Option<TabDrag>,
    // The tabs `Ctrl+click` has picked, by uid.
    picked: &[u64],
    icons_cache: &mut crate::shell::icons::Icons,
    out: &mut Vec<Action>,
) -> Vec<Slot> {
    let bar = ui
        .allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover())
        .0;
    // The title bar is a *region*, so it names one — `surfaces.titlebar`, which is
    // `background-layer` in the dark palette (`#14171A`, the design system's
    // `tokens::palette::GRAY_2`) and a blue of its own in the light one.
    // Named by its region rather than by the role so that a palette which wants the strip a step
    // off the panels can say so; see `crate::theme::Surfaces`.
    ui.painter()
        .rect_filled(bar, CornerRadius::ZERO, t.surfaces.titlebar);

    // ---- Dragging and maximising, over the whole bar --------------------
    //
    // Registered *first*, so everything below claims its own pixels back: within a layer
    // egui gives a click to the last widget that asked for it, which means the mark, the
    // tabs, the `+` and the caption buttons all win over this without any of them having
    // to be subtracted from it. What is left over — and it is the whole bar minus those —
    // drags the window and maximises on a double click, which is what a title bar does.
    //
    // Below `TOP_BAND`, so the top resize edge and this are different pixels rather than a
    // race between two gestures.
    let caption = Rect::from_min_max(pos2(bar.left(), bar.top() + TOP_BAND), bar.max);
    let caption = ui.interact(caption, Id::new("caption-drag"), Sense::click_and_drag());
    if caption.double_clicked() {
        out.push(Action::Window(WindowAction::ToggleMaximize));
    } else if caption.drag_started() {
        out.push(Action::Window(WindowAction::Drag));
    }

    // ---- The application mark, which is also the only global menu --------
    let mut x = bar.left() + space::S2;
    let mark = Rect::from_min_size(
        pos2(x, (bar.center().y - TOOL_SIZE * 0.5).round()),
        vec2(TOOL_SIZE, TOOL_SIZE),
    );
    let mark_response = ui.interact(mark, Id::new("app-menu"), Sense::click());
    if mark_response.hovered() {
        ui.painter()
            .rect_filled(mark, CornerRadius::same(radius::SMALL), crate::ui::hover_fill(t));
    }
    // The one icon in the window that takes no colour from the theme. Everywhere else an icon
    // is a glyph in the colour of the text beside it; this is the brand, it is a full-colour
    // image, and `brand::mark` picks the rung of its size ladder that matches the monitor.
    crate::brand::mark(
        ui.painter(),
        Rect::from_center_size(mark.center(), vec2(16.0, 16.0)),
    );
    let switches = Switches {
        sidebar,
        win_key,
        update_every: update.every,
    };
    app_menu(ui, &mark_response, t.palette, switches, out);
    x = mark.right() + space::S2;

    // ---- The update badge, beside the mark, when there is one -----------
    //
    // [`plan_strips`] was given the same width, through [`badge_room`], so the tabs already
    // start after it.
    if let Some(badge) = update.badge {
        x = update_badge(ui, t, bar, x, badge, update.current, out) + space::S2;
    }

    // ---- Window buttons, from the right ---------------------------------
    let controls_left = window_buttons(ui, t, bar, maximized, out);

    // ---- The bar's bottom edge, before the tabs -------------------------
    //
    // Before, so a tab with a surface of its own paints over it. That is the whole of what
    // "a tab is welded to the content below it" means now that the panes reach the bar: the
    // active tab and the path bar beneath it are the same colour, and a `stroke-subtle`
    // hairline drawn across them afterwards cut the weld in half — which is precisely what it
    // used to do, invisibly, because there were four points of canvas under it anyway.
    //
    // A *quiet* tab has no fill and still shows the line through it, which is right: a tab
    // that is not the active one is not welded to anything.
    ui.painter().line_segment(
        [bar.left_bottom(), bar.right_bottom()],
        Stroke::new(1.0, t.stroke.subtle),
    );

    // ---- The tabs, where the plan put them ------------------------------
    //
    // Each strip is at the x-range of the pane it belongs to, so a tab sits above the
    // listing it governs. `strips` is empty when the top row of panes has its own band
    // instead, and then the bar names the folder in front — a title bar's usual job.
    let mut slots = Vec::new();
    for (pane, strip) in strips {
        if let Some(pane) = panes.iter().find(|p| p.id == *pane) {
            slots.extend(tab_strip(
                ui,
                t,
                *strip,
                pane,
                pane.id == focused,
                drag,
                picked,
                icons_cache,
                out,
            ));
        }
    }
    if strips.is_empty() {
        let label = panes
            .iter()
            .find(|p| p.id == focused)
            .map(|p| p.tab().title.clone())
            .unwrap_or_default();
        if !label.is_empty() {
            lifted_label(
                ui.painter(),
                t,
                &label,
                t.text.secondary,
                bar,
                x,
                controls_left - space::S3,
                controls_left,
            );
        }
    }

    slots
}

/// Lay out and paint one pane's tabs at `strip`, with its `+` button at the end.
///
/// Used both by the title bar and by a split pane's own header, so a tab behaves the
/// same wherever it is. Returns where each one ended up, which the drag resolution needs.
#[allow(clippy::too_many_arguments)]
pub fn tab_strip(
    ui: &mut Ui,
    t: &Theme,
    strip: Rect,
    pane: &Pane,
    focused: bool,
    drag: &Option<TabDrag>,
    picked: &[u64],
    icons_cache: &mut crate::shell::icons::Icons,
    out: &mut Vec<Action>,
) -> Vec<Slot> {
    if strip.width() < TAB_MIN * 0.5 {
        return Vec::new();
    }

    let natural = tab_widths(ui, t, pane);
    let wanted: f32 = natural.iter().sum();
    // The `+` button and the gap before it are the strip's fixed cost.
    let available = (strip.width() - TOOL_SIZE - space::S2 * 2.0).max(0.0);

    // Too many tabs: shrink them all in proportion, down to a floor where only the glyph
    // and the close button are left. Browsers do this, and it beats a scrolling strip
    // because every tab stays clickable.
    let scale = if wanted > available && wanted > 0.0 {
        (available / wanted).max(0.0)
    } else {
        1.0
    };

    let mut slots = Vec::with_capacity(natural.len());
    // Which tabs painted no surface of their own, for the dividers below.
    let mut bare = Vec::with_capacity(natural.len());
    let mut x = strip.left();

    for (index, tab) in pane.tabs.iter().enumerate() {
        let want = natural[index];
        // The floor is the *lesser* of the minimum and the natural width, so a tab whose
        // title is already short keeps its size rather than being padded out.
        let width = (want * scale).max(TAB_MIN.min(want));
        // Down to the bottom edge of the strip, and hard against its neighbour: the two
        // things that make a row of tabs read as a browser's rather than as a row of chips.
        let rect = Rect::from_min_max(
            pos2(x.round(), (strip.top() + TAB_TOP).round()),
            pos2((x + width).round(), strip.bottom().round()),
        );
        x += width;
        if rect.right() > strip.right() {
            // No room left; only reachable at absurd tab counts in a narrow pane.
            break;
        }

        let active = pane.active == index;
        let being_dragged = drag
            .as_ref()
            .is_some_and(|d| d.live && d.tabs.contains(&tab.uid));
        let is_picked = picked.contains(&tab.uid);
        // Windows' icon for the folder this tab is on — the Downloads arrow, the machine
        // for This PC, a drive's own icon — with the painted glyph until it arrives. Tabs
        // come in tens, so a lookup per path is affordable here in a way it would not be
        // in a listing.
        let shell = icons_cache
            .place(&tab.path)
            .and_then(|icon| icons_cache.uv(icon));
        let filled = paint_tab(
            ui,
            t,
            rect,
            &tab.title,
            &tab.path,
            tab.dir.is_none(),
            active,
            focused,
            being_dragged,
            is_picked,
            shell,
            pane.id,
            index,
            out,
        );
        slots.push(Slot {
            pane: pane.id,
            tab: index,
            rect,
        });
        bare.push(!filled);
    }

    // A hairline between two tabs that both have no surface of their own. Tabs touch now, so
    // without this a run of quiet ones reads as a single long row of labels. Where either
    // neighbour is filled its own edge does the job, and a line there would be noise.
    for index in 1..slots.len() {
        if bare[index - 1] && bare[index] {
            let x = slots[index].rect.left().round() - 0.5;
            let inset = space::S2;
            ui.painter().line_segment(
                [
                    pos2(x, slots[index].rect.top() + inset),
                    pos2(x, slots[index].rect.bottom() - inset),
                ],
                Stroke::new(1.0, t.stroke.subtle),
            );
        }
    }

    // The `+` button: a new tab on the same folder this pane is showing.
    let plus = Rect::from_min_size(
        pos2(
            (x + space::S2).round(),
            // Centred on the tabs, not on the strip, now that the tabs no longer are.
            ((strip.top() + TAB_TOP + strip.bottom()) * 0.5 - TOOL_SIZE * 0.5).round(),
        ),
        vec2(TOOL_SIZE, TOOL_SIZE),
    );
    if plus.right() <= strip.right()
        && crate::ui::tool_button(
            ui,
            t,
            plus,
            Id::new(("new-tab", pane.id)),
            &crate::icons::plus,
            // Its key as well as what it does, which is the one thing the menu under the mark said
            // and this button did not — and the two are the same command, so they say it the same
            // way. See `azur_egui_theme::components::shortcut_in` for the bracket going grey.
            &crate::app::shortcuts::tip("New tab in this folder", &crate::app::shortcuts::Command::NewTab),
            true,
            false,
        )
        .clicked()
    {
        out.push(Action::NewTab { pane: pane.id });
    }

    slots
}

/// What each of a pane's tabs would like to be, before anything has to give.
fn tab_widths(ui: &Ui, t: &Theme, pane: &Pane) -> Vec<f32> {
    pane.tabs
        .iter()
        .map(|tab| {
            let label = ui.painter().layout_no_wrap(
                tab.title.clone(),
                t.fonts.body.clone(),
                Color32::PLACEHOLDER,
            );
            (label.size().x + TAB_FURNITURE).clamp(TAB_MIN, TAB_MAX)
        })
        .collect()
}

/// One tab.
#[allow(clippy::too_many_arguments)]
fn paint_tab(
    ui: &mut Ui,
    t: &Theme,
    rect: Rect,
    title: &str,
    // Where the tab is, for the painted glyph when the shell has no icon for it yet.
    path: &std::path::Path,
    loading: bool,
    active: bool,
    pane_focused: bool,
    being_dragged: bool,
    // Picked with `Ctrl+click`, to be carried together by the next drag.
    picked: bool,
    shell: Option<(egui::TextureId, Rect)>,
    pane: PaneId,
    index: usize,
    out: &mut Vec<Action>,
) -> bool {
    let response = ui.interact(
        rect,
        Id::new(("tab", pane, index)),
        Sense::click_and_drag(),
    );
    // Whether the pointer is over the tab, close button included. Not `hovered()`: the close
    // button sits on top and takes the hover, so a background tab keyed on it lost its button the
    // frame after showing it, and the button could never be clicked. Nothing being dragged, which
    // `hovered()` also said, so a tab carried across the strip does not light up the ones it passes.
    let pointer_over = response.contains_pointer() && ui.ctx().dragged_id().is_none();

    let corner = if t.fluent.is_some() {
        FLUENT_TAB_CORNER
    } else {
        TAB_CORNER
    };
    // Whether this tab has a surface of its own, which is what decides whether it needs a
    // divider from its neighbour: touching tabs with no fill between them would read as one
    // long row of labels.
    let mut filled = true;
    // The strip's whole ladder is pinned to [`crate::ui::seam`] rather than to Azur's control
    // steps, and moved with it when it did. Four fills, in order of how much they claim:
    // nothing, `background-layer-alt` (a hover, or an unfocused pane's active tab), then the seam
    // itself (a press, or the focused pane's active tab). A press taking the *selected* colour is
    // deliberate — it is about to become the selection.
    //
    // Reading them off `control-hover` / `control-active` was right while the bar was
    // `control-active` too, and became an inversion the moment it was not: a hovered inactive tab
    // came out brighter than the selected one, which reads as though the pointer had selected it.
    //
    // A tab that is being dragged stays in place as a ghost outline, so the strip
    // does not reflow under the pointer mid-gesture.
    if being_dragged {
        ui.painter().rect_stroke(
            rect,
            corner,
            Stroke::new(1.0, t.stroke.subtle),
            StrokeKind::Inside,
        );
    } else if active {
        // Grey, and the only thing that says which pane the keyboard is in: a step further from
        // the strip for the focused pane's active tab than for an unfocused one's. That signal
        // used to be a 2px accent line along the bottom edge, which is gone.
        //
        // The focused pane's colour comes from `crate::ui::seam`, which is also the path bar
        // below it and the lines between the panels — this tab is the visible end of that
        // surface, so the two cannot be allowed to drift apart.
        //
        // And it reaches one point past its own rect, to paint over the strip's bottom hairline.
        // That line marks where the title bar or the band ends, which is worth marking
        // everywhere except across a weld: the focused pane's tab and its path bar are one
        // surface, and a `stroke-subtle` line drawn through them cut it in half. An unfocused
        // pane's tab is a different grey from the bar below it and keeps the edge, which is
        // right — it is not welded to a surface it does not match.
        ui.painter().rect_filled(
            if pane_focused {
                Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y + 1.0))
            } else {
                rect
            },
            corner,
            if pane_focused {
                crate::ui::bar(t)
            } else {
                t.bg.layer_alt
            },
        );
    } else if response.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, corner, crate::ui::bar(t));
    } else if pointer_over {
        ui.painter().rect_filled(rect, corner, t.bg.layer_alt);
    } else {
        filled = false;
    }

    // `text-primary` only for the tab that is actually current — the active tab of the pane the
    // keyboard is in — and for whatever the pointer is over.
    //
    // An unfocused pane's active tab used to get it too, back when its fill was three steps off
    // the strip and could carry the distinction alone. It is one step now that the whole ladder
    // has come down with [`crate::ui::seam`], and one step at the bottom of the dark ramp is
    // `GRAY_2` to `GRAY_3` — barely a change. So the label says it as well, which is the more
    // legible of the two channels anyway.
    // A tab picked for a drag is *selected*, which the design system already has a vocabulary for:
    // the selected-row fill and the accent as ink for the hairline. Over the tab's own fill rather
    // than instead of it, because a picked tab can be the active one or under the pointer — and a
    // theme's idea of selected comes along with every palette, which a tint of ours would not.
    if picked && !being_dragged {
        if let Some(fill) = crate::ui::row_fill(t, true, false) {
            ui.painter().rect_filled(rect, corner, fill);
        }
        ui.painter().rect_stroke(
            rect,
            corner,
            Stroke::new(1.0, t.accent.mark),
            StrokeKind::Inside,
        );
        filled = true;
    }
    let text_color = if being_dragged {
        t.text.disabled
    } else if (active && pane_focused) || pointer_over || picked {
        t.text.primary
    } else {
        t.text.secondary
    };

    // The glyph: a folder, or the machine for This PC. Dimmed while the listing is
    // still on its way, which is the only loading indicator a fast scan has time
    // to show.
    let box_rect = tab_glyph(rect);
    match shell {
        Some((texture, uv)) => {
            ui.painter().image(
                texture,
                box_rect,
                uv,
                // Faded while the listing is still on its way, which is the only loading
                // indicator a fast scan has time to show.
                if loading {
                    Color32::from_white_alpha(110)
                } else {
                    Color32::WHITE
                },
            );
        }
        None => {
            // This PC and the bin are places rather than folders, and are drawn in the text's
            // colour rather than the folder's.
            let place = crate::fs::is_synthetic(path);
            let glyph: azur_icons::Icon<'_> = if path.as_os_str().is_empty() {
                &icons::this_pc
            } else if place {
                &icons::trash
            } else if active {
                &icons::folder_open
            } else {
                &icons::folder
            };
            glyph(
                ui.painter(),
                box_rect,
                if loading {
                    t.text.disabled
                } else if place {
                    text_color
                } else {
                    t.folder
                },
            );
        }
    };

    // The close button, which only appears when there is room for it.
    let mut text_right = rect.right() - space::S2;
    let close_room = rect.width() > TAB_MIN + 8.0;
    let show_close = close_room && (active || pointer_over);
    if close_room {
        let close = Rect::from_min_size(
            pos2(
                rect.right() - space::S2 - TOOL_ICON,
                (rect.center().y - TOOL_ICON * 0.5).round(),
            ),
            vec2(TOOL_ICON, TOOL_ICON),
        );
        text_right = close.left() - space::S2;
        if show_close {
            let close_response =
                ui.interact(close, Id::new(("tab-close", pane, index)), Sense::click());
            if close_response.hovered() {
                ui.painter().rect_filled(
                    close.expand(2.0),
                    CornerRadius::same(radius::SMALL),
                    t.bg.control_active,
                );
            }
            azur_icons::close(
                ui.painter(),
                close,
                if close_response.hovered() {
                    t.status.danger
                } else {
                    t.text.tertiary
                },
            );
            if close_response.clicked() {
                out.push(Action::CloseTab { pane, tab: index });
            }
        }
    }

    let label_left = tab_label_left(rect);
    if text_right > label_left {
        lifted_label(
            ui.painter(),
            t,
            title,
            text_color,
            rect,
            label_left,
            text_right,
            text_right,
        );
    }

    // Clicks. A middle click closes, as everywhere else that has tabs.
    //
    // `Ctrl+click` picks the tab for a drag and nothing else — it does not switch to it — and a
    // plain click puts the picks away, as it does in a browser.
    if response.clicked() {
        if ui.input(|i| i.modifiers.command) {
            out.push(Action::TogglePick { pane, tab: index });
        } else {
            out.push(Action::ActivateTab { pane, tab: index });
        }
    }
    if response.middle_clicked() {
        out.push(Action::CloseTab { pane, tab: index });
    }
    // A drag starts here and is picked up next frame, which is also when the
    // pointer has moved far enough for it to be a drag at all.
    if response.drag_started() {
        let origin = ui
            .input(|i| i.pointer.press_origin())
            .unwrap_or(rect.left_center());
        out.push(Action::BeginTabDrag {
            pane,
            tab: index,
            grab_dx: origin.x - rect.left(),
        });
    }
    filled
}

/// What the title bar knows about updates. See [`crate::update`].
#[derive(Clone, Copy)]
pub struct Update<'a> {
    /// How often the window asks, for the tick in the application menu's *Auto update*.
    pub every: crate::update::Every,
    /// What to show beside the mark. `None` is nothing, which is every window that is up to date.
    pub badge: Option<&'a crate::update::Badge>,
    /// This build's version, for the badge's menu.
    pub current: &'a str,
}

/// The ticks in the application menu, as they stand.
#[derive(Clone, Copy)]
struct Switches {
    sidebar: bool,
    win_key: bool,
    update_every: crate::update::Every,
}

/// The application menu: the handful of settings that belong to the window rather
/// than to a pane.
fn app_menu(
    ui: &mut Ui,
    trigger: &egui::Response,
    palette: crate::theme::Palette,
    switches: Switches,
    out: &mut Vec<Action>,
) {
    use azur_egui_theme::components::{Menu, MenuItem};

    let Switches {
        sidebar,
        win_key,
        update_every,
    } = switches;
    // **As tall as the window has room for, and no taller a ceiling than that.** `Menu` scrolls past
    // 320 points unless told otherwise — the design system's `.list { max-height }` — and this menu
    // passed that some entries ago, so its last one was sitting under a scroll. `max_height` is a
    // ceiling and not a size (see `Menu::show`), so the popup is still exactly as tall as what is in
    // it; what changes is that only a window too short to hold the whole menu makes it scroll.
    // Counting the entries instead would be one more number to keep in step with this function.
    let room = ui.ctx().content_rect().height() - HEIGHT - space::S1 * 2.0 - space::S2 * 2.0;
    let menu = Menu::new(trigger).min_width(220.0).max_height(room.max(120.0));
    menu.show(ui.ctx(), |ui| {
        // First, because it is the way to everything below it and to everything that is not here.
        if ui
            .add(
                MenuItem::new("Command palette...")
                    .shortcut(crate::app::shortcuts::PALETTE.label())
                    .icon(&azur_icons::search),
            )
            .clicked()
        {
            out.push(Action::TogglePalette);
        }
        azur_egui_theme::components::menu_divider(ui);
        if ui
            .add(MenuItem::new("New tab").shortcut(crate::app::shortcuts::label(&crate::app::shortcuts::Command::NewTab)).icon(&crate::icons::plus))
            .clicked()
        {
            out.push(Action::NewTabFocused);
        }
        if ui
            .add(
                MenuItem::new("Split to the right")
                    .shortcut(crate::app::shortcuts::label(&crate::app::shortcuts::Command::SplitRight))
                    .icon(&icons::split_side),
            )
            .clicked()
        {
            out.push(Action::SplitFocused {
                side: crate::pane::Side::Right,
            });
        }
        if ui
            .add(MenuItem::new("Split below").icon(&icons::split_down))
            .clicked()
        {
            out.push(Action::SplitFocused {
                side: crate::pane::Side::Bottom,
            });
        }
        // Two folder trees side by side, and what one has that the other does not. A tab like the
        // two entries above make, so it sits with them — see [`crate::diff`]. The ellipsis is the
        // convention's: it opens on the folder you are in and waits for the second one to be typed.
        if ui
            .add(MenuItem::new("Folder diff...").icon(&icons::diff))
            .clicked()
        {
            out.push(Action::FolderDiff);
        }
        azur_egui_theme::components::menu_divider(ui);
        // The panel down the left, which is the one piece of furniture in this window with no switch
        // of its own anywhere on screen — there is nowhere to put one that is not inside the thing
        // being hidden. Ticked rather than named twice: one entry that says whether the panel is
        // showing, rather than a `Show` and a `Hide` that are never both true.
        //
        // At the head of the section the window's own shape is in, because that is what it belongs
        // with: what this hides and what the two entries below it resize are the same window, and the
        // section above is about panes and tabs *inside* it.
        //
        // **`Ctrl+B` and not the `Ctrl+Win+←` this was first bound to**, because that combination is
        // Windows' own "previous virtual desktop" and never reaches this program at all — a menu that
        // printed a shortcut which does nothing is worse than one that printed none. Both are read; see
        // [`crate::app::App::window_keys`].
        if ui
            .add(
                MenuItem::new("Left panel")
                    .shortcut(crate::app::shortcuts::label(&crate::app::shortcuts::Command::Sidebar))
                    .selected(sidebar)
                    .icon(&icons::split_side),
            )
            .clicked()
        {
            out.push(Action::ToggleSidebar);
        }
        if ui
            .add(
                MenuItem::new("Across every screen")
                    .shortcut(crate::app::shortcuts::label(&crate::app::shortcuts::Command::SpanScreens))
                    .icon(&azur_icons::window_maximize),
            )
            .clicked()
        {
            out.push(Action::Window(WindowAction::SpanScreens));
        }
        if ui
            .add(
                MenuItem::new("Reset window size")
                    .shortcut(crate::app::shortcuts::label(&crate::app::shortcuts::Command::ResetSize))
                    .icon(&azur_icons::window_restore),
            )
            .clicked()
        {
            out.push(Action::Window(WindowAction::ResetSize));
        }
        azur_egui_theme::components::menu_divider(ui);
        // The themes, behind one entry and grouped by side — the design system's own list, so
        // every application offers them the same way; see `azur_egui_theme::palettes::submenu`.
        // Out here they were the first thing the menu said, which is a great deal of prominence
        // for something set once.
        if let Some(wants) = azur_egui_theme::palettes::submenu(ui, palette) {
            out.push(Action::SetTheme(wants));
        }
        // Updates, behind one entry like the themes: *Check now*, and then how often the window asks
        // by itself — one choice of three, ticked. A submenu rather than four rows here, which keeps
        // this menu its length. Above the default-explorer entry, which keeps its place last for the
        // reason it gives. See [`crate::update`].
        let entry = MenuItem::new("Auto update").icon(&icons::downloads);
        azur_egui_theme::components::submenu(ui, entry, |ui| {
            if ui.add(MenuItem::new("Check now")).clicked() {
                out.push(Action::CheckForUpdate);
            }
            azur_egui_theme::components::menu_divider(ui);
            for every in crate::update::Every::ALL {
                if ui
                    .add(MenuItem::new(every.label()).selected(update_every == every))
                    .clicked()
                {
                    out.push(Action::SetUpdateEvery(every));
                }
            }
        });
        // Windows' own folder key, and **the one entry in this window that changes something outside
        // it**. It is last but for `Close window`, and that is the reasoning: everything above acts
        // on this window and stops existing when the window closes, and this one outlives the
        // process. Ticked when `Win+E` opens this build.
        //
        // See [`crate::shell::winkey`], which is where the setting lives and where what is
        // deliberately *not* claimed alongside it is set out. Worth knowing while reading this line:
        // the label names the outcome and not the gesture, and **the gesture is only `Win+E`** —
        // double-clicking a folder, and "show in folder" from a browser's downloads, still open
        // Explorer.
        //
        // No `shortcut("Win+E")`, deliberately. That column means "this key does this here", and
        // `Win+E` never reaches this program as a keystroke at all — the shell holds it and launches
        // the executable. Printing it there would be the same class of lie the `Ctrl+B` note above
        // is about, one step further on: a key that does something, listed against the thing that is
        // not how it does it.
        if ui
            .add(
                MenuItem::new("Set as default explorer")
                    .selected(win_key)
                    .icon(&icons::folder_open),
            )
            .clicked()
        {
            out.push(Action::SetWinKey(!win_key));
        }
        azur_egui_theme::components::menu_divider(ui);
        if ui
            .add(MenuItem::new("Close window").shortcut(crate::app::shortcuts::label(&crate::app::shortcuts::Command::CloseWindow)).danger(true))
            .clicked()
        {
            out.push(Action::Window(WindowAction::Close));
        }
    });
}

// ---------------------------------------------------------------------------
// The update badge
// ---------------------------------------------------------------------------

/// Inside the badge: the room either side, and between its glyph and its text.
const BADGE_PAD: f32 = space::S2;
const BADGE_GAP: f32 = space::S1;

fn badge_text(badge: &crate::update::Badge) -> String {
    use crate::update::Badge;
    match badge {
        Badge::Available { version } => version.clone(),
        Badge::Downloading { version, percent } => format!("{version} · {percent}%"),
        Badge::Failed { .. } => "Update failed".into(),
    }
}

/// The badge's width. A download is measured at 100%, so the tabs beside it do not shuffle along
/// as the number grows.
fn badge_width(painter: &egui::Painter, t: &Theme, badge: &crate::update::Badge) -> f32 {
    use crate::update::Badge;
    let widest = match badge {
        Badge::Downloading { version, .. } => badge_text(&Badge::Downloading {
            version: version.clone(),
            percent: 100,
        }),
        _ => badge_text(badge),
    };
    let text = painter
        .layout_no_wrap(widest, t.fonts.body.clone(), t.text.secondary)
        .size()
        .x;
    (BADGE_PAD + TOOL_ICON + BADGE_GAP + text + BADGE_PAD).ceil()
}

/// How much of the title bar the badge takes, the gap after it included — what
/// [`plan_strips`] has to start the tabs past.
pub fn badge_room(painter: &egui::Painter, t: &Theme, badge: &crate::update::Badge) -> f32 {
    badge_width(painter, t, badge) + space::S2
}

/// The update badge, at `x` beside the mark, and the menu it opens. Returns its right edge.
///
/// Quiet on purpose: `text-secondary` and no fill until it is hovered, like the caption buttons,
/// because an update is news and not an alarm. A download in progress is not clickable — there is
/// nothing to choose until it has finished or failed.
fn update_badge(
    ui: &mut Ui,
    t: &Theme,
    bar: Rect,
    x: f32,
    badge: &crate::update::Badge,
    current: &str,
    out: &mut Vec<Action>,
) -> f32 {
    use azur_egui_theme::components::{
        galley_on_baseline, ink_baseline, menu_header, tooltip, Menu, MenuItem,
    };
    use crate::update::Badge;

    let rect = Rect::from_min_size(
        pos2(x, (bar.center().y - TOOL_SIZE * 0.5).round()),
        vec2(badge_width(ui.painter(), t, badge), TOOL_SIZE),
    );
    let busy = matches!(badge, Badge::Downloading { .. });
    let sense = if busy { Sense::hover() } else { Sense::click() };
    let response = ui.interact(rect, Id::new("update-badge"), sense);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    let lit = open || (response.hovered() && !busy);
    if lit {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius::SMALL), crate::ui::hover_fill(t));
    }
    let ink = if lit { t.text.primary } else { t.text.secondary };
    let glyph = icon_rect(rect, rect.left() + BADGE_PAD, TOOL_ICON);
    match badge {
        Badge::Failed { .. } => azur_icons::warning(ui.painter(), glyph, ink),
        _ => icons::downloads(ui.painter(), glyph, ink),
    }
    let galley = ui
        .painter()
        .layout_no_wrap(badge_text(badge), t.fonts.body.clone(), ink);
    let baseline = ink_baseline(ui.painter(), &t.fonts.body, rect.top(), rect.height());
    galley_on_baseline(ui.painter(), glyph.right() + BADGE_GAP, baseline, galley);

    let (version, tip) = match badge {
        Badge::Available { version } => (
            version,
            format!("{} {version} is available — click to update", crate::brand::NAME),
        ),
        Badge::Downloading { version, .. } => {
            (version, format!("Downloading {} {version}", crate::brand::NAME))
        }
        Badge::Failed { version, why } => (version, why.clone()),
    };
    if !busy {
        Menu::new(&response).min_width(200.0).show(ui.ctx(), |ui| {
            menu_header(
                ui,
                &format!("{} {version} · you have {current}", crate::brand::NAME),
            );
            let install = match badge {
                Badge::Failed { .. } => "Try again",
                _ => "Update and restart",
            };
            if ui
                .add(MenuItem::new(install).icon(&icons::downloads))
                .clicked()
            {
                out.push(Action::InstallUpdate);
            }
            if ui
                .add(MenuItem::new("What's new").icon(&icons::link))
                .clicked()
            {
                out.push(Action::OpenReleasePage);
            }
            // Not offered once an install has been tried: a failure is something to retry or read
            // about, and hiding it would only hide the reason.
            if matches!(badge, Badge::Available { .. })
                && ui.add(MenuItem::new("Skip this version")).clicked()
            {
                out.push(Action::SkipUpdate);
            }
        });
    }
    if !open {
        tooltip(response, &tip);
    }
    rect.right()
}

/// The minimise / maximise / close buttons. Returns their left edge, which is
/// where the tab strip has to stop.
fn window_buttons(
    ui: &mut Ui,
    t: &Theme,
    bar: Rect,
    maximized: bool,
    out: &mut Vec<Action>,
) -> f32 {
    // The platform's own caption buttons are 46×32 with a 10px hairline glyph, and
    // matching that is what makes this window read as a window rather than as an
    // application pretending to be one. Straight out of Azur's `TitleBar`.
    const WIDTH: f32 = CAPTION_WIDTH;
    const GLYPH: f32 = 10.0;

    let buttons: [(WindowAction, azur_icons::Icon<'_>, bool); 3] = [
        (WindowAction::Close, &azur_icons::window_close, true),
        (
            WindowAction::ToggleMaximize,
            if maximized {
                &azur_icons::window_restore
            } else {
                &azur_icons::window_maximize
            },
            false,
        ),
        (WindowAction::Minimize, &azur_icons::window_minimize, false),
    ];

    let mut left = bar.right();
    for (which, glyph, danger) in buttons {
        left -= WIDTH;
        let rect = Rect::from_min_size(pos2(left.round(), bar.top()), vec2(WIDTH, bar.height()));
        // The fill covers the whole button so it reads as one block; only the input
        // rect steps below the resize band.
        let hit = Rect::from_min_max(pos2(rect.left(), rect.top() + TOP_BAND), rect.max);
        let response = ui.interact(hit, Id::new(("caption", which as u8)), Sense::click());

        let (fill, color) = if response.hovered() {
            if danger {
                // One red whatever the palette; see `desktop::CLOSE_FILL`.
                (Some(azur_egui_theme::desktop::CLOSE_FILL), azur_egui_theme::desktop::CLOSE_INK)
            } else {
                (Some(crate::ui::hover_fill(t)), t.text.primary)
            }
        } else {
            (None, t.text.secondary)
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
        }
        glyph(
            ui.painter(),
            Rect::from_center_size(rect.center(), vec2(GLYPH, GLYPH)),
            color,
        );
        if response.clicked() {
            out.push(Action::Window(which));
        }
    }
    left
}

// ---------------------------------------------------------------------------
// The drag
// ---------------------------------------------------------------------------

/// Work out where the dragged tab would land, show it, and act on the release.
///
/// Called after the panes have been drawn, because the slots can now be anywhere: in the
/// title bar with one pane, or inside each pane's own header when split.
pub fn resolve_drag(
    ui: &mut Ui,
    t: &Theme,
    panes: &[Pane],
    slots: &[Slot],
    drag: &mut Option<TabDrag>,
    out: &mut Vec<Action>,
) {
    let Some(state) = drag.as_mut() else { return };
    let ctx = ui.ctx();

    let pointer = ctx.pointer_interact_pos();
    let held = ctx.input(|i| i.pointer.any_down());
    let Some(pointer) = pointer else {
        *drag = None;
        return;
    };

    // A few pixels of slop, so a slightly unsteady click is still a click.
    if !state.live {
        let origin = ctx.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
        if pointer.distance(origin) < 6.0 {
            if !held {
                *drag = None;
            }
            return;
        }
        state.live = true;
    }

    let target = drop_target(pointer, slots, panes, state);

    paint_drag(ctx, t, panes, slots, state, pointer, target);
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

    if !held {
        let from = (state.pane, state.tab);
        // One tab is the drag this always was, and says so in the actions it has always sent; more
        // than one names its tabs, since their indexes are all about to move under each other.
        let several = state.tabs.len() > 1;
        match target {
            Drop::Strip { pane, index } if several => out.push(Action::MoveTabs {
                uids: state.tabs.clone(),
                to: pane,
                index,
            }),
            Drop::Into { pane } if several => out.push(Action::MoveTabs {
                uids: state.tabs.clone(),
                to: pane,
                index: usize::MAX,
            }),
            Drop::Split { pane, side } if several => out.push(Action::SplitTabs {
                uids: state.tabs.clone(),
                target: pane,
                side,
            }),
            Drop::Strip { pane, index } => out.push(Action::MoveTab {
                from: from.0,
                tab: from.1,
                to: pane,
                index,
            }),
            Drop::Into { pane } => out.push(Action::MoveTab {
                from: from.0,
                tab: from.1,
                to: pane,
                index: usize::MAX,
            }),
            Drop::Split { pane, side } => out.push(Action::SplitTab {
                from: from.0,
                tab: from.1,
                target: pane,
                side,
            }),
            Drop::Nowhere => {}
        }
        *drag = None;
    }
}

/// A drag that began in another window, as this one sees it: no tab of ours is being carried, so
/// everywhere accepts it, and the ghost names what the other window said it is holding.
pub fn foreign_drag(title: String) -> TabDrag {
    TabDrag {
        // No pane has this id — they are counted from one.
        pane: 0,
        tab: 0,
        grab_dx: 0.0,
        title,
        tabs: Vec::new(),
        live: true,
    }
}

/// Draw a drag from another window with its pointer at `pointer`. What [`resolve_drag`] does for a
/// drag of this window's own, less the part that needs the button — which is [`land_foreign`].
pub fn show_foreign(
    ui: &Ui,
    t: &Theme,
    panes: &[Pane],
    slots: &[Slot],
    state: &TabDrag,
    pointer: Pos2,
) {
    let target = drop_target(pointer, slots, panes, state);
    paint_drag(ui.ctx(), t, panes, slots, state, pointer, target);
}

/// Where tabs let go of at `pointer` by another window land in this one.
pub fn land_foreign(panes: &[Pane], slots: &[Slot], state: &TabDrag, pointer: Pos2) -> Drop {
    drop_target(pointer, slots, panes, state)
}

/// Everything a drag draws: where it could go, where it would go, and the tab itself.
///
/// Split out of [`resolve_drag`] so a drag that began in *another window* — see
/// [`show_foreign`] — is drawn by the one routine, and cannot drift from a drag that began here.
fn paint_drag(
    ctx: &egui::Context,
    t: &Theme,
    panes: &[Pane],
    slots: &[Slot],
    state: &TabDrag,
    pointer: Pos2,
    target: Drop,
) {
    // The preview goes in a foreground layer: the panes are drawn after this
    // function runs, and a layer is ordered by rank rather than by when it was
    // added to.
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("yafe-dock-hint")));

    // ---- Where it could go -----------------------------------------------
    //
    // A compass of five in every pane that would take the tab, in grey. Without it the gesture is
    // invisible until the pointer happens to be in the right place: a drag with nothing under it
    // looked like a drag that was not going to work.
    //
    // **It stays up once a target is reached**, including the mark the accent is about to cover.
    // Clearing the marks of the pane being dropped into meant the compass vanished exactly when
    // it was being used, and a reader moving between the five places lost the other four. The
    // accent goes on top, so what says "here" is still the only blue on screen.
    for pane in panes {
        for zone in Zone::ALL {
            if !accepts(pane, state, zone) {
                continue;
            }
            crate::ui::drop_hint(&painter, dock::hint_rect(pane.rect, zone), zone, t);
        }
    }

    // And where it *would* go if the button came up now, over the top of the grey.
    match target {
        Drop::Split { pane, side } => {
            if let Some(rect) = pane_rect(panes, pane) {
                crate::ui::drop_preview(&painter, dock::preview_rect(rect, Zone::Split(side)), t);
            }
        }
        Drop::Into { pane } => {
            if let Some(rect) = pane_rect(panes, pane) {
                crate::ui::drop_preview(&painter, rect, t);
            }
        }
        Drop::Strip { pane, index } => {
            // A caret between the tabs, where the tab would be inserted.
            let (x, band) = caret_at(slots, pane, index);
            painter.rect_filled(
                Rect::from_min_size(pos2(x - 1.0, band.top()), vec2(2.0, band.height())),
                CornerRadius::same(radius::CIRCULAR),
                t.accent.default,
            );
        }
        Drop::Nowhere => {}
    }

    // The ghost, following the pointer.
    ghost(&painter, t, pointer, state);
}

/// Which drop the pointer is currently over.
fn drop_target(pointer: Pos2, slots: &[Slot], panes: &[Pane], state: &TabDrag) -> Drop {
    // A strip wins over the pane behind it, so reordering never needs the pointer to
    // avoid the listing. Which pane's strip is worked out from the slots themselves, since
    // the bar holds one group per pane and the nearest tab decides which group.
    let over_strip = slots
        .iter()
        .filter(|s| {
            let band = s.rect.expand2(vec2(space::S3, space::S2));
            pointer.y >= band.top() && pointer.y <= band.bottom()
        })
        .min_by(|a, b| {
            let distance = |s: &Slot| (pointer.x - s.rect.center().x).abs();
            distance(a).total_cmp(&distance(b))
        })
        .map(|s| s.pane);

    if let Some(pane) = over_strip {

        // Insert before the first tab of that strip whose midpoint is past the pointer.
        let mut index = 0;
        for slot in slots.iter().filter(|s| s.pane == pane) {
            if pointer.x < slot.rect.center().x {
                break;
            }
            index = slot.tab + 1;
        }

        // Dropping the tabs back where they already are means nothing: they are all in this strip,
        // side by side, and the caret is at either end of them or between them.
        if let Some(here) = panes.iter().find(|p| p.id == pane) {
            let carried = state.carried_in(here);
            if carried.len() == state.tabs.len()
                && carried.last().zip(carried.first()).is_some_and(|(last, first)| {
                    last - first + 1 == carried.len() && (*first..=*last + 1).contains(&index)
                })
            {
                return Drop::Nowhere;
            }
        }
        return Drop::Strip { pane, index };
    }

    // Over the panes: the edges split, the middle moves.
    for pane in panes {
        if pane.rect.contains(pointer) {
            let zone = dock::zone_at(pane.rect, pointer);
            if !accepts(pane, state, zone) {
                return Drop::Nowhere;
            }
            return match zone {
                Zone::Split(side) => Drop::Split { pane: pane.id, side },
                Zone::Into => Drop::Into { pane: pane.id },
            };
        }
    }
    Drop::Nowhere
}

/// Whether dropping the dragged tabs in this zone of this pane would do anything.
///
/// Both no-ops are about a pane that already holds some of what is carried: moving into it when
/// it holds all of it, and splitting it when what is carried is all the pane holds — which would
/// leave an empty pane behind.
///
/// Asked by [`drop_target`] of the one zone the pointer is in, and by the hints of all of them,
/// so a grey rect is never drawn where a release would do nothing.
fn accepts(pane: &Pane, state: &TabDrag, zone: Zone) -> bool {
    let carried = state.carried_in(pane).len();
    // A pane holding none of what is being carried takes anything.
    if carried == 0 {
        return true;
    }
    match zone {
        // Moving into a pane is a no-op once everything carried is already in it.
        Zone::Into => carried < state.tabs.len(),
        // And a split leaves the pane with what it did not lose — which has to be something.
        Zone::Split(_) => pane.tabs.len() > carried,
    }
}

/// Where a pane is this frame, by id.
fn pane_rect(panes: &[Pane], pane: PaneId) -> Option<Rect> {
    panes.iter().find(|p| p.id == pane).map(|p| p.rect)
}

/// Where the insertion caret goes for a strip drop, and how tall to draw it.
fn caret_at(slots: &[Slot], pane: PaneId, index: usize) -> (f32, Rect) {
    let group: Vec<&Slot> = slots.iter().filter(|s| s.pane == pane).collect();
    let band = group
        .first()
        .map(|s| s.rect.expand2(vec2(0.0, 2.0)))
        .unwrap_or(Rect::NOTHING);
    let x = match group.get(index) {
        Some(slot) => slot.rect.left() - space::S2 * 0.5,
        None => group
            .last()
            .map(|s| s.rect.right() + space::S2 * 0.5)
            .unwrap_or(band.left()),
    };
    (x, band)
}

/// The tab that follows the pointer.
fn ghost(painter: &egui::Painter, t: &Theme, pointer: Pos2, state: &TabDrag) {
    let width = 168.0;
    let rect = Rect::from_min_size(
        pos2(
            (pointer.x - state.grab_dx.min(width - 24.0)).round(),
            (pointer.y - TAB_HEIGHT * 0.5).round(),
        ),
        vec2(width, TAB_HEIGHT),
    );
    let corner = CornerRadius::same(radius::SMALL);
    painter.rect_filled(rect, corner, t.bg.layer_alt);
    painter.rect_stroke(rect, corner, Stroke::new(1.0, t.accent.default), StrokeKind::Inside);
    icons::folder(painter, tab_glyph(rect), t.folder);
    // Cut short of the far edge by a tab's end padding, and laid in a box that runs to it.
    lifted_label(
        painter,
        t,
        &state.title,
        t.text.primary,
        rect,
        tab_label_left(rect),
        rect.right() - space::S2,
        rect.right(),
    );
}

/// The box a tab's glyph is drawn in: [`TOOL_ICON`] square, [`GLYPH_X`] in from the tab's left edge.
fn tab_glyph(tab: Rect) -> Rect {
    icon_rect(tab, tab.left() + GLYPH_X, TOOL_ICON)
}

/// Where a tab's label starts: past its glyph and the gap after it.
fn tab_label_left(tab: Rect) -> f32 {
    tab.left() + GLYPH_X + TOOL_ICON + space::S2
}

/// A name on this bar, in `body`: cut to end at `cut` with an ellipsis, and laid from `left` in a box
/// that runs to `right` and is lifted [`TEXT_LIFT`] off `band` — a tab's rect, or the whole bar.
///
/// `cut` and `right` are two figures because the ghost under a dragged tab and the title bar's
/// fallback name keep some air clear of the text and still lay it in a box out to the edge; a tab,
/// whose box already stops short of its close button, gives both the same.
#[allow(clippy::too_many_arguments)]
fn lifted_label(
    painter: &egui::Painter,
    t: &Theme,
    text: &str,
    color: Color32,
    band: Rect,
    left: f32,
    cut: f32,
    right: f32,
) {
    let galley = truncated(painter, text, t.fonts.body.clone(), color, cut - left);
    crate::ui::text_left(
        painter,
        Rect::from_min_max(
            pos2(left, band.top() - TEXT_LIFT),
            pos2(right, band.bottom() - TEXT_LIFT),
        ),
        galley,
    );
}

// ---------------------------------------------------------------------------
// Resize borders
// ---------------------------------------------------------------------------

/// The eight grab bands a decorated window would have got from the platform.
///
/// # Why not an `Area`
///
/// The obvious implementation — one foreground [`egui::Area`] per band, positioned
/// with `fixed_pos` and filled with `allocate_rect` — is silently, spectacularly
/// wrong, and it is worth recording why.
///
/// An `Area` lays its content out relative to its own origin and then clamps that
/// origin so the area fits on screen. Handing it an *absolute* rect means the content
/// size is measured from wherever the origin currently is to the far edge of the
/// rect; the clamp then moves the origin to fit that size; which makes the content
/// measure larger still. The two chase each other and settle at **half the window**.
/// The east band, asked for six pixels down the right-hand edge, came out as
/// `[600, 16]-[1200, 784]` — silently swallowing every click in the right half of
/// the window, with nothing in the source to suggest it.
///
/// So the bands are plain [`egui::Ui::interact`] calls on the root `Ui`, whose
/// coordinate space *is* screen space. No layout, no clamping, nothing to feed back.
///
/// # Why they never overlap anything
///
/// Registered last, so they win any contest. The top band is [`TOP_BAND`] tall and the title
/// bar's own controls all start below it, so up there is still no contest to win — a grab band
/// that has to fight the close button for a click is a grab band that will one day win.
///
/// The other three do now overlap the panels, since the panels reach the window's edges.
/// [`RESIZE_BAND`] says what that costs and why it is the lesser evil.
pub fn resize_borders(ui: &mut Ui, maximized: bool) {
    use egui::viewport::ResizeDirection as Dir;
    use egui::ViewportCommand as Cmd;

    // A maximised window cannot be resized, and offering the cursor for it is a lie.
    if maximized {
        return;
    }

    let screen = ui.ctx().viewport_rect();
    // A window this small has no margin to put them in; the platform's minimum size
    // keeps this out of reach in practice.
    if screen.width() < CORNER * 4.0 || screen.height() < CORNER * 4.0 {
        return;
    }

    let band = RESIZE_BAND;
    let (left, right) = (screen.left(), screen.right());
    let (top, bottom) = (screen.top(), screen.bottom());

    let bands: [(&str, Rect, Dir, egui::CursorIcon); 8] = [
        (
            "n",
            Rect::from_min_max(pos2(left + CORNER, top), pos2(right - CORNER, top + TOP_BAND)),
            Dir::North,
            egui::CursorIcon::ResizeNorth,
        ),
        (
            "s",
            Rect::from_min_max(pos2(left + CORNER, bottom - band), pos2(right - CORNER, bottom)),
            Dir::South,
            egui::CursorIcon::ResizeSouth,
        ),
        (
            "w",
            Rect::from_min_max(pos2(left, top + CORNER), pos2(left + band, bottom - CORNER)),
            Dir::West,
            egui::CursorIcon::ResizeWest,
        ),
        (
            "e",
            Rect::from_min_max(pos2(right - band, top + CORNER), pos2(right, bottom - CORNER)),
            Dir::East,
            egui::CursorIcon::ResizeEast,
        ),
        // The top corners are only as tall as the top band, so they cannot reach the
        // application mark or the window buttons. The bottom two sit in open canvas
        // and get the full square.
        (
            "nw",
            Rect::from_min_max(pos2(left, top), pos2(left + CORNER, top + TOP_BAND)),
            Dir::NorthWest,
            egui::CursorIcon::ResizeNorthWest,
        ),
        (
            "ne",
            Rect::from_min_max(pos2(right - CORNER, top), pos2(right, top + TOP_BAND)),
            Dir::NorthEast,
            egui::CursorIcon::ResizeNorthEast,
        ),
        (
            "sw",
            Rect::from_min_max(pos2(left, bottom - CORNER), pos2(left + CORNER, bottom)),
            Dir::SouthWest,
            egui::CursorIcon::ResizeSouthWest,
        ),
        (
            "se",
            Rect::from_min_max(pos2(right - CORNER, bottom - CORNER), screen.max),
            Dir::SouthEast,
            egui::CursorIcon::ResizeSouthEast,
        ),
    ];

    // **The left button only.** `Sense::drag()` senses a drag from *any* button, and
    // `Response::drag_started` does not say which — so a middle-button drag on an edge resized the
    // window, and a middle-button drag is a paste on X11 and a scroll gesture everywhere else.
    // Nothing in this program resizes on middle-click, so the button is named here rather than
    // filtered further up. The same restriction on the cursor icon, or an edge would promise a
    // resize under a button that no longer performs one.
    let with = egui::PointerButton::Primary;
    for (name, rect, direction, cursor) in bands {
        let response = ui.interact(rect, Id::new(("yafe-resize", name)), Sense::drag());
        if response.hovered() || response.dragged_by(with) {
            ui.ctx().set_cursor_icon(cursor);
        }
        if response.drag_started_by(with) {
            ui.ctx().send_viewport_cmd(Cmd::BeginResize(direction));
        }
    }
}

#[cfg(test)]
mod tests;

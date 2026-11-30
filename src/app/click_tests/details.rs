//! The details view: rows, columns, and what a click on one does.

use super::*;

#[test]
fn a_row_is_clickable_across_its_whole_width() {
    let mut h = Harness::new();
    let pane = h.pane_rect(0);
    let y = h.row_center(0, 0).y;

    for (label, x) in [
        ("the glyph", pane.left() + 14.0),
        ("the name", pane.left() + 120.0),
        ("the middle", pane.center().x),
        ("the far right", pane.right() - 12.0),
    ] {
        h.app.panes[0].tab_mut().clear_selection();
        h.click_at(pos2(x, y));
        assert_eq!(
            h.tab(0).selected_count,
            1,
            "clicking {label} (x={x}) did not select the row"
        );
        assert_eq!(h.tab(0).cursor, Some(0), "and it is the first row");
    }
}

#[test]
fn double_clicking_anywhere_on_a_row_opens_it() {
    let mut h = Harness::new();
    assert!(h.tab(0).is_dir_at(0), "the first row should be a folder");
    let pane = h.pane_rect(0);

    for x in [pane.left() + 120.0, pane.center().x, pane.right() - 12.0] {
        let done = h.double_click_at(pos2(x, h.row_center(0, 0).y));
        assert!(
            done.contains(&"Navigate"),
            "a double click at x={x} has to open the folder, got {done:?}"
        );
        h.app.panes[0].tab_mut().navigate(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        h.settle();
        h.wait();
    }
}

#[test]
fn clicking_below_the_rows_clears_the_selection() {
    // A folder of three files, so there *is* empty space below the rows. The repository root the
    // harness opens by default is as long as its checkout is, which is not the same on every machine
    // — on the CI runner the click landed on a row.
    let root = crate::sandbox::fresh("below-the-rows");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.join(name), b"x").expect("a file in the sandbox");
    }
    let mut h = Harness::opening(vec![root]);
    h.click_at(h.row_center(0, 0));
    assert_eq!(h.tab(0).selected_count, 1);

    let pane = h.pane_rect(0);
    h.click_at(pos2(pane.center().x, pane.bottom() - 40.0));
    assert_eq!(
        h.tab(0).selected_count,
        0,
        "empty space below the rows cancels a selection"
    );
}

#[test]
fn ctrl_click_adds_to_the_selection() {
    let mut h = Harness::new();
    h.click_at(h.row_center(0, 0));
    h.click_with(
        h.row_center(0, 2),
        PointerButton::Primary,
        Modifiers::COMMAND,
    );
    assert_eq!(h.tab(0).selected_count, 2);
}

#[test]
fn shift_click_selects_a_range() {
    let mut h = Harness::new();
    h.click_at(h.row_center(0, 0));
    h.click_with(h.row_center(0, 3), PointerButton::Primary, Modifiers::SHIFT);
    assert_eq!(h.tab(0).selected_count, 4);
}

/// A pane on a folder of six files that **nothing else writes to**, for the keyboard tests below.
///
/// Not the repository root the harness opens by default, and the difference is not tidiness: a
/// re-read of a folder puts the cursor and the selection back to nothing — [`Tab::set_dir`] — and
/// the folder this suite runs in is one `cargo` is writing `target/` into the whole time. A watch
/// event landing between two keystrokes made the *next* arrow start from an empty cursor, which is a
/// test that fails once a run and never in the same place twice.
fn on_a_quiet_folder() -> Harness {
    let root = crate::sandbox::fresh("keyboard-cursor");
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        std::fs::write(root.join(name), b"x").expect("a file in the sandbox");
    }
    Harness::opening(vec![root])
}

/// **`Ctrl` with the arrows moves the cursor and nothing else, and `Ctrl+Space` picks the row it
/// stopped on.** The keyboard's half of building a selection out of rows that are not neighbours.
///
/// Driven through the real keyboard rather than through `Tab`, because the claim is as much about
/// the modifier reaching the listing as about what the listing does with it: `Ctrl+Up` and
/// `Ctrl+Down` are two thirds of the window shortcuts that carry the Windows key, and `Ctrl+Space`
/// arrives in the middle of the type-ahead's characters.
#[test]
fn ctrl_moves_the_cursor_without_the_selection_and_space_picks_a_row() {
    let mut h = on_a_quiet_folder();
    h.click_at(h.row_center(0, 0));
    assert_eq!((h.tab(0).cursor, h.tab(0).selected_count), (Some(0), 1));

    // ---- Ctrl+Down: the cursor moves, the selection does not ------------
    for expected in [1, 2] {
        h.chord(egui::Key::ArrowDown, Modifiers::COMMAND);
        assert_eq!(h.tab(0).cursor, Some(expected), "Ctrl+Down moves the cursor");
        assert_eq!(
            h.tab(0).selected_count, 1,
            "and leaves the selection where it was"
        );
        assert!(h.tab(0).is_selected(0), "which is still the first row");
    }
    h.chord(egui::Key::ArrowUp, Modifiers::COMMAND);
    assert_eq!(h.tab(0).cursor, Some(1), "and Ctrl+Up is the same going back");
    assert_eq!(h.tab(0).selected_count, 1);

    // ---- Ctrl+Space: flip the row under the cursor ----------------------
    h.chord(egui::Key::Space, Modifiers::COMMAND);
    assert_eq!(h.tab(0).selected_count, 2, "Ctrl+Space adds the focused row");
    assert!(h.tab(0).is_selected(1) && h.tab(0).is_selected(0), "both of them");
    assert_eq!(h.tab(0).cursor, Some(1), "and the cursor has not moved");
    // And again takes it back off, which is what makes it a toggle rather than an add.
    h.chord(egui::Key::Space, Modifiers::COMMAND);
    assert_eq!(h.tab(0).selected_count, 1, "Ctrl+Space again unpicks it");
    assert!(!h.tab(0).is_selected(1));

    // ---- A bare arrow still takes the selection with it -----------------
    h.frame(tap(egui::Key::ArrowDown));
    assert_eq!(h.tab(0).cursor, Some(2));
    assert_eq!(h.tab(0).selected_count, 1, "a bare Down is one row, alone");
    assert!(h.tab(0).is_selected(2), "the one it landed on");

    // ---- And Shift still extends, with Ctrl held or not -----------------
    //
    // `Ctrl+Shift+Down` is an extend reached for with `Ctrl` already down from picking rows out one
    // at a time, so Shift wins the pair rather than the two cancelling out.
    h.chord(egui::Key::ArrowDown, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(h.tab(0).cursor, Some(3));
    assert_eq!(h.tab(0).selected_count, 2, "Ctrl+Shift+Down still extends");
}

/// **The dashed cursor ring is drawn on a selected row too**, which is the only thing on screen
/// that says where `Ctrl` with the arrows has left the cursor once it is inside the selection.
///
/// Asked of the pixels rather than of `Tab::cursor`, because the bug this is for is a listing whose
/// state is right and whose rows all look the same: the ring used to be suppressed on anything
/// selected, so `Ctrl+Down` through a selection drew nothing at all.
///
/// **Counted by ink rather than by where it landed.** A ring is a run of dashes, each a line segment
/// of its own, and which row they are in is a question about the scroll offset and the group headers
/// as much as about the ring — while the *colour* is the claim: [`filelist::cursor_ink`] gives the
/// ring on a selected row the row's own text colour, and every other row in the listing the grey.
#[test]
fn the_cursor_ring_shows_on_a_selected_row() {
    use crate::ui::filelist::cursor_ink;

    let mut h = on_a_quiet_folder();
    // Rows 0 and 1 selected, cursor on 1 — so the cursor is on a row that is selected.
    h.click_at(h.row_center(0, 0));
    h.click_with(h.row_center(0, 1), PointerButton::Primary, Modifiers::SHIFT);
    assert_eq!((h.tab(0).cursor, h.tab(0).selected_count), (Some(1), 2));

    let dashes = |h: &Harness, ink: egui::Color32| -> usize {
        h.segments().into_iter().filter(|&(_, colour)| colour == ink).count()
    };
    let (on_selected, off) = (
        cursor_ink(&h.app.theme, true),
        cursor_ink(&h.app.theme, false),
    );
    assert!(
        dashes(&h, on_selected) > 4,
        "the row under the cursor has to be ringed even though it is selected"
    );

    // And off the selection it is the grey one instead, which is the other half of the same rule:
    // `Ctrl+Down` onto an unselected row moves only the cursor, so the ring is all there is to see.
    let grey_before = dashes(&h, off);
    h.chord(egui::Key::ArrowDown, Modifiers::COMMAND);
    assert_eq!(
        (h.tab(0).cursor, h.tab(0).selected_count),
        (Some(2), 2),
        "Ctrl+Down has to leave the selection behind for this to be about an unselected row"
    );
    assert_eq!(
        dashes(&h, on_selected), 0,
        "and take the selected row's ring with it — one cursor, one ring"
    );
    assert!(
        dashes(&h, off) > grey_before + 4,
        "the unselected row it landed on wears the grey ring"
    );
}

#[test]
fn a_column_header_sorts() {
    let mut h = Harness::new();
    let pane = h.pane_rect(0);
    let before = (h.tab(0).sort_by, h.tab(0).ascending);
    let done = h.click_at(pos2(pane.left() + 60.0, h.header_y(0)));
    assert!(done.contains(&"Sort"), "the Name header has to sort, got {done:?}");
    assert_ne!(
        (h.tab(0).sort_by, h.tab(0).ascending),
        before,
        "and the order has to change"
    );
}

#[test]
fn every_column_header_is_reachable() {
    let mut h = Harness::new();
    let y = h.header_y(0);
    for (index, column) in crate::fs::Column::ALL.into_iter().enumerate() {
        // Status is only a column in a synced folder, and the harness's folder is not one.
        if column == crate::fs::Column::Status {
            assert_eq!(h.tab(0).widths[index], 0.0, "an unsynced folder grew a Status column");
            continue;
        }
        // And Hard links only where a file has a second name, which none in the harness has.
        if column == crate::fs::Column::HardLinks {
            assert_eq!(h.tab(0).widths[index], 0.0, "single names grew a Hard links column");
            continue;
        }
        let id = Id::new(("th", h.app.panes[0].id, index));
        let pane = h.pane_rect(0);
        let found = (0..pane.width() as i32)
            .step_by(4)
            .map(|dx| pos2(pane.left() + dx as f32, y))
            .find(|at| h.hovers(id, *at));
        assert!(
            found.is_some(),
            "the {} header is not reachable by the pointer",
            column.header()
        );
    }
}

/// Scrolled to the end, the space under the last file is [`filelist::TAIL`].
///
/// The figure is the point of the test, but the *mechanism* is why it is worth having: the slack
/// is a row and a half, `ScrollArea::show_rows` reserves whole rows only, and `filelist::rows`
/// therefore does that function's arithmetic itself over `show_viewport`. Nothing on screen says
/// which of the two it is using — a listing virtualised wrongly looks perfect until it is scrolled
/// — so this measures the one thing that would change if it drifted back.
///
/// Measured off the rows rather than off the scroll extent, and against the body rect the pane
/// was actually given — `Pane::drop_area` is that rect — rather than one added up again from the
/// furniture's heights, which would make this a test of its own arithmetic.
#[test]
fn the_listing_leaves_half_a_row_of_slack_under_the_last_file() {
    let mut h = Harness::new();
    // Short enough that the folder overflows it, so there is an end to scroll to at all.
    h.size = egui::vec2(1024.0, 300.0);
    h.settle();

    let pane = h.app.panes[0].id;
    let body = h.app.panes[0].drop_area;
    let count = h.tab(0).order.len();
    let rows = count as f32 * crate::pane::ROW_HEIGHT;
    assert!(
        rows > body.height(),
        "this folder fits in the pane, so there is no end to scroll to"
    );

    // As far as it will go. `ScrollArea` clamps an offset to the extent it has, which is the
    // extent this is about — so asking for the whole listing's worth is asking for exactly the
    // end, whatever that turns out to be.
    h.app.pane_mut(pane).expect("the pane").tab_mut().scroll_to = Some(rows);
    h.frame(Vec::new());
    h.frame(Vec::new());

    let slack = body.bottom() - (body.top() + rows - h.tab(0).scroll_y);
    assert!(
        (slack - filelist::TAIL).abs() < 0.5,
        "at the end of the listing the gap under the last row is {slack}, not {}",
        filelist::TAIL
    );
}

/// **The last column's text stops short of the scrollbar.** The rows span the pane and egui clips
/// the scroll area's content at the bar's gutter, so a column laid out to the pane's edge had its
/// last few points of text cut off by the bar, mid-word. Measured off the header, which is laid out
/// with the same widths as the rows and is outside the scroll area, so nothing clips it to look
/// right — and against the *text's* edge, a cell's padding in from the column's, because the column
/// itself is let half that padding into the gutter.
#[test]
fn the_last_column_leaves_room_for_the_scrollbar() {
    let mut h = Harness::new();
    // Short enough that the folder overflows it, so the bar is up.
    h.size = egui::vec2(1024.0, 300.0);
    h.settle();

    let body = h.app.panes[0].drop_area;
    assert!(
        h.tab(0).order.len() as f32 * crate::pane::ROW_HEIGHT > body.height(),
        "this folder fits in the pane, so there is no scrollbar"
    );
    let last = h
        .app
        .columns
        .order()
        .into_iter()
        .rfind(|column| h.tab(0).widths[column.index()] > 0.0 && h.app.columns.shown(*column))
        .expect("a column on show");
    let (_, right) = header_span(&mut h, last).expect("the last column's header");
    // The scan steps 2 points, so the column's edge is up to 2 past the last point that hit it.
    let text = right.x + 2.0 - crate::ui::filelist::CELL_PAD;
    let gutter = h.ctx.global_style().spacing.scroll.allocated_width();
    assert!(gutter > 0.0, "the listing's scrollbar takes no room, so there is nothing to test");
    assert!(
        text <= body.right() - gutter,
        "{}'s text reaches {text}, under the scrollbar's gutter that starts at {}",
        last.header(),
        body.right() - gutter
    );
}

/// **A row says what it is when the pointer rests on it**, including what git says.
///
/// The four columns are on the row already; what the tooltip adds is the part a column cannot hold
/// — the exact byte count, a name too long for the Name column — and the badge's meaning in words.
/// So the assertions are on the name, the exact size, and the git line, and on the tooltip *not*
/// appearing while the pointer is doing something: over a rubber band it would be in the way.
#[test]
#[cfg(windows)]
fn a_row_says_what_it_is_when_the_pointer_rests_on_it() {
    let root = crate::sandbox::dir("tip");
    crate::sandbox::remove(&root);
    std::fs::create_dir_all(&root).unwrap();
    // A size with a grouping comma in it, and a name longer than a narrow Name column.
    std::fs::write(root.join("a-rather-long-name.txt"), vec![b'x'; 9605]).unwrap();

    let mut h = Harness::new();
    let pane = h.app.panes[0].id;
    h.app.perform(
        &h.ctx.clone(),
        Action::Navigate {
            pane,
            path: root.clone(),
        },
    );
    h.settle();

    // On the name. Not the middle of the row, which is the Keywords cell: that one holds the row's
    // tooltip back, because resting there is how the cell is made into a field — see
    // `ui::filelist::keywords`.
    let over = pos2(h.pane_rect(0).left() + 120.0, h.row_center(0, 0).y);
    // egui holds a tooltip back for `interaction.tooltip_delay` *and* until the pointer has come
    // to rest, so this moves once and then waits.
    h.frame(vec![Event::PointerMoved(over)]);
    for _ in 0..40 {
        h.frame(Vec::new());
    }
    // The tooltip is a **table**, so it is a galley per cell rather than one with newlines in it:
    // `Name` is its first key, and the row's own name is the value beside it. Found by the key,
    // because the value is a string the row itself also paints — see `tooltip_table`.
    let painted = h.texts();
    let lines: Vec<String> = painted.iter().map(|(_, text)| text.clone()).collect();
    let tip = |h: &Harness, key: &str| -> Option<(Pos2, String)> {
        // Inside the tooltip's own area and nowhere else: `Name`, `Size`, `Type` and `Modified`
        // are the column headers as well, four inches up the same window.
        let frame = h.tooltip_rect()?;
        let painted: Vec<(Pos2, String)> = h
            .texts()
            .into_iter()
            .filter(|(at, _)| frame.contains(*at))
            .collect();
        // The keys are drawn down the left-hand column and the values down the right, so the
        // value of a key is the next text along the same line.
        let (at, _) = painted.iter().find(|(_, text)| text == key)?;
        let value = painted
            .iter()
            .filter(|(pos, _)| (pos.y - at.y).abs() < 1.0 && pos.x > at.x)
            .min_by(|(a, _), (b, _)| a.x.total_cmp(&b.x))?;
        Some((*at, value.1.clone()))
    };
    let (at, name) = tip(&h, "Name")
        .unwrap_or_else(|| panic!("no tooltip over the row: {lines:?}"));
    assert_eq!(
        name, "a-rather-long-name.txt",
        "the name is the reason the tooltip exists"
    );

    // **And it is at the pointer.** The response it hangs off is the whole visible block of
    // rows, so anchored the way a button's tooltip is it would come up below the *last* row on
    // screen — hundreds of points from the row it describes, and about a row the pointer is
    // nowhere near. The bound is loose on purpose: what is being asserted is the anchor, not
    // the frame's padding or which way egui flipped it to stay on screen.
    let away = (at - over).abs();
    assert!(
        away.x < 60.0 && away.y < 60.0,
        "the tooltip is at {at:?} and the pointer is at {over:?}: {away:?} away"
    );

    // **And not under the cursor**, which is the other half of being at the pointer: the arrow
    // hangs down and to the right of the position it is pointing at, so a tooltip flush against
    // that position is a tooltip with an arrow drawn over its first word. The rect is the
    // frame's own, not the text's, because the frame is what the cursor would be seen on top of
    // — and it is below the pointer here because row 0 has the whole list under it to open into.
    let frame = h.tooltip_rect().expect("the tooltip is up, so it has an area");
    assert!(
        !frame.contains(over),
        "the pointer is inside the tooltip: {frame:?} around {over:?}"
    );
    assert!(
        frame.top() - over.y >= azur_egui_theme::components::CURSOR_CLEARANCE,
        "the tooltip clears the pointer by {}, less than the arrow is tall: {frame:?}",
        frame.top() - over.y
    );

    let size = tip(&h, "Size").expect("a file has a size").1;
    assert!(
        size.contains("9,605 bytes"),
        "the exact size is the thing the Size column cannot say: {size:?}"
    );
    assert!(
        size.contains("9.38 KB"),
        "and the rounded one is what the column does say: {size:?}"
    );
    assert!(tip(&h, "Type").is_some() && tip(&h, "Modified").is_some());
    assert!(
        tip(&h, "Git").is_none(),
        "there is no repository here, so there is no line about one"
    );
    assert!(
        tip(&h, "In").is_none(),
        "and the folder is not flattened, so every row is in it"
    );

    // And it stays out of the way of a gesture. A press starts a band, and a tooltip over a band
    // is a tooltip over the thing being dragged.
    h.frame(vec![Event::PointerButton {
        pos: over,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(vec![Event::PointerMoved(over + vec2(0.0, 8.0))]);
    let while_down: Vec<String> = h.texts().into_iter().map(|(_, text)| text).collect();
    assert!(
        !while_down
            .iter()
            .any(|text| text.contains("9,605 bytes")),
        "the tooltip is up while the button is down: {while_down:?}"
    );
    crate::sandbox::remove(&root);

    // ---- And what git says, which is a line the row can only draw as a badge ----
    //
    // In this repository, which is where the harness opens: `README.md` is a file git has an
    // opinion about whenever this suite is run from a working tree with changes in it. Skipped
    // rather than failed where git has nothing to say — a clean checkout is not a broken tooltip.
    let mut h = Harness::new();
    let row = (0..h.tab(0).order.len()).find(|&at| {
        let tab = h.tab(0);
        tab.entry_at(at)
            .and_then(|entry| tab.git_of(entry))
            .is_some_and(|state| state != crate::git::State::Clean)
    });
    let Some(row) = row else {
        eprintln!("nothing in this working tree has changed: skipping the git half");
        return;
    };
    let name = {
        let tab = h.tab(0);
        let entry = tab.entry_at(row).expect("the row");
        tab.dir.as_ref().expect("a listing").leaf(entry).to_owned()
    };
    let over = h.row_center(0, row);
    h.frame(vec![Event::PointerMoved(over)]);
    for _ in 0..40 {
        h.frame(Vec::new());
    }
    let frame = h.tooltip_rect().expect("the tooltip is up");
    let painted: Vec<(Pos2, String)> = h
        .texts()
        .into_iter()
        .filter(|(at, _)| frame.contains(*at))
        .collect();
    let lines: Vec<String> = painted.iter().map(|(_, text)| text.clone()).collect();
    let value_of = |key: &str| -> Option<String> {
        let (at, _) = painted.iter().find(|(_, text)| text == key)?;
        painted
            .iter()
            .filter(|(pos, _)| (pos.y - at.y).abs() < 1.0 && pos.x > at.x)
            .min_by(|(a, _), (b, _)| a.x.total_cmp(&b.x))
            .map(|(_, text)| text.clone())
    };
    assert_eq!(
        value_of("Name").as_deref(),
        Some(name.as_str()),
        "no tooltip over `{name}`: {lines:?}"
    );
    let said = value_of("Git")
        .unwrap_or_else(|| panic!("`{name}` has changed and the tooltip has no `Git` line"));
    assert!(
        !said.is_empty(),
        "`{name}` has changed, and the tooltip does not say what: {said:?}"
    );
}

/// **A shortcut says where it points and what it runs it with — in the row, and in the tooltip.**
///
/// Two facts and two places for them. The Name column has one line to work in, so it runs the
/// target and the command line together after the name, dimmed; the tooltip has room to give each
/// a labelled line of its own, and it is where the *whole* target lives — the dimmed half of a
/// Name cell is the first thing that cell gives up when the column is narrow, and it is elided
/// from the front, which is exactly the case where the rest of the path is what was wanted.
///
/// Skipped rather than failed where the shell will not write a `.lnk`, the same as the other tests
/// that need a real one: no shortcut is not a broken tooltip.
#[test]
#[cfg(windows)]
fn a_shortcut_row_says_where_it_points_and_what_it_runs() {
    // Writes and resolves a real `.lnk`, which is the shell's COM: two of those in flight in one
    // process get one answer between them, and the tests that hold this lock hang waiting for it.
    let _serialised = crate::shell::serialised();
    let root = crate::sandbox::dir("tip-lnk");
    crate::sandbox::remove(&root);
    std::fs::create_dir_all(&root).expect("sandbox");
    let target = root.join("target.txt");
    std::fs::write(&target, b"x").expect("a file to point at");
    let link = root.join("shortcut.lnk");
    let arguments = "/quiet \"two words\"";
    if !crate::shell::links::write_shortcut(&link, &target, arguments) {
        eprintln!("the shell would not write a shortcut here; skipping");
        crate::sandbox::remove(&root);
        return;
    }

    let mut h = Harness::new();
    let pane = h.app.panes[0].id;
    h.app.perform(
        &h.ctx.clone(),
        Action::Navigate {
            pane,
            path: root.clone(),
        },
    );
    h.settle();

    let row = (0..h.tab(0).order.len())
        .find(|&at| {
            let tab = h.tab(0);
            tab.entry_at(at)
                .zip(tab.dir.as_ref())
                .is_some_and(|(entry, dir)| dir.leaf(entry) == "shortcut.lnk")
        })
        .expect("the shortcut is not in its own folder's listing");
    let over = h.row_center(0, row);

    // The target is read on a worker — a `.lnk` means COM, and one pointing at an unreachable
    // share is the classic Explorer hang — so the row asks on the frame it is drawn and the
    // answer lands a frame or two later. Frames are free here; the wait is for another thread, so it
    // is a deadline and not a count of frames.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        h.frame(vec![Event::PointerMoved(over)]);
        if h.tab(0).links.values().any(|target| target.is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        h.tab(0).links.values().any(|target| target.is_some()),
        "the shortcut was never resolved, so there is nothing for either half of this to show"
    );

    // The row's own dimmed half: the target *and* the command line, which is what makes two
    // shortcuts to one program readable as two different things.
    //
    // The middle of it is not asserted, because the path is elided from the front to fit the
    // column — which is the behaviour, and the reason the tooltip below carries the whole of it.
    // What is asserted is the shape: the name, then the target, then what it is run with.
    let shown: Vec<String> = h.texts().into_iter().map(|(_, text)| text).collect();
    let tail = format!("tip-lnk\\target.txt {arguments}");
    assert!(
        shown
            .iter()
            .any(|text| text.starts_with("shortcut.lnk > ") && text.ends_with(&tail)),
        "the Name cell does not read `shortcut.lnk > …{tail}`: {shown:?}"
    );

    // And the tooltip, which egui holds back until the pointer has come to rest.
    for _ in 0..40 {
        h.frame(Vec::new());
    }
    let frame = h.tooltip_rect().expect("the tooltip is up over the shortcut");
    let painted: Vec<(Pos2, String)> = h
        .texts()
        .into_iter()
        .filter(|(at, _)| frame.contains(*at))
        .collect();
    let lines: Vec<String> = painted.iter().map(|(_, text)| text.clone()).collect();
    let value_of = |key: &str| -> Option<String> {
        let (at, _) = painted.iter().find(|(_, text)| text == key)?;
        painted
            .iter()
            .filter(|(pos, _)| (pos.y - at.y).abs() < 1.0 && pos.x > at.x)
            .min_by(|(a, _), (b, _)| a.x.total_cmp(&b.x))
            .map(|(_, text)| text.clone())
    };
    assert_eq!(
        value_of("Target").as_deref(),
        Some(target.to_string_lossy().as_ref()),
        "the tooltip has no `Target` line, or it is the wrong path: {lines:?}"
    );
    assert_eq!(
        value_of("Arguments").as_deref(),
        Some(arguments),
        "the command line is its own line, not the tail of the path: {lines:?}"
    );
    crate::sandbox::remove(&root);
}

/// The listing keeps [`filelist::TAIL`] of nothing under it, in a folder of any size.
///
/// The folder's own menu — the one with `New` on it — is what you get by right-clicking a
/// part of the listing that is not a file. In a folder taller than the pane
/// there was no such part: every pixel from the header to the status line was a row, and the
/// gap at the end was whatever the last row happened to leave, which was frequently nothing.
#[test]
#[cfg(windows)]
fn the_listing_keeps_room_under_it_for_the_folder() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("sandbox")
        .join("tall");
    crate::sandbox::remove(&root);
    std::fs::create_dir_all(&root).expect("sandbox");
    for i in 0..60 {
        std::fs::write(root.join(format!("file-{i:02}.txt")), b"x").expect("a file");
    }

    let mut h = Harness::new();
    let pane = h.app.panes[0].id;
    h.app.perform(
        &h.ctx.clone(),
        Action::Navigate {
            pane,
            path: root.clone(),
        },
    );
    h.settle();

    let body = h.app.panes[0].drop_area;
    let count = h.tab(0).order.len();
    assert!(
        count as f32 * crate::pane::ROW_HEIGHT > body.height(),
        "{count} rows fit inside the pane, so this proves nothing"
    );

    // To the end of it, which is where there used to be nothing to click.
    h.app.pane_mut(pane).expect("the pane").tab_mut().scroll_to = Some(100_000.0);
    h.frame(Vec::new());
    h.frame(Vec::new());

    let tail = h
        .ctx
        .read_response(Id::new(("rows-empty", pane)))
        .map(|r| r.rect)
        .expect("nothing is listening below the last row");
    assert!(
        (tail.height() - filelist::TAIL).abs() < 1.0,
        "the space under the last file is {:.0} points, not {:.0}",
        tail.height(),
        filelist::TAIL
    );

    let raised = h.click_with(tail.center(), PointerButton::Secondary, Modifiers::NONE);
    assert!(raised.contains(&"ShellMenu"), "{raised:?}");
    assert!(
        h.app
            .asking
            .as_ref()
            .expect("the menu is still on its way")
            .items
            .is_empty(),
        "the space under the last file gave a file's menu"
    );

    crate::sandbox::remove(&root);
}

/// **What a several-second decompression has to show for itself**, on the pixels: a card on the
/// transfer panel, the same one a copy gets, with a Cancel that reaches the extraction — and the
/// status line left to say what it says about the folder.
///
/// Read off the painted text rather than off the snapshot, because the card existing and the card
/// being drawn are different claims, and clicked rather than steered because a button covered by
/// something else reads perfectly well at its call site.
///
/// The extraction is a [`crate::archive::extract::pretend`] rather than a real one. Catching a real
/// decompression mid-flight would mean racing a worker thread from the test, and a test that waits
/// for a race is one that fails on a faster machine.
#[test]
fn an_extraction_in_flight_is_on_the_transfer_panel() {
    let mut h = Harness::new();
    h.settle();

    let on_the_line = |h: &Harness| -> Vec<String> {
        let floor = h.pane_rect(0).bottom() - crate::ui::filelist::STATUS_HEIGHT;
        h.texts()
            .iter()
            .filter(|(at, _)| at.y > floor)
            .map(|(_, text)| text.clone())
            .collect()
    };
    let find = |h: &Harness, want: &str| {
        h.texts()
            .into_iter()
            .find(|(_, text)| text == want)
            .map(|(at, _)| at)
    };
    let headline = "Extracting 3 items from pkg.7z";

    // Only its name is used: nothing is read, and the pretend extraction never touches it.
    let archive = crate::sandbox::fresh("extraction-panel").join("pkg.7z");
    let pretend = crate::archive::extract::pretend(&archive, 3, 43_200_512, 151_000_000);
    // Two frames: an `Area` spends its first one measuring itself and paints nothing.
    h.frame(Vec::new());
    h.frame(Vec::new());
    assert!(find(&h, headline).is_some(), "`{headline}` is not on the panel");
    assert!(
        h.texts().iter().any(|(_, text)| text.starts_with("41.2 MB of 144 MB")),
        "the panel does not say how far it has got: {:?}",
        h.texts()
    );
    let drawn = on_the_line(&h);
    assert!(
        !drawn.iter().any(|text| text.starts_with("Extracting")),
        "the extraction is on the status line as well as the panel: {drawn:?}"
    );
    assert!(
        drawn.iter().any(|text| text.ends_with(" ms")),
        "the status line lost its own figures to an extraction it no longer reports: {drawn:?}"
    );

    let cancel = find(&h, "Cancel").expect("the panel has no Cancel");
    let pressed = h.click_at(cancel + vec2(4.0, 4.0));
    assert!(pressed.contains(&"Steer"), "the button did not answer: {pressed:?}");
    assert!(pretend.0.cancelled(), "Cancel did not reach the extraction");

    // And off the panel on the frame after it ends, so nothing is left offering to stop work that
    // is over.
    drop(pretend);
    h.frame(Vec::new());
    assert!(find(&h, headline).is_none(), "the card outlived the extraction");
}

/// **A row found by typing its name lands two rows clear of the bottom edge**, not on it.
///
/// Brought only to the edge of the view, the row the type-ahead found sat on the listing's very last
/// line — under the status line's hairline, and cropped. So a jump asks for context; see
/// [`crate::pane::Tab::scroll_context`]. Driven through the window's own text events, so it is the
/// whole route from the keystroke to the scroll offset the frame used.
#[test]
fn a_row_found_by_typing_is_not_left_on_the_edge() {
    let root = crate::sandbox::fresh("typeahead-scroll");
    for n in 0..200 {
        std::fs::write(root.join(format!("a{n:03}.txt")), b"x").expect("a file in the sandbox");
    }
    let mut h = Harness::opening(vec![root]);
    for ch in ["a", "1", "5", "0"] {
        h.frame(vec![Event::Text(ch.to_owned())]);
    }
    // One more for the scroll the jump asked for, and one for the offset it left to be recorded.
    h.frame(Vec::new());
    h.frame(Vec::new());

    let tab = h.tab(0);
    let at = tab.cursor.expect("the type-ahead found a row");
    let name = tab.dir.as_ref().map(|dir| dir.name(tab.order[at] as usize).to_owned());
    assert_eq!(name.as_deref(), Some("a150.txt"), "it found the row that was typed");

    let rows_top = h.pane_content_top(0)
        + crate::ui::breadcrumb::HEIGHT
        + crate::ui::filelist::HEADER_HEIGHT;
    // Give or take the one hairline between the rows and the status line, which the rows' own rect
    // runs over: measured at a point, and without the context the gap is two whole rows.
    let bottom_of_view = h.pane_rect(0).bottom() - crate::ui::filelist::STATUS_HEIGHT + 1.0;
    let row = crate::pane::ROW_HEIGHT;
    // The row two below the one found, whose bottom has to be on show.
    let context_bottom = rows_top + row * (at as f32 + 1.0 + crate::ui::filelist::SCROLL_CONTEXT)
        - tab.scroll_y;
    assert!(
        context_bottom <= bottom_of_view + 0.5,
        "the found row is at the edge: two rows below it end at {context_bottom}, the view at \
         {bottom_of_view} (scrolled to {})",
        tab.scroll_y
    );
    assert!(
        rows_top + row * at as f32 - tab.scroll_y >= rows_top,
        "and the row itself is not off the top"
    );
}

/// **A click on a Keywords cell is a click on the row until the pointer has rested there.** Then the
/// same click opens the field on it, and `Escape` takes the field away with nothing kept.
///
/// See `ui::filelist::keywords` for why: the column is a quarter of every row, and a listing where a
/// quarter of each row opened a text field would be one where selecting a file was a matter of aim.
#[test]
fn a_keywords_cell_edits_only_once_the_pointer_has_rested_on_it() {
    // Its own folder, of plain files: a row with no file ID has nowhere to keep keywords and never
    // arms, and which rows of a checkout have one is the runner's volume's business.
    let root = crate::sandbox::fresh("keywords-cell");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.join(name), b"x").expect("a file in the sandbox");
    }
    let mut h = Harness::opening(vec![root]);
    let keywords = crate::fs::Column::Keywords.index();
    assert!(
        h.tab(0).widths[keywords] > 0.0,
        "the sandbox is on NTFS, so its listing has the column"
    );
    let header = Id::new(("th", h.app.panes[0].id, keywords));
    let pane = h.pane_rect(0);
    let y = h.header_y(0);
    let left = (0..pane.width() as i32)
        .step_by(2)
        .map(|dx| pane.left() + dx as f32)
        .find(|&x| h.hovers(header, pos2(x, y)))
        .expect("the Keywords header is on screen");
    let cell = pos2(left + 16.0, h.row_center(0, 0).y);

    h.wait();
    let done = h.click_at(cell);
    assert!(!done.contains(&"BeginKeywords"), "a click on arrival edited: {done:?}");
    assert_eq!(h.tab(0).selected_count, 1, "and it has to select the row instead");
    assert!(h.tab(0).keywords.is_none());

    // The pointer stays where it is: resting on the cell, for longer than the arm.
    h.wait();
    let done = h.click_at(cell);
    assert!(done.contains(&"BeginKeywords"), "a click on a rested cell has to edit: {done:?}");
    h.frame(Vec::new());
    assert!(h.tab(0).keywords.is_some(), "and the field is open");

    h.chord(egui::Key::Escape, Modifiers::NONE);
    h.frame(Vec::new());
    assert!(h.tab(0).keywords.is_none(), "Escape takes the field away");
    assert!(
        !h.take_journal().contains(&"CommitKeywords"),
        "and keeps nothing"
    );
}

/// Where a column's header can be reached by the pointer: its leftmost and rightmost points along
/// the header line, scanned in 2-point steps.
fn header_span(h: &mut Harness, column: crate::fs::Column) -> Option<(Pos2, Pos2)> {
    let id = Id::new(("th", h.app.panes[0].id, column.index()));
    let (pane, y) = (h.pane_rect(0), h.header_y(0));
    let hits: Vec<Pos2> = (0..pane.width() as i32)
        .step_by(2)
        .map(|dx| pos2(pane.left() + dx as f32, y))
        .filter(|at| h.hovers(id, *at))
        .collect();
    Some((*hits.first()?, *hits.last()?))
}

/// A header is a handle: dragging Modified onto the left half of Name puts it first, it is drawn
/// there, and the arrangement is the window's setting. That a *click* still sorts is
/// [`a_column_header_sorts`].
#[test]
fn dragging_a_header_moves_its_column() {
    use crate::fs::Column;
    let mut h = Harness::new();
    let (modified, _) = header_span(&mut h, Column::Modified).expect("a Modified header");
    let (name, _) = header_span(&mut h, Column::Name).expect("a Name header");
    let done = h.drag(modified + vec2(8.0, 0.0), name + vec2(4.0, 0.0));
    assert!(done.contains(&"MoveColumn"), "the drag moved nothing, got {done:?}");
    assert!(!done.contains(&"Sort"), "and a drag is not a click, got {done:?}");
    assert_eq!(h.app.columns.order()[0], Column::Modified);
    assert_eq!(h.app.settings().columns.order()[0], Column::Modified);

    let (modified, _) = header_span(&mut h, Column::Modified).expect("Modified is still there");
    let (name, _) = header_span(&mut h, Column::Name).expect("so is Name");
    assert!(modified.x < name.x, "Modified was not drawn first");
    // And the rows follow the header: a click at the far left of a row is on Modified's cell now,
    // and still selects the row, whose name is drawn after it.
    h.click_at(pos2(modified.x + 4.0, h.row_center(0, 0).y));
    assert_eq!(h.tab(0).selected_count, 1, "a row no longer selects from its first column");
}

/// Half a grip, less a little, so the press lands inside it whichever way the edge rounds.
const GRIP_HALF: f32 = crate::ui::filelist::GRIP - 2.0;

/// A grip straddles an edge, so half of it is over the next column's header — which can be dragged
/// now. A drag that starts on that half still resizes, and moves nothing.
#[test]
fn a_drag_on_a_grip_resizes_rather_than_moving_the_next_column() {
    use crate::fs::Column;
    // Its own folder: the widths are fitted to what a listing holds, and a checkout whose names
    // and sizes differ from this machine's leaves Size a different amount of room to grow into.
    let root = crate::sandbox::fresh("grip-drag");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.join(name), b"x").expect("a file in the sandbox");
    }
    let mut h = Harness::opening(vec![root]);
    let (_, size_right) = header_span(&mut h, Column::Size).expect("a Size header");
    let before = h.tab(0).widths[Column::Size.index()];
    // Just past Size's right edge: over Type's header, and inside Size's grip.
    let from = size_right + vec2(GRIP_HALF, 0.0);
    let done = h.drag(from, from + vec2(30.0, 0.0));
    assert!(!done.contains(&"MoveColumn"), "the grip picked Type up, got {done:?}");
    assert!(
        h.tab(0).widths[Column::Size.index()] > before,
        "and Size did not widen"
    );
}

/// **A held edge follows the pointer, and Name takes up the difference only once it is let go.**
/// Name is the column that flexes, and it used to flex under the drag: the edge being dragged right
/// stayed put while the column grew out of its left side. See [`crate::ui::filelist::Resizing`].
#[test]
fn a_held_edge_follows_the_pointer_and_name_gives_way_on_the_release() {
    use crate::fs::Column;
    let mut h = Harness::new();
    let header = |h: &Harness, column: Column| {
        h.ctx
            .read_response(Id::new(("th", h.app.panes[0].id, column.index())))
            .expect("a header")
            .rect
    };
    // Whichever column is drawn after Name, so Name is the one that would have given way.
    let order = h.app.columns.order();
    let after = order[order.iter().position(|&c| c == Column::Name).unwrap() + 1..]
        .iter()
        .copied()
        .find(|c| h.tab(0).widths[c.index()] > 0.0)
        .expect("a column after Name");
    let (_, right) = header_span(&mut h, after).expect("its header");
    let name = header(&h, Column::Name);
    let edge = header(&h, after).right();

    let from = right + vec2(GRIP_HALF, 0.0);
    h.drag_and_hold(from, from + vec2(30.0, 0.0));
    // Still held, and still: the header is drawn before its grip takes the frame's travel, and a
    // response is read back a pass late.
    h.frame(Vec::new());
    h.frame(Vec::new());
    let held = header(&h, after);
    assert!(
        (held.right() - (edge + 30.0)).abs() < 1.0,
        "the edge is at {}, not {}",
        held.right(),
        edge + 30.0
    );
    assert_eq!(header(&h, Column::Name), name, "Name moved under the drag");

    h.frame(vec![Event::PointerButton {
        pos: from + vec2(30.0, 0.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(Vec::new());
    h.frame(Vec::new());
    let name_after = header(&h, Column::Name);
    assert!(
        (name_after.width() - (name.width() - 30.0)).abs() < 1.0,
        "Name is {} wide, not {}",
        name_after.width(),
        name.width() - 30.0
    );
    assert!(h.tab(0).resizing.is_none(), "the release left the drag held");
}

/// Right-click a header, and return the menu that opened as the words it put on screen — the
/// headers carry the same names, so its entries are what was not there before.
fn open_columns_menu(h: &mut Harness, at: Pos2) -> Vec<(Pos2, String)> {
    let before = h.texts();
    h.click_with(at, PointerButton::Secondary, Modifiers::NONE);
    h.texts()
        .into_iter()
        .filter(|(at, _)| !before.iter().any(|(had, _)| had == at))
        .collect()
}

/// The header's right-click menu: every column with a tick, Name among them and greyed. Unticking
/// Type takes it off — and the listing, sorted by Type, goes back to Name — and the same menu, still
/// open, puts it back.
#[test]
fn the_headers_right_click_menu_hides_a_column_but_never_name() {
    use crate::fs::Column;
    let mut h = Harness::new();
    h.app.panes[0].tab_mut().sort_by = Column::Type;
    let (name, _) = header_span(&mut h, Column::Name).expect("a Name header");
    let menu = open_columns_menu(&mut h, name + vec2(20.0, 0.0));
    let entry = |label: &str| menu.iter().find(|(_, text)| text == label).map(|(at, _)| *at);
    for column in Column::ALL {
        assert!(entry(column.header()).is_some(), "no `{}` in {menu:?}", column.header());
    }

    let tick = |at: Pos2| pos2(at.x + 2.0, at.y + 6.0);
    let done = h.click_at(tick(entry("Name").unwrap()));
    assert!(!done.contains(&"ShowColumn"), "Name could be unticked, got {done:?}");
    assert!(h.app.columns.shown(Column::Name));

    let done = h.click_at(tick(entry("Type").unwrap()));
    assert!(done.contains(&"ShowColumn"), "unticking Type did nothing, got {done:?}");
    assert!(!h.app.columns.shown(Column::Type));
    assert!(!h.app.settings().columns.shown(Column::Type), "and it was not written down");
    assert_eq!(h.tab(0).sort_by, Column::Name, "still sorted by a column nobody can see");
    h.frame(Vec::new());
    assert!(header_span(&mut h, Column::Type).is_none(), "a hidden column kept its header");

    let done = h.click_at(tick(entry("Type").unwrap()));
    assert!(done.contains(&"ShowColumn"), "the menu closed after one tick, got {done:?}");
    assert!(h.app.columns.shown(Column::Type));
}

/// A hidden Hard links column is never asked about — the count is a walk of the folder — and the
/// tab is not marked asked, so putting the column back asks on the next frame.
#[test]
fn a_hidden_hard_links_column_is_not_counted() {
    use crate::fs::Column;
    let mut h = Harness::new();
    h.app.columns.set_shown(Column::HardLinks, false);
    assert!(h.tab(0).dir.is_some(), "the listing never landed");
    // As a freshly landed listing is.
    h.app.panes[0].tab_mut().hard_links_asked = false;
    h.frame(Vec::new());
    h.frame(Vec::new());
    assert!(!h.tab(0).hard_links_asked, "a hidden column was counted");

    h.app.columns.set_shown(Column::HardLinks, true);
    h.frame(Vec::new());
    assert!(h.tab(0).hard_links_asked, "putting the column back did not ask");
}

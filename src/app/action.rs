//! Everything the interface can ask for, and nothing that carries it out.
//!
//! The drawing code never mutates structure — it pushes one of these, and [`super::App::apply`]
//! performs it after the frame, when nothing is borrowed. See the module header on [`super`] for
//! why that is what makes "drag this tab into a split that does not exist yet" expressible.

use super::*;

/// What the title bar asks of the platform.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowAction {
    Minimize,
    ToggleMaximize,
    /// Spread the window across **every** monitor, leaving the taskbar showing. `Ctrl+Win+Up`.
    ///
    /// Not the platform's maximise, which is one monitor by definition — see `win::span_screens`,
    /// where the rectangle is worked out and where what it does about the taskbar is argued. The
    /// window is left an ordinary restored window that happens to be the size of the desktop, which
    /// is what lets [`Self::ResetSize`] put it back with nothing more than a resize.
    SpanScreens,
    /// Back to [`crate::config::WINDOW_SIZE`] — the way out of a window dragged to a shape you
    /// did not mean, the way back from [`Self::SpanScreens`], and the counterpart of double-clicking
    /// the sidebar splitter. `Ctrl+Win+Down`.
    ResetSize,
    /// Every open preview panel full screen, each on the monitor its centre is on; or back out of it.
    /// `F11`. See [`crate::app::App::theatre`].
    ToggleFullscreen,
    Close,
    Drag,
}

/// Everything the interface can ask for. Performed after the frame, never during.
pub enum Action {
    Focus(PaneId),

    // Tabs
    ActivateTab { pane: PaneId, tab: usize },
    NewTab { pane: PaneId },
    /// The same, for the global menu, which has no pane in hand.
    NewTabFocused,
    /// Split whichever pane has focus, showing the folder it is already on.
    SplitFocused { side: Side },
    /// Open a folder diff in a new tab of the focused pane: its folder on the left, and on the right
    /// the folder another pane is showing — or a path field waiting for one. See [`crate::diff`].
    FolderDiff,
    /// Open a folder diff of two named folders in a new tab of `pane` — the context menu's
    /// `Folder diff`, on a selection of two.
    DiffFolders {
        pane: PaneId,
        left: PathBuf,
        right: PathBuf,
    },
    /// Show every row of a folder diff, or only what differs — on both halves, whichever was clicked.
    SetDiffShow {
        pane: PaneId,
        show: crate::diff::Show,
    },
    CloseTab { pane: PaneId, tab: usize },
    /// Put the last closed tab back, in whichever pane has focus. `Ctrl+Shift+T`.
    ReopenTab,
    NextTab { pane: PaneId, delta: isize },
    BeginTabDrag { pane: PaneId, tab: usize, grab_dx: f32 },
    /// Move a tab into another pane's strip. `index == usize::MAX` means append.
    MoveTab { from: PaneId, tab: usize, to: PaneId, index: usize },
    /// Pull a tab out into a new pane beside `target`.
    SplitTab { from: PaneId, tab: usize, target: PaneId, side: Side },
    /// `Ctrl+click` on a tab: add it to the tabs picked for a drag, or take it out if it was there.
    /// Picking never activates the tab.
    TogglePick { pane: PaneId, tab: usize },
    /// [`Action::MoveTab`] for a drag carrying several tabs, named by [`crate::pane::Tab::uid`] in
    /// the order they were carried. `index` is where the first lands, measured with all of them
    /// still in place.
    MoveTabs { uids: Vec<u64>, to: PaneId, index: usize },
    /// [`Action::SplitTab`] for several: they all land in the one new pane.
    SplitTabs { uids: Vec<u64>, target: PaneId, side: Side },
    /// Tabs another window let go of over this one, to be put where the pointer was: into a strip,
    /// into a pane, or into a pane of their own beside one. See [`crate::handover`].
    AdoptTabs { tabs: Box<crate::handover::Handover>, to: chrome::Drop },
    /// Open a path in a new pane beside `pane`.
    OpenInSplit { pane: PaneId, path: PathBuf, side: Side },

    // Navigation
    Navigate { pane: PaneId, path: PathBuf },
    NavigateNewTab { pane: PaneId, path: PathBuf },
    Back(PaneId),
    Forward(PaneId),
    /// Go to `at` in the tab's history, from the Back or Forward button's menu.
    GoToHistory { pane: PaneId, at: usize },
    Up(PaneId),
    Refresh(PaneId),
    EditPath(PaneId),

    // The view
    Sort { pane: PaneId, column: Column },
    SelectAll(PaneId),
    /// Nothing selected — `Escape` in the listing, for the palette, which has no listing to press
    /// it in.
    ClearSelection(PaneId),
    /// Every row on screen that was not selected, and none that was. See
    /// [`crate::pane::Tab::invert_selection`].
    InvertSelection(PaneId),
    /// Add every file of the cursor's extension. See [`crate::pane::Tab::select_same_extension`].
    SelectSameExtension(PaneId),
    /// `count` files at random, in place of the selection. See [`crate::pane::Tab::select_random`].
    SelectRandom { pane: PaneId, count: usize },
    /// Put the caret in this pane's filter box, as `Ctrl+F` does. See [`crate::pane::Tab::find_wanted`].
    FocusFilter(PaneId),
    /// Show the files Windows marks hidden, or stop — the window's preference, so every pane
    /// follows, like [`Self::SetRegroup`] below. `Ctrl+H`, and written to the settings file.
    ///
    /// No pane, unlike the toggles either side of it. See [`crate::app::App::show_hidden`].
    ToggleHidden,
    /// Show this folder's whole tree instead of its own children, or stop.
    ToggleFlat(PaneId),
    /// Flatten for a filter that has just been typed, or stop when it has been cleared — the
    /// filter pressing [`Action::ToggleFlat`] on the user's behalf, and remembering that it did so
    /// it can undo it. See [`crate::pane::Tab::filter_flat`].
    FilterFlat { pane: PaneId, on: bool },
    /// Search subfolders for the filter that is up, where the window held back on its own — a
    /// network drive. The status line's link. See [`crate::pane::Tab::search_here`].
    SearchSubfoldersHere(PaneId),
    /// Whether a filter searches subfolders at all — the funnel menu's tick, and written to the
    /// settings file. See [`crate::config::Config::search_subfolders`].
    SetSearchSubfolders(bool),
    /// `↓` in the filter box: on to the results.
    FilterDown(PaneId),
    /// `Enter` in the filter box: open the match under the cursor, or the first.
    FilterEnter(PaneId),
    /// `Ctrl+Enter` in the filter box: select every match and go back to the listing. See
    /// [`crate::pane::Tab::select_matches`].
    FilterSelect(PaneId),
    /// The batch rename panel's Rename: every name the rule makes, as one job. See
    /// [`crate::pane::batch`].
    BatchApply(PaneId),
    /// Close the batch rename panel without renaming anything.
    BatchCancel(PaneId),
    /// A mode of the batch rename panel was clicked: switch to it, and remember it as the one the
    /// panel opens in. Written down now, not on Rename. See
    /// [`crate::config::Config::batch_mode`].
    SetBatchMode {
        pane: PaneId,
        mode: crate::pane::batch::Mode,
    },
    /// Count what is inside every folder on show, and draw each row's share of the total — or stop.
    ///
    /// Unlike [`Self::ToggleFlat`] beside it, nothing is re-read: the listing is the same listing and
    /// this adds a figure to a cell that was blank. What it does start is a tree walk per folder, off
    /// the UI thread — see [`crate::sizes`]. Per tab, and it survives a navigation, which is the one
    /// view setting that does; [`crate::pane::Tab::sizes`] is where that exception is argued.
    ToggleSizes(PaneId),
    /// Show a flattened tree as a list or as a tree — the window's preference, so every pane
    /// showing one follows. See [`crate::pane::FlatMode`].
    SetFlatMode(crate::pane::FlatMode),
    /// Rows or tiles, for the tab in front of this pane — the switch at the left of its status line.
    /// See [`crate::pane::ViewMode`].
    ///
    /// The mode rather than a toggle, so that `--tiles` and the switch are the same operation: a flag
    /// that set `Tab::view_mode` by hand would quietly miss whatever switching has to do besides, which
    /// it already did — the scroll fix-up below. `SetFlatMode` beside it is the same shape for the same
    /// reason.
    SetView { pane: PaneId, mode: crate::pane::ViewMode },
    /// Show a chain of folders with nothing in them but each other as one row, or stop — the
    /// window's preference again, so every pane showing a tree follows.
    SetRegroup(bool),
    /// Judge a folder as it opens and show it as tiles if it is mostly pictures, or stop.
    ///
    /// The window's preference, and the one on this list that deliberately **does nothing to what is
    /// on screen** — see [`crate::pane::AutoTiles`]. `SetFlatMode` and `SetRegroup` above take effect
    /// at once on every pane, because what they change is how a listing that is already here is
    /// arranged; this changes how the *next* folder opens. A rule about opening that re-arranged the
    /// folders already open would move the thing somebody is reading, and would then be arguing with
    /// the switch four points to the left of it on the same bar.
    ///
    /// Ticked in the view switch's own context menu — see [`crate::ui::filelist::tiles_menu`], which
    /// is also where [`Self::SetTilesThreshold`] is dragged.
    SetAutoTiles(bool),
    /// And how much of a folder has to be pictures for that, as a percentage. The other half of
    /// [`Self::SetAutoTiles`], with everything said there applying — including that it changes
    /// nothing on screen.
    SetTilesThreshold(f32),
    /// Write `/` rather than `\` between the parts of a path in the path field, or stop. The
    /// window's preference again, and the path field's own context menu is where it is ticked —
    /// see [`crate::ui::breadcrumb::field_menu`].
    SetForwardSlashes(bool),
    /// `From bookmarks` under `Suggestions` in the path field's menu.
    SetSuggestBookmarks(bool),
    /// `From history`, which also starts or stops the recording. See
    /// [`crate::history::History::set_paused`].
    SetSuggestHistory(bool),
    /// Show one of the listings a *name* cannot ask for, or go back to the whole folder.
    ///
    /// What the filter box's funnel menu offers, and what the status line's `N changed` asks for —
    /// see [`crate::pane::Lens`]. **More than the filter, because either half alone answers half the
    /// question**: the lens over a folder's own children finds only what is in *that* folder, so the
    /// flatten comes with it, and pictures come with the tiles as well.
    SetLens {
        pane: PaneId,
        lens: Option<crate::pane::Lens>,
    },
    /// Open or shut a folder in a flattened tree, by its position in the display order.
    ToggleCollapsed { pane: PaneId, position: usize },
    /// Open this folder's preview panel on whatever the keyboard is on, or shut it.
    TogglePreview(PaneId),
    /// Show or hide this pane's console.
    ToggleConsole(PaneId),
    /// Show or hide the panel down the left: the drives, the bookmarks and the places.
    ///
    /// The window's preference, like [`Self::ToggleHidden`] and unlike its neighbours here — there is
    /// one of it, whichever pane has the keyboard, because there is one of the panel. In the
    /// application menu under the mark, and on `Ctrl+Win+Left`. Written to the settings file: a
    /// window somebody wants the whole width of is a window they want the whole width of tomorrow.
    ToggleSidebar,
    /// Shut it — the panel's own close button.
    ClosePreview(PaneId),
    /// Let the video this pane is previewing fill the screen, or give the window back.
    ///
    /// **Both halves are this one action**, which is what keeps the four ways in and out of it
    /// agreeing: the button in the strip, a double click on the picture, `Escape`, and the panel
    /// noticing the player it was showing has gone. See [`crate::app::App::theatre`].
    ToggleVideoFullscreen(PaneId),
    /// The preview panel's position or size changed, so the settings file is out of date.
    RememberLayout,

    // Files
    /// Put the selection on the clipboard as a move.
    Cut(PaneId),
    /// Put the selection on the clipboard as a copy.
    Copy(PaneId),
    /// Act on whatever is on the clipboard, into this pane's folder.
    Paste(PaneId),
    /// The same three, on paths named outright rather than on whatever a pane has selected.
    ///
    /// What the shell's own `cut`, `copy` and `paste` verbs are redirected into — see
    /// [`App::ours_rather_than_the_shell_s`]. They cannot go through [`Action::Cut`] and its two
    /// siblings, because those read the pane: the menu was raised over a *particular* selection
    /// and, for `paste`, over a particular folder that is not the one the pane is showing.
    CutItems(Vec<PathBuf>),
    CopyItems(Vec<PathBuf>),
    PasteIntoFolder(PathBuf),
    /// Link to what is on the clipboard rather than paste it: the context menu's *Paste as symbolic
    /// link*, *Paste as hard link* and *Paste as junction*. A cut on the clipboard is linked to as it
    /// is and stays on the clipboard, since nothing has moved.
    PasteLinks {
        into: PathBuf,
        kind: crate::shell::links::Make,
    },
    /// `permanent` is Shift+Delete; otherwise it goes to the Recycle Bin.
    Delete { pane: PaneId, permanent: bool },
    /// Take back the last file operation this window performed, or do the last undone one again.
    ///
    /// One action with a direction rather than two, because everything either of them does is the
    /// same: ask [`crate::shell::ops::history::History`] for a job, and start it. See that module
    /// for what is undoable and what is not.
    Undo { redo: bool },
    /// Start renaming the row under the cursor.
    BeginRename(PaneId),
    /// Open the batch rename panel on the selection in this mode — the palette's three entries for
    /// `F2` on several rows. The mode is remembered as [`Self::SetBatchMode`] remembers it.
    BeginBatch {
        pane: PaneId,
        mode: crate::pane::batch::Mode,
    },
    /// Finish a rename, or do nothing if the name is unchanged or empty.
    CommitRename { pane: PaneId, name: String },
    CancelRename(PaneId),
    /// Start editing a row's keywords — a click on its Keywords cell once the pointer has rested
    /// there. By entry index, which is the row the field opens on; the file it is about is taken
    /// from the listing at that moment. See [`crate::ui::filelist::KEYWORDS_ARM`].
    BeginKeywords { pane: PaneId, entry: usize },
    /// Keep what was typed as that file's keywords. Empty takes them all away.
    CommitKeywords { pane: PaneId, text: String },
    CancelKeywords(PaneId),
    NewFolder(PaneId),
    /// Pick the selection up and hand it to OLE.
    DragOut { pane: PaneId, items: Vec<PathBuf> },
    /// What a right-button drag was asked about, once it has been answered.
    ///
    /// The effect and not a `moving` flag, because the menu offers three answers: Explorer's
    /// *Copy here*, *Move here* and *Create shortcuts here*. See [`crate::shell::menu::Own`].
    DropHere {
        pane: PaneId,
        items: Vec<PathBuf>,
        into: PathBuf,
        effect: crate::shell::clipboard::Effect,
    },
    /// An Alt-drag, answered: one of the links its menu offered. See
    /// [`crate::shell::links::offered`].
    MakeLinks {
        pane: PaneId,
        items: Vec<PathBuf>,
        into: PathBuf,
        kind: crate::shell::links::Make,
    },
    /// Show the shell context menu for these items at this screen position.
    ///
    /// `items` empty means the folder's *background* menu — the one you get by right-clicking
    /// below the files, and the only one New is on. It is a different shell object from a
    /// selection's and not the same one with the items left out; `shell::menu`'s `context_of`
    /// has the difference. Paste, Refresh, Sort by and the view settings are *not* on it:
    /// Explorer synthesises those around it, and this program has them on their shortcuts.
    ShellMenu {
        pane: PaneId,
        items: Vec<PathBuf>,
        at: (i32, i32),
    },
    /// Show the shell context menu for a drive, as an item of This PC — Open, Eject, Format,
    /// Disconnect, Properties and whatever is installed — wherever the drive was right-clicked.
    ///
    /// Not a [`Action::ShellMenu`], because that one takes its folder from the pane, and the
    /// sidebar's drives are not in whatever folder the pane is showing. `pane` is only where Open
    /// navigates.
    DriveMenu {
        pane: PaneId,
        drive: PathBuf,
        at: (i32, i32),
    },

    // The outside world
    Open(PathBuf),
    /// Open a shortcut in a tab of its own, if it leads somewhere a tab can go.
    OpenNewTab(PathBuf),
    Reveal(PathBuf),
    OpenTerminal(PathBuf),
    /// Close a network connection that has no drive letter. See
    /// [`crate::shell::menu::Own::Disconnect`].
    Disconnect(PathBuf),
    CopyPaths(Vec<PathBuf>),
    AddBookmark(PathBuf),
    /// Pin a folder into a group, rather than at the end of the list.
    AddBookmarkIn { group: usize, path: PathBuf },
    /// Rearrange the bookmarks: take the row at `from` and put it at `to`, which is an
    /// insertion point in the list as it stands. Either end can be inside a group — that is
    /// how a bookmark goes in and comes out — and the whole of the arithmetic is
    /// [`crate::ui::sidebar::Bookmarks::move_to`].
    MoveBookmark {
        from: crate::ui::sidebar::Spot,
        to: crate::ui::sidebar::Spot,
    },
    RemoveBookmark(PathBuf),
    ToggleBookmark(PathBuf),
    /// Go and look for machines on the network, once, because the button was pressed.
    ///
    /// The only thing that starts a browse — see [`crate::loader::Volumes::discover`]. Nothing
    /// automatic produces this action: not startup, not the window regaining focus, not F5.
    DiscoverNetwork,
    /// A new group, at the end of the list, with its name open for typing.
    AddBookmarkGroup,
    /// Move a group of the left panel beside another, because its heading was dragged there.
    /// See [`crate::ui::sidebar::Sections::move_beside`].
    MoveSection {
        from: crate::ui::sidebar::Section,
        to: crate::ui::sidebar::Section,
        after: bool,
    },
    /// Put a group of the left panel on it or take it off, from the panel's right-click menu.
    ShowSection {
        section: crate::ui::sidebar::Section,
        shown: bool,
    },
    /// Put the left panel's groups back in their first-run order.
    ResetSectionOrder,
    /// Move a details-view column beside another, because its header was dragged there — in every
    /// pane, since the arrangement is the window's. See [`crate::pane::Columns::move_beside`].
    MoveColumn {
        from: crate::fs::Column,
        to: crate::fs::Column,
        after: bool,
    },
    /// Show a details-view column or hide it, from the header's right-click menu. Name is refused.
    ShowColumn {
        column: crate::fs::Column,
        shown: bool,
    },
    /// Every column back, in the first-run order.
    ResetColumns,
    /// Take a folder out of the history the path field offers — `Shift+Delete` on the offer.
    ForgetVisit(PathBuf),
    /// Fold a group away, or open it again. `usize` is a position in the bookmark list.
    ToggleBookmarkGroup(usize),
    /// Put a group's name in a field. The three of these are the same trio a file rename uses,
    /// for the same reason: the field lives for as long as the gesture and belongs to neither
    /// the settings nor the row.
    BeginRenameBookmarkGroup(usize),
    CommitRenameBookmarkGroup { group: usize, name: String },
    CancelRenameBookmarkGroup,
    /// Take a group apart, leaving the bookmarks that were in it where it was.
    UngroupBookmarks(usize),
    /// Remove a group, and the bookmarks in it with it.
    RemoveBookmarkGroup(usize),
    SetTheme(crate::theme::Palette),
    /// egui's own zoom, a step either way or back to none — what `Ctrl` `+`, `-` and `0` do, for the
    /// palette. The new factor is noticed and written down by the frame like any other.
    Zoom(crate::app::Zoom),
    /// Put the command palette up, or take it down. `Ctrl+Shift+P`. See [`crate::app::palette`].
    TogglePalette,
    /// Claim `Win+E` — Windows' own folder key — or give it back to Explorer. In the application
    /// menu under the mark, and nowhere else.
    ///
    /// **Not written to the settings file**, unlike every other tick in that menu. The setting is a
    /// registry key and the registry is the only copy of it; see [`crate::shell::winkey`], which
    /// argues that at length, and which is also the only thing in this program that changes
    /// anything outside the window.
    SetWinKey(bool),
    /// How often to ask GitHub whether a newer release is out. In the application menu's *Auto
    /// update* submenu, and written to the settings file. See [`crate::update`].
    SetUpdateEvery(crate::update::Every),
    /// *Check now*, in the same submenu: ask GitHub at once, and say what it answered.
    CheckForUpdate,
    /// The update badge's *Update and restart*: download the release on offer, put it in place of
    /// this executable and restart into it. Refused while a copy is running.
    InstallUpdate,
    /// The badge's *What's new*: the release's page on GitHub.
    OpenReleasePage,
    /// The badge's *Skip this version*: hide this offer until a later release is out.
    SkipUpdate,
    /// A button on a copy's or an extraction's progress panel: pause, cancel, an answer to a
    /// conflict, or close.
    Steer {
        transfer: u64,
        steer: crate::shell::ops::fast::Steer,
    },
    /// The answer to "a copy is still running", asked when the window is closed during one. See
    /// [`crate::app::App::mind_the_close`].
    Leave(crate::ui::transfers::Leave),
    Window(WindowAction),
}

impl Action {
    /// What opening row `at` of `tab` in pane `pane` is: a folder navigated to, or anything else
    /// opened — a double click, `Enter`, `Enter` in the filter box and the palette's `Open`, which
    /// is why it is said once. `None` for a position with no row.
    pub fn open_row(pane: PaneId, tab: &Tab, at: usize) -> Option<Self> {
        let path = tab.target_at(at)?;
        Some(if tab.is_dir_at(at) {
            Self::Navigate { pane, path }
        } else {
            Self::Open(path)
        })
    }

    /// A stable name, for the journal the click tests read.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Focus(_) => "Focus",
            Self::ActivateTab { .. } => "ActivateTab",
            Self::NewTab { .. } => "NewTab",
            Self::NewTabFocused => "NewTabFocused",
            Self::SplitFocused { .. } => "SplitFocused",
            Self::FolderDiff => "FolderDiff",
            Self::DiffFolders { .. } => "DiffFolders",
            Self::SetDiffShow { .. } => "SetDiffShow",
            Self::CloseTab { .. } => "CloseTab",
            Self::ReopenTab => "ReopenTab",
            Self::NextTab { .. } => "NextTab",
            Self::BeginTabDrag { .. } => "BeginTabDrag",
            Self::MoveTab { .. } => "MoveTab",
            Self::SplitTab { .. } => "SplitTab",
            Self::TogglePick { .. } => "TogglePick",
            Self::MoveTabs { .. } => "MoveTabs",
            Self::SplitTabs { .. } => "SplitTabs",
            Self::AdoptTabs { .. } => "AdoptTabs",
            Self::OpenInSplit { .. } => "OpenInSplit",
            Self::Navigate { .. } => "Navigate",
            Self::NavigateNewTab { .. } => "NavigateNewTab",
            Self::Back(_) => "Back",
            Self::Forward(_) => "Forward",
            Self::GoToHistory { .. } => "GoToHistory",
            Self::Up(_) => "Up",
            Self::Refresh(_) => "Refresh",
            Self::EditPath(_) => "EditPath",
            Self::Sort { .. } => "Sort",
            Self::SelectAll(_) => "SelectAll",
            Self::ClearSelection(_) => "ClearSelection",
            Self::InvertSelection(_) => "InvertSelection",
            Self::SelectSameExtension(_) => "SelectSameExtension",
            Self::SelectRandom { .. } => "SelectRandom",
            Self::FocusFilter(_) => "FocusFilter",
            Self::ToggleHidden => "ToggleHidden",
            Self::ToggleFlat(_) => "ToggleFlat",
            Self::FilterFlat { .. } => "FilterFlat",
            Self::SearchSubfoldersHere(_) => "SearchSubfoldersHere",
            Self::SetSearchSubfolders(_) => "SetSearchSubfolders",
            Self::FilterDown(_) => "FilterDown",
            Self::FilterEnter(_) => "FilterEnter",
            Self::FilterSelect(_) => "FilterSelect",
            Self::BatchApply(_) => "BatchApply",
            Self::BatchCancel(_) => "BatchCancel",
            Self::SetBatchMode { .. } => "SetBatchMode",
            Self::ToggleSizes(_) => "ToggleSizes",
            Self::SetFlatMode(_) => "SetFlatMode",
            Self::SetView { .. } => "SetView",
            Self::SetRegroup(_) => "SetRegroup",
            Self::SetAutoTiles(_) => "SetAutoTiles",
            Self::SetTilesThreshold(_) => "SetTilesThreshold",
            Self::SetForwardSlashes(_) => "SetForwardSlashes",
            Self::SetSuggestBookmarks(_) => "SetSuggestBookmarks",
            Self::SetSuggestHistory(_) => "SetSuggestHistory",
            Self::SetLens { .. } => "SetLens",
            Self::ToggleCollapsed { .. } => "ToggleCollapsed",
            Self::TogglePreview(_) => "TogglePreview",
            Self::ToggleConsole(_) => "ToggleConsole",
            Self::ToggleSidebar => "ToggleSidebar",
            Self::ClosePreview(_) => "ClosePreview",
            Self::ToggleVideoFullscreen(_) => "ToggleVideoFullscreen",
            Self::RememberLayout => "RememberLayout",
            Self::Cut(_) => "Cut",
            Self::Copy(_) => "Copy",
            Self::Paste(_) => "Paste",
            Self::CutItems(_) => "CutItems",
            Self::CopyItems(_) => "CopyItems",
            Self::PasteIntoFolder(_) => "PasteIntoFolder",
            Self::PasteLinks { .. } => "PasteLinks",
            Self::Delete { .. } => "Delete",
            // Named apart, because a test that drives Ctrl+Z and Ctrl+Y wants to see which
            // arrived and the journal is the only place it can.
            Self::Undo { redo: false } => "Undo",
            Self::Undo { redo: true } => "Redo",
            Self::BeginRename(_) => "BeginRename",
            Self::BeginBatch { .. } => "BeginBatch",
            Self::CommitRename { .. } => "CommitRename",
            Self::CancelRename(_) => "CancelRename",
            Self::BeginKeywords { .. } => "BeginKeywords",
            Self::CommitKeywords { .. } => "CommitKeywords",
            Self::CancelKeywords(_) => "CancelKeywords",
            Self::NewFolder(_) => "NewFolder",
            Self::ShellMenu { .. } => "ShellMenu",
            Self::DriveMenu { .. } => "DriveMenu",
            Self::DragOut { .. } => "DragOut",
            Self::DropHere { .. } => "DropHere",
            Self::MakeLinks { .. } => "MakeLinks",
            Self::Open(_) => "Open",
            Self::OpenNewTab(_) => "OpenNewTab",
            Self::Reveal(_) => "Reveal",
            Self::OpenTerminal(_) => "OpenTerminal",
            Self::Disconnect(_) => "Disconnect",
            Self::CopyPaths(_) => "CopyPaths",
            Self::AddBookmark(_) => "AddBookmark",
            Self::AddBookmarkIn { .. } => "AddBookmarkIn",
            Self::MoveBookmark { .. } => "MoveBookmark",
            Self::RemoveBookmark(_) => "RemoveBookmark",
            Self::ToggleBookmark(_) => "ToggleBookmark",
            Self::DiscoverNetwork => "DiscoverNetwork",
            Self::AddBookmarkGroup => "AddBookmarkGroup",
            Self::MoveSection { .. } => "MoveSection",
            Self::ShowSection { .. } => "ShowSection",
            Self::ResetSectionOrder => "ResetSectionOrder",
            Self::MoveColumn { .. } => "MoveColumn",
            Self::ShowColumn { .. } => "ShowColumn",
            Self::ResetColumns => "ResetColumns",
            Self::ForgetVisit(_) => "ForgetVisit",
            Self::ToggleBookmarkGroup(_) => "ToggleBookmarkGroup",
            Self::BeginRenameBookmarkGroup(_) => "BeginRenameBookmarkGroup",
            Self::CommitRenameBookmarkGroup { .. } => "CommitRenameBookmarkGroup",
            Self::CancelRenameBookmarkGroup => "CancelRenameBookmarkGroup",
            Self::UngroupBookmarks(_) => "UngroupBookmarks",
            Self::RemoveBookmarkGroup(_) => "RemoveBookmarkGroup",
            Self::SetTheme { .. } => "SetTheme",
            Self::Zoom(_) => "Zoom",
            Self::TogglePalette => "TogglePalette",
            Self::SetWinKey(_) => "SetWinKey",
            Self::SetUpdateEvery(_) => "SetUpdateEvery",
            Self::CheckForUpdate => "CheckForUpdate",
            Self::InstallUpdate => "InstallUpdate",
            Self::OpenReleasePage => "OpenReleasePage",
            Self::SkipUpdate => "SkipUpdate",
            Self::Steer { .. } => "Steer",
            Self::Leave(_) => "Leave",
            Self::Window(_) => "Window",
        }
    }
}

/// A context menu the shell is still being asked about.
    ///
/// Everything needed to open it, held for the tenth-of-a-second-or-so the shell takes, so
/// that the menu can appear complete rather than grow while somebody is reading it. The
/// pointer may well have moved by the time it arrives; `at` is where the click was, which is
/// where a menu belongs.
pub(super) struct Asking {
    pub(super) token: u64,
    pub(super) pane: PaneId,
    pub(super) at: egui::Pos2,
    pub(super) items: Vec<PathBuf>,
    pub(super) folder: PathBuf,
    /// How much of a menu was asked for, so that a slow one can be asked for again with less.
    pub(super) depth: crate::shell::menu::Depth,
    /// Whether the menu gets `Folder diff` — see [`crate::shell::menu::Own::FolderDiff`].
    pub(super) diffable: bool,
    /// The pass this was asked for in, so the click that asked for it is not also the click
    /// that cancels it — see [`App::pump_asking`].
    pub(super) since: u64,
    /// When it was asked for, for the deadline in [`App::pump_asking`].
    pub(super) asked: std::time::Instant,
}

//! Tabs on their way from one window to another: what travels, and how it is written down.
//!
//! A drag that leaves a window carries its tabs with it — to a new window, which is a new process,
//! or to a window that is already open, which is another one. Neither shares memory with the
//! sender, so what a tab *is* has to be small enough to say in a line of text: where it points, and
//! the trail of folders behind it, so Back still goes somewhere. Nothing else crosses. The listing
//! is read again by the window that receives it, and the selection, the scroll position, the sort
//! and the preview start from what a new tab starts from.
//!
//! The panes come across too, when a whole arrangement is handed over: the tree that divided them
//! is [`crate::dock::Node::encode`]'s own line, numbered by position, exactly as the settings file
//! writes it. A window that is *dropped into* ignores that and takes the tabs alone; a window that
//! is *made for them* opens divided the way they were.
//!
//! ```text
//! azur-tabs=1
//! layout=h0.500(0,1)
//! focus=1
//! at=1200,300
//! pane=0
//! tab=1|C:\src|C:\src\ui
//! pane=0
//! tab=0|D:\
//! ```
//!
//! # Read leniently, and why
//!
//! Anything a reader does not understand is skipped rather than refused: a line it has no name for,
//! a number that is not one, a version it has never heard of. The worst a window can then be handed
//! is folder paths, and a folder path is a tab. A handover that yields no tab at all is the only
//! thing refused.
//!
//! A path is one line and one `|`-separated field. Neither character can be in a Windows path, so
//! nothing needs escaping; a path that somehow has one is left out rather than written wrongly.

use std::path::PathBuf;

use crate::config::{Config, PaneTabs};

#[cfg(windows)]
#[path = "windows/handover.rs"]
pub(crate) mod win;
/// The platform half: finding the other windows, talking to them, starting a new one.
#[cfg(windows)]
pub(crate) use win as sys;
#[cfg(not(windows))]
pub(crate) use off as sys;

/// Off Windows there is no other window to find, to talk to or to start: every question is answered
/// "none", and a drag never leaves the window it began in.
#[cfg(not(windows))]
pub(crate) mod off {
    use super::Handover;
    use std::path::{Path, PathBuf};

    pub const FILE_PREFIX: &str = "azur-files-handover-";

    pub enum Message {
        Hover { at: [i32; 2], title: String },
        Leave,
        Drop { at: [i32; 2], tabs: Box<Handover> },
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Other {
        pub window: isize,
        pub process: u32,
    }

    pub struct Spawned {
        pub process: u32,
        pub file: PathBuf,
        pub child: Option<std::process::Child>,
    }

    impl Spawned {
        pub fn ended(&mut self) -> bool {
            true
        }
        pub fn discard(&self) {}
    }

    pub fn mark(_window: isize, _ctx: &egui::Context) {}
    pub fn take_messages() -> Vec<Message> {
        Vec::new()
    }
    pub fn hover(_to: isize, _at: [i32; 2], _title: &str) {}
    pub fn leave(_to: isize, _at: [i32; 2]) {}
    pub fn give(_to: isize, _at: [i32; 2], _tabs: &Handover) -> bool {
        false
    }
    pub fn others() -> Vec<Other> {
        Vec::new()
    }
    pub fn cursor() -> Option<[i32; 2]> {
        None
    }
    pub fn inside(_window: isize, _at: [i32; 2]) -> bool {
        true
    }
    pub fn to_client(_window: isize, _at: [i32; 2]) -> Option<[f32; 2]> {
        None
    }
    pub fn window_at(_at: [i32; 2]) -> Option<Other> {
        None
    }
    pub fn move_window(_window: isize, _at: [i32; 2]) {}
    pub fn raise(_window: isize) {}
    pub fn open_window(_tabs: &Handover, _exe: Option<&Path>) -> Option<Spawned> {
        None
    }
}

/// What `--handover=<file>` names, read and removed.
///
/// **Only a file this program made is deleted**: one in the temporary folder, under the name
/// [`sys::open_window`] gives it. The flag is on the command line of a shipped build, and
/// whoever types it should not be able to turn it into a way to remove a file of their choosing.
/// Any other path is read and left alone.
pub fn from_file(path: &std::path::Path) -> Option<Handover> {
    let text = std::fs::read_to_string(path).ok()?;
    let ours = path.parent() == Some(std::env::temp_dir().as_path())
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(sys::FILE_PREFIX) && name.ends_with(".txt"));
    if ours {
        let _ = std::fs::remove_file(path);
    }
    Handover::parse(&text)
}

/// One tab: the folders it has been through, and which of them it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub history: Vec<PathBuf>,
    pub at: usize,
}

impl Tab {
    /// Where the tab points.
    pub fn path(&self) -> PathBuf {
        self.history.get(self.at).cloned().unwrap_or_default()
    }
}

/// One pane's tabs, and which was in front.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: usize,
}

/// A set of tabs, and the panes they were in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Handover {
    /// In layout order, which is the numbering [`Handover::layout`] uses.
    pub panes: Vec<Pane>,
    /// The tree over those panes. `None` for one pane, and for a handover that has no arrangement
    /// to keep.
    pub layout: Option<String>,
    /// Which pane had the keyboard, as a position in [`Handover::panes`].
    pub focus: usize,
    /// Where on the desktop the window it opens should be put, in screen pixels.
    pub at: Option<[i32; 2]>,
}

/// The first line of a handover, and the only one that has to be there to be recognised.
const MAGIC: &str = "azur-tabs=";

/// What a history entry or a path may not contain, or the line it is written on would not read back.
fn writable(path: &std::path::Path) -> bool {
    !path
        .to_string_lossy()
        .chars()
        .any(|c| c == '|' || c == '\n' || c == '\r')
}

impl Handover {
    /// How many tabs, in all.
    #[cfg(test)]
    pub fn tabs(&self) -> usize {
        self.panes.iter().map(|pane| pane.tabs.len()).sum()
    }

    /// Write it out.
    pub fn encode(&self) -> String {
        use std::fmt::Write as _;
        let mut text = format!("{MAGIC}1\n");
        if let Some(layout) = &self.layout {
            let _ = writeln!(text, "layout={layout}");
        }
        let _ = writeln!(text, "focus={}", self.focus);
        if let Some([x, y]) = self.at {
            let _ = writeln!(text, "at={x},{y}");
        }
        for pane in &self.panes {
            let _ = writeln!(text, "pane={}", pane.active);
            for tab in &pane.tabs {
                // The entries that can be written, with `at` moved to keep naming the same folder —
                // or the nearest one that survived, when the folder it named did not.
                let mut kept = Vec::with_capacity(tab.history.len());
                let mut at = 0;
                for (index, path) in tab.history.iter().enumerate() {
                    if index == tab.at {
                        at = kept.len();
                    }
                    if writable(path) {
                        kept.push(path);
                    } else if index == tab.at {
                        at = kept.len().saturating_sub(1);
                    }
                }
                if kept.is_empty() {
                    continue;
                }
                let _ = write!(text, "tab={}", at.min(kept.len() - 1));
                for path in kept {
                    let _ = write!(text, "|{}", path.display());
                }
                text.push('\n');
            }
        }
        text
    }

    /// Read one back. `None` when it names no tab at all.
    pub fn parse(text: &str) -> Option<Self> {
        let mut out = Self::default();
        // A tab line before any pane line is a handover from a writer that did not group them, and
        // all of them go into one pane.
        let mut current: Option<Pane> = None;
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "layout" => out.layout = Some(value.to_owned()).filter(|v| !v.is_empty()),
                "focus" => out.focus = value.parse().unwrap_or(0),
                "at" => {
                    out.at = value.split_once(',').and_then(|(x, y)| {
                        Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
                    });
                }
                "pane" => {
                    out.panes.extend(current.take());
                    current = Some(Pane {
                        tabs: Vec::new(),
                        active: value.parse().unwrap_or(0),
                    });
                }
                "tab" => {
                    let mut fields = value.split('|');
                    let at = fields.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                    let history: Vec<PathBuf> = fields.map(PathBuf::from).collect();
                    if history.is_empty() {
                        continue;
                    }
                    let at = at.min(history.len() - 1);
                    current
                        .get_or_insert_with(Pane::default)
                        .tabs
                        .push(Tab { history, at });
                }
                _ => {}
            }
        }
        out.panes.extend(current);
        out.panes.retain(|pane| !pane.tabs.is_empty());
        if out.panes.is_empty() {
            return None;
        }
        for pane in &mut out.panes {
            pane.active = pane.active.min(pane.tabs.len() - 1);
        }
        out.focus = out.focus.min(out.panes.len() - 1);
        // A tree over some other number of panes is not this handover's tree.
        if out.panes.len() < 2 {
            out.layout = None;
        }
        Some(out)
    }

    /// `config` with its session replaced by this one: the panes, the tree and the keyboard.
    /// What [`crate::app::App::opening`] reads a window's tabs from, and the only thing of it that
    /// does not carry the trail behind each tab — that is put back by
    /// [`crate::app::App::adopt_trails`].
    pub fn config_with(&self, mut config: Config) -> Config {
        config.panes = self
            .panes
            .iter()
            .map(|pane| PaneTabs {
                paths: pane.tabs.iter().map(Tab::path).collect(),
                active: pane.active,
            })
            .collect();
        config.layout = self.layout.clone();
        config.focus = self.focus;
        config
    }

    /// Every tab as a one-pane handover, for a drop into a window that already has its own panes.
    pub fn flattened(&self) -> Self {
        Self {
            panes: vec![Pane {
                tabs: self
                    .panes
                    .iter()
                    .flat_map(|pane| pane.tabs.iter().cloned())
                    .collect(),
                active: 0,
            }],
            layout: None,
            focus: 0,
            at: self.at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(history: &[&str], at: usize) -> Tab {
        Tab {
            history: history.iter().map(PathBuf::from).collect(),
            at,
        }
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        let handover = Handover {
            panes: vec![
                Pane {
                    tabs: vec![tab(&["C:\\src", "C:\\src\\ui"], 1), tab(&["D:\\"], 0)],
                    active: 1,
                },
                Pane {
                    tabs: vec![tab(&["", "C:\\"], 0)],
                    active: 0,
                },
            ],
            layout: Some("h0.500(0,1)".to_owned()),
            focus: 1,
            at: Some([-1200, 300]),
        };
        assert_eq!(Handover::parse(&handover.encode()), Some(handover));
    }

    #[test]
    fn a_trail_that_goes_through_this_pc_keeps_the_empty_path() {
        let handover = Handover {
            panes: vec![Pane {
                tabs: vec![tab(&["", "C:\\"], 0)],
                active: 0,
            }],
            ..Default::default()
        };
        let back = Handover::parse(&handover.encode()).expect("a tab");
        assert_eq!(back.panes[0].tabs[0].history, [PathBuf::new(), PathBuf::from("C:\\")]);
        assert_eq!(back.panes[0].tabs[0].path(), PathBuf::new());
    }

    #[test]
    fn an_entry_that_cannot_be_written_is_left_out_and_the_position_follows() {
        let handover = Handover {
            panes: vec![Pane {
                tabs: vec![tab(&["C:\\a", "C:\\b|c", "C:\\d"], 2)],
                active: 0,
            }],
            ..Default::default()
        };
        let back = Handover::parse(&handover.encode()).expect("a tab");
        let tab = &back.panes[0].tabs[0];
        assert_eq!(tab.history, [PathBuf::from("C:\\a"), PathBuf::from("C:\\d")]);
        assert_eq!(tab.path(), PathBuf::from("C:\\d"), "still on the folder it was on");
    }

    #[test]
    fn what_is_not_understood_is_skipped_and_the_paths_still_open() {
        let text = "azur-tabs=99\nfuture=thing\nnonsense\nfocus=banana\npane=x\ntab=7|C:\\a\ntab=\ntab=0|C:\\b\r\n";
        let back = Handover::parse(text).expect("two tabs");
        assert_eq!(back.panes.len(), 1);
        let paths: Vec<PathBuf> = back.panes[0].tabs.iter().map(Tab::path).collect();
        assert_eq!(paths, [PathBuf::from("C:\\a"), PathBuf::from("C:\\b")]);
        assert_eq!(back.focus, 0);
    }

    #[test]
    fn tabs_with_no_pane_line_go_into_one_pane() {
        let back = Handover::parse("tab=0|C:\\a\ntab=0|C:\\b\n").expect("tabs");
        assert_eq!(back.panes.len(), 1);
        assert_eq!(back.tabs(), 2);
    }

    #[test]
    fn nothing_is_refused_but_a_handover_with_no_tab() {
        assert_eq!(Handover::parse(""), None);
        assert_eq!(Handover::parse("azur-tabs=1\npane=0\n"), None);
        assert_eq!(Handover::parse("garbage \u{0}\u{1}"), None);
    }

    #[test]
    fn a_tree_over_one_pane_is_dropped_and_positions_are_clamped() {
        let back = Handover::parse("layout=h0.5(0,1)\nfocus=9\npane=9\ntab=9|C:\\a\n").expect("a tab");
        assert_eq!(back.layout, None);
        assert_eq!(back.focus, 0);
        assert_eq!(back.panes[0].active, 0);
        assert_eq!(back.panes[0].tabs[0].at, 0);
    }

    #[test]
    fn flattening_puts_every_tab_in_one_pane_in_order() {
        let handover = Handover {
            panes: vec![
                Pane { tabs: vec![tab(&["C:\\a"], 0), tab(&["C:\\b"], 0)], active: 1 },
                Pane { tabs: vec![tab(&["C:\\c"], 0)], active: 0 },
            ],
            layout: Some("h0.5(0,1)".to_owned()),
            focus: 1,
            at: None,
        };
        let flat = handover.flattened();
        assert_eq!(flat.panes.len(), 1);
        assert_eq!(flat.layout, None);
        let paths: Vec<PathBuf> = flat.panes[0].tabs.iter().map(Tab::path).collect();
        assert_eq!(
            paths,
            [PathBuf::from("C:\\a"), PathBuf::from("C:\\b"), PathBuf::from("C:\\c")]
        );
    }

    #[test]
    fn it_becomes_the_session_a_window_opens_with() {
        let handover = Handover::parse("layout=v0.5(0,1)\nfocus=1\npane=0\ntab=0|C:\\a\npane=0\ntab=0|C:\\b\n")
            .expect("tabs");
        let config = handover.config_with(Config::default());
        assert_eq!(config.panes.len(), 2);
        assert_eq!(config.layout.as_deref(), Some("v0.5(0,1)"));
        assert_eq!(config.focus, 1);
        assert_eq!(config.panes[1].paths, [PathBuf::from("C:\\b")]);
    }
}

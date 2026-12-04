//! The Windows half of [`crate::handover`]: finding the other windows of this program, talking to
//! them while a drag is over one, and starting a new one.
//!
//! # How a window is found, and why not by process
//!
//! Every window marks itself with a window property (`SetPropW`) once it has a handle. The other
//! windows of this program are then the top-level windows that carry the mark and belong to some
//! other process — one `EnumWindows`, no process snapshot, and the same answer to "is there another
//! window?" (for the session, see `App::save_settings`) as to "is that the window under the cursor?".
//!
//! # How they talk
//!
//! `WM_COPYDATA`, which exists for exactly this: a small block of bytes from one process to a
//! window of another, delivered on that window's own thread and answered before the sender goes on.
//! The window's procedure belongs to winit, so the one message is picked off by a subclass
//! (`SetWindowSubclass`) and everything else goes straight through. The subclass does no work
//! beyond reading the bytes and queueing them: the window acts on them in its next frame, with its
//! own geometry in hand, which is also why the reply is only "I understood and queued it".
//!
//! The reply is what a move waits for. The sender takes its tabs out of its own window **only
//! after the other one has said it has them** — a move that fails leaves the tabs where they were,
//! and one that dies in between leaves a tab in two windows rather than in none.
//!
//! Three messages: *hover* (the pointer is over you with these tabs; about thirty a second),
//! *leave* (it is not any more), *drop* (here they are).
//!
//! # Who waits
//!
//! **Hover and leave are said from a thread of their own**, because `SendMessageTimeoutW` returns
//! when the other window has *answered*, and a window that is busy — a copy starting, a huge folder
//! being sorted — answers late: thirty of them a second from the UI thread is a drag that freezes
//! the window it came from. They are fire and forget, a newer hover replacing one still queued.
//! **A drop waits**, on the UI thread, because the answer is the whole point of it; it first takes
//! the same lock the thread sends under, which is what keeps a late hover from landing after it.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Condvar, Mutex, MutexGuard, Once, OnceLock};

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetCursorPos, GetPropW, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, RemovePropW,
    SendMessageTimeoutW, SetPropW, GWL_EXSTYLE, SMTO_ABORTIFHUNG, WM_COPYDATA, WM_NCDESTROY,
    WS_EX_TRANSPARENT,
};

use crate::handover::Handover;

/// The property every window of this program carries.
const MARK: PCWSTR = w!("AzurFiles.Window");
/// Which subclass this is, on a window that could have others.
const SUBCLASS: usize = 0x00A2_F11E;
/// The most a message may carry. A tab is a line, and a window has tens of them; this is three
/// orders above that and keeps a stray `WM_COPYDATA` from anything else from being read at length.
const LARGEST: u32 = 4 * 1024 * 1024;
/// How long a sender waits for the other window to answer.
const PATIENCE_MS: u32 = 1500;

const HOVER: usize = 0xA2F1_0001;
const LEAVE: usize = 0xA2F1_0002;
const DROP: usize = 0xA2F1_0003;

/// What another window has said, waiting to be acted on in the next frame.
pub enum Message {
    /// The pointer is over this window, at this screen position, carrying tabs the first of which
    /// is called `title` (with a count of the rest after it, when there are any).
    Hover { at: [i32; 2], title: String },
    /// The pointer went somewhere else.
    Leave,
    /// The button came up here.
    Drop { at: [i32; 2], tabs: Box<Handover> },
}

static INBOX: Mutex<Vec<Message>> = Mutex::new(Vec::new());
/// To ask for a frame when a message lands, from the window procedure, which has no other way to.
static WAKE: OnceLock<egui::Context> = OnceLock::new();

/// Everything that has arrived since the last call.
pub fn take_messages() -> Vec<Message> {
    INBOX
        .lock()
        .map(|mut inbox| std::mem::take(&mut *inbox))
        .unwrap_or_default()
}

/// Mark a window as this program's and listen for the others. Once, from the UI thread, when the
/// handle is first known.
pub fn mark(window: isize, ctx: &egui::Context) {
    let hwnd = HWND(window as *mut c_void);
    let _ = WAKE.set(ctx.clone());
    // SAFETY: a window of this thread, given a property and a subclass that `subclass` takes off
    // again at `WM_NCDESTROY`, as both are required to be; the procedure and its reference data
    // are free of state.
    unsafe {
        let _ = SetPropW(hwnd, MARK, Some(HANDLE(std::ptr::dangling_mut::<c_void>())));
        let _ = SetWindowSubclass(hwnd, Some(subclass), SUBCLASS, 0);
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_COPYDATA {
        // SAFETY: for this message `lparam` is a `COPYDATASTRUCT` the sender keeps alive until we
        // return, and `lpData` points at `cbData` bytes of it.
        let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref() };
        let accepted = data.is_some_and(|data| {
            if data.lpData.is_null() || data.cbData > LARGEST {
                return false;
            }
            let bytes =
                unsafe { std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize) };
            queue(data.dwData, bytes)
        });
        return LRESULT(isize::from(accepted));
    }
    if message == WM_NCDESTROY {
        // SAFETY: the window's last message, on its own thread: what `mark` put on it comes off
        // before it goes, which is what both a property and a subclass ask for.
        unsafe {
            let _ = RemovePropW(hwnd, MARK);
            let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS);
        }
    }
    // SAFETY: the rest of the chain, with what we were given.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// What `bytes` say, as the kind of message `kind` names. Nothing when it is not one of ours: a
/// stray `WM_COPYDATA` from anything else on the machine is answered with a no and otherwise ignored.
fn read(kind: usize, bytes: &[u8]) -> Option<Message> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (position, rest) = text.split_once('\n')?;
    let (x, y) = position.split_once(',')?;
    let at = [x.trim().parse().ok()?, y.trim().parse().ok()?];
    Some(match kind {
        HOVER => Message::Hover {
            at,
            title: rest.to_owned(),
        },
        LEAVE => Message::Leave,
        DROP => Message::Drop {
            at,
            tabs: Box::new(Handover::parse(rest)?),
        },
        _ => return None,
    })
}

/// Read one message and put it in the inbox. Whether it was understood.
fn queue(kind: usize, bytes: &[u8]) -> bool {
    let Some(message) = read(kind, bytes) else {
        return false;
    };
    if let Ok(mut inbox) = INBOX.lock() {
        inbox.push(message);
    }
    if let Some(ctx) = WAKE.get() {
        ctx.request_repaint();
    }
    true
}

/// Tell another window something. Whether it said it had it.
fn send(to: isize, kind: usize, at: [i32; 2], rest: &str) -> bool {
    let text = format!("{},{}\n{rest}", at[0], at[1]);
    let data = COPYDATASTRUCT {
        dwData: kind,
        cbData: text.len() as u32,
        lpData: text.as_ptr() as *mut c_void,
    };
    let mut answer = 0usize;
    // SAFETY: `data` and the text behind it outlive the call, which does not return until the other
    // window has finished with them or the wait has been given up on — and a window that is hung is
    // given up on rather than waited for.
    let reached = unsafe {
        SendMessageTimeoutW(
            HWND(to as *mut c_void),
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            SMTO_ABORTIFHUNG,
            PATIENCE_MS,
            Some(&mut answer),
        )
    };
    reached.0 != 0 && answer == 1
}

/// A message on its way to another window.
struct Outgoing {
    to: isize,
    kind: usize,
    at: [i32; 2],
    text: String,
}

/// What the sending thread works through. `wire` is held for the length of every send, so that
/// whoever holds it is the only one talking.
struct Outbox {
    queue: Mutex<VecDeque<Outgoing>>,
    ready: Condvar,
    wire: Mutex<()>,
}

static OUTBOX: Outbox = Outbox {
    queue: Mutex::new(VecDeque::new()),
    ready: Condvar::new(),
    wire: Mutex::new(()),
};
static SENDER: Once = Once::new();

/// A lock whose holder panicked is still a lock: the data is a queue of messages and nothing in it
/// can be left half-made.
fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Put a message at the back of a queue. A hover replaces one still waiting for the same window,
/// because where the pointer is *now* is the only thing worth saying; a leave is never dropped.
fn enqueue(queue: &mut VecDeque<Outgoing>, message: Outgoing) {
    if message.kind == HOVER {
        queue.retain(|queued| !(queued.to == message.to && queued.kind == HOVER));
    }
    queue.push_back(message);
}

/// Queue a message for the sending thread, starting it the first time.
fn post(message: Outgoing) {
    SENDER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("handover-send".to_owned())
            .spawn(speak);
    });
    enqueue(&mut held(&OUTBOX.queue), message);
    OUTBOX.ready.notify_one();
}

/// The sending thread: one message at a time, in order, each under the wire.
fn speak() {
    loop {
        {
            let mut queue = held(&OUTBOX.queue);
            while queue.is_empty() {
                queue = OUTBOX
                    .ready
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
        // The wire first and the message second, so a drop that has taken the wire has also taken
        // its pick of what is still queued.
        let _wire = held(&OUTBOX.wire);
        let next = held(&OUTBOX.queue).pop_front();
        if let Some(message) = next {
            send(message.to, message.kind, message.at, &message.text);
        }
    }
}

/// Say the pointer is over `to` with these tabs. Does not wait.
pub fn hover(to: isize, at: [i32; 2], title: &str) {
    post(Outgoing {
        to,
        kind: HOVER,
        at,
        text: title.to_owned(),
    });
}

/// Say it is not any more. Does not wait.
pub fn leave(to: isize, at: [i32; 2]) {
    post(Outgoing {
        to,
        kind: LEAVE,
        at,
        text: String::new(),
    });
}

/// Hand the tabs over. True when `to` has taken them. **Waits for the answer.**
pub fn give(to: isize, at: [i32; 2], tabs: &Handover) -> bool {
    let _wire = held(&OUTBOX.wire);
    // Whatever was still on its way to this window is about a drag that is over.
    held(&OUTBOX.queue).retain(|queued| queued.to != to);
    send(to, DROP, at, &tabs.encode())
}

/// One top-level window of this program in some other process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Other {
    pub window: isize,
    pub process: u32,
}

fn marked(hwnd: HWND) -> bool {
    // SAFETY: a property lookup on a handle that may be stale, which it answers by saying none.
    !unsafe { GetPropW(hwnd, MARK) }.is_invalid()
}

fn process_of(hwnd: HWND) -> u32 {
    let mut process = 0u32;
    // SAFETY: a query about a handle, into a variable of ours.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    process
}

/// Every window of this program that belongs to some other process.
///
/// **None, under test**: the windows of this program that happen to be open on the machine running
/// the suite are no part of it, and would send `App::save_settings` to read the real settings file.
pub fn others() -> Vec<Other> {
    if cfg!(test) {
        return Vec::new();
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: the vector `others` passed, alive for the whole enumeration.
        let found = unsafe { &mut *(lparam.0 as *mut Vec<Other>) };
        let process = process_of(hwnd);
        // SAFETY: a plain query.
        if process != unsafe { GetCurrentProcessId() } && marked(hwnd) {
            found.push(Other {
                window: hwnd.0 as isize,
                process,
            });
        }
        TRUE
    }

    let mut found: Vec<Other> = Vec::new();
    // SAFETY: the callback writes only through the pointer it is handed, which outlives the call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut found as *mut _ as isize)) };
    found
}

/// Where the cursor is, in screen pixels.
pub fn cursor() -> Option<[i32; 2]> {
    let mut at = POINT::default();
    // SAFETY: a query into a variable of ours.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some([at.x, at.y])
}

/// Whether a screen position is inside the client area of `window`.
pub fn inside(window: isize, at: [i32; 2]) -> bool {
    let hwnd = HWND(window as *mut c_void);
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: queries about a window of this process, into variables of ours.
    unsafe {
        if GetClientRect(hwnd, &mut client).is_err() || !ClientToScreen(hwnd, &mut origin).as_bool() {
            return true;
        }
    }
    at[0] >= origin.x
        && at[0] < origin.x + client.right
        && at[1] >= origin.y
        && at[1] < origin.y + client.bottom
}

/// A screen position in `window`'s own pixels.
pub fn to_client(window: isize, at: [i32; 2]) -> Option<[f32; 2]> {
    let mut point = POINT { x: at[0], y: at[1] };
    // SAFETY: a conversion on a window of this process, in a variable of ours.
    unsafe { ScreenToClient(HWND(window as *mut c_void), &mut point) }
        .as_bool()
        .then_some([point.x as f32, point.y as f32])
}

/// Whether a point is inside a rectangle, the right and bottom edges being outside it.
fn contains(rect: &RECT, at: POINT) -> bool {
    at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom
}

/// The window of another process of this program that is on top at `at`, if what is on top there is
/// one — and nothing, when a different program's window is, since that is a drop on the desktop as
/// far as these tabs are concerned.
pub fn window_at(at: [i32; 2]) -> Option<Other> {
    struct Look {
        at: POINT,
        top: Option<HWND>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: the `Look` `window_at` passed, alive for the whole enumeration.
        let look = unsafe { &mut *(lparam.0 as *mut Look) };
        // SAFETY: plain queries about a handle that may have gone.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return TRUE;
            }
            // Click-through windows are overlays — a game bar, a screen annotation — and the window
            // under them is what the pointer is really over.
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0 {
                return TRUE;
            }
            // A window on another virtual desktop is still "visible", and still in the list.
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return TRUE;
            }
            // What is *drawn*: `GetWindowRect` includes the invisible resize border of a framed
            // window, about seven pixels a side, and a pointer there is over whatever is behind.
            let mut rect = RECT::default();
            let drawn = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rect as *mut RECT as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok();
            if !drawn && GetWindowRect(hwnd, &mut rect).is_err() {
                return TRUE;
            }
            if !contains(&rect, look.at) {
                return TRUE;
            }
        }
        look.top = Some(hwnd);
        // Windows are enumerated front to back, so the first one under the point is the answer.
        BOOL(0)
    }

    let mut look = Look {
        at: POINT { x: at[0], y: at[1] },
        top: None,
    };
    // SAFETY: the callback writes only through the pointer it is handed, which outlives the call.
    // Stopping the enumeration early is how it reports, and `EnumWindows` calls that an error.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut look as *mut _ as isize)) };
    let top = look.top?;
    // SAFETY: a plain query.
    let ours = process_of(top) == unsafe { GetCurrentProcessId() };
    (!ours && marked(top)).then(|| Other {
        window: top.0 as isize,
        process: process_of(top),
    })
}

/// Move a window of this process so its top-left is at `at`, screen pixels, leaving its size alone.
pub fn move_window(window: isize, at: [i32; 2]) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };
    // SAFETY: a window of this process, moved and not resized, restacked or activated.
    let _ = unsafe {
        SetWindowPos(
            HWND(window as *mut c_void),
            None,
            at[0],
            at[1],
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// Bring another window to the front. Asked by the window that was in front a moment ago, which
/// is the one that is allowed to.
pub fn raise(window: isize) {
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    // SAFETY: a request about a handle that may have gone, which Windows answers by refusing.
    let _ = unsafe { SetForegroundWindow(HWND(window as *mut c_void)) };
}

/// A process started to hold some tabs, and what it was started with.
pub struct Spawned {
    pub process: u32,
    /// What it was told to read, and delete once it has.
    pub file: PathBuf,
    /// To ask whether it is still there. Not known to a test, which starts nothing.
    pub child: Option<Child>,
}

impl Spawned {
    /// Whether the process has ended. One that has, without a window to show for it, never will.
    pub fn ended(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
    }

    /// Take back the file it was started with, which a process that did not get as far as reading
    /// it has left behind.
    pub fn discard(&self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// Start a new window holding `tabs`, in `exe` or in this program when none is given. The process
/// it is, or nothing when it would not start.
///
/// The tabs go in a file in the temporary folder and the new process is told where, because a
/// command line holds 32,000 characters and a window with a long history in every tab does not
/// fit in them. The new process reads the file and deletes it. **Never under test**: the program
/// that would be started is the test executable, and it would run the suite again.
pub fn open_window(tabs: &Handover, exe: Option<&Path>) -> Option<Spawned> {
    if cfg!(test) {
        return None;
    }
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let file = std::env::temp_dir().join(format!(
        "{}{}-{}.txt",
        FILE_PREFIX,
        std::process::id(),
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&file, tabs.encode()).ok()?;
    let exe = match exe {
        Some(exe) => exe.to_path_buf(),
        None => std::env::current_exe().ok()?,
    };
    let child = std::process::Command::new(exe)
        .arg(format!("--handover={}", file.display()))
        .spawn();
    match child {
        Ok(child) => Some(Spawned {
            process: child.id(),
            file,
            child: Some(child),
        }),
        Err(_) => {
            let _ = std::fs::remove_file(&file);
            None
        }
    }
}

/// What a handover file's name starts with.
pub const FILE_PREFIX: &str = "azur-files-handover-";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handover::{Pane, Tab};

    fn two_tabs() -> Handover {
        Handover {
            panes: vec![Pane {
                tabs: vec![
                    Tab {
                        history: vec![PathBuf::from(r"C:\one"), PathBuf::from(r"C:\one\deeper")],
                        at: 1,
                    },
                    Tab {
                        history: vec![PathBuf::from(r"C:\two")],
                        at: 0,
                    },
                ],
                active: 1,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_hover_says_where_the_pointer_is_and_what_it_carries() {
        let Some(Message::Hover { at, title }) = read(HOVER, b"120,-30\nDocuments (+2)") else {
            panic!("not a hover");
        };
        assert_eq!(at, [120, -30]);
        assert_eq!(title, "Documents (+2)");
    }

    #[test]
    fn a_leave_needs_no_title() {
        assert!(matches!(read(LEAVE, b"0,0\n"), Some(Message::Leave)));
    }

    #[test]
    fn a_drop_carries_the_tabs_it_was_made_from() {
        let sent = two_tabs();
        let text = format!("5,6\n{}", sent.encode());
        let Some(Message::Drop { at, tabs }) = read(DROP, text.as_bytes()) else {
            panic!("not a drop");
        };
        assert_eq!(at, [5, 6]);
        assert_eq!(tabs.panes, sent.panes);
    }

    #[test]
    fn anything_that_is_not_one_of_ours_is_refused() {
        assert!(read(HOVER, b"no position at all").is_none(), "no newline");
        assert!(read(HOVER, b"x,y\ntitle").is_none(), "position is not numbers");
        assert!(read(HOVER, b"1\ntitle").is_none(), "one coordinate");
        assert!(read(HOVER, &[0xff, 0xfe, b'\n']).is_none(), "not text");
        assert!(read(DROP, b"1,2\nthis is not a handover").is_none(), "a drop with no tabs");
        assert!(read(0xDEAD, b"1,2\n").is_none(), "a kind nobody sends");
    }

    #[test]
    fn a_rectangle_holds_its_top_left_and_not_its_bottom_right() {
        let rect = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 220,
        };
        let at = |x, y| POINT { x, y };
        assert!(contains(&rect, at(10, 20)));
        assert!(contains(&rect, at(109, 219)));
        assert!(!contains(&rect, at(110, 100)));
        assert!(!contains(&rect, at(50, 220)));
        assert!(!contains(&rect, at(9, 100)));
        assert!(!contains(&rect, at(50, 19)));
    }

    #[test]
    fn a_newer_hover_replaces_one_still_waiting_and_a_leave_is_never_lost() {
        let mut queue: VecDeque<Outgoing> = VecDeque::new();
        let say = |queue: &mut VecDeque<Outgoing>, to: isize, kind: usize| {
            let message = Outgoing {
                to,
                kind,
                at: [0, 0],
                text: String::new(),
            };
            enqueue(queue, message);
        };
        say(&mut queue, 1, HOVER);
        say(&mut queue, 1, HOVER);
        say(&mut queue, 2, HOVER);
        say(&mut queue, 1, LEAVE);
        say(&mut queue, 1, LEAVE);
        let kinds: Vec<(isize, usize)> = queue.iter().map(|m| (m.to, m.kind)).collect();
        assert_eq!(
            kinds,
            [(1, HOVER), (2, HOVER), (1, LEAVE), (1, LEAVE)],
            "one hover per window, and every leave"
        );
    }
}

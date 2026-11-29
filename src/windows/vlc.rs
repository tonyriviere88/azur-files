//! libVLC, borrowed from the VLC the user already has installed: the player a file falls back to
//! when Media Foundation will not play it.
//!
//! The Windows half of [`super`], beside [`super::win`]. It answers exactly the questions
//! `win::Engine` does — the same methods, the same [`Word`]s — so [`super::Backend`] can hold
//! either and nothing above it knows which one is playing.
//!
//! # Nothing is shipped
//!
//! **The library is found on the machine and loaded at run time**, never linked and never bundled.
//! A machine without VLC pays nothing: no bytes in the executable, no import that would stop the
//! window opening, no licence text to carry. [`locate`] reads the installer's own registry key and
//! the default folder, and [`Lib::load`] pulls about twenty functions out of `libvlc.dll` by name.
//!
//! Which means **it can fail in ways Media Foundation cannot**, and each of them is a plain `Err`
//! and never a panic, so the panel keeps the sentence Media Foundation already gave it:
//!
//! - No VLC at all.
//! - **A 32-bit VLC.** `LoadLibraryExW` answers `ERROR_BAD_EXE_FORMAT`. The 32-bit installer is
//!   still the one the download page offers some people, and this executable is 64-bit.
//! - The Microsoft Store build, which lives under `WindowsApps` where no other process may load it.
//! - **VLC 4**, whose C API is not this one. Only the 3.x line is driven; see [`Lib::load`].
//!
//! The answer is remembered for the process, failure included: VLC installed while the program is
//! running is found at the next start.
//!
//! # Frames, as Media Foundation's are
//!
//! libVLC is run in its *video memory* mode: it decodes into buffers this module owns and calls
//! back when one is complete. No window is created, which is what [`crate::preview::visual`]'s
//! header rules out for the same reason frame-server mode was chosen for the Media Engine. The
//! pixels are handed over as `RV32` — blue, green, red, pad in memory — which is the order
//! `win::read_back` already reads.
//!
//! **Three buffers and a mutex** ([`Slots`]): one being written by VLC's decoder thread, one
//! holding the newest finished frame, one being read by the UI. A writer never takes either of the
//! other two, so neither side waits for the other's copy.
//!
//! The size is chosen once, when libVLC negotiates the format: the file's own, capped at
//! [`crate::preview::CAP`]. [`Engine::frame`] then shrinks that to the size [`super::wanted`] asked
//! for with a box filter. Never larger: `wanted` is never bigger than the cap either.
//!
//! # Paused on the first frame
//!
//! The panel follows the keyboard, so a video must show its first frame and then wait. libVLC has
//! no "preload"; the way to a first frame is to play. So [`Engine::open`] plays **muted**, and
//! [`Engine::words`] pauses the moment a frame has arrived (or, for a file with sound and no
//! picture, the moment it is known to be one), restores the mute and says [`Word::Ready`]. libVLC
//! gives no licence to call back into it from inside its own callbacks, and this kind of thing
//! deadlocks when it is done anyway — which is why the pause is taken on the UI thread, a frame
//! later, and not from the display callback.
//!
//! # Not here
//!
//! - **Seeking an ended video does nothing.** libVLC leaves a finished player stopped and ignores
//!   `set_time` until it is played again. The play button restarts it from the beginning, which is
//!   what [`super::Player::toggle`] asks for after the end.
//! - **No subtitles, no tracks menu, no audio device choice.** It is a preview.
//!
//! # Opened off the UI thread
//!
//! [`Engine::open`] is **called from a worker** ([`super::Player::fall_back`]); the one exception
//! is [`super::Player::open`] when Media Foundation cannot even start, which is a machine with no
//! graphics device and has nothing else to show. Measured on VLC 3.0.24, in a fresh process:
//! loading the DLL is 5 ms, `libvlc_new` with its plugin scan 63–82 ms, and making a player and
//! starting it 21–25 ms — about 100 ms for the first fallback and 25 ms for each one after, which
//! is several dropped frames at the moment the selection lands on a video. libVLC's API is
//! callable from any thread, so the engine is made there and handed over; every method below is
//! then called on the UI thread, as `win::Engine`'s are.
//!
//! What stays after the engine is open is the time to a first frame, about 80 ms of libVLC's own
//! decoding, which the panel spends on `Opening…` like any file still being read.

use std::cell::Cell;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use egui::{Color32, ColorImage};
use windows_sys::Win32::Foundation::{GetLastError, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH,
};

use super::Word;

// `libvlc_state_t`, from `libvlc_media.h`: sequential from zero.
const STATE_PLAYING: c_int = 3;
const STATE_PAUSED: c_int = 4;
const STATE_STOPPED: c_int = 5;
const STATE_ENDED: c_int = 6;
const STATE_ERROR: c_int = 7;

// `libvlc_event_e`, from `libvlc_events.h`: `MediaPlayerMediaChanged` is `0x100` and the rest of the
// block follows it one by one. Only what changes what the panel shows is listened to.
const EVENTS: [c_int; 6] = [
    0x104, // Playing
    0x105, // Paused
    0x106, // Stopped
    0x109, // EndReached
    0x10A, // EncounteredError
    0x111, // LengthChanged
];

const ERROR_BAD_EXE_FORMAT: u32 = 193;

const COULD_NOT_PLAY: &str = "This video cannot be played";

type Handle = *mut c_void;
type LockCb = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> *mut c_void;
type UnlockCb = unsafe extern "C" fn(*mut c_void, *mut c_void, *const *mut c_void);
type DisplayCb = unsafe extern "C" fn(*mut c_void, *mut c_void);
type FormatCb = unsafe extern "C" fn(
    *mut *mut c_void,
    *mut c_char,
    *mut c_uint,
    *mut c_uint,
    *mut c_uint,
    *mut c_uint,
) -> c_uint;
type CleanupCb = unsafe extern "C" fn(*mut c_void);
type EventCb = unsafe extern "C" fn(*const c_void, *mut c_void);

/// The functions this module calls, and the instance they were made for.
///
/// Held for the life of the process and never freed: the library is not unloaded for the reason
/// `win::shared` leaks its device — a plugin thread still winding down is a crash that happens after
/// the window has closed, with nothing on screen to explain it.
struct Lib {
    instance: Handle,
    media_new_path: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    media_release: unsafe extern "C" fn(Handle),
    player_new: unsafe extern "C" fn(Handle) -> Handle,
    player_release: unsafe extern "C" fn(Handle),
    player_play: unsafe extern "C" fn(Handle) -> c_int,
    player_stop: unsafe extern "C" fn(Handle),
    player_set_pause: unsafe extern "C" fn(Handle, c_int),
    player_get_time: unsafe extern "C" fn(Handle) -> i64,
    player_set_time: unsafe extern "C" fn(Handle, i64),
    player_get_length: unsafe extern "C" fn(Handle) -> i64,
    player_get_state: unsafe extern "C" fn(Handle) -> c_int,
    event_manager: unsafe extern "C" fn(Handle) -> Handle,
    event_attach: unsafe extern "C" fn(Handle, c_int, EventCb, *mut c_void) -> c_int,
    audio_set_mute: unsafe extern "C" fn(Handle, c_int),
    audio_get_mute: unsafe extern "C" fn(Handle) -> c_int,
    audio_track_count: unsafe extern "C" fn(Handle) -> c_int,
    video_track_count: unsafe extern "C" fn(Handle) -> c_int,
    video_set_callbacks:
        unsafe extern "C" fn(Handle, LockCb, Option<UnlockCb>, Option<DisplayCb>, *mut c_void),
    video_set_format_callbacks: unsafe extern "C" fn(Handle, FormatCb, Option<CleanupCb>),
}

// SAFETY: a table of function pointers and one instance handle. libVLC documents its API as callable
// from any thread, and the instance is only ever read.
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

/// The library, loaded on first use and remembered — failure included, so a machine without VLC
/// asks the registry once and not once per file.
fn lib() -> Result<&'static Lib, String> {
    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(Lib::load).as_ref().map_err(String::clone)
}

impl Lib {
    fn load() -> Result<Lib, String> {
        let dir = locate().ok_or_else(|| "VLC is not installed".to_owned())?;
        let dll = crate::shell::wide(&dir.join("libvlc.dll"));
        // **Altered search path**, so the DLLs `libvlc.dll` itself needs — `libvlccore.dll` first among
        // them — are looked for beside it and not on this program's `PATH`.
        // SAFETY: `dll` is NUL-terminated and outlives the call.
        let module = unsafe {
            LoadLibraryExW(dll.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH)
        };
        if module.is_null() {
            // SAFETY: reads the calling thread's last error, straight after the call that set it.
            return Err(if unsafe { GetLastError() } == ERROR_BAD_EXE_FORMAT {
                "VLC is installed as 32-bit".to_owned()
            } else {
                "VLC could not be loaded".to_owned()
            });
        }

        macro_rules! sym {
            ($name:literal) => {
                symbol(module, concat!($name, "\0"))?
            };
        }

        let version: unsafe extern "C" fn() -> *const c_char = sym!("libvlc_get_version");
        // SAFETY: returns a static NUL-terminated string.
        let version = unsafe { CStr::from_ptr(version()) }.to_string_lossy().into_owned();
        // 3.x only. 4.0 renamed and re-typed parts of this API, and calling it with these signatures
        // would be a crash and not a refusal.
        if !version.starts_with("3.") {
            return Err(format!("VLC {version} is not supported"));
        }

        let new: unsafe extern "C" fn(c_int, *const *const c_char) -> Handle = sym!("libvlc_new");
        let instance = make_instance(new)?;

        Ok(Lib {
            instance,
            media_new_path: sym!("libvlc_media_new_path"),
            media_release: sym!("libvlc_media_release"),
            player_new: sym!("libvlc_media_player_new_from_media"),
            player_release: sym!("libvlc_media_player_release"),
            player_play: sym!("libvlc_media_player_play"),
            player_stop: sym!("libvlc_media_player_stop"),
            player_set_pause: sym!("libvlc_media_player_set_pause"),
            player_get_time: sym!("libvlc_media_player_get_time"),
            player_set_time: sym!("libvlc_media_player_set_time"),
            player_get_length: sym!("libvlc_media_player_get_length"),
            player_get_state: sym!("libvlc_media_player_get_state"),
            event_manager: sym!("libvlc_media_player_event_manager"),
            event_attach: sym!("libvlc_event_attach"),
            audio_set_mute: sym!("libvlc_audio_set_mute"),
            audio_get_mute: sym!("libvlc_audio_get_mute"),
            audio_track_count: sym!("libvlc_audio_get_track_count"),
            video_track_count: sym!("libvlc_video_get_track_count"),
            video_set_callbacks: sym!("libvlc_video_set_callbacks"),
            video_set_format_callbacks: sym!("libvlc_video_set_format_callbacks"),
        })
    }
}

/// A function out of the loaded library, as the type of the field it will be stored in — which is
/// written to match the 3.0 headers, and is the only thing standing between a wrong guess and a crash.
/// `name` carries its own terminating NUL.
fn symbol<T: Copy>(module: HMODULE, name: &'static str) -> Result<T, String> {
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>(), "a function pointer");
    // SAFETY: `module` is live and `name` is NUL-terminated.
    match unsafe { GetProcAddress(module, name.as_ptr()) } {
        // SAFETY: both are function pointers of the same size, and `T` is what the caller says the
        // function is.
        Some(found) => Ok(unsafe { std::mem::transmute_copy(&found) }),
        None => Err(format!("VLC is missing {}", name.trim_end_matches('\0'))),
    }
}

/// The one instance every player shares.
///
/// Quiet, no overlay text, and **no user configuration**: `--ignore-config` keeps this program's
/// players from inheriting somebody's `vlcrc` — a different audio device, a forced deinterlacer, a
/// hotkey plugin. If that set of options is refused it is tried again with none at all, because
/// `libvlc_new` answers an option it does not know by returning nothing, and a player with default
/// options beats no player.
fn make_instance(
    new: unsafe extern "C" fn(c_int, *const *const c_char) -> Handle,
) -> Result<Handle, String> {
    const OPTIONS: [&str; 5] =
        ["--quiet", "--ignore-config", "--no-video-title-show", "--no-osd", "--no-stats"];
    let options: Vec<CString> = OPTIONS
        .iter()
        .map(|o| CString::new(*o).expect("no NUL in a literal"))
        .collect();
    let pointers: Vec<*const c_char> = options.iter().map(|o| o.as_ptr()).collect();
    // SAFETY: `pointers` holds `len` NUL-terminated strings that outlive the call.
    let mut instance = unsafe { new(pointers.len() as c_int, pointers.as_ptr()) };
    if instance.is_null() {
        // SAFETY: zero arguments, and a null `argv` is what that means.
        instance = unsafe { new(0, std::ptr::null()) };
    }
    if instance.is_null() {
        Err("VLC would not start".to_owned())
    } else {
        Ok(instance)
    }
}

/// The folder VLC is installed in, if it is.
///
/// The installer's own registry value first, then the default folder. **Only the 64-bit view of the
/// registry**: a 32-bit VLC writes under `WOW6432Node`, and finding it would only be to fail to load
/// it.
///
/// Under test this is never answered unless a test sets [`tests::REAL`], so a suite run on a machine
/// that has VLC does not start playing files in the sandbox through it. The one test that does is
/// `#[ignore]`d.
fn locate() -> Option<PathBuf> {
    #[cfg(test)]
    return tests::REAL.get().cloned();
    #[cfg(not(test))]
    locate_installed()
}

#[cfg(not(test))]
fn locate_installed() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

    let mut candidates = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        if let Ok(key) = crate::shell::registry::Key::open(root, "SOFTWARE\\VideoLAN\\VLC", KEY_READ) {
            if let Some((_, dir)) = key.string::<520>(Some("InstallDir")) {
                if !dir.is_empty() {
                    candidates.push(PathBuf::from(dir));
                }
            }
        }
    }
    if let Some(files) = std::env::var_os("ProgramFiles") {
        candidates.push(Path::new(&files).join("VideoLAN").join("VLC"));
    }
    pick(candidates)
}

/// The first folder that holds what is needed to load VLC: both libraries, and the `plugins` folder
/// libVLC finds next to them. Anything less is a folder that looks like VLC and fails to start.
fn pick(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|dir| {
        dir.join("libvlc.dll").is_file()
            && dir.join("libvlccore.dll").is_file()
            && dir.join("plugins").is_dir()
    })
}

/// Which of three buffers is doing what. See the module header.
#[derive(Default)]
struct Slots {
    /// Being filled by the decoder.
    writing: Option<usize>,
    /// The newest complete frame.
    latest: Option<usize>,
    /// Being read by the UI.
    reading: Option<usize>,
    /// How many frames have been completed, and how many of them have been taken.
    seq: u64,
    seen: u64,
}

impl Slots {
    /// A buffer the decoder may write: not the newest, not the one being read. Three buffers and
    /// two exclusions always leave one.
    fn writer(&mut self) -> usize {
        let free = (0..3)
            .find(|i| Some(*i) != self.latest && Some(*i) != self.reading)
            .expect("three buffers, two of them excluded");
        self.writing = Some(free);
        free
    }

    /// The decoder finished `slot`.
    fn shown(&mut self, slot: usize) {
        self.latest = Some(slot);
        self.writing = None;
        self.seq += 1;
    }

    /// The newest frame, if it is one not already taken — or whatever there is, when `again`.
    fn take(&mut self, again: bool) -> Option<usize> {
        // `latest` is empty after a change of format until the first frame in the new one, whatever
        // `seq` says — and nothing is marked taken that was not handed over.
        let slot = self.latest?;
        if !again && self.seq == self.seen {
            return None;
        }
        self.seen = self.seq;
        self.reading = Some(slot);
        self.reading
    }

    fn done(&mut self) {
        self.reading = None;
    }
}

/// The pixels, and the shape they are in.
#[derive(Default)]
struct Frames {
    slots: Slots,
    bufs: [Vec<u8>; 3],
    /// Left over from a change of format, kept until the player goes because a read may still be
    /// pointing into them.
    retired: Vec<[Vec<u8>; 3]>,
    /// The picture's size in pixels, and a row's length in bytes.
    dims: [u32; 2],
    pitch: usize,
}

/// What the callbacks and the UI thread share. Reached from libVLC's threads through a raw pointer
/// made from an [`Arc`], which [`Engine`] gives back after the player has stopped.
struct Shared {
    ctx: egui::Context,
    frames: Mutex<Frames>,
    /// The file's own size, `width << 32 | height`, once a format has been negotiated.
    native: AtomicU64,
}

impl Shared {
    fn has_frame(&self) -> bool {
        self.frames.lock().map(|f| f.slots.seq > 0).unwrap_or(false)
    }
}

/// How big a frame to ask libVLC for: the file's own size, capped, and even.
fn delivery(w: u32, h: u32) -> [u32; 2] {
    let cap = crate::preview::CAP as f32;
    let scale = (cap / w.max(h) as f32).min(1.0);
    let even = |n: u32| (((n as f32 * scale).round() as u32).max(2) + 1) & !1;
    [even(w), even(h)]
}

/// libVLC has chosen a format and asks what to decode into.
unsafe extern "C" fn setup(
    opaque: *mut *mut c_void,
    chroma: *mut c_char,
    width: *mut c_uint,
    height: *mut c_uint,
    pitches: *mut c_uint,
    lines: *mut c_uint,
) -> c_uint {
    // SAFETY: `*opaque` is the pointer `Engine::open` made from an `Arc<Shared>`, alive until after
    // the player is stopped.
    let shared = unsafe { &*(*opaque as *const Shared) };
    // SAFETY: libVLC passes live in-out parameters, and `chroma` has room for its four letters.
    let (w, h) = unsafe { (*width, *height) };
    if w == 0 || h == 0 {
        return 0;
    }
    let [dw, dh] = delivery(w, h);
    let pitch = (dw as usize * 4 + 31) & !31;
    let rows = (dh as usize + 31) & !31;
    // SAFETY: as above; `pitches` and `lines` each have a slot for the one plane.
    unsafe {
        std::ptr::copy_nonoverlapping(b"RV32".as_ptr(), chroma.cast::<u8>(), 4);
        *width = dw;
        *height = dh;
        *pitches = pitch as c_uint;
        *lines = rows as c_uint;
    }
    if let Ok(mut frames) = shared.frames.lock() {
        let fresh = [vec![0u8; pitch * rows], vec![0u8; pitch * rows], vec![0u8; pitch * rows]];
        let old = std::mem::replace(&mut frames.bufs, fresh);
        if frames.slots.reading.is_some() {
            frames.retired.push(old);
        }
        frames.slots = Slots { seq: frames.slots.seq, seen: frames.slots.seen, ..Slots::default() };
        frames.dims = [dw, dh];
        frames.pitch = pitch;
    } else {
        return 0;
    }
    shared.native.store((w as u64) << 32 | h as u64, Ordering::Release);
    1
}

/// The decoder wants somewhere to put the next frame.
unsafe extern "C" fn lock(opaque: *mut c_void, planes: *mut *mut c_void) -> *mut c_void {
    // SAFETY: see `setup`.
    let shared = unsafe { &*(opaque as *const Shared) };
    let Ok(mut frames) = shared.frames.lock() else {
        return std::ptr::null_mut();
    };
    let slot = frames.slots.writer();
    let at = frames.bufs[slot].as_mut_ptr();
    // SAFETY: one plane, and the buffer is not touched by anyone else until `display` — the slot
    // is neither the newest frame nor the one being read.
    unsafe { *planes = at.cast() };
    slot as *mut c_void
}

unsafe extern "C" fn unlock(_: *mut c_void, _: *mut c_void, _: *const *mut c_void) {}

/// The decoder finished a frame.
unsafe extern "C" fn display(opaque: *mut c_void, picture: *mut c_void) {
    // SAFETY: see `setup`.
    let shared = unsafe { &*(opaque as *const Shared) };
    if let Ok(mut frames) = shared.frames.lock() {
        frames.slots.shown(picture as usize);
    }
    shared.ctx.request_repaint();
}

/// Something happened to the player. **Nothing is done but waking the frame loop**, which then asks
/// the player what it is — see [`Engine::words`]. It runs on one of libVLC's threads, where calling
/// back into the library is the classic way to deadlock it.
unsafe extern "C" fn event(_: *const c_void, data: *mut c_void) {
    // SAFETY: see `setup`.
    let shared = unsafe { &*(data as *const Shared) };
    shared.ctx.request_repaint();
}

/// One open file, playing.
pub(crate) struct Engine {
    lib: &'static Lib,
    player: Handle,
    shared: Arc<Shared>,
    /// The `Arc` handed to libVLC's callbacks as a raw pointer, given back by the thread that
    /// releases the player.
    opaque: *const Shared,
    /// The first frame has been shown and the player paused on it. See the module header.
    primed: Cell<bool>,
    /// Whether the user has asked for it to be playing, as opposed to what libVLC says — which lags
    /// behind a pause by a moment, and would flicker a button that has just been pressed.
    want_play: Cell<bool>,
    muted: Cell<bool>,
    /// The state last turned into a [`Word`].
    last: Cell<c_int>,
    failed: Cell<bool>,
    /// The size the last frame was delivered at, so a resize can be told from a repeat.
    sized: [u32; 2],
}

impl Engine {
    /// Open a file and start it, muted, towards its first frame.
    pub(crate) fn open(path: &Path, ctx: &egui::Context) -> Result<Self, String> {
        let lib = lib()?;
        let path = CString::new(path.to_str().ok_or_else(|| COULD_NOT_PLAY.to_owned())?)
            .map_err(|_| COULD_NOT_PLAY.to_owned())?;
        // SAFETY: the instance is live for the process and the path is NUL-terminated UTF-8, which is
        // what libVLC on Windows takes.
        let media = unsafe { (lib.media_new_path)(lib.instance, path.as_ptr()) };
        if media.is_null() {
            return Err(COULD_NOT_PLAY.to_owned());
        }
        // SAFETY: `media` is live; the player keeps its own reference, so ours is let go at once.
        let player = unsafe { (lib.player_new)(media) };
        unsafe { (lib.media_release)(media) };
        if player.is_null() {
            return Err(COULD_NOT_PLAY.to_owned());
        }

        let shared = Arc::new(Shared {
            ctx: ctx.clone(),
            frames: Mutex::new(Frames::default()),
            native: AtomicU64::new(0),
        });
        let opaque = Arc::into_raw(shared.clone());
        // SAFETY: `player` is live. The pointer stays valid until the release thread gives it back,
        // which is after the player has stopped delivering anything.
        unsafe {
            (lib.video_set_callbacks)(player, lock, Some(unlock), Some(display), opaque as *mut c_void);
            (lib.video_set_format_callbacks)(player, setup, None);
            let manager = (lib.event_manager)(player);
            for kind in EVENTS {
                (lib.event_attach)(manager, kind, event, opaque as *mut c_void);
            }
            (lib.audio_set_mute)(player, 1);
        }
        let engine = Self {
            lib,
            player,
            shared,
            opaque,
            primed: Cell::new(false),
            want_play: Cell::new(false),
            muted: Cell::new(false),
            last: Cell::new(-1),
            failed: Cell::new(false),
            sized: [0, 0],
        };
        // SAFETY: as above. On failure `engine` is dropped and releases everything itself.
        if unsafe { (lib.player_play)(player) } != 0 {
            return Err(COULD_NOT_PLAY.to_owned());
        }
        Ok(engine)
    }

    fn state(&self) -> c_int {
        // SAFETY: a getter on a live player.
        unsafe { (self.lib.player_get_state)(self.player) }
    }

    /// Everything libVLC has said since the last look, as the words the panel understands.
    ///
    /// libVLC is asked, not listened to: its events arrive on its own threads and may not call back
    /// into it, so they only wake the frame loop (see [`event`]) and this reads the state on the UI
    /// thread. The cost is that a state which comes and goes between two looks is not seen, and
    /// none of the five words is one that has to be.
    pub(crate) fn words(&self) -> impl Iterator<Item = Word> {
        self.poll().into_iter()
    }

    fn poll(&self) -> Vec<Word> {
        let mut said = Vec::new();
        let state = self.state();
        if self.failed.get() {
            return said;
        }
        if state == STATE_ERROR {
            self.failed.set(true);
            said.push(Word::Failed(COULD_NOT_PLAY.to_owned()));
            return said;
        }

        if !self.primed.get() {
            let lib = self.lib;
            // SAFETY: getters on a live player.
            let (picture, sound, length) = unsafe {
                (
                    (lib.video_track_count)(self.player),
                    (lib.audio_track_count)(self.player),
                    (lib.player_get_length)(self.player),
                )
            };
            let ended = state == STATE_ENDED || state == STATE_STOPPED;
            // A file with a sound track and no picture is never going to produce a frame, so it is
            // primed once it is known to be playing.
            let sound_only = state == STATE_PLAYING && picture == 0 && sound > 0 && length > 0;
            if self.shared.has_frame() || sound_only {
                self.prime(&mut said);
            } else if ended {
                if sound > 0 && picture == 0 {
                    self.prime(&mut said);
                } else {
                    self.failed.set(true);
                    said.push(Word::Failed(COULD_NOT_PLAY.to_owned()));
                }
            }
            return said;
        }

        // The mute is re-asserted whenever libVLC disagrees: a player that has not opened its audio
        // device yet answers "undefined" and drops what it was told. A getter first, so the write
        // only happens when it is needed.
        // SAFETY: as above.
        unsafe {
            if (self.lib.audio_get_mute)(self.player) != self.muted.get() as c_int {
                (self.lib.audio_set_mute)(self.player, self.muted.get() as c_int);
            }
        }
        if matches!(state, STATE_PLAYING | STATE_PAUSED | STATE_ENDED) && state != self.last.get() {
            self.last.set(state);
            said.push(match state {
                STATE_PLAYING => Word::Playing,
                STATE_PAUSED => Word::Paused,
                _ => Word::Ended,
            });
        }
        said
    }

    /// The first frame is here: stop on it, give the sound back, and say so.
    fn prime(&self, said: &mut Vec<Word>) {
        self.primed.set(true);
        self.last.set(STATE_PAUSED);
        // SAFETY: on a live player.
        unsafe {
            (self.lib.player_set_pause)(self.player, 1);
            (self.lib.audio_set_mute)(self.player, self.muted.get() as c_int);
        }
        said.push(Word::Ready);
    }

    pub(crate) fn native(&self) -> Option<[u32; 2]> {
        let packed = self.shared.native.load(Ordering::Acquire);
        let (w, h) = ((packed >> 32) as u32, packed as u32);
        (w > 0 && h > 0).then_some([w, h])
    }

    /// In seconds; `NaN` while it is not known, which the panel treats as "no scrubber".
    pub(crate) fn duration(&self) -> f64 {
        // SAFETY: a getter on a live player.
        let ms = unsafe { (self.lib.player_get_length)(self.player) };
        if ms > 0 {
            ms as f64 / 1000.0
        } else {
            f64::NAN
        }
    }

    pub(crate) fn at(&self) -> f64 {
        // SAFETY: as above.
        let ms = unsafe { (self.lib.player_get_time)(self.player) };
        ms.max(0) as f64 / 1000.0
    }

    pub(crate) fn paused(&self) -> bool {
        !self.want_play.get() || matches!(self.state(), STATE_STOPPED | STATE_ENDED | STATE_ERROR)
    }

    pub(crate) fn play(&self) {
        self.want_play.set(true);
        // SAFETY: on a live player. A finished player is started over; one that is merely paused is
        // resumed.
        unsafe {
            if matches!(self.state(), STATE_STOPPED | STATE_ENDED) {
                (self.lib.player_play)(self.player);
            } else {
                (self.lib.player_set_pause)(self.player, 0);
            }
        }
    }

    pub(crate) fn pause(&self) {
        self.want_play.set(false);
        // SAFETY: as above.
        unsafe { (self.lib.player_set_pause)(self.player, 1) };
    }

    pub(crate) fn seek(&self, to: f64) {
        // SAFETY: as above.
        unsafe { (self.lib.player_set_time)(self.player, (to.max(0.0) * 1000.0) as i64) };
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        self.muted.set(muted);
        // Still priming, the player is muted whatever was asked for: it is given back with the first
        // frame, in `prime`.
        if self.primed.get() {
            // SAFETY: as above.
            unsafe { (self.lib.audio_set_mute)(self.player, muted as c_int) };
        }
    }

    pub(crate) fn has_audio(&self) -> bool {
        // SAFETY: as above.
        unsafe { (self.lib.audio_track_count)(self.player) > 0 }
    }

    /// The frame on show, at `size` pixels — or `None` when it is the one already handed over.
    pub(crate) fn frame(&mut self, size: [u32; 2]) -> Option<ColorImage> {
        if size[0] == 0 || size[1] == 0 {
            return None;
        }
        let again = size != self.sized;
        let (ptr, len, pitch, dims) = {
            let mut frames = self.shared.frames.lock().ok()?;
            let slot = frames.slots.take(again)?;
            let buf = &frames.bufs[slot];
            (buf.as_ptr(), buf.len(), frames.pitch, frames.dims)
        };
        // SAFETY: the slot is `reading`, which the decoder is never handed, and a format change moves
        // the old buffers aside rather than freeing them while one is being read.
        let pixels = unsafe { std::slice::from_raw_parts(ptr, len) };
        let image = shrink(pixels, pitch, dims, size);
        if let Ok(mut frames) = self.shared.frames.lock() {
            frames.slots.done();
        }
        self.sized = size;
        Some(image)
    }
}

impl Drop for Engine {
    /// Silent at once, stopped and released on another thread.
    ///
    /// `libvlc_media_player_stop` joins the decoder and the audio output, and either can take longer
    /// than a frame — which is a hitch every time the selection moves off a video. The player is
    /// muted first so a stop that takes a while is not audible. If the thread cannot be made the
    /// player is leaked, which costs memory and cannot hang.
    fn drop(&mut self) {
        // SAFETY: on a live player, from the thread that made it.
        unsafe { (self.lib.audio_set_mute)(self.player, 1) };
        let (lib, player, opaque) = (self.lib, self.player as usize, self.opaque as usize);
        let _ = std::thread::Builder::new().name("vlc-release".to_owned()).spawn(move || {
            // SAFETY: the player is released exactly once, here; after `stop` returns no callback is
            // running, so the reference the callbacks held can be dropped.
            unsafe {
                (lib.player_stop)(player as Handle);
                (lib.player_release)(player as Handle);
                drop(Arc::from_raw(opaque as *const Shared));
            }
        });
    }
}

/// `pixels` — `dims` of them, `pitch` bytes a row, blue-green-red-pad — as an image of `size`, by
/// averaging the source pixels each output pixel covers.
///
/// A box filter and not a nearest pick: this is a picture being shrunk by a factor of several, and
/// taking one sample in six is the shimmer a scrubbed video would show. `size` is never larger than
/// `dims` (see [`super::wanted`]); if it were, each output pixel would simply cover one source pixel.
fn shrink(pixels: &[u8], pitch: usize, dims: [u32; 2], size: [u32; 2]) -> ColorImage {
    let (sw, sh) = (dims[0] as usize, dims[1] as usize);
    let (dw, dh) = (size[0] as usize, size[1] as usize);
    let mut out = Vec::with_capacity(dw * dh);
    for y in 0..dh {
        let y0 = (y * sh / dh).min(sh.saturating_sub(1));
        let y1 = ((y + 1) * sh / dh).max(y0 + 1).min(sh);
        for x in 0..dw {
            let x0 = (x * sw / dw).min(sw.saturating_sub(1));
            let x1 = ((x + 1) * sw / dw).max(x0 + 1).min(sw);
            let (mut b, mut g, mut r) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let row = &pixels[sy * pitch + x0 * 4..sy * pitch + x1 * 4];
                for px in row.chunks_exact(4) {
                    b += px[0] as u32;
                    g += px[1] as u32;
                    r += px[2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            // Opaque, as `win::read_back` makes it: a video has no alpha, and the pad byte is not one.
            out.push(Color32::from_rgb((r / n) as u8, (g / n) as u8, (b / n) as u8));
        }
    }
    ColorImage { size: [dw, dh], pixels: out, source_size: egui::vec2(dw as f32, dh as f32) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the one real-VLC test says VLC is. Never set by anything else.
    pub(super) static REAL: OnceLock<PathBuf> = OnceLock::new();

    /// **Plays a real file through the installed VLC**, which is the only thing here that touches the
    /// real library, the real audio device (muted, then paused on the first frame) and the real
    /// decoder. Run it with a file Media Foundation cannot decode — Theora in Ogg — in the sandbox:
    ///
    /// ```text
    /// YAFE_VLC_SAMPLE=<file in target/sandbox> cargo claude-test real_vlc -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs VLC installed and a sample file in the sandbox"]
    fn real_vlc_plays_a_file_and_shows_frames() {
        let dir = pick([PathBuf::from(r"C:\Program Files\VideoLAN\VLC")]).expect("VLC installed");
        REAL.get_or_init(|| dir);
        let sample = std::env::var_os("YAFE_VLC_SAMPLE").expect("YAFE_VLC_SAMPLE");
        let sample = PathBuf::from(sample);
        assert!(crate::sandbox::inside(&sample), "the sample must be in target/sandbox");

        let ctx = egui::Context::default();
        let mut engine = Engine::open(&sample, &ctx).expect("VLC opens it");

        let mut said: Vec<&str> = Vec::new();
        for _ in 0..600 {
            said.extend(engine.words().map(|w| word_name(&w)));
            if said.contains(&"ready") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!("words: {said:?}");
        assert!(said.contains(&"ready"), "never said Ready: {said:?}");
        let native = engine.native().expect("a picture size");
        println!("native {native:?} duration {} audio {}", engine.duration(), engine.has_audio());
        assert!(engine.paused(), "it must wait on the first frame");

        let size = [native[0] / 2, native[1] / 2];
        let first = engine.frame(size).expect("a first frame");
        assert_eq!(first.size, [size[0] as usize, size[1] as usize]);
        let lit = first
            .pixels
            .iter()
            .filter(|p| p.r() as u32 + p.g() as u32 + p.b() as u32 > 30)
            .count();
        println!("first frame: {lit} of {} pixels are not black", first.pixels.len());
        assert!(lit > first.pixels.len() / 50, "the frame is black");

        // Play, and the clock moves and new frames arrive.
        engine.play();
        let start = engine.at();
        let mut frames = 0;
        for _ in 0..300 {
            for _ in engine.words() {}
            if engine.frame(size).is_some() {
                frames += 1;
            }
            if engine.at() > start + 1.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        println!("played {:.2}s, {frames} frames", engine.at() - start);
        assert!(engine.at() > start + 0.5, "the clock did not move");
        assert!(frames > 5, "only {frames} frames while playing");
        assert!(!engine.paused());

        // Pause, seek while paused, and a different frame comes out.
        engine.pause();
        std::thread::sleep(std::time::Duration::from_millis(150));
        for _ in engine.words() {}
        engine.seek(0.2);
        let mut after = None;
        for _ in 0..200 {
            if let Some(image) = engine.frame(size) {
                after = Some(image);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!("seek while paused: frame {}, at {:.2}", after.is_some(), engine.at());
        assert!(after.is_some(), "a paused seek showed nothing");
        assert!(engine.at() < start + 1.0, "the seek did not move the clock back");

        // A resize hands the held frame over again at the new size.
        let small = [size[0] / 2, size[1] / 2];
        assert!(engine.frame(small).is_some(), "a resize must re-deliver the frame");
        drop(engine);
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    /// **What the first fallback costs, split by step**, because the first one is the only one that
    /// pays for the library: `libvlc_new` scans the plugin cache. Run in a fresh process each time —
    /// the numbers are about a process that has never loaded VLC.
    ///
    /// ```text
    /// YAFE_VLC_SAMPLE=<file in target/sandbox> cargo claude-test vlc_start_up -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "a measurement: needs VLC installed and a sample file in the sandbox"]
    fn vlc_start_up_is_timed() {
        use std::time::Instant;

        let dir = pick([PathBuf::from(r"C:\Program Files\VideoLAN\VLC")]).expect("VLC installed");
        REAL.get_or_init(|| dir.clone());
        let sample = PathBuf::from(std::env::var_os("YAFE_VLC_SAMPLE").expect("YAFE_VLC_SAMPLE"));
        assert!(crate::sandbox::inside(&sample), "the sample must be in target/sandbox");

        // The DLL alone, so what `lib()` adds on top of it is the instance and the symbols.
        let t = Instant::now();
        let dll = crate::shell::wide(&dir.join("libvlc.dll"));
        // SAFETY: NUL-terminated, outlives the call; the module stays loaded for the process.
        let module = unsafe {
            LoadLibraryExW(dll.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH)
        };
        assert!(!module.is_null());
        let load = t.elapsed();

        let t = Instant::now();
        lib().expect("VLC loads");
        let new = t.elapsed();

        let ctx = egui::Context::default();
        let t = Instant::now();
        let mut engine = Engine::open(&sample, &ctx).expect("VLC opens it");
        let open = t.elapsed();

        let t = Instant::now();
        let mut ready = None;
        while t.elapsed() < std::time::Duration::from_secs(10) {
            if engine.words().any(|w| matches!(w, Word::Ready)) {
                ready = Some(t.elapsed());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let native = engine.native().expect("a size");
        let t = Instant::now();
        let _ = engine.frame(native);
        let first_frame = t.elapsed();

        let t = Instant::now();
        drop(engine);
        let dropped = t.elapsed();
        println!(
            "TIMING load_dll={load:?} libvlc_new+symbols={new:?} open(player+play)={open:?} \
             to_ready={ready:?} first_frame_copy={first_frame:?} drop_on_ui_thread={dropped:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    fn word_name(word: &Word) -> &'static str {
        match word {
            Word::Ready => "ready",
            Word::Playing => "playing",
            Word::Paused => "paused",
            Word::Ended => "ended",
            Word::Failed(_) => "failed",
            Word::Unsupported(_) => "unsupported",
        }
    }

    #[test]
    fn a_writer_never_takes_the_newest_frame_or_the_one_being_read() {
        let mut slots = Slots::default();
        for _ in 0..50 {
            let slot = slots.writer();
            assert_ne!(Some(slot), slots.latest);
            assert_ne!(Some(slot), slots.reading);
            slots.shown(slot);
            if let Some(held) = slots.take(false) {
                // While a frame is held the writer keeps clear of it over many more frames.
                for _ in 0..5 {
                    let w = slots.writer();
                    assert_ne!(w, held);
                    slots.shown(w);
                }
                slots.done();
            }
        }
    }

    #[test]
    fn a_frame_is_handed_over_once_unless_asked_for_again() {
        let mut slots = Slots::default();
        assert_eq!(slots.take(true), None, "nothing to hand over before the first frame");
        let slot = slots.writer();
        slots.shown(slot);
        assert_eq!(slots.take(false), Some(slot));
        slots.done();
        assert_eq!(slots.take(false), None, "the same frame is not handed over twice");
        assert_eq!(slots.take(true), Some(slot), "but a resize asks for it again");
    }

    #[test]
    fn a_format_change_hands_nothing_over_until_a_frame_in_the_new_one() {
        let mut slots = Slots::default();
        let slot = slots.writer();
        slots.shown(slot);
        assert!(slots.take(false).is_some());
        slots.done();

        // What `setup` does when the format changes: the counters stay, the slots are emptied.
        slots = Slots { seq: slots.seq, seen: slots.seen, ..Slots::default() };
        assert_eq!(slots.take(true), None, "there is no frame in the new format yet");

        let slot = slots.writer();
        slots.shown(slot);
        assert_eq!(slots.take(false), Some(slot), "and the first one in it is not skipped");
    }

    #[test]
    fn delivery_keeps_the_aspect_even_and_never_exceeds_the_cap() {
        let cap = crate::preview::CAP;
        assert_eq!(delivery(640, 360), [640, 360]);
        let [w, h] = delivery(7680, 4320);
        assert!(w <= cap + 1 && h <= cap + 1, "{w}x{h}");
        assert_eq!((w % 2, h % 2), (0, 0));
        let ratio = w as f32 / h as f32;
        assert!((ratio - 16.0 / 9.0).abs() < 0.01, "{ratio}");
    }

    #[test]
    fn shrinking_averages_what_each_output_pixel_covers_and_drops_the_pad() {
        // 4x2 source, pitch 20 (four spare bytes a row, as a real pitch has): left half black,
        // right half white, the pad byte set to something that would show if it leaked in.
        let mut src = vec![0u8; 20 * 2];
        for y in 0..2 {
            for x in 2..4 {
                let at = y * 20 + x * 4;
                src[at..at + 4].copy_from_slice(&[255, 255, 255, 7]);
            }
        }
        let image = shrink(&src, 20, [4, 2], [2, 1]);
        assert_eq!(image.size, [2, 1]);
        assert_eq!(image.pixels, vec![Color32::from_rgb(0, 0, 0), Color32::from_rgb(255, 255, 255)]);

        // And mixed: two black, two white in one output pixel is mid grey.
        let image = shrink(&src, 20, [4, 2], [1, 1]);
        assert_eq!(image.pixels[0], Color32::from_rgb(127, 127, 127));
    }

    #[test]
    fn shrinking_reads_blue_green_red_in_that_order() {
        // One pixel, B=10 G=20 R=30.
        let src = [10u8, 20, 30, 0];
        let image = shrink(&src, 4, [1, 1], [1, 1]);
        assert_eq!(image.pixels[0], Color32::from_rgb(30, 20, 10));
    }

    #[test]
    fn a_folder_is_vlc_only_when_it_has_both_libraries_and_the_plugins() {
        let root = crate::sandbox::fresh("vlc-pick");
        let bare = root.join("bare");
        let half = root.join("half");
        let whole = root.join("whole");
        for dir in [&bare, &half, &whole] {
            std::fs::create_dir_all(dir).expect("a folder in the sandbox");
        }
        std::fs::write(half.join("libvlc.dll"), b"").expect("a file in the sandbox");
        for name in ["libvlc.dll", "libvlccore.dll"] {
            std::fs::write(whole.join(name), b"").expect("a file in the sandbox");
        }
        std::fs::create_dir_all(whole.join("plugins")).expect("a folder in the sandbox");

        assert_eq!(pick([bare, half, root.join("missing"), whole.clone()]), Some(whole));
        assert_eq!(pick([root.join("missing")]), None);
        crate::sandbox::remove(&root);
    }

    #[test]
    fn under_test_vlc_is_never_looked_for() {
        assert!(locate().is_none());
    }
}

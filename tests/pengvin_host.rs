// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs the whole PengVIn mod against a pretend PengVIn and a pretend game:
//! loading, the camera hook, vehicles, remapping, the overlay and shutdown.
//! Needs no game, controller or Linux (`cargo test --features pengvin`).
#![cfg(pengvin)]

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

use GyroAim::config::{self, ActivationMode, Settings};
use GyroAim::gyro::{self, ImuCalibration, SampleContext, Tracker};
use GyroAim::pengvin::abi::{self, Callbacks, HookFn, Pad, Surface, Utf8, at};
use GyroAim::pengvin::{device, net, pengvin_mod_entry};
use GyroAim::{game, menu};

const BASE: u64 = 0x1_4000_0000;
const CAMERA: u64 = 0x2_0000_0000;
const PLAYER: u64 = 0x2_0001_0000;
const LOOK_PULL: u64 = BASE + 0x00e4_e3d0;
const PAUSED: u64 = BASE + 0x0abb_e2e0;
const PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

// --- The pretend game ---

static MEMORY: Mutex<Option<HashMap<u64, u8>>> = Mutex::new(None);
static WRITES: Mutex<Vec<(u64, usize)>> = Mutex::new(Vec::new());
static WRITES_FAIL: AtomicBool = AtomicBool::new(false);

fn poke(addr: u64, bytes: &[u8]) {
    let mut memory = MEMORY.lock().unwrap();
    let memory = memory.get_or_insert_default();
    for (i, b) in bytes.iter().enumerate() {
        memory.insert(addr + i as u64, *b);
    }
}

/// The image reads as zero where nothing was put; anything else must exist.
fn byte(memory: &HashMap<u64, u8>, addr: u64) -> Option<u8> {
    let image = BASE..BASE + game::MIN_IMAGE_SIZE as u64;
    memory.get(&addr).copied().or(image.contains(&addr).then_some(0))
}

unsafe extern "C" fn read(addr: usize, out: *mut u8, len: usize) -> bool {
    HOST_CALLS.fetch_add(1, SeqCst);
    let memory = MEMORY.lock().unwrap();
    let memory = memory.as_ref().unwrap();
    for i in 0..len {
        let Some(b) = byte(memory, (addr + i) as u64) else {
            return false;
        };
        unsafe { out.add(i).write(b) };
    }
    true
}

unsafe extern "C" fn write(addr: usize, data: *const u8, len: usize) -> bool {
    if WRITES_FAIL.load(SeqCst) {
        return false;
    }
    WRITES.lock().unwrap().push((addr as u64, len));
    poke(addr as u64, unsafe { std::slice::from_raw_parts(data, len) });
    true
}

fn camera_angle() -> [f32; 2] {
    let mut out = [0u8; 8];
    assert!(unsafe { read(CAMERA as usize, out.as_mut_ptr(), 8) });
    [f32::from_le_bytes(out[..4].try_into().unwrap()), f32::from_le_bytes(out[4..].try_into().unwrap())]
}

// --- The pretend PengVIn ---

static HOST_CALLS: AtomicU64 = AtomicU64::new(0);
static FOCUSED: AtomicBool = AtomicBool::new(true);
static PAD: Mutex<Pad> =
    Mutex::new(Pad { buttons: 0, left_trigger: 0.0, right_trigger: 0.0, left_x: 0.0, left_y: 0.0, right_x: 0.0, right_y: 0.0 });
static EXTRAS: AtomicU32 = AtomicU32::new(0);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static KEYS: Mutex<Vec<(u8, bool)>> = Mutex::new(Vec::new());
static HOOK: Mutex<Option<(HookFn, HookFn)>> = Mutex::new(None);
static REFUSE_HOOK: AtomicBool = AtomicBool::new(false);
static VEHICLE: AtomicU64 = AtomicU64::new(0);
static DRIVEBY: AtomicU64 = AtomicU64::new(0);
static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local!(static SCRIPT_THREAD: Cell<bool> = const { Cell::new(false) });

unsafe extern "C" fn log(_: usize, _: u8, text: Utf8) {
    LOG.lock().unwrap().push(unsafe { text.to_string() });
}
unsafe extern "C" fn toast(_: usize, _: Utf8, _: u32) {}
unsafe extern "C" fn focused() -> bool {
    HOST_CALLS.fetch_add(1, SeqCst);
    FOCUSED.load(SeqCst)
}
unsafe extern "C" fn pad_state(slot: u32, out: *mut Pad) -> bool {
    HOST_CALLS.fetch_add(1, SeqCst);
    assert_eq!(slot, 0);
    unsafe { out.write(*PAD.lock().unwrap()) };
    true
}
unsafe extern "C" fn pad_vendor(_: u32) -> u8 {
    2
}
unsafe extern "C" fn pad_extras(_: usize, _: u32) -> u32 {
    EXTRAS.load(SeqCst)
}
unsafe extern "C" fn inject_key(_: usize, vk: u8, down: bool) -> bool {
    KEYS.lock().unwrap().push((vk, down));
    true
}
unsafe extern "C" fn stage_entry(
    _: usize,
    target: usize,
    expected: *const u8,
    len: usize,
    before: Option<HookFn>,
    after: Option<HookFn>,
    _: usize,
    _: *const u64,
) -> bool {
    assert_eq!(target as u64, LOOK_PULL);
    assert_eq!(unsafe { std::slice::from_raw_parts(expected, len) }, PROLOGUE);
    if REFUSE_HOOK.load(SeqCst) {
        return false;
    }
    *HOOK.lock().unwrap() = before.zip(after);
    true
}
unsafe extern "C" fn on_script_thread() -> bool {
    SCRIPT_THREAD.with(Cell::get)
}
unsafe extern "C" fn exists(_: u64) -> bool {
    true
}
unsafe extern "C" fn invoke(hash: u64, args: *const u64, count: usize, out: *mut u64, cells: usize) -> bool {
    assert!(SCRIPT_THREAD.with(Cell::get), "natives are for the script thread only");
    let (value, want) = match hash {
        0x6471_F11F_F69D_8A77 => (77, (0, 2)),
        0xE5D1_5782_9F6B_52FE => (VEHICLE.load(SeqCst), (3, 2)),
        0xE407_0D40_4D3F_7933 => (DRIVEBY.load(SeqCst), (2, 1)),
        0x46F6_1F88_9670_BA90 => (0, (0, 1)),
        _ => panic!("unexpected native {hash:#x}"),
    };
    assert_eq!((count, cells), want);
    if count > 0 {
        assert_eq!(unsafe { args.read() }, 77, "natives get the player");
    }
    unsafe { out.write(value) };
    true
}
unsafe extern "C" fn http_get(_: usize, request: *const abi::HttpGet) -> i64 {
    let r = unsafe { &*request };
    let (url, headers) = unsafe { (r.url.to_string(), r.headers.to_string()) };
    assert!(headers.starts_with("User-Agent: GyroAim/") && headers.ends_with("\r\n"), "{headers:?}");
    if url.ends_with("/refused") {
        return -13;
    }
    let (done, user) = (r.done.unwrap(), r.user);
    let status = if url.ends_with("/missing") { 404 } else { 200 };
    std::thread::spawn(move || {
        let body = b"hello";
        let answer = abi::HttpAnswer { error: 0, status, flags: 0, reserved: 0, body: body.as_ptr(), len: body.len() as u64 };
        unsafe { done(user, 1, &answer) };
    });
    1
}
unsafe extern "C" fn run_program(_: usize, run: *const abi::ProgramRun, started: *mut abi::ProgramStarted) -> i32 {
    let run = unsafe { &*run };
    let args = unsafe { std::slice::from_raw_parts(run.argv, run.argc as usize) };
    let args = args.iter().map(|a| unsafe { std::ffi::CStr::from_ptr(*a) }.to_string_lossy().into_owned());
    OPENED.lock().unwrap().push(args.collect::<Vec<_>>().join(" "));
    unsafe { ((*started).output, (*started).errors) = (-1, -1) };
    0
}

/// The host's table, `size` bytes long as far as the mod is told.
struct Table(Vec<u64>);

impl Table {
    fn new(data_dir: &str) -> Self {
        let mut t = Self(vec![0; 1752 / 8]);
        t.put(at::ABI_VERSION, abi::ABI_VERSION);
        t.put(at::SIZE, 1752u32);
        t.put(at::TITLE_BASE, BASE);
        t.put(at::TITLE_IMAGE_SIZE, game::MIN_IMAGE_SIZE as u32);
        t.put(at::TITLE_TIMESTAMP, game::BUILD_TIMESTAMP);
        t.put(at::DATA_DIR, Utf8::new(data_dir));
        t.put(at::MOD_DIR, Utf8::new("/no/such/folder"));
        t.put(at::LOG, log as *const () as usize);
        t.put(at::TOAST, toast as *const () as usize);
        t.put(at::NATIVES, abi::Natives {
            resolve: 0,
            exists: Some(exists),
            invoke: Some(invoke),
            on_script_thread: Some(on_script_thread),
            script_thread: 0,
        });
        t.put(at::MEMORY, abi::Memory { read: Some(read), write: Some(write) });
        t.put(at::HOOKS, abi::Hooks { ctx: 0, stage_patch: 0, stage_entry: Some(stage_entry) });
        t.put(at::INPUT, abi::Input {
            ctx: 0,
            focus: 0,
            block_title: None,
            is_key_down: 0,
            pad_state: Some(pad_state),
            pad_vendor: Some(pad_vendor),
            pointer_pos: 0,
            set_cursor_visible: 0,
            window_focused: Some(focused),
        });
        t.put(at::INPUT_EXT, abi::InputExt { ctx: 0, block_key: None, inject_key: Some(inject_key) });
        t.put(at::PROGRAMS, abi::Programs { ctx: 0, run: Some(run_program) });
        t.put(at::INPUT_MORE, abi::InputMore {
            ctx: 0,
            mouse_buttons: 0,
            pad_extras: Some(pad_extras),
            pointer_view: 0,
            rumble: None,
        });
        t.put(at::HTTP, abi::Http { ctx: 0, get: Some(http_get), cancel: None });
        t
    }

    fn put<T>(&mut self, offset: usize, value: T) {
        assert!(offset + size_of::<T>() <= self.0.len() * 8);
        unsafe { self.0.as_mut_ptr().cast::<u8>().add(offset).cast::<T>().write_unaligned(value) };
    }

    fn load(&self, callbacks: &mut Callbacks) -> bool {
        unsafe { pengvin_mod_entry(self.0.as_ptr().cast::<c_void>(), callbacks) }
    }
}

fn no_callbacks() -> Callbacks {
    Callbacks {
        size: size_of::<Callbacks>() as u32,
        user: 0,
        tick: None,
        overlay: None,
        on_key: None,
        on_mouse: None,
        on_gamepad: None,
        shutdown: None,
    }
}

// --- What the test does with them ---

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}: {:#?}", LOG.lock().unwrap());
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn logged(text: &str) -> bool {
    LOG.lock().unwrap().iter().any(|l| l.contains(text))
}

/// One camera update of the game: our hook runs around its look function.
fn camera_frame() -> [f32; 2] {
    let before_angle = camera_angle();
    let (before, after) = HOOK.lock().unwrap().unwrap();
    let mut regs = [0u64; 400 / 8];
    regs[abi::REGS_RCX / 8] = CAMERA;
    unsafe {
        before(0, regs.as_mut_ptr().cast());
        regs[abi::REGS_RCX / 8] = 0xdead; // the game does not keep it
        after(0, regs.as_mut_ptr().cast());
    }
    let now = camera_angle();
    [now[0] - before_angle[0], now[1] - before_angle[1]]
}

/// A controller turned at `dps` for a few reports.
fn turn_controller(tracker: &mut Tracker, ns: &mut u64, dps: [f32; 3]) {
    let now = Instant::now();
    for _ in 0..4 {
        *ns += 4_000_000;
        let context = SampleContext::default();
        let motion =
            tracker.sample_sdl_with_context(dps.map(f32::to_radians), Some([0.0, 9.80665, 0.0]), *ns, 1.0, false, context, now);
        device::record(9000, 0x054c, || "Test pad".into(), motion, now);
    }
}

fn press(callbacks: &Callbacks, vk: u8) -> bool {
    unsafe { callbacks.on_key.unwrap()(0, vk, true, 0, 0) }
}

fn game_pad(callbacks: &Callbacks, pad: &mut Pad) -> u32 {
    unsafe { callbacks.on_gamepad.unwrap()(0, 0, true, pad) }
}

static DRAWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
static OUTSIDE: AtomicUsize = AtomicUsize::new(0);
const SCREEN: (f32, f32) = (1280.0, 800.0);

fn inside(x: f32, y: f32, w: f32, h: f32) {
    if x < -0.5 || y < -0.5 || x + w > SCREEN.0 + 0.5 || y + h > SCREEN.1 + 0.5 {
        OUTSIDE.fetch_add(1, SeqCst);
    }
}
unsafe extern "C" fn rect(_: usize, x: f32, y: f32, w: f32, h: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
    inside(x, y, w, h);
}
unsafe extern "C" fn outline(_: usize, x: f32, y: f32, w: f32, h: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
    inside(x, y, w, h);
}
unsafe extern "C" fn measure(_: usize, text: Utf8, scale: f32, w: *mut f32, h: *mut f32) {
    unsafe {
        w.write(text.len as f32 * 7.7 * scale);
        h.write(16.0 * scale);
    }
}
unsafe extern "C" fn text(_: usize, x: f32, y: f32, text: Utf8, scale: f32, _: f32, _: f32, _: f32, _: f32, align: i32) {
    let width = text.len as f32 * 7.7 * scale;
    inside(if align == 2 { x - width } else { x }, y, width, 16.0 * scale);
    DRAWN.lock().unwrap().push(unsafe { text.to_string() });
}

fn frame(callbacks: &Callbacks) -> Vec<String> {
    let surface =
        Surface { size: 208, ctx: 0, width: SCREEN.0, height: SCREEN.1, rect, outline, line: 0, text, measure };
    DRAWN.lock().unwrap().clear();
    unsafe { callbacks.overlay.unwrap()(0, &surface) };
    std::mem::take(&mut *DRAWN.lock().unwrap())
}

/// The "row / rows" shown on pages that scroll.
fn position(drawn: &[String]) -> Option<(usize, usize)> {
    drawn.iter().find_map(|t| {
        let (at, all) = t.split_once(" / ")?;
        Some((at.parse().ok()?, all.parse().ok()?))
    })
}

#[test]
fn the_mod_works_from_loading_to_shutdown() {
    let dir = std::env::temp_dir().join(format!("gyro-aim-host-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("GyroRemap.ini"), "[remap]\nany.btn2 = A\nany.btn20 = NONE\nany.btn3 = KEY_SPACE\n").unwrap();
    let dir_text = dir.to_string_lossy().into_owned();

    poke(LOOK_PULL, &PROLOGUE);
    poke(CAMERA, &[0; 0x400]);
    poke(CAMERA, &0.5f32.to_le_bytes());
    poke(CAMERA + 4, &0.25f32.to_le_bytes());
    for at in [0x20, 0x24, 0x30, 0x34] {
        poke(CAMERA + at, &1.0f32.to_le_bytes());
    }
    poke(CAMERA + 0x34c, &1u32.to_le_bytes());
    poke(PLAYER, &[0; 0x400]);
    poke(PLAYER + 0x30, &[3]);
    poke(BASE + 0x0ab5_6e38, &PLAYER.to_le_bytes());

    // It refuses anything it does not know, without leaving callbacks behind.
    let mut callbacks = no_callbacks();
    assert!(!unsafe { pengvin_mod_entry(std::ptr::null(), &mut callbacks) });
    let mut old = Table::new(&dir_text);
    old.put(at::SIZE, 400u32);
    assert!(!old.load(&mut callbacks));
    let mut other_game = Table::new(&dir_text);
    other_game.put(at::TITLE_TIMESTAMP, 1u32);
    assert!(!other_game.load(&mut callbacks));
    assert!(logged("build 1.0.2.1"));
    let table = Table::new(&dir_text);
    poke(LOOK_PULL, &[0xE9]);
    assert!(!table.load(&mut callbacks), "someone else changed the camera function");
    poke(LOOK_PULL, &PROLOGUE);
    REFUSE_HOOK.store(true, SeqCst);
    assert!(!table.load(&mut callbacks));
    REFUSE_HOOK.store(false, SeqCst);
    let mut small = Callbacks { size: 8, ..no_callbacks() };
    assert!(!table.load(&mut small));
    assert!(callbacks.tick.is_none() && small.tick.is_none());

    // Loading writes the default settings into the data folder.
    assert!(table.load(&mut callbacks), "{:#?}", LOG.lock().unwrap());
    assert!(dir.join("GyroAim.ini").is_file());
    SCRIPT_THREAD.with(|s| s.set(true));
    let tick = |ready: bool| unsafe { callbacks.tick.unwrap()(0, 1, 0.016, ready) };

    // Nothing happens before the player is in the game.
    tick(false);
    assert!(!logged("GyroAim started"));
    assert!(!press(&callbacks, 0x73));
    tick(true);
    wait_for("the threads", || logged("GyroAim started") && logged("context changed"));

    // Turning the controller turns the camera, and writes nothing else.
    let settings = Settings { activation: ActivationMode::AlwaysOn, smoothing_ms: 0.0, ..Settings::default() };
    let mut tracker = Tracker::new(ImuCalibration::default(), settings);
    let mut ns = 1;
    turn_controller(&mut tracker, &mut ns, [0.0, 90.0, 0.0]);
    assert_eq!(camera_frame(), [0.0; 2], "motion from before the first camera update is dropped");
    WRITES.lock().unwrap().clear();
    std::thread::sleep(Duration::from_millis(3));
    turn_controller(&mut tracker, &mut ns, [0.0, 90.0, 0.0]);
    let turned = camera_frame();
    assert!(turned[0] > 0.01 && turned[0] < 0.1 && turned[1].abs() < 1e-4, "turning left turns the view left: {turned:?}");
    assert_eq!(*WRITES.lock().unwrap(), [(CAMERA, 8), (CAMERA + 0x8c, 9)]);

    // Paused, or with another window in front, the camera stays put.
    let still = |tracker: &mut Tracker, ns: &mut u64, why: &str| {
        std::thread::sleep(Duration::from_millis(3));
        turn_controller(tracker, ns, [0.0, 90.0, 0.0]);
        assert_eq!(camera_frame(), [0.0; 2], "{why}");
    };
    poke(PAUSED, &[1]);
    still(&mut tracker, &mut ns, "paused");
    poke(PAUSED, &[0]);
    FOCUSED.store(false, SeqCst);
    still(&mut tracker, &mut ns, "not in front");
    FOCUSED.store(true, SeqCst);

    // The game says there is a vehicle whose seats can't be read: that counts as
    // driving, and only the game's own aiming turns the gyro on.
    VEHICLE.store(5, SeqCst);
    let context = |driving: bool, aiming: bool| {
        wait_for("the vehicle state", || {
            tick(true);
            let mut t = Tracker::new(ImuCalibration::default(), Settings::default());
            let on = gyro::driving_seat() == driving;
            let mut active = false;
            for n in 1..3u64 {
                let now = Instant::now();
                active = t
                    .sample_sdl_ts([0.0, 1.0, 0.0], Some([0.0, 9.80665, 0.0]), n * 4_000_000, 1.0, false, now)
                    .is_some();
            }
            on && active == aiming
        });
    };
    context(true, false); // L2 is the brake
    DRIVEBY.store(0xffff_ff01, SeqCst);
    context(true, true);
    DRIVEBY.store(0xffff_ff00, SeqCst); // only the low byte counts
    context(true, false);
    VEHICLE.store(0, SeqCst);
    context(false, false); // on foot with empty hands, L2 does nothing

    // Remap rules: Square also presses Cross, Triangle a key, and the touchpad's click is hidden.
    let held = Pad { buttons: abi::PAD_X | abi::PAD_Y | abi::PAD_VIEW, ..Pad::default() };
    *PAD.lock().unwrap() = held;
    EXTRAS.store(abi::EXTRA_TOUCHPAD, SeqCst);
    wait_for("the remapped button", || {
        let mut pad = held;
        game_pad(&callbacks, &mut pad) == 0 && pad.buttons == abi::PAD_X | abi::PAD_Y | abi::PAD_A
    });
    wait_for("the key", || KEYS.lock().unwrap().contains(&(0x20, true)));
    *PAD.lock().unwrap() = Pad::default();
    EXTRAS.store(0, SeqCst);
    wait_for("the key's release", || KEYS.lock().unwrap().last() == Some(&(0x20, false)));
    let mut other_slot = held;
    assert_eq!(unsafe { callbacks.on_gamepad.unwrap()(0, 1, true, &mut other_slot) }, 0);
    assert_eq!(other_slot, held, "other players are left alone");

    // The overlay: opens with F4, takes the pad and keys, changes and saves settings.
    assert!(frame(&callbacks).is_empty());
    assert!(!press(&callbacks, 0x28), "arrow keys are the game's while it is closed");
    assert!(press(&callbacks, 0x73));
    wait_for("the overlay", menu::is_open);
    let drawn = frame(&callbacks);
    assert!(drawn.iter().any(|t| t.contains("Live Settings")), "{drawn:?}");
    assert!(drawn.iter().any(|t| t.contains("Hook: OK") && t.contains("Pad: ")), "{drawn:?}");
    assert!(drawn.iter().all(|t| t.is_ascii()), "PengVIn's font may lack other letters: {drawn:?}");
    assert_eq!(OUTSIDE.load(SeqCst), 0, "everything is inside the picture");
    assert_eq!(game_pad(&callbacks, &mut Pad::default()), u32::MAX);
    assert!(press(&callbacks, 0x0D));
    wait_for("the changed setting", || !config::current().enabled);
    wait_for("the saved setting", || {
        std::fs::read_to_string(dir.join("GyroAim.ini")).is_ok_and(|t| t.contains("enabled = false"))
    });
    // The remapping pages: a rule for LB, made by pressing it.
    let ini = || std::fs::read_to_string(dir.join("GyroRemap.ini")).unwrap_or_default();
    let shows = |what: &str| {
        wait_for(what, || {
            let drawn = frame(&callbacks);
            assert!(drawn.iter().all(|t| t.is_ascii()), "{drawn:?}");
            assert_eq!(OUTSIDE.load(SeqCst), 0, "{drawn:?}");
            drawn.iter().any(|t| t.contains(what))
        });
    };
    let hold = |buttons: u32| *PAD.lock().unwrap() = Pad { buttons, ..Pad::default() };
    assert!(press(&callbacks, 0x26));
    assert!(press(&callbacks, 0x0D));
    shows("3 rule(s) in GyroRemap.ini");
    assert!(unsafe { callbacks.on_key.unwrap()(0, 0x0D, true, 1, 0) }, "a held Enter is kept, but does nothing");
    hold(abi::PAD_A);
    shows("Press a button or grip");
    std::thread::sleep(Duration::from_millis(30));
    shows("Press a button or grip"); // the A that started it does not count
    hold(0);
    std::thread::sleep(Duration::from_millis(30));
    hold(abi::PAD_LB);
    shows("Not saved yet");
    hold(0);
    assert!(!ini().contains("btn9"));
    assert!(press(&callbacks, 0x0D));
    shows("LB: controller buttons");
    assert!(press(&callbacks, 0x0D));
    shows("Saved:  any.btn9 = NONE+A");
    assert!(ini().contains("any.btn3 = KEY_SPACE\nany.btn9 = NONE+A\n"), "{}", ini());
    assert!(ini().starts_with("[remap]\n"));
    // A page longer than the window.
    assert!(press(&callbacks, 0x1B));
    shows("When I press");
    assert!(press(&callbacks, 0x28));
    assert!(press(&callbacks, 0x0D));
    shows("LB: keyboard keys");
    assert!(press(&callbacks, 0x26));
    let last = position(&frame(&callbacks));
    wait_for("the end of the list", || position(&frame(&callbacks)).is_some_and(|(at, all)| at == all && all > 40));
    assert!(last.is_some());
    shows("LB: keyboard keys");
    // Back out with the pad; the B that closes the overlay stays out of the game.
    for page in ["When I press", "Add a rule", "Live Settings"] {
        hold(abi::PAD_B);
        shows(page);
        assert!(menu::is_open());
        hold(0);
        std::thread::sleep(Duration::from_millis(30));
    }
    hold(abi::PAD_B);
    let b = Pad { buttons: abi::PAD_B, ..Pad::default() };
    // The game asks for the pad only after the press has already closed it.
    wait_for("the overlay to close", || !menu::is_open());
    let mut pad = b;
    assert_eq!((game_pad(&callbacks, &mut pad), pad.buttons), (0, 0), "still held");
    hold(0);
    std::thread::sleep(Duration::from_millis(30));
    game_pad(&callbacks, &mut Pad::default());
    let mut pad = b;
    assert_eq!((game_pad(&callbacks, &mut pad), pad.buttons), (0, abi::PAD_B), "a new press counts");
    // The new rule works in the game.
    let lb = Pad { buttons: abi::PAD_LB, ..Pad::default() };
    hold(abi::PAD_LB);
    wait_for("the new rule", || {
        let mut pad = lb;
        game_pad(&callbacks, &mut pad) == 0 && pad.buttons == abi::PAD_A
    });
    hold(0);
    menu::notify("GyroAim v9.9.9 is available".into());
    assert!(frame(&callbacks).iter().any(|t| t.contains("v9.9.9")));
    assert_eq!(OUTSIDE.load(SeqCst), 0);

    // The update check's web access.
    assert_eq!(net::fetch("example.test", "/ok", ""), Ok("hello".into()));
    assert!(net::fetch("example.test", "/missing", "Accept: a/b\r\n").unwrap_err().contains("404"));
    assert!(net::fetch("example.test", "/refused", "").unwrap_err().contains("refused"));
    net::open_url("https://example.test/page");
    assert_eq!(*OPENED.lock().unwrap(), ["xdg-open https://example.test/page"]);

    // A camera that can't be written turns the mod off instead of trying forever.
    camera_frame();
    std::thread::sleep(Duration::from_millis(3));
    turn_controller(&mut tracker, &mut ns, [0.0, 90.0, 0.0]);
    WRITES_FAIL.store(true, SeqCst);
    camera_frame();
    WRITES_FAIL.store(false, SeqCst);
    assert!(logged("could not write to the camera"));
    still(&mut tracker, &mut ns, "disabled");

    // After shutdown PengVIn's functions are never called again.
    unsafe { callbacks.shutdown.unwrap()(0) };
    let calls = HOST_CALLS.load(SeqCst);
    tick(true);
    let (before, after) = HOOK.lock().unwrap().unwrap();
    let mut regs = [CAMERA; 400 / 8];
    unsafe {
        before(0, regs.as_mut_ptr().cast());
        after(0, regs.as_mut_ptr().cast());
    }
    assert_eq!(game_pad(&callbacks, &mut Pad::default()), 0);
    assert!(!press(&callbacks, 0x73));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(HOST_CALLS.load(SeqCst), calls);
    std::fs::remove_dir_all(&dir).unwrap();
}

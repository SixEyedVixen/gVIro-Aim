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

use GyroAim::config::{self, ActivationMode, AimProfile, Settings, SteeringProfile, TouchGate};
use GyroAim::gyro::{self, ImuCalibration, SampleContext, Tracker};
use GyroAim::pengvin::abi::{self, Callbacks, HookFn, Pad, Surface, Utf8, at};
#[cfg(feature = "pengvin-update-check")]
use GyroAim::pengvin::net;
use GyroAim::pengvin::{device, pengvin_mod_entry};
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
static TEST_LOCK: Mutex<()> = Mutex::new(());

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

// --- The pretend PengVIn's config and hotkeys tables ---

#[derive(Clone, Copy, Debug, PartialEq)]
enum ConfigVal {
    Bool(bool),
    Int(i64),
    Float(f64),
    Choice(u32),
    Button,
}

struct ConfigEntry {
    key: String,
    val: ConfigVal,
    cb: usize,
}

static CONFIG: Mutex<Vec<ConfigEntry>> = Mutex::new(Vec::new());
type RegisteredAction = (String, abi::KeyChord, abi::PadChord, Option<abi::ActionFn>);
static ACTIONS: Mutex<Vec<RegisteredAction>> = Mutex::new(Vec::new());

fn config_val(key: &str) -> Option<ConfigVal> {
    CONFIG.lock().unwrap().iter().find(|e| e.key == key).map(|e| e.val)
}

fn set_user_config(key: &str, val: ConfigVal) {
    let (id, cb, old) = {
        let mut list = CONFIG.lock().unwrap();
        let i = list.iter().position(|e| e.key == key).unwrap();
        let id = (i + 1) as abi::ConfigId;
        let old = list[i].val;
        list[i].val = val;
        (id, list[i].cb, old)
    };
    if old == val && val != ConfigVal::Button {
        return;
    }
    unsafe {
        match val {
            ConfigVal::Bool(v) => {
                let f: unsafe extern "C" fn(usize, abi::ConfigId, bool) = std::mem::transmute(cb);
                f(0, id, v);
            }
            ConfigVal::Int(v) => {
                let f: unsafe extern "C" fn(usize, abi::ConfigId, i64) = std::mem::transmute(cb);
                f(0, id, v);
            }
            ConfigVal::Float(v) => {
                let f: unsafe extern "C" fn(usize, abi::ConfigId, f64) = std::mem::transmute(cb);
                f(0, id, v);
            }
            ConfigVal::Choice(v) => {
                let f: unsafe extern "C" fn(usize, abi::ConfigId, u32) = std::mem::transmute(cb);
                f(0, id, v);
            }
            ConfigVal::Button => {
                let f: abi::ConfigButtonFn = std::mem::transmute(cb);
                f(0, id);
            }
        }
    }
}

fn register_config(key: Utf8, val: ConfigVal, cb: usize) -> abi::ConfigId {
    let key = unsafe { key.to_string() };
    let mut list = CONFIG.lock().unwrap();
    if let Some(i) = list.iter().position(|e| e.key == key) {
        list[i].cb = cb;
        return (i + 1) as abi::ConfigId;
    }
    list.push(ConfigEntry { key, val, cb });
    list.len() as abi::ConfigId
}

unsafe extern "C" fn register_bool(
    _: usize,
    key: Utf8,
    _: Utf8,
    _: Utf8,
    default: bool,
    cb: Option<abi::ConfigBoolFn>,
    _: usize,
) -> abi::ConfigId {
    register_config(key, ConfigVal::Bool(default), cb.map_or(0, |f| f as usize))
}
unsafe extern "C" fn register_int(
    _: usize,
    key: Utf8,
    _: Utf8,
    _: Utf8,
    default: i64,
    _: i64,
    _: i64,
    _: i64,
    cb: Option<abi::ConfigIntFn>,
    _: usize,
) -> abi::ConfigId {
    register_config(key, ConfigVal::Int(default), cb.map_or(0, |f| f as usize))
}
unsafe extern "C" fn register_float(
    _: usize,
    key: Utf8,
    _: Utf8,
    _: Utf8,
    default: f64,
    _: f64,
    _: f64,
    _: f64,
    cb: Option<abi::ConfigFloatFn>,
    _: usize,
) -> abi::ConfigId {
    register_config(key, ConfigVal::Float(default), cb.map_or(0, |f| f as usize))
}
unsafe extern "C" fn register_choice(
    _: usize,
    key: Utf8,
    _: Utf8,
    _: Utf8,
    _: *const Utf8,
    _: usize,
    default: u32,
    cb: Option<abi::ConfigChoiceFn>,
    _: usize,
) -> abi::ConfigId {
    register_config(key, ConfigVal::Choice(default), cb.map_or(0, |f| f as usize))
}
unsafe extern "C" fn register_button(
    _: usize,
    key: Utf8,
    _: Utf8,
    _: Utf8,
    cb: Option<abi::ConfigButtonFn>,
    _: usize,
) -> abi::ConfigId {
    register_config(key, ConfigVal::Button, cb.map_or(0, |f| f as usize))
}
unsafe extern "C" fn get_bool(_: usize, id: abi::ConfigId) -> bool {
    match CONFIG.lock().unwrap()[(id - 1) as usize].val {
        ConfigVal::Bool(v) => v,
        _ => panic!("not a bool setting"),
    }
}
unsafe extern "C" fn set_bool(_: usize, id: abi::ConfigId, v: bool) -> bool {
    CONFIG.lock().unwrap()[(id - 1) as usize].val = ConfigVal::Bool(v);
    true
}
unsafe extern "C" fn get_int(_: usize, id: abi::ConfigId) -> i64 {
    match CONFIG.lock().unwrap()[(id - 1) as usize].val {
        ConfigVal::Int(v) => v,
        _ => panic!("not an int setting"),
    }
}
unsafe extern "C" fn set_int(_: usize, id: abi::ConfigId, v: i64) -> bool {
    CONFIG.lock().unwrap()[(id - 1) as usize].val = ConfigVal::Int(v);
    true
}
unsafe extern "C" fn get_float(_: usize, id: abi::ConfigId) -> f64 {
    match CONFIG.lock().unwrap()[(id - 1) as usize].val {
        ConfigVal::Float(v) => v,
        _ => panic!("not a float setting"),
    }
}
unsafe extern "C" fn set_float(_: usize, id: abi::ConfigId, v: f64) -> bool {
    CONFIG.lock().unwrap()[(id - 1) as usize].val = ConfigVal::Float(v);
    true
}
unsafe extern "C" fn get_choice(_: usize, id: abi::ConfigId) -> u32 {
    match CONFIG.lock().unwrap()[(id - 1) as usize].val {
        ConfigVal::Choice(v) => v,
        _ => panic!("not a choice setting"),
    }
}
unsafe extern "C" fn set_choice(_: usize, id: abi::ConfigId, v: u32) -> bool {
    CONFIG.lock().unwrap()[(id - 1) as usize].val = ConfigVal::Choice(v);
    true
}

unsafe extern "C" fn register_action(_: usize, desc: *const abi::ActionDesc) -> abi::ActionId {
    let d = unsafe { &*desc };
    assert_eq!(d.size, size_of::<abi::ActionDesc>() as u32);
    let mut list = ACTIONS.lock().unwrap();
    list.push((unsafe { d.id.to_string() }, d.default_key, d.default_pad, d.callback));
    list.len() as abi::ActionId
}

fn fire_action(id: &str) {
    let cb = ACTIONS
        .lock()
        .unwrap()
        .iter()
        .find(|(name, _, _, _)| name == id)
        .and_then(|(_, _, _, cb)| *cb)
        .unwrap();
    unsafe { cb(0, 1) };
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
        t.put(at::ACTIONS, abi::Actions { ctx: 0, register: register_action });
        t.put(at::CONFIG, abi::Config {
            ctx: 0,
            register_bool,
            register_int,
            register_float,
            register_choice,
            register_button,
            get_bool,
            set_bool,
            get_int,
            set_int,
            get_float,
            set_float,
            get_choice,
            set_choice,
        });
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

fn init_game_memory() {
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
}

#[test]
fn the_mod_works_from_loading_to_shutdown() {
    let _guard = TEST_LOCK.lock().unwrap();
    CONFIG.lock().unwrap().clear();
    ACTIONS.lock().unwrap().clear();
    let dir = std::env::temp_dir().join(format!("gyro-aim-host-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("GyroRemap.ini"), "[remap]\nany.btn2 = A\nany.btn20 = NONE\nany.btn3 = KEY_SPACE\n").unwrap();
    let dir_text = dir.to_string_lossy().into_owned();
    init_game_memory();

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

    // PengVIn Settings and Hotkeys are registered and wired to live config.
    assert_eq!(config_val("enabled"), Some(ConfigVal::Bool(true)));
    assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(100)));
    assert_eq!(config_val("sniper_sensitivity_x"), Some(ConfigVal::Int(100)));
    assert_eq!(config_val("invert_x"), Some(ConfigVal::Bool(false)));
    assert_eq!(config_val("touch_gate_mode"), Some(ConfigVal::Choice(0)));
    set_user_config("touch_gate_mode", ConfigVal::Choice(2));
    assert_eq!(config::current().touch_gate, TouchGate::PauseWhileTouched);
    assert!(std::fs::read_to_string(dir.join("GyroAim.ini")).unwrap().contains("touch_gate = pause_while_touched"));
    let before = config::current();
    config::update_and_save(before, Settings { touch_gate: TouchGate::WhileTouched, ..before });
    assert_eq!(config_val("touch_gate_mode"), Some(ConfigVal::Choice(1)));
    set_user_config("touch_gate_mode", ConfigVal::Choice(0));
    assert_eq!(config::current().touch_gate, TouchGate::Off);
    let actions = ACTIONS.lock().unwrap();
    assert_eq!(
        actions[actions.len() - 3..].iter().map(|(id, key, pad, _)| (id.clone(), *key, *pad)).collect::<Vec<_>>(),
        [
            (
                "toggle_overlay".to_string(),
                abi::KeyChord::key(0x73),
                abi::PadChord::new(abi::PAD_RIGHT_SHOULDER | abi::PAD_DOWN)
            ),
            ("toggle_enabled".to_string(), abi::KeyChord::UNBOUND, abi::PadChord::UNBOUND),
            ("recenter_steering".to_string(), abi::KeyChord::UNBOUND, abi::PadChord::UNBOUND),
        ]
    );
    drop(actions);
    let step = || unsafe { callbacks.tick.unwrap()(0, 1, 0.016, false) };
    fire_action("toggle_overlay");
    step();
    assert!(!menu::is_open(), "nothing drives the overlay before the player is in the game");
    set_user_config("sensitivity_x", ConfigVal::Int(175));
    assert!((config::current().gains(false)[0] - 1.75).abs() < 1e-5);
    assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(175)));
    set_user_config("invert_x", ConfigVal::Bool(true));
    assert!((config::current().gains(false)[0] + 1.75).abs() < 1e-5);
    set_user_config("r2_require_l2", ConfigVal::Bool(false));
    assert!(!config::current().r2_require_l2);
    assert!(!config::current().r2_use_fallback);
    set_user_config("r2_use_fallback", ConfigVal::Bool(true));
    assert!(config::current().r2_use_fallback);
    set_user_config("r2_precision_threshold", ConfigVal::Int(12));
    assert_eq!(config::current().r2_precision_threshold, 12.0);
    set_user_config("r2_freeze_mode", ConfigVal::Choice(1));
    assert_eq!(config::current().r2_freeze_mode, config::FreezeMode::ScopedWeapons);
    set_user_config("sniper_sensitivity_x", ConfigVal::Int(45));
    // Horizontal inversion applies to both categories, even when the profile changes.
    assert!((config::current().gains(true)[0] + 0.45).abs() < 1e-5);
    set_user_config("aim_profile", ConfigVal::Choice(3));
    assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(100)));
    assert_eq!(config_val("accel"), Some(ConfigVal::Float(f64::from(1.6f32))));
    assert_eq!(config_val("sniper_sensitivity_x"), Some(ConfigVal::Int(45)));
    set_user_config("aim_profile", ConfigVal::Choice(2));
    assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(175)));
    set_user_config("activation", ConfigVal::Choice(1));
    assert_eq!(config::current().activation, ActivationMode::WeaponHeld);
    set_user_config("activation", ConfigVal::Choice(3));
    assert_eq!(config::current().activation, ActivationMode::AlwaysOn);
    assert_eq!(config::current().activation.menu_index(), 4);
    set_user_config("activation", ConfigVal::Choice(4));
    assert_eq!(config::current().activation, ActivationMode::L2AndWeapon);
    assert_eq!(config::current().activation.menu_index(), 3);
    set_user_config("custom_l2_threshold", ConfigVal::Bool(true));
    set_user_config("l2_threshold", ConfigVal::Int(75));
    assert!(config::current().custom_l2_threshold);
    assert_eq!(config::current().l2_threshold, 75.0);
    set_user_config("passenger_activation", ConfigVal::Choice(1));
    set_user_config("passenger_custom_l2_threshold", ConfigVal::Bool(true));
    set_user_config("passenger_l2_threshold", ConfigVal::Int(90));
    let ini = std::fs::read_to_string(dir.join("GyroAim.ini")).unwrap();
    let saved = Settings::parse_with_env(&ini, |_| None);
    assert_eq!(saved.activation, ActivationMode::L2AndWeapon);
    assert!(saved.custom_l2_threshold);
    assert_eq!(saved.l2_threshold, 75.0);
    assert_eq!(saved.passenger_activation, ActivationMode::WeaponHeld);
    assert!(saved.passenger_custom_l2_threshold);
    assert_eq!(saved.passenger_l2_threshold, 90.0);
    set_user_config("enabled", ConfigVal::Bool(false));
    assert!(!config::current().enabled);
    fire_action("toggle_enabled");
    step();
    assert!(config::current().enabled);
    fire_action("recenter_steering");
    step();
    let path = dir.join("GyroAim.ini");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\nquad = true\nunknown_key = 42\n")).unwrap();
    set_user_config("reset_defaults", ConfigVal::Button);
    assert_eq!(config::current(), Settings::default());
    assert_eq!(config_val("custom_l2_threshold"), Some(ConfigVal::Bool(false)));
    assert_eq!(config_val("l2_threshold"), Some(ConfigVal::Int(100)));
    assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(100)));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("unknown_key = 42\n"));
    assert_eq!(Settings::parse_with_env(&text, |_| None), Settings::default());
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
    context(false, true); // on foot, L2 aims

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

    // The overlay: opens via PengVIn Hotkeys action, takes the pad and keys, changes and saves settings.
    assert!(frame(&callbacks).is_empty());
    assert!(!press(&callbacks, 0x28), "arrow keys are the game's while it is closed");
    fire_action("toggle_overlay");
    step();
    tick(true);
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
            std::thread::sleep(Duration::from_millis(2));
            let drawn = frame(&callbacks);
            assert!(drawn.iter().all(|t| t.is_ascii()), "{drawn:?}");
            assert_eq!(OUTSIDE.load(SeqCst), 0, "{drawn:?}");
            drawn.iter().any(|t| t.contains(what))
        });
    };
    let hold = |buttons: u32| *PAD.lock().unwrap() = Pad { buttons, ..Pad::default() };
    for (tab, first_type, second_type, diagnostics) in [
        ("4 Wheels", "Cars & Trucks", "Quads", "Quad Diagnostics"),
        ("2 Wheels", "Motorcycles", "Bicycles", "Bicycle Diagnostics"),
        ("Marine", "Boats", "Jet Skis", "Jet Ski Diagnostics"),
        ("Aircraft", "Planes", "Helicopters", "Helicopter Diagnostics"),
    ] {
        assert!(press(&callbacks, 0x09));
        shows(tab);
        shows(first_type);
        assert!(press(&callbacks, 0x26)); // Wrap to the final diagnostic row.
        shows(second_type);
        shows(diagnostics);
    }
    assert!(press(&callbacks, 0x09));
    shows("Calibration");
    shows("Via PengVIn Hotkeys");
    assert!(press(&callbacks, 0x09));
    shows("Legacy Remapping Rules");
    assert!(press(&callbacks, 0x28));
    assert!(press(&callbacks, 0x0D));
    std::thread::sleep(Duration::from_millis(25));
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

    // The update check's web access (only built with the optional feature).
    #[cfg(feature = "pengvin-update-check")]
    {
        assert_eq!(net::fetch("example.test", "/ok", ""), Ok("hello".into()));
        assert!(net::fetch("example.test", "/missing", "Accept: a/b\r\n").unwrap_err().contains("404"));
        assert!(net::fetch("example.test", "/refused", "").unwrap_err().contains("refused"));
        net::open_url("https://example.test/page");
        assert_eq!(*OPENED.lock().unwrap(), ["xdg-open https://example.test/page"]);
    }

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

#[test]
fn migrates_saved_pengvin_settings_into_gyroaim_ini() {
    let _guard = TEST_LOCK.lock().unwrap();
    CONFIG.lock().unwrap().clear();
    ACTIONS.lock().unwrap().clear();
    let dir = std::env::temp_dir().join(format!("gyro-aim-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir_text = dir.to_string_lossy().into_owned();
    init_game_memory();

    // Simulate persisted `.pengvin/config/gviro-aim.toml` settings.
    CONFIG.lock().unwrap().extend([
        ConfigEntry { key: "enabled".into(), val: ConfigVal::Bool(false), cb: 0 },
        ConfigEntry { key: "sensitivity_x".into(), val: ConfigVal::Int(175), cb: 0 },
        ConfigEntry { key: "invert_x".into(), val: ConfigVal::Bool(true), cb: 0 },
        ConfigEntry { key: "sniper_sensitivity_x".into(), val: ConfigVal::Int(45), cb: 0 },
        ConfigEntry { key: "activation".into(), val: ConfigVal::Choice(2), cb: 0 },
        ConfigEntry { key: "touch_gate".into(), val: ConfigVal::Bool(true), cb: 0 },
        ConfigEntry { key: "steering".into(), val: ConfigVal::Bool(true), cb: 0 },
        ConfigEntry { key: "steering_sensitivity".into(), val: ConfigVal::Float(1.75), cb: 0 },
    ]);
    let mut callbacks = no_callbacks();
    let table = Table::new(&dir_text);
    assert!(table.load(&mut callbacks));
    let s = config::current();
    assert!(!s.enabled);
    assert!((s.gain_x + 1.75).abs() < 1e-5);
    assert!((s.sniper_gain_x - 0.45).abs() < 1e-5);
    assert_eq!(s.activation, ActivationMode::L2OrWeapon);
    assert!(s.steering);
    let ini = std::fs::read_to_string(dir.join("GyroAim.ini")).unwrap();
    let migrated = Settings::parse_with_env(&ini, |_| None);
    assert!(!migrated.enabled);
    assert!((migrated.gain_x + 1.75).abs() < 1e-5);
    assert!((migrated.sniper_gain_x - 0.45).abs() < 1e-5);
    assert_eq!(migrated.activation, ActivationMode::L2OrWeapon);
    assert!(migrated.steering);
    assert_eq!(migrated.steering_profile, SteeringProfile::Custom);
    assert_eq!(migrated.steering_tuning().sensitivity, 1.75);
    assert_eq!(migrated.steering_tuning().expo, 0.0);
    assert_eq!(s.steering_tuning(), migrated.steering_tuning());
    assert_eq!(s.touch_gate, TouchGate::WhileTouched);
    assert_eq!(migrated.touch_gate, TouchGate::WhileTouched);
    assert_eq!(config_val("touch_gate_mode"), Some(ConfigVal::Choice(1)));
    assert_eq!(CONFIG.lock().unwrap().iter().find(|entry| entry.key == "touch_gate").unwrap().cb, 0);
    unsafe { callbacks.shutdown.unwrap()(0) };

    // Edits made to GyroAim.ini between two starts win over what PengVIn saved.
    let edited = ini.replace("sensitivity_x = 175", "sensitivity_x = 210")
        .replace("menu_key = F4", "menu_key = none").replace("touch_gate = true", "touch_gate = pause_while_touched");
    assert!(edited.contains("\nsensitivity_x = 210") && edited.contains("menu_key = none"), "{edited}");
    std::fs::write(dir.join("GyroAim.ini"), &edited).unwrap();
    assert!(table.load(&mut callbacks));
    let s = config::current();
    assert!((s.gain_x + 2.1).abs() < 1e-5, "{}", s.gain_x);
    assert!((s.sniper_gain_x - 0.45).abs() < 1e-5);
    assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(210)));
    assert_eq!(s.touch_gate, TouchGate::PauseWhileTouched);
    assert_eq!(config_val("touch_gate_mode"), Some(ConfigVal::Choice(2)));
    assert_eq!(std::fs::read_to_string(dir.join("GyroAim.ini")).unwrap(), edited, "the file is left as it was");

    // `menu_key = none` registers the menu action without a key.
    let key = ACTIONS.lock().unwrap().iter().rev().find(|(id, ..)| id == "toggle_overlay").unwrap().1;
    assert_eq!(key, abi::KeyChord::UNBOUND);
    unsafe { callbacks.shutdown.unwrap()(0) };

    // An explicit choice wins on first start too, including a saved Off.
    for (choice, expected) in [(0, TouchGate::Off), (2, TouchGate::PauseWhileTouched)] {
        std::fs::remove_file(dir.join("GyroAim.ini")).unwrap();
        CONFIG.lock().unwrap().clear();
        CONFIG.lock().unwrap().extend([
            ConfigEntry { key: "touch_gate".into(), val: ConfigVal::Bool(true), cb: 0 },
            ConfigEntry { key: "touch_gate_mode".into(), val: ConfigVal::Choice(choice), cb: 0 },
        ]);
        assert!(table.load(&mut callbacks));
        assert_eq!(config::current().touch_gate, expected);
        assert_eq!(config::current().steering_profile, SteeringProfile::Balanced);
        let text = std::fs::read_to_string(dir.join("GyroAim.ini")).unwrap();
        assert_eq!(Settings::parse_with_env(&text, |_| None).touch_gate, expected);
        unsafe { callbacks.shutdown.unwrap()(0) };
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn preserves_old_aiming_defaults_on_first_start_without_ini() {
    let _guard = TEST_LOCK.lock().unwrap();
    let dir = std::env::temp_dir().join(format!("gyro-aim-old-aim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir_text = dir.to_string_lossy().into_owned();
    init_game_memory();
    let table = Table::new(&dir_text);
    let check = |entries: Vec<ConfigEntry>, verify: fn(Settings, Settings)| {
        let _ = std::fs::remove_file(dir.join("GyroAim.ini"));
        CONFIG.lock().unwrap().clear();
        ACTIONS.lock().unwrap().clear();
        CONFIG.lock().unwrap().extend(entries);
        let mut callbacks = no_callbacks();
        assert!(table.load(&mut callbacks));
        let ini = std::fs::read_to_string(dir.join("GyroAim.ini")).unwrap();
        let parsed = Settings::parse_with_env(&ini, |_| None);
        verify(config::current(), parsed);
        unsafe { callbacks.shutdown.unwrap()(0) };
    };
    let entry = |key: &str, val| ConfigEntry { key: key.into(), val, cb: 0 };

    // Old saved aiming settings with changed activation and accel, no new keys saved.
    check(vec![
        entry("sensitivity_x", ConfigVal::Int(144)),
        entry("sniper_sensitivity_x", ConfigVal::Int(53)),
        entry("activation", ConfigVal::Choice(2)),
        entry("accel", ConfigVal::Float(2.2)),
        entry("accel_min_dps", ConfigVal::Float(8.0)),
        entry("accel_max_dps", ConfigVal::Float(90.0)),
    ], |live, parsed| {
        for s in [live, parsed] {
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Custom, AimProfile::Custom));
            assert!(!s.r2_precision && !s.sniper_r2_freeze);
            assert_eq!(s.activation, ActivationMode::L2OrWeapon);
            assert_eq!(s.passenger_activation, ActivationMode::L2OrWeapon);
            assert_eq!(s.scope_matching, 0.0);
            let aim = s.aim_tuning(false);
            assert!((aim.x - 1.44).abs() < 1e-5 && aim.fine == 1.0 && (aim.fast - 2.2).abs() < 1e-5);
            assert_eq!((aim.start, aim.end), (8.0, 90.0));
            let sniper = s.aim_tuning(true);
            assert!((sniper.x - 0.53).abs() < 1e-5 && sniper.fine == 1.0 && (sniper.fast - 2.2).abs() < 1e-5);
            assert_eq!((sniper.start, sniper.end), (8.0, 90.0));
            // Custom stays linear instead of switching to Balanced's smoothstep curve.
            assert!((s.aim_scale(28.5, false) - 1.3).abs() < 1e-5, "{}", s.aim_scale(28.5, false));
        }
        assert_eq!(config_val("aim_profile"), Some(ConfigVal::Choice(0)));
        assert_eq!(config_val("sniper_profile"), Some(ConfigVal::Choice(0)));
        assert_eq!(config_val("r2_precision"), Some(ConfigVal::Bool(false)));
        assert_eq!(config_val("sniper_r2_freeze"), Some(ConfigVal::Bool(false)));
        assert_eq!(config_val("passenger_activation"), Some(ConfigVal::Choice(2)));
        assert_eq!(config_val("accel"), Some(ConfigVal::Float(f64::from(2.2f32))));
        assert_eq!(config_val("accel_min_dps"), Some(ConfigVal::Float(8.0)));
        assert_eq!(config_val("accel_max_dps"), Some(ConfigVal::Float(90.0)));
        assert_eq!(config_val("sensitivity_x"), Some(ConfigVal::Int(144)));
        assert_eq!(config_val("sniper_sensitivity_x"), Some(ConfigVal::Int(53)));
    });

    // Only auto_calibrate changed among pre-existing aiming keys.
    check(vec![entry("auto_calibrate", ConfigVal::Bool(false))], |live, parsed| {
        for s in [live, parsed] {
            assert!(!s.auto_calibrate);
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Custom, AimProfile::Custom));
            assert!(!s.r2_precision && !s.sniper_r2_freeze);
            assert_eq!(s.scope_matching, 0.0);
        }
    });

    // Saved new keys win even when they equal the new defaults.
    check(vec![
        entry("sensitivity_x", ConfigVal::Int(144)),
        entry("activation", ConfigVal::Choice(2)),
        entry("aim_profile", ConfigVal::Choice(2)),
        entry("sniper_profile", ConfigVal::Choice(1)),
        entry("r2_precision", ConfigVal::Bool(true)),
        entry("sniper_r2_freeze", ConfigVal::Bool(true)),
        entry("passenger_activation", ConfigVal::Choice(0)),
    ], |live, parsed| {
        for s in [live, parsed] {
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Balanced, AimProfile::Precision));
            assert!(s.r2_precision && s.sniper_r2_freeze);
            assert_eq!(s.activation, ActivationMode::L2OrWeapon);
            assert_eq!(s.passenger_activation, ActivationMode::L2Hold);
        }
        assert_eq!(config_val("aim_profile"), Some(ConfigVal::Choice(2)));
        assert_eq!(config_val("sniper_profile"), Some(ConfigVal::Choice(1)));
        assert_eq!(config_val("r2_precision"), Some(ConfigVal::Bool(true)));
        assert_eq!(config_val("sniper_r2_freeze"), Some(ConfigVal::Bool(true)));
        assert_eq!(config_val("passenger_activation"), Some(ConfigVal::Choice(0)));
    });

    // Nothing saved gives Settings::default().
    check(vec![], |live, parsed| {
        assert_eq!(live, Settings::default());
        assert_eq!(parsed, Settings::default());
        assert_eq!(config_val("aim_profile"), Some(ConfigVal::Choice(2)));
        assert_eq!(config_val("sniper_profile"), Some(ConfigVal::Choice(1)));
        assert_eq!(config_val("r2_precision"), Some(ConfigVal::Bool(true)));
        assert_eq!(config_val("sniper_r2_freeze"), Some(ConfigVal::Bool(true)));
        assert_eq!(config_val("passenger_activation"), Some(ConfigVal::Choice(0)));
    });

    // Only steering saved migrates steering and keeps the new aiming defaults.
    check(vec![
        entry("steering", ConfigVal::Bool(true)),
        entry("steering_sensitivity", ConfigVal::Float(1.75)),
    ], |live, parsed| {
        for s in [live, parsed] {
            assert!(s.steering);
            assert_eq!(s.steering_profile, SteeringProfile::Custom);
            assert_eq!(s.steering_tuning().sensitivity, 1.75);
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Balanced, AimProfile::Precision));
            assert!(s.r2_precision && s.sniper_r2_freeze);
            assert_eq!(s.passenger_activation, ActivationMode::L2Hold);
            assert_eq!(s.scope_matching, 100.0);
        }
    });

    // Only driver_aim_priority saved (new in this branch) keeps the new aiming defaults.
    check(vec![entry("driver_aim_priority", ConfigVal::Bool(true))], |live, parsed| {
        for s in [live, parsed] {
            assert!(s.driver_aim_priority);
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Balanced, AimProfile::Precision));
            assert!(s.r2_precision && s.sniper_r2_freeze);
            assert_eq!(s.passenger_activation, ActivationMode::L2Hold);
            assert_eq!(s.scope_matching, 100.0);
        }
    });

    // Only touch gate saved (legacy bool or explicit mode) keeps the new aiming defaults.
    check(vec![entry("touch_gate", ConfigVal::Bool(true))], |live, parsed| {
        for s in [live, parsed] {
            assert_eq!(s.touch_gate, TouchGate::WhileTouched);
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Balanced, AimProfile::Precision));
            assert!(s.r2_precision && s.sniper_r2_freeze);
            assert_eq!(s.passenger_activation, ActivationMode::L2Hold);
            assert_eq!(s.scope_matching, 100.0);
        }
    });
    check(vec![entry("touch_gate_mode", ConfigVal::Choice(2))], |live, parsed| {
        for s in [live, parsed] {
            assert_eq!(s.touch_gate, TouchGate::PauseWhileTouched);
            assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Balanced, AimProfile::Precision));
            assert!(s.r2_precision && s.sniper_r2_freeze);
            assert_eq!(s.passenger_activation, ActivationMode::L2Hold);
            assert_eq!(s.scope_matching, 100.0);
        }
    });

    std::fs::remove_dir_all(&dir).unwrap();
}

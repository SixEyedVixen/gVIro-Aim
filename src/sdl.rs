// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional SDL3.dll sensor reader for non-Sony motion controllers (Switch Pro,
//! Steam Deck, 8BitDo, etc.) using non-destructive `SDL_GetGamepadSensorData`.
//! Skips Sony VID `0x054C` because `hid.rs` handles DualShock 4 & DualSense
//! directly at native HID report rates.

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};

use minhook::MinHook;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::w;

use crate::config;
use crate::input;
use crate::remap;
use crate::gyro::{ImuCalibration, Motion, Tracker};

const SONY_VID: u16 = 0x054C;
const SDL_INIT_GAMEPAD: u32 = 0x0000_2000;
const SDL_SENSOR_ACCEL: i32 = 1;
const SDL_SENSOR_GYRO: i32 = 2;
const SDL_GAMEPAD_BUTTON_RIGHT_STICK: i32 = 8;
const SDL_GAMEPAD_AXIS_LEFT_TRIGGER: i32 = 4;
/// SDL3 defines 26 gamepad buttons (0..=25): the standard 0..=14, then MISC1,
/// the four paddles, TOUCHPAD and MISC2..MISC6. Which of them a Steam
/// Controller's grips / trackpad clicks land on is logged on press.
const SDL_BUTTON_SCAN: i32 = 26;

/// `SDL_GamepadButton` values (positional, so `WEST` is X on an Xbox layout).
const SDL_MENU_BUTTONS: [(i32, u32); 10] = [
    (10, input::RB),    // RIGHT_SHOULDER
    (0, input::A),      // SOUTH
    (1, input::B),      // EAST
    (2, input::X),      // WEST
    (3, input::Y),      // NORTH
    (4, input::VIEW),   // BACK
    (11, input::UP),    // DPAD_UP
    (12, input::DOWN),  // DPAD_DOWN
    (13, input::LEFT),  // DPAD_LEFT
    (14, input::RIGHT), // DPAD_RIGHT
];

// ---- Answering VODKA's own SDL reads ------------------------------------
//
// VODKA reads pads through SDL3 on its own thread and feeds the title from
// that snapshot, so the remap layer hooks the two getters it uses. This
// module's own poll thread must see the real state (it decides what the rules
// do), so it marks itself and the detours pass its reads straight through.

thread_local! {
    static OWN_THREAD: Cell<bool> = const { Cell::new(false) };
}
static ORIG_GET_BUTTON: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_AXIS: AtomicUsize = AtomicUsize::new(0);
static HOOKS: Once = Once::new();

type GetButtonFn = unsafe extern "C" fn(*mut c_void, i32) -> bool;
type GetAxisFn = unsafe extern "C" fn(*mut c_void, i32) -> i16;

unsafe extern "C" fn get_button_detour(pad: *mut c_void, button: i32) -> bool {
    let orig: GetButtonFn = unsafe { std::mem::transmute(ORIG_GET_BUTTON.load(Ordering::Acquire)) };
    let real = unsafe { orig(pad, button) };
    if OWN_THREAD.with(Cell::get) {
        return real;
    }
    if remap::overlay_holds(button, real, crate::menu::is_open()) {
        return false;
    }
    remap::sdl_button(button, real, crate::gyro::game_ctx())
}

unsafe extern "C" fn get_axis_detour(pad: *mut c_void, axis: i32) -> i16 {
    let orig: GetAxisFn = unsafe { std::mem::transmute(ORIG_GET_AXIS.load(Ordering::Acquire)) };
    let real = unsafe { orig(pad, axis) };
    if OWN_THREAD.with(Cell::get) {
        return real;
    }
    remap::sdl_axis(axis, real, crate::gyro::game_ctx())
}

fn install_input_hooks(api: &SdlApi) {
    HOOKS.call_once(|| unsafe {
        let targets = [
            (api.get_button as *mut c_void, get_button_detour as *const () as *mut c_void, &ORIG_GET_BUTTON, "SDL_GetGamepadButton"),
            (api.get_axis as *mut c_void, get_axis_detour as *const () as *mut c_void, &ORIG_GET_AXIS, "SDL_GetGamepadAxis"),
        ];
        for (target, detour, slot, name) in targets {
            match MinHook::create_hook(target, detour) {
                Ok(orig) => {
                    slot.store(orig as usize, Ordering::Release);
                    match MinHook::enable_hook(target) {
                        Ok(()) => tracing::info!("GyroAim hooked {name} (remap layer for VODKA's SDL reads)"),
                        Err(err) => tracing::warn!(?err, "GyroAim failed to enable {name} hook"),
                    }
                }
                Err(err) => tracing::warn!(?err, "GyroAim failed to hook {name}"),
            }
        }
    });
}

struct SdlApi {
    init_sub_system: unsafe extern "C" fn(u32) -> bool,
    get_gamepads: unsafe extern "C" fn(*mut i32) -> *mut u32,
    free: unsafe extern "C" fn(*mut c_void),
    open_gamepad: unsafe extern "C" fn(u32) -> *mut c_void,
    close_gamepad: unsafe extern "C" fn(*mut c_void),
    get_name: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    get_vendor: Option<unsafe extern "C" fn(*mut c_void) -> u16>,
    get_button: unsafe extern "C" fn(*mut c_void, i32) -> bool,
    get_axis: unsafe extern "C" fn(*mut c_void, i32) -> i16,
    has_sensor: unsafe extern "C" fn(*mut c_void, i32) -> bool,
    set_sensor_enabled: unsafe extern "C" fn(*mut c_void, i32, bool) -> bool,
    get_sensor_data: unsafe extern "C" fn(*mut c_void, i32, *mut f32, i32) -> bool,
    get_product: Option<unsafe extern "C" fn(*mut c_void) -> u16>,
    get_version: Option<unsafe extern "C" fn() -> i32>,
    num_touchpads: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    num_fingers: Option<unsafe extern "C" fn(*mut c_void, i32) -> i32>,
    get_finger: Option<unsafe extern "C" fn(*mut c_void, i32, i32, *mut bool, *mut f32, *mut f32, *mut f32) -> bool>,
    rumble: Option<unsafe extern "C" fn(*mut c_void, u16, u16, u32) -> bool>,
}

struct SdlPad {
    id: u32,
    handle: *mut c_void,
    tracker: Tracker,
    has_accel: bool,
    touchpads: i32,
    last_buttons: u32,
    last_touch: u32,
}

static SDL_MOTION: LazyLock<Mutex<Option<Motion>>> = LazyLock::new(Mutex::default);
static HAS_CONNECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn has_connected_pad() -> bool {
    HAS_CONNECTED.load(std::sync::atomic::Ordering::Acquire)
}

pub fn start() {
    let _ = std::thread::Builder::new()
        .name("gyro-sdl-poll".into())
        .spawn(move || {
            // Wait up to 30 s for VODKA (if configured for SDL) to load SDL3.dll.
            let Some(api) = (0..60).find_map(|_| {
                let api = load_existing_sdl();
                if api.is_none() {
                    std::thread::sleep(Duration::from_millis(500));
                }
                api
            }) else {
                tracing::debug!("SDL3.dll not loaded in process; SDL motion reader idle");
                return;
            };
            // This thread must see real pad state: the detours skip it.
            OWN_THREAD.with(|f| f.set(true));
            install_input_hooks(&api);
            unsafe {
                let _ = (api.init_sub_system)(SDL_INIT_GAMEPAD);
            }
            let mut pads: Vec<SdlPad> = Vec::new();
            let mut last_scan = Instant::now() - Duration::from_secs(5);
            let mut last_rev = config::revision();
            let mut last_finger = [None; remap::MAX_TOUCHPADS as usize];
            loop {
                let rev = config::revision();
                if rev != last_rev {
                    last_rev = rev;
                    let latest = config::current();
                    for pad in &mut pads {
                        pad.tracker.set_settings(latest);
                    }
                }
                if last_scan.elapsed() >= Duration::from_secs(2) {
                    last_scan = Instant::now();
                    rescan(&api, &mut pads);
                }
                let now = Instant::now();
                let (mut all_buttons, mut all_touch) = (0u32, 0u32);
                let mut all_xy = [(0.5f32, 0.5f32); remap::MAX_TOUCHPADS as usize];
                // Which pad's which finger each position in `all_xy` belongs to.
                let mut all_finger = [None; remap::MAX_TOUCHPADS as usize];
                let ctx = crate::gyro::game_ctx();
                for pad in &mut pads {
                    // Raw buttons + touchpad contact for the remap layer (and probe log).
                    let (buttons, touch, xy, finger) = read_extras(&api, pad);
                    all_buttons |= buttons;
                    all_touch |= touch;
                    for (i, p) in xy.iter().enumerate() {
                        if touch & (1 << i) != 0 {
                            all_xy[i] = *p;
                            all_finger[i] = Some((pad.id, finger[i]));
                        }
                    }
                    if buttons != pad.last_buttons || touch != pad.last_touch {
                        tracing::info!(
                            id = pad.id,
                            buttons = %remap::describe_bits(buttons),
                            touch = %remap::describe_bits(touch),
                            "GyroAim SDL input changed (btnN / touchN names for GyroRemap.ini)"
                        );
                        pad.last_buttons = buttons;
                        pad.last_touch = touch;
                    }
                    let mut gyro_rad = [0.0f32; 3];
                    if !unsafe { (api.get_sensor_data)(pad.handle, SDL_SENSOR_GYRO, gyro_rad.as_mut_ptr(), 3) } {
                        continue;
                    }
                    let accel = if pad.has_accel {
                        let mut a = [0.0f32; 3];
                        unsafe { (api.get_sensor_data)(pad.handle, SDL_SENSOR_ACCEL, a.as_mut_ptr(), 3) }.then_some(a)
                    } else {
                        None
                    };
                    // Gyro activation follows the aim / R3 the game sees, remaps included.
                    let l2 = unsafe { (api.get_axis)(pad.handle, SDL_GAMEPAD_AXIS_LEFT_TRIGGER) };
                    let l2 = remap::sdl_axis(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, l2, ctx);
                    let l2 = (l2.max(0) as f32 / 32767.0).clamp(0.0, 1.0);
                    let r3 = unsafe { (api.get_button)(pad.handle, SDL_GAMEPAD_BUTTON_RIGHT_STICK) };
                    let r3 = remap::sdl_button(SDL_GAMEPAD_BUTTON_RIGHT_STICK, r3, ctx);
                    let menu = SDL_MENU_BUTTONS
                        .iter()
                        .filter(|(b, _)| unsafe { (api.get_button)(pad.handle, *b) })
                        .fold(0, |acc, (_, ours)| acc | ours);
                    input::publish(input::Source::Sdl, u64::from(pad.id), menu);
                    let motion = pad.tracker.sample_sdl_ts(gyro_rad, accel, 0, l2, r3, now);
                    Motion::record(&mut SDL_MOTION.lock().unwrap_or_else(PoisonError::into_inner), motion);
                }
                let mut switched = 0u32;
                for (i, (was, is)) in last_finger.iter().zip(&all_finger).enumerate() {
                    if was.is_some() && is.is_some() && was != is {
                        switched |= 1 << i;
                    }
                }
                last_finger = all_finger;
                remap::publish_sdl(all_buttons, all_touch, all_xy, switched);
                remap::mouse_step(crate::gyro::game_ctx());
                for pulse in remap::take_haptic() {
                    let mode = remap::haptic_mode();
                    // 0 = trackpad actuators (rumble if they are not reachable), 1 = rumble, 2 = both.
                    let sent_pad = mode != 1 && crate::trackpad_haptics::send(pulse.side, pulse.click, pulse.strength);
                    let pad_ok = sent_pad && crate::trackpad_haptics::working();
                    if remap::wants_rumble(mode, pulse.click, pad_ok) && let Some(rumble) = api.rumble {
                        let (low, high) = remap::rumble_levels(&pulse);
                        for pad in pads.iter().filter(|p| p.touchpads > 0) {
                            unsafe { rumble(pad.handle, low, high, pulse.ms) };
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        });
}

pub fn take_gyro() -> [f32; 2] {
    let now = Instant::now();
    SDL_MOTION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .map(|m| m.drain(now))
        .unwrap_or([0.0; 2])
}

/// Buttons, touched pads, and each pad's finger position and finger index.
type Extras = (u32, u32, [(f32, f32); remap::MAX_TOUCHPADS as usize], [i32; remap::MAX_TOUCHPADS as usize]);

/// Reads every SDL button bit plus per-touchpad finger contact for one pad.
fn read_extras(api: &SdlApi, pad: &SdlPad) -> Extras {
    let mut buttons = 0u32;
    for b in 0..SDL_BUTTON_SCAN {
        if unsafe { (api.get_button)(pad.handle, b) } {
            buttons |= 1 << b;
        }
    }
    let mut touch = 0u32;
    let mut xy = [(0.5f32, 0.5f32); remap::MAX_TOUCHPADS as usize];
    let mut finger = [0i32; remap::MAX_TOUCHPADS as usize];
    if let (Some(num_fingers), Some(get_finger)) = (api.num_fingers, api.get_finger) {
        for tp in 0..pad.touchpads.min(remap::MAX_TOUCHPADS as i32) {
            let fingers = unsafe { num_fingers(pad.handle, tp) };
            for f in 0..fingers.max(0) {
                let (mut down, mut x, mut y, mut p) = (false, 0.0f32, 0.0f32, 0.0f32);
                if unsafe { get_finger(pad.handle, tp, f, &mut down, &mut x, &mut y, &mut p) } && down {
                    touch |= 1 << tp;
                    xy[tp as usize] = (x, y);
                    finger[tp as usize] = f;
                    break;
                }
            }
        }
    }
    (buttons, touch, xy, finger)
}

fn rescan(api: &SdlApi, pads: &mut Vec<SdlPad>) {
    let mut count = 0i32;
    let ptr = unsafe { (api.get_gamepads)(&mut count) };
    if ptr.is_null() {
        return;
    }
    let ids = if count > 0 {
        unsafe { std::slice::from_raw_parts(ptr, count as usize).to_vec() }
    } else {
        Vec::new()
    };
    unsafe { (api.free)(ptr.cast()) };
    pads.retain(|p| {
        let keep = ids.contains(&p.id);
        if !keep {
            input::forget(input::Source::Sdl, u64::from(p.id));
            unsafe { (api.close_gamepad)(p.handle) };
        }
        keep
    });
    for id in ids {
        if pads.iter().any(|p| p.id == id) {
            continue;
        }
        let handle = unsafe { (api.open_gamepad)(id) };
        if handle.is_null() {
            continue;
        }
        if let Some(get_vendor) = api.get_vendor
            && unsafe { get_vendor(handle) } == SONY_VID
        {
            unsafe { (api.close_gamepad)(handle) };
            continue;
        }
        let has_gyro = unsafe { (api.has_sensor)(handle, SDL_SENSOR_GYRO) }
            && unsafe { (api.set_sensor_enabled)(handle, SDL_SENSOR_GYRO, true) };
        if !has_gyro {
            unsafe { (api.close_gamepad)(handle) };
            continue;
        }
        let has_accel = unsafe { (api.has_sensor)(handle, SDL_SENSOR_ACCEL) }
            && unsafe { (api.set_sensor_enabled)(handle, SDL_SENSOR_ACCEL, true) };
        let name = unsafe {
            let p = (api.get_name)(handle);
            if p.is_null() { "SDL gamepad".into() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        let touchpads = api.num_touchpads.map_or(0, |f| unsafe { f(handle) });
        let vendor = api.get_vendor.map_or(0, |f| unsafe { f(handle) });
        let product = api.get_product.map_or(0, |f| unsafe { f(handle) });
        let version = api.get_version.map_or(0, |f| unsafe { f() });
        tracing::info!(
            id,
            name = %name,
            vid = format_args!("{vendor:#06x}"),
            pid = format_args!("{product:#06x}"),
            sdl_version = version,
            touchpads,
            has_accel,
            "GyroAim enabled SDL3 gyro sensor"
        );
        if vendor == crate::trackpad_haptics::VALVE_VID {
            crate::trackpad_haptics::controller_connected();
        }
        if crate::trackpad_haptics::is_steam_controller(vendor, product) {
            remap::steam_controller_connected();
        }
        pads.push(SdlPad {
            id,
            handle,
            tracker: Tracker::new(ImuCalibration::default(), config::current()),
            has_accel,
            touchpads,
            last_buttons: 0,
            last_touch: 0,
        });
    }
    HAS_CONNECTED.store(!pads.is_empty(), std::sync::atomic::Ordering::Release);
}

fn load_existing_sdl() -> Option<SdlApi> {
    unsafe {
        let module = GetModuleHandleW(w!("SDL3.dll"));
        if module.is_null() {
            return None;
        }
        macro_rules! get {
            ($name:literal) => {
                std::mem::transmute(GetProcAddress(module, concat!($name, "\0").as_ptr())?)
            };
        }
        Some(SdlApi {
            init_sub_system: get!("SDL_InitSubSystem"),
            get_gamepads: get!("SDL_GetGamepads"),
            free: get!("SDL_free"),
            open_gamepad: get!("SDL_OpenGamepad"),
            close_gamepad: get!("SDL_CloseGamepad"),
            get_name: get!("SDL_GetGamepadName"),
            get_vendor: GetProcAddress(module, c"SDL_GetGamepadVendor".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void) -> u16>(f)),
            get_button: get!("SDL_GetGamepadButton"),
            get_axis: get!("SDL_GetGamepadAxis"),
            has_sensor: get!("SDL_GamepadHasSensor"),
            set_sensor_enabled: get!("SDL_SetGamepadSensorEnabled"),
            get_sensor_data: get!("SDL_GetGamepadSensorData"),
            get_product: GetProcAddress(module, c"SDL_GetGamepadProduct".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void) -> u16>(f)),
            get_version: GetProcAddress(module, c"SDL_GetVersion".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, unsafe extern "C" fn() -> i32>(f)),
            num_touchpads: GetProcAddress(module, c"SDL_GetNumGamepadTouchpads".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void) -> i32>(f)),
            num_fingers: GetProcAddress(module, c"SDL_GetNumGamepadTouchpadFingers".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, i32) -> i32>(f)),
            rumble: GetProcAddress(module, c"SDL_RumbleGamepad".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, unsafe extern "C" fn(*mut c_void, u16, u16, u32) -> bool>(f)),
            get_finger: GetProcAddress(module, c"SDL_GetGamepadTouchpadFinger".as_ptr().cast()).map(|f| {
                std::mem::transmute::<
                    _,
                    unsafe extern "C" fn(*mut c_void, i32, i32, *mut bool, *mut f32, *mut f32, *mut f32) -> bool,
                >(f)
            }),
        })
    }
}

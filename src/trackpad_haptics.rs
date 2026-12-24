// SPDX-License-Identifier: GPL-3.0-or-later
//! Real trackpad haptics for the 2026 Steam Controller.
//!
//! The controller's trackpad actuators are driven by a 4-byte HID output
//! report, `[0x82, side, command, gain_dB]` (Valve's `MsgHapticCommand`, which
//! SDL's Triton driver also sends): `side` 0 = left pad, 1 = right pad, 2 =
//! both; `command` 1 = tick, 2 = click; the gain is a signed dB value that the
//! firmware clamps to -23..=+24. This format comes from community protocol
//! notes and has not been confirmed on every firmware, so every failure falls
//! back to the plain rumble and the log says what happened.
//!
//! The report is written through SDL3's own exported hidapi (`SDL_hid_*`), as
//! a second handle next to the one SDL's gamepad driver already holds. A
//! worker thread owns the handles so a slow write never stalls the input loop.

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

pub const VALVE_VID: u16 = 0x28de;
/// Steam Controller (2026) over USB cable and over the wireless puck.
const PID_USB: u16 = 0x1302;
const PID_PUCK: u16 = 0x1304;

/// Whether this is the 2026 Steam Controller.
pub fn is_steam_controller(vendor: u16, product: u16) -> bool {
    vendor == VALVE_VID && matches!(product, PID_USB | PID_PUCK)
}

const REPORT_ID: u8 = 0x82;
const CMD_TICK: u8 = 1;
const CMD_CLICK: u8 = 2;
/// Gain at strength 1.0 (clicks are stronger than ticks); the floor is -23 dB.
const CLICK_CEIL_DB: f32 = 6.0;
const TICK_CEIL_DB: f32 = 2.0;
const FLOOR_DB: f32 = -23.0;

/// The 4-byte report for one pulse. `strength` is 0..=1; 0 plays nothing.
pub fn packet(side: u8, click: bool, strength: f32) -> Option<[u8; 4]> {
    if strength <= 0.0 {
        return None;
    }
    let ceil = if click { CLICK_CEIL_DB } else { TICK_CEIL_DB };
    let db = (ceil + 20.0 * strength.min(1.0).log10()).clamp(FLOOR_DB, ceil);
    Some([REPORT_ID, side.min(2), if click { CMD_CLICK } else { CMD_TICK }, (db.round() as i8) as u8])
}

#[derive(Clone, Copy)]
struct Msg {
    bytes: [u8; 4],
    click: bool,
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static WORKING: AtomicBool = AtomicBool::new(false);
/// Set when a Valve controller (re)connects: handles opened before that may be dead.
static REOPEN: AtomicBool = AtomicBool::new(false);
static START: Once = Once::new();

/// Makes the worker open the controller's HID interfaces afresh before its next pulse.
pub fn controller_connected() {
    REOPEN.store(true, Ordering::Release);
}

/// Whether the last write to a controller succeeded; callers fall back to rumble while false.
pub fn working() -> bool {
    WORKING.load(Ordering::Acquire)
}

/// Queues a pulse (starts the worker on first use). Returns false when it could not be queued.
pub fn send(side: u8, click: bool, strength: f32) -> bool {
    let Some(bytes) = packet(side, click, strength) else {
        return true;
    };
    START.call_once(|| {
        let (tx, rx) = channel();
        *TX.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        let _ = std::thread::Builder::new().name("GyroAim trackpad haptics".into()).spawn(move || worker(rx));
    });
    TX.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|tx| tx.send(Msg { bytes, click }).is_ok())
}

#[repr(C)]
struct HidDeviceInfo {
    path: *mut c_char,
    vendor_id: u16,
    product_id: u16,
    serial_number: *mut u16,
    release_number: u16,
    manufacturer_string: *mut u16,
    product_string: *mut u16,
    usage_page: u16,
    usage: u16,
    interface_number: i32,
    interface_class: i32,
    interface_subclass: i32,
    interface_protocol: i32,
    bus_type: i32,
    next: *mut HidDeviceInfo,
}

struct HidApi {
    init: unsafe extern "C" fn() -> i32,
    enumerate: unsafe extern "C" fn(u16, u16) -> *mut HidDeviceInfo,
    free_enumeration: unsafe extern "C" fn(*mut HidDeviceInfo),
    open_path: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    write: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> i32,
    close: unsafe extern "C" fn(*mut c_void),
}

fn load_api() -> Option<HidApi> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    unsafe {
        let module = GetModuleHandleW(windows_sys::w!("SDL3.dll"));
        if module.is_null() {
            return None;
        }
        macro_rules! get {
            ($name:literal) => {
                std::mem::transmute(GetProcAddress(module, concat!($name, "\0").as_ptr())?)
            };
        }
        Some(HidApi {
            init: get!("SDL_hid_init"),
            enumerate: get!("SDL_hid_enumerate"),
            free_enumeration: get!("SDL_hid_free_enumeration"),
            open_path: get!("SDL_hid_open_path"),
            write: get!("SDL_hid_write"),
            close: get!("SDL_hid_close"),
        })
    }
}

struct Handle {
    dev: *mut c_void,
    interface: i32,
    pid: u16,
}

/// Opens every interface of the controller that could take the report. The
/// puck's pad slots are interfaces 2..=5 (0 and 1 are keyboard / mouse); the
/// USB cable uses interface 0. Slots with no controller simply ignore writes.
fn open_all(api: &HidApi) -> Vec<Handle> {
    let mut out = Vec::new();
    unsafe {
        let _ = (api.init)();
        for pid in [PID_PUCK, PID_USB] {
            let list = (api.enumerate)(VALVE_VID, pid);
            let mut cur = list;
            while !cur.is_null() {
                let info = &*cur;
                let want = if pid == PID_PUCK { info.interface_number >= 2 } else { info.interface_number == 0 };
                if want && !info.path.is_null() {
                    let dev = (api.open_path)(info.path);
                    if !dev.is_null() {
                        out.push(Handle { dev, interface: info.interface_number, pid });
                    }
                }
                cur = info.next;
            }
            if !list.is_null() {
                (api.free_enumeration)(list);
            }
        }
    }
    out
}

fn close_all(api: &HidApi, handles: &mut Vec<Handle>) {
    for h in handles.drain(..) {
        unsafe { (api.close)(h.dev) };
    }
}

fn worker(rx: Receiver<Msg>) {
    let Some(api) = load_api() else {
        tracing::warn!("GyroAim trackpad haptics unavailable: SDL3 hidapi exports not found; using rumble");
        return;
    };
    let mut handles: Vec<Handle> = Vec::new();
    let mut last_open: Option<Instant> = None;
    let mut last_tick: Option<Instant> = None;
    let mut last_list = String::new();
    let mut reported_ok = false;
    let mut reported_fail = false;
    while let Ok(msg) = rx.recv() {
        // Ticks can pile up faster than the pad can play them; keep the newest every 15 ms.
        if !msg.click {
            if last_tick.is_some_and(|t| t.elapsed() < Duration::from_millis(15)) {
                continue;
            }
            last_tick = Some(Instant::now());
        }
        if REOPEN.swap(false, Ordering::AcqRel) {
            close_all(&api, &mut handles);
            last_open = None;
        }
        if handles.is_empty() && last_open.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
            last_open = Some(Instant::now());
            handles = open_all(&api);
            if handles.is_empty() && !reported_fail {
                reported_fail = true;
                tracing::warn!("GyroAim trackpad haptics: no Steam Controller (28de:1302 / 1304) HID interface could be opened; using rumble");
            } else if !handles.is_empty() {
                let list: Vec<String> = handles.iter().map(|h| format!("{:04x}/if{}", h.pid, h.interface)).collect();
                let list = list.join(", ");
                if list != last_list {
                    tracing::info!(interfaces = %list, "GyroAim trackpad haptics: opened controller HID interfaces");
                    last_list = list;
                }
            }
        }
        let mut wrote = false;
        for h in &handles {
            // hidapi pads short writes to the report length.
            let n = unsafe { (api.write)(h.dev, msg.bytes.as_ptr(), msg.bytes.len()) };
            if n > 0 {
                wrote = true;
            }
        }
        WORKING.store(wrote, Ordering::Release);
        if wrote && !reported_ok {
            reported_ok = true;
            tracing::info!(bytes = ?msg.bytes, "GyroAim trackpad haptics: first haptic report written");
        } else if !wrote && !handles.is_empty() && !reported_fail {
            reported_fail = true;
            tracing::warn!("GyroAim trackpad haptics: writing the haptic report failed on every interface; using rumble");
        }
        if !wrote {
            // Unplugged, most likely: drop the dead handles so the retry above opens new ones.
            close_all(&api, &mut handles);
        }
    }
    close_all(&api, &mut handles);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_match_the_documented_layout() {
        assert_eq!(packet(0, true, 1.0), Some([0x82, 0, 2, 6]));
        assert_eq!(packet(1, false, 1.0), Some([0x82, 1, 1, 2]));
        assert_eq!(packet(2, true, 0.0), None);
        // half strength is 6 dB lower
        assert_eq!(packet(0, true, 0.5).map(|p| p[3] as i8), Some(0));
        // tiny strength is clamped to the -23 dB floor
        assert_eq!(packet(1, false, 0.0001).map(|p| p[3] as i8), Some(-23));
        // sides above 2 are clamped
        assert_eq!(packet(9, false, 1.0).map(|p| p[1]), Some(2));
    }
}

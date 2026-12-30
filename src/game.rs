// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only ECS and UI state inspection for GTA VI Xbox Series build 1.0.2.1.
//! Zero game memory writes; every pointer-chasing read is fault-safe (`peek`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use crate::gyro;
use crate::remap::GameCtx;

/// Title PE `TimeDateStamp` in build 1.0.2.1.
pub const BUILD_TIMESTAMP: u32 = 1_794_606_036;
pub const MIN_IMAGE_SIZE: usize = 0x0ABB_EF50;

pub const ENGINE_TIME_MS: usize = 0x0abb_ef40;
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const EXTRA_PAUSE: usize = 0x0745_3ed0;
const UI_MODAL_MGR: usize = 0x09e2_4df8;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;
const HUD_QUICK_SELECT: u32 = 0x2c79_0e9c;
const HUD_PAUSE_MENU: u32 = 0x01c4_6ad2;
const HUD_SHOP_MENU: u32 = 0x4ce0_2008;

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;

const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_COMP_WEAPON_EQUIP: usize = 0x19;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
const WEAPON_UNARMED: u32 = 0xa271_9263;
/// Every weapon of the game's sniper group in build 1.0.2.1 (hashes from
/// Kerosene's weapon catalog, <https://github.com/ACDevkit/Kerosene>).
const SNIPER_RIFLES: [u32; 23] = [
    0x39e0_c0cd, // weapon_tool_binoculars (scoped like a sniper)
    0xf6f0_83a9, // Fairview FF-50
    0x8115_09a3, //   Island Poacher FF-50
    0x2f82_4957, // Fairview FF-SR
    0xe965_13dc, //   Internal Affairs FF-SR
    0x13a8_dc79, // Fortune & Son Laird 350
    0x0369_e5c7, //   Fincredible
    0x50b8_17d4, //   Hunter's
    0x639c_a278, //   Kingfishers
    0x9d58_7f85, //   Mister Mangrove
    0xb042_ca80, //   Twin's
    0x3db0_3763, // Shrewsbury SM-69
    0x1d01_18bb, //   Firebreak
    0xd1f5_9b29, //   Cruel Huntsman's
    0x7319_6453, //   FIB
    0xf2ab_ae5d, //   Killtelligence
    0xc4e9_d4ed, // Shrewsbury SMS-01
    0x9ba4_3839, //   Gun Nut
    0xf80b_fc1e, //   IAA
    // Base-game names, listed at https://sixstarmods.com/wiki/weapons/
    0x785b_75a9, // weapon_sniper_country
    0xa1af_081f, // weapon_sniper_heavy
    0xfe6c_6c73, // weapon_sniper_hunter
    0x681a_f4ee, // weapon_sniper_service
];
/// Not sniper rifles, but they take the 3-9x scope as well as a red dot, so they
/// count only when the player turns "Scope on Rifles" on.
const SCOPE_RIFLES: [u32; 12] = [
    0xe685_e32f, // Hawk & Little Mediator
    0x0616_263a, //   Mossy Mediator
    0x796a_1f2a, // Hawk & Little Morgan
    0xacbf_3e81, // Hillinger M306
    0xcf33_9c0d, // Hillinger M306 TMR
    0xd685_6f41, //   Black Eagle Import M306 TMR
    0x7708_0f3e, // Wortham W-14
    0x6980_d289, //   Shack Attack W-14
    0x5e50_e4e2, //   Copperheads W-14
    0x5694_b416, // Wortham W-22
    0x0cb1_ac53, //   Kingfishers W-22
    0xdbca_dd80, //   Redneck W-22
];
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;

const VEH_COMP_STRIDE: usize = 0x0abb_dfe4;
const VEH_COMP_MAP: usize = 0x0abb_dff0;
const VEH_COMP_POOLS: usize = 0x0abb_e000;
const VEH_COMP_TAGS: usize = 0x0d;
const VEH_TAGS_BITSET_OFF: u64 = 0x680;
const VEH_TAG_MGR: usize = 0x0856_6280;
const VEH_TAG_WHEELCHAIR: u32 = 0xb9c8_d333;

static TITLE_BASE: AtomicUsize = AtomicUsize::new(0);

/// The game itself says the player is in a vehicle (asked through natives, PengVIn only).
static NATIVE_VEHICLE: AtomicBool = AtomicBool::new(false);

pub fn set_native_vehicle(in_vehicle: bool) {
    NATIVE_VEHICLE.store(in_vehicle, Ordering::Release);
}

pub fn set_title_base(base: usize) {
    TITLE_BASE.store(base, Ordering::Release);
    gyro::set_weapon_detection_ready(base != 0);
}

pub fn title_base() -> usize {
    TITLE_BASE.load(Ordering::Acquire)
}

#[inline]
pub fn ptr_ok(addr: u64) -> bool {
    addr >= 0x1_0000 && addr < 0x0000_7fff_ffff_0000 && (addr & 0x07) == 0
}

#[inline]
fn ptr_ok_u16(addr: u64) -> bool {
    addr >= 0x1_0000 && addr < 0x0000_7fff_ffff_0000 && (addr & 0x01) == 0
}

/// Checks whether the title's mapped image reports a foreground game window
/// and none of the pause, frontend, modal, or radial-wheel overlays are active.
pub fn camera_active() -> bool {
    in_foreground() && !world_blocked()
}

#[cfg(not(pengvin))]
fn in_foreground() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    // SAFETY: queries foreground window into a local u32.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid == std::process::id()
}

#[cfg(pengvin)]
fn in_foreground() -> bool {
    crate::pengvin::window_focused()
}

/// Reads a `T` from game memory without ever faulting: memory the game frees or
/// unmaps between our pointer checks and the read gives `None` instead of
/// crashing the whole process (these reads run on our own background thread,
/// racing the game).
#[inline]
fn peek<T: Copy>(addr: u64) -> Option<T> {
    if !(0x1_0000..0x0000_7fff_ffff_0000).contains(&addr) {
        return None;
    }
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    // SAFETY: `out` has room for a `T`, and is fully written when the copy succeeds.
    unsafe { copy_from_game(addr, out.as_mut_ptr().cast(), size_of::<T>()).then(|| out.assume_init()) }
}

/// Copies `len` bytes of game memory to `out`, or returns `false`; never faults.
#[cfg(not(pengvin))]
unsafe fn copy_from_game(addr: u64, out: *mut u8, len: usize) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut read = 0usize;
    // SAFETY: ReadProcessMemory copies into `out` or fails; it never faults.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const std::ffi::c_void, out.cast(), len, &mut read) };
    ok != 0 && read == len
}

#[cfg(pengvin)]
use crate::pengvin::copy_from_game;

#[inline]
fn peek_ptr(addr: u64) -> Option<u64> {
    peek::<u64>(addr).filter(|&p| ptr_ok(p))
}

/// Reads a value at an offset into the verified title image.
#[inline]
fn image<T: Copy>(base: usize, rva: usize) -> Option<T> {
    peek((base + rva) as u64)
}

pub fn world_blocked() -> bool {
    let base = title_base();
    if base == 0 {
        return false;
    }
    blocked_in(base, weapon_wheel_open_in(base))
}

/// `world_blocked` with the weapon wheel's visibility already read.
fn blocked_in(base: usize, wheel: bool) -> bool {
    if wheel {
        return true;
    }
    let flag = |rva: usize| image::<u8>(base, rva).is_none_or(|b| b != 0);
    if flag(UI_FRONTEND_ACTIVE)
        || flag(USER_PAUSE)
        || flag(MENU_PAUSE)
        || flag(SYS_PAUSE)
        || image::<u64>(base, LOCAL_PLAYER).is_none_or(|p| p == 0)
        || image::<u32>(base, EXTRA_PAUSE).is_none_or(|v| v != 0)
    {
        return true;
    }
    if let Some(modal) = image::<u64>(base, UI_MODAL_MGR).filter(|&m| ptr_ok(m))
        && peek::<u32>(modal + 0x14).is_some_and(|v| v != 0)
    {
        return true;
    }
    if let Some((entries, count)) = hud_table(base) {
        let vis = |hash| hud_comp_visible(base, entries, count, hash).unwrap_or(false);
        if vis(HUD_PAUSE_MENU) || vis(HUD_SHOP_MENU) {
            return true;
        }
    }
    false
}

/// Refreshes global gyro context and returns `(in_driving_seat, blocked)`.
pub fn refresh_context() -> (bool, bool) {
    let base = title_base();
    if base == 0 {
        return (false, false);
    }
    // Read everything first and publish afterwards: the wheel is read once, so
    // it can't be "blocked" and yet not a wheel, and the remap layer gets the
    // whole context in one store.
    let wheel = weapon_wheel_open_in(base);
    let blocked = blocked_in(base, wheel);
    let seat = in_driving_seat_in(base).unwrap_or(false)
        || (NATIVE_VEHICLE.load(Ordering::Acquire) && !vehicle_found_in(base));
    let driving = seat && !blocked;
    let radio = !blocked && radio_open_in(base);
    gyro::set_world_paused(blocked);
    gyro::set_driving_seat(driving);
    let weapon = if blocked { None } else { held_weapon_in(base) };
    gyro::set_weapon_held(weapon.is_some());
    let scoped = crate::config::current().scope_on_rifles;
    gyro::set_sniper_held(weapon.is_some_and(|w| is_sniper(w) || (scoped && SCOPE_RIFLES.contains(&w))));
    gyro::set_game_ctx(GameCtx::from_state(seat, driving, blocked, radio, wheel));
    (driving, blocked)
}

pub fn engine_time_ms() -> u32 {
    let base = title_base();
    if base == 0 {
        return 0;
    }
    image::<u32>(base, ENGINE_TIME_MS).unwrap_or(0)
}

fn hud_table(base: usize) -> Option<(u64, usize)> {
    let mgr = peek_ptr((base + UI_HUD_MGR) as u64)?;
    let entries = peek::<u64>(mgr + 0x20)?;
    let count = usize::from(peek::<u16>(mgr + 0x28)?);
    ((1..=4096).contains(&count) && ptr_ok(entries)).then_some((entries, count))
}

fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> Option<bool> {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + (mid * 16) as u64;
        match peek::<u32>(entry)?.cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let comp = peek_ptr(entry + 8)?;
                return comp_visible(base, comp);
            }
        }
    }
    None
}

/// Visibility of one HUD component (`None` when it is not a standard-state one).
fn comp_visible(base: usize, comp: u64) -> Option<bool> {
    let vtbl = peek_ptr(comp)?;
    if peek::<u64>(vtbl + 0x28)? != (base + HUD_STD_STATE_VFN) as u64 {
        return None;
    }
    if peek::<u8>(comp + 0x3a)? != 2 || peek::<u16>(comp + 0x38)? != 0 {
        return Some(false);
    }
    let vis = peek::<u32>(comp + 0x34)?;
    Some((vis & 2) != 0 || (vis & 1) == 0)
}

static RADIO_HASH: AtomicU32 = AtomicU32::new(0);
static PROBE_HUD: AtomicBool = AtomicBool::new(false);
static HUD_SNAPSHOT: LazyLock<Mutex<HashMap<u32, bool>>> = LazyLock::new(Mutex::default);

/// Applies `radio_hud` / `probe_hud` from `GyroRemap.ini`.
pub fn configure_hud(radio_hash: Option<u32>, probe: bool) {
    let new = radio_hash.unwrap_or(0);
    if RADIO_HASH.swap(new, Ordering::AcqRel) != new {
        tracing::info!(radio_hud = format_args!("{new:#010x}"), "GyroAim radio wheel HUD id set");
    }
    if PROBE_HUD.swap(probe, Ordering::AcqRel) != probe {
        tracing::info!(probe, "GyroAim HUD probe toggled");
        HUD_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

fn weapon_wheel_open_in(base: usize) -> bool {
    hud_table(base)
        .and_then(|(entries, count)| hud_comp_visible(base, entries, count, HUD_QUICK_SELECT))
        .unwrap_or(false)
}

fn radio_open_in(base: usize) -> bool {
    let hash = RADIO_HASH.load(Ordering::Acquire);
    if hash == 0 {
        return false;
    }
    hud_table(base)
        .and_then(|(entries, count)| hud_comp_visible(base, entries, count, hash))
        .unwrap_or(false)
}

/// When `probe_hud` is on, logs every HUD component whose visibility changed
/// since the last call, as `HUD component 0x.... visible=true|false`. Open the
/// radio wheel and look for the id that flips with it.
pub fn probe_hud_changes() {
    if !PROBE_HUD.load(Ordering::Acquire) {
        return;
    }
    let base = title_base();
    let Some((entries, count)) = (base != 0).then(|| hud_table(base)).flatten() else {
        return;
    };
    let mut snap = HUD_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
    for i in 0..count {
        let entry = entries + (i * 16) as u64;
        let (Some(hash), Some(comp)) = (peek::<u32>(entry), peek_ptr(entry + 8)) else {
            continue;
        };
        let Some(vis) = comp_visible(base, comp) else {
            continue;
        };
        if let Some(prev) = snap.insert(hash, vis)
            && prev != vis
        {
            tracing::info!("GyroAim HUD component {hash:#010x} visible={vis}");
        }
    }
}

fn ecs_slot_with_size(ent_idx: usize, stride: usize, map: u64, pools: u64, comp_id: usize) -> Option<(u64, u64)> {
    if ent_idx >= 0x1_0000
        || stride == 0
        || stride > 0x400
        || comp_id >= stride
        || !ptr_ok_u16(map)
        || !ptr_ok(pools)
    {
        return None;
    }
    let slot = peek::<u16>(map + ((ent_idx * stride + comp_id) * 2) as u64)?;
    if slot == 0xffff {
        return None;
    }
    let pool_base = peek::<u64>(pools + (comp_id * 16) as u64)?;
    let elem_size = peek::<u64>(pools + (comp_id * 16 + 8) as u64)?;
    if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
        return None;
    }
    let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
    ptr_ok(comp).then_some((comp, elem_size))
}

fn ped_comp_with_size(base: usize, ped_handle: u32, comp_id: usize) -> Option<(u64, u64)> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    let stride = image::<u32>(base, PED_COMP_STRIDE)? as usize;
    let map = image::<u64>(base, PED_COMP_MAP)?;
    let pools = image::<u64>(base, PED_COMP_POOLS)?;
    ecs_slot_with_size((ped_handle & INVALID_HANDLE_IDX) as usize, stride, map, pools, comp_id)
}

fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    let pool = peek_ptr((base + PED_POOL) as u64).or_else(|| peek_ptr((base + ENTITY_POOL_PED) as u64))?;
    let storage = peek::<u64>(pool)?;
    let elem_size = u64::from(peek::<u32>(pool + 0x08)?);
    let flags_ptr = peek::<u64>(pool + 0x28)?;
    let occ_mask = peek::<u32>(pool + 0x30)?;
    if !ptr_ok(storage) || !ptr_ok(flags_ptr) || occ_mask == 0 || !(1..=0x4_0000).contains(&elem_size) {
        return None;
    }
    let flag = peek::<u32>(flags_ptr + u64::from(idx) * 4)?;
    if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
        return None;
    }
    let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
    (ptr_ok(ped) && peek::<u8>(ped + 0x30)? == ENTITY_TYPE_PED).then_some(ped)
}

fn is_vehicle(veh: u64) -> bool {
    ptr_ok(veh) && peek::<u8>(veh + 0x30) == Some(ENTITY_TYPE_VEHICLE)
}

fn vehicle_ped_is_in(base: usize, player: u64, ped_handle: u32) -> Option<u64> {
    if peek::<u8>(player + 0x30)? != ENTITY_TYPE_PED {
        return None;
    }
    if let Some((comp, _)) = ped_comp_with_size(base, ped_handle, PED_COMP_VEHICLE)
        && let (Some(flags), Some(veh)) = (peek::<u32>(comp + 0x10), peek::<u64>(comp + 0x898))
        && flags & PED_IN_VEHICLE_BIT != 0
        && is_vehicle(veh)
    {
        return Some(veh);
    }
    if let Some((comp, _)) = ped_comp_with_size(base, ped_handle, PED_COMP_VEH_ALT)
        && peek::<u8>(comp + 0xdb2).is_some_and(|b| b & 1 != 0)
        && let Some(veh) = peek::<u64>(comp + 0xda0)
        && is_vehicle(veh)
    {
        return Some(veh);
    }
    None
}

fn is_driver_of(base: usize, veh: u64, player: u64) -> Option<bool> {
    let veh_handle = peek::<u32>(veh + 0x9c)?;
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return Some(false);
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    let reg = (base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE) as u64;
    let stride = peek::<u32>(reg + 0x14)? as usize;
    let comp_slot = usize::from(peek::<u8>(reg + VEH_SEAT_COMP_SLOT_OFF as u64)?);
    if comp_slot == 0xff {
        return Some(false);
    }
    let map = peek::<u64>(reg + 0x20)?;
    let pools = peek::<u64>(reg + 0x30)?;
    let (seat_comp, _) = ecs_slot_with_size(ent_idx, stride, map, pools, comp_slot)?;
    let seat_mgr = seat_comp + 0x40;
    let driver_seat = u64::from(peek::<u8>(seat_mgr)?);
    if driver_seat > 0x0f {
        return Some(false);
    }
    let ped_ref = peek::<u32>(seat_mgr + 0x44 + driver_seat * 4)?;
    Some(ped_from_pool_ref(base, ped_ref) == Some(player))
}

fn is_wheelchair_veh(base: usize, veh: u64) -> Option<bool> {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return Some(false);
    }
    let veh_handle = peek::<u32>(veh + 0x9c)?;
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return Some(false);
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    let stride = image::<u32>(base, VEH_COMP_STRIDE)? as usize;
    let map = image::<u64>(base, VEH_COMP_MAP)?;
    let pools = image::<u64>(base, VEH_COMP_POOLS)?;
    let (comp, elem_size) = ecs_slot_with_size(ent_idx, stride, map, pools, VEH_COMP_TAGS)?;
    let mgr = peek_ptr((base + VEH_TAG_MGR) as u64)?;
    let table = peek::<u64>(mgr + 0x10)?;
    let limit = peek::<i32>(mgr + 0x3c)?;
    if !ptr_ok(table) || limit <= 0 {
        return Some(false);
    }
    let count = peek::<u32>(table + 0x14)?;
    let hashes = peek::<u64>(table + 0x18)?;
    if count == 0 || count > 8192 || !ptr_ok(hashes) {
        return Some(false);
    }
    let max_bits = (limit as u32).min(4096);
    let mut bit = None;
    for i in 0..count {
        if peek::<u32>(hashes + u64::from(i) * 4)? == VEH_TAG_WHEELCHAIR {
            bit = Some(i);
            break;
        }
    }
    let Some(bit) = bit.filter(|&b| b < max_bits) else {
        return Some(false);
    };
    let word_off = VEH_TAGS_BITSET_OFF + u64::from(bit >> 5) * 4;
    if word_off.checked_add(4).is_none_or(|end| end > elem_size) {
        return Some(false);
    }
    let word = peek::<u32>(comp + word_off)?;
    Some((word >> (bit & 31)) & 1 != 0)
}

fn in_driving_seat_in(base: usize) -> Option<bool> {
    let player = peek_ptr((base + LOCAL_PLAYER) as u64)?;
    let handle = peek::<u32>(player + 0x9c)?;
    let Some(veh) = vehicle_ped_is_in(base, player, handle) else {
        return Some(false);
    };
    // Wheelchairs count as passenger seats; if that can't be read, assume not.
    Some(is_driver_of(base, veh, player)? && !is_wheelchair_veh(base, veh).unwrap_or(false))
}

/// Whether the vehicle the player is in could be found in memory. When the game
/// says there is one but its seats can't be read, the player counts as the
/// driver, so that braking with L2 is never mistaken for aiming.
fn vehicle_found_in(base: usize) -> bool {
    let find = || {
        let player = peek_ptr((base + LOCAL_PLAYER) as u64)?;
        let veh = vehicle_ped_is_in(base, player, peek::<u32>(player + 0x9c)?)?;
        is_driver_of(base, veh, player)
    };
    find().is_some()
}

fn is_sniper(weapon: u32) -> bool {
    SNIPER_RIFLES.contains(&weapon)
}

/// Hash of the weapon in the player's hands; `None` when unarmed or unreadable.
fn held_weapon_in(base: usize) -> Option<u32> {
    weapon_probe(base).ok()
}

fn weapon_probe(base: usize) -> Result<u32, &'static str> {
    let player = peek_ptr((base + LOCAL_PLAYER) as u64).ok_or("no player")?;
    if peek::<u8>(player + 0x30).ok_or("no entity type")? != ENTITY_TYPE_PED {
        return Err("player is not a ped");
    }
    let ped_handle = peek::<u32>(player + 0x9c).ok_or("no ped handle")?;
    let (comp, elem_size) = ped_comp_with_size(base, ped_handle, PED_COMP_WEAPON_EQUIP).ok_or("no weapon component")?;
    if elem_size < 0x98 {
        return Err("weapon component too small");
    }
    let slot = peek_ptr(comp + 0x90).ok_or("no weapon slot")?;
    let obj = peek_ptr(slot + 0x20).ok_or("no weapon object")?;
    let item = peek_ptr(obj + 0x28).ok_or("no weapon item")?;
    let hash = peek::<u32>(item + 0x20).ok_or("no weapon hash")?;
    if hash == 0 || hash == WEAPON_UNARMED {
        return Err("unarmed");
    }
    let unarmed_flag = peek_ptr(item + 0x10)
        .and_then(|cwi| peek::<u8>(cwi + 0x351))
        .is_some_and(|b| b & 0x80 != 0);
    if unarmed_flag && !is_sniper(hash) { Err("unarmed flag") } else { Ok(hash) }
}

#[cfg(all(test, not(pengvin)))]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    #[test]
    fn peek_reads_live_memory_and_survives_freed_memory() {
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            assert!(!page.is_null());
            page.cast::<u64>().write(0x1234_5678_9abc_def0);
            let addr = page as u64;
            assert_eq!(peek::<u64>(addr), Some(0x1234_5678_9abc_def0));
            VirtualFree(page, 0, MEM_RELEASE);
            // A raw read here would crash the game; peek just reports failure.
            assert_eq!(peek::<u64>(addr), None);
            assert_eq!(peek::<u8>(0), None);
        }
    }
}

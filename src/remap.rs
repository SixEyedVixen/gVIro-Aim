// SPDX-License-Identifier: GPL-3.0-or-later
//! Context-aware button remapping for controllers whose extra inputs (grips,
//! trackpads, misc buttons) never reach the game over XInput, e.g. the 2026
//! Steam Controller when Steam Input is not running.
//!
//! `sdl.rs` publishes the raw SDL3 gamepad button / touchpad state here, and
//! the `XInputGetState` detour in `steering.rs` calls [`apply`] to OR the
//! mapped Xbox buttons into the state the game reads. The context (on foot,
//! driving, menu / pause / wheel open) comes from `game.rs`.
//!
//! Rules live in `GyroRemap.ini` beside the DLL (see `GyroRemap.ini.example`):
//!
//! ```text
//! shift = btn17                # optional "mode shift" button (held)
//! driving.btn16 = LB           # while driving: grip btn16 presses LB
//! foot.btn16 = X
//! shift+foot.btn18 = RS        # while `shift` is held, on foot
//! any.touch0 = RS              # left/first touchpad touched -> RS, always
//! any.btn20 = NONE             # hide the touchpad click (SDL button 20 = View) from the game
//! foot.btn20 = NONE+Y          # ...and make it press Y while on foot
//! ```
//!
//! VODKA reads pads through SDL3 on its own thread, so `sdl.rs` hooks
//! `SDL_GetGamepadButton` / `SDL_GetGamepadAxis` and answers VODKA's reads
//! through [`sdl_button`] / [`sdl_axis`]. The `XInputGetState` path ([`apply`])
//! stays for setups where the game really reads XInput.
//!
//! Rules are additive: they OR into the real controller state. A `NONE`
//! target additionally hides the source button from the title (see below). A rule without `shift+` applies only while the shift
//! button is NOT held, so the shift button works like a Steam Input mode shift.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

mod edit;
pub mod pages;

pub const XI_UP: u16 = 0x0001;
pub const XI_DOWN: u16 = 0x0002;
pub const XI_LEFT: u16 = 0x0004;
pub const XI_RIGHT: u16 = 0x0008;
pub const XI_START: u16 = 0x0010;
pub const XI_BACK: u16 = 0x0020;
pub const XI_LS: u16 = 0x0040;
pub const XI_RS: u16 = 0x0080;
pub const XI_LB: u16 = 0x0100;
pub const XI_RB: u16 = 0x0200;
pub const XI_A: u16 = 0x1000;
pub const XI_B: u16 = 0x2000;
pub const XI_X: u16 = 0x4000;
pub const XI_Y: u16 = 0x8000;

/// SDL gamepad buttons beyond this index are not tracked (SDL3 has 26).
pub const MAX_SDL_BUTTONS: u32 = 32;
/// Touchpads tracked (one bit each).
pub const MAX_TOUCHPADS: u32 = 8;

/// SDL buttons of the trackpad clicks: touchpad 0 (left) and touchpad 1 (right).
const LEFT_PAD_CLICK: u8 = 20;
const RIGHT_PAD_CLICK: u8 = 21;

static SDL_BUTTONS: AtomicU32 = AtomicU32::new(0);
static SDL_TOUCH: AtomicU32 = AtomicU32::new(0);
/// Last finger position per touchpad, normalised 0..=1 with (0, 0) top-left.
static TOUCH_XY: LazyLock<Mutex<[(f32, f32); MAX_TOUCHPADS as usize]>> =
    LazyLock::new(|| Mutex::new([(0.5, 0.5); MAX_TOUCHPADS as usize]));

/// Bit n = the position of touchpad n now comes from another finger than last tick.
static TOUCH_SWITCHED: AtomicU32 = AtomicU32::new(0);

/// Called by the SDL poll thread every tick with the OR of all pads. `switched`
/// marks touchpads whose position jumped to another finger, which is not movement.
pub fn publish_sdl(buttons: u32, touch: u32, xy: [(f32, f32); MAX_TOUCHPADS as usize], switched: u32) {
    SDL_BUTTONS.store(buttons, Ordering::Release);
    SDL_TOUCH.store(touch, Ordering::Release);
    let (smooth_ms, dead) = {
        let cfg = CONFIG.read().unwrap_or_else(|e| e.into_inner());
        (cfg.smooth_ms, cfg.deadzone)
    };
    TOUCH_SWITCHED.store(switched, Ordering::Release);
    let mut filter = FILTER.lock().unwrap_or_else(|e| e.into_inner());
    forget_positions(&mut filter.pos, switched);
    let filtered = filter_touch(&mut filter, smooth_ms, dead, touch, xy, Instant::now());
    drop(filter);
    *TOUCH_XY.lock().unwrap_or_else(|e| e.into_inner()) = filtered;
}

/// Clears the remembered position of every touchpad in `pads`, so the next one starts afresh.
fn forget_positions(pos: &mut [Option<(f32, f32)>; MAX_TOUCHPADS as usize], pads: u32) {
    for (n, p) in pos.iter_mut().enumerate() {
        if pads & (1 << n) != 0 {
            *p = None;
        }
    }
}

struct FilterState {
    pos: [Option<(f32, f32)>; MAX_TOUCHPADS as usize],
    last: Option<Instant>,
}

static FILTER: Mutex<FilterState> = Mutex::new(FilterState { pos: [None; MAX_TOUCHPADS as usize], last: None });

/// Removes jitter from the raw finger positions: a deadzone swallows
/// movements smaller than `dead` (fraction of the pad), then an exponential
/// smoother with time constant `smooth_ms` evens out what is left. The
/// position snaps to the finger on first contact, so there is no lag when you
/// touch down. Untouched pads pass through unchanged.
fn filter_touch(
    st: &mut FilterState,
    smooth_ms: f32,
    dead: f32,
    touch: u32,
    raw: [(f32, f32); MAX_TOUCHPADS as usize],
    now: Instant,
) -> [(f32, f32); MAX_TOUCHPADS as usize] {
    let dt = st.last.map_or(0.004, |l| now.saturating_duration_since(l).as_secs_f32()).clamp(0.0005, 0.05);
    st.last = Some(now);
    let alpha = if smooth_ms <= 0.0 { 1.0 } else { 1.0 - (-dt * 1000.0 / smooth_ms).exp() };
    let mut out = raw;
    for n in 0..MAX_TOUCHPADS as usize {
        if touch & (1 << n) == 0 {
            st.pos[n] = None;
            continue;
        }
        let Some(p) = st.pos[n] else {
            st.pos[n] = Some(raw[n]);
            continue;
        };
        let (dx, dy) = (raw[n].0 - p.0, raw[n].1 - p.1);
        let len = dx.hypot(dy);
        let (tx, ty) = if dead <= 0.0 {
            raw[n]
        } else if len <= dead || len == 0.0 {
            p
        } else {
            let k = (len - dead) / len;
            (p.0 + dx * k, p.1 + dy * k)
        };
        let np = if alpha >= 1.0 { (tx, ty) } else { (p.0 + (tx - p.0) * alpha, p.1 + (ty - p.1) * alpha) };
        st.pos[n] = Some(np);
        out[n] = np;
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctx {
    Foot,
    Driving,
    /// The radio wheel is up (needs `radio_hud = 0x...` in the ini).
    Radio,
    /// The weapon wheel is up (it is also `blocked`, but this wins).
    Wheel,
    /// Pause / frontend / modal / radial weapon wheel (anything `world_blocked`).
    Menu,
    /// The game can't be read (yet, or not this build): only `any` rules apply.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtxMatch {
    Any,
    /// One or more contexts joined with `+` in the ini (e.g. `driving+radio`); bit = `Ctx` as u8.
    Set(u8),
}

fn ctx_bit(c: Ctx) -> u8 {
    1 << (c as u8)
}

impl CtxMatch {
    fn matches(self, ctx: Ctx) -> bool {
        match self {
            CtxMatch::Any => true,
            CtxMatch::Set(m) => m & ctx_bit(ctx) != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Btn(u8),
    Touch(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub buttons: u16,
    pub lt: bool,
    pub rt: bool,
    /// Drive the left / right stick from a touchpad's finger position (SDL path only).
    pub lstick: bool,
    pub rstick: bool,
    /// Send the touchpad's finger movement to the game as real mouse movement.
    pub mouse: bool,
    /// Real mouse buttons: bit 0 left, 1 right, 2 middle (`LMB` / `RMB` / `MMB`).
    pub mbuttons: u8,
    /// Keyboard keys held (bit = index into `KEYS`).
    pub keys: u128,
    /// Touchpad finger position drives W/A/S/D (or the arrow keys): see `KEYS`.
    pub wasd: bool,
    pub arrows: bool,
}

/// Keyboard keys a rule can press: `(ini name, scancode, extended)`. Keys are sent
/// as hardware scancodes (like a real keyboard), so games that read raw input see them.
const KEYS: &[(&str, u16, bool)] = &[
    ("A", 30, false), ("B", 48, false), ("C", 46, false), ("D", 32, false), ("E", 18, false), ("F", 33, false),
    ("G", 34, false), ("H", 35, false), ("I", 23, false), ("J", 36, false), ("K", 37, false), ("L", 38, false),
    ("M", 50, false), ("N", 49, false), ("O", 24, false), ("P", 25, false), ("Q", 16, false), ("R", 19, false),
    ("S", 31, false), ("T", 20, false), ("U", 22, false), ("V", 47, false), ("W", 17, false), ("X", 45, false),
    ("Y", 21, false), ("Z", 44, false),
    ("1", 2, false), ("2", 3, false), ("3", 4, false), ("4", 5, false), ("5", 6, false), ("6", 7, false),
    ("7", 8, false), ("8", 9, false), ("9", 10, false), ("0", 11, false),
    ("SPACE", 57, false), ("SHIFT", 42, false), ("CTRL", 29, false), ("ALT", 56, false), ("TAB", 15, false),
    ("ESC", 1, false), ("ENTER", 28, false),
    ("F1", 59, false), ("F2", 60, false), ("F3", 61, false), ("F4", 62, false), ("F5", 63, false), ("F6", 64, false),
    ("F7", 65, false), ("F8", 66, false), ("F9", 67, false), ("F10", 68, false), ("F11", 87, false), ("F12", 88, false),
    ("UP", 72, true), ("LEFT", 75, true), ("RIGHT", 77, true), ("DOWN", 80, true),
];

fn key_index(name: &str) -> Option<usize> {
    KEYS.iter().position(|(n, _, _)| *n == name)
}

fn key_bit(name: &str) -> u128 {
    key_index(name).map_or(0, |i| 1u128 << i)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rule {
    ctx: CtxMatch,
    shifted: bool,
    source: Source,
    target: Target,
    /// `NONE`: hide the source button from the title while the rule applies.
    suppress: bool,
    /// `tap:` prefix: press for `tap_ms` on each new press instead of while held.
    tap: bool,
    /// `toggle:` prefix: each press flips the target on / off (held until flipped back).
    toggle: bool,
    /// `toggle(btnN):` extra source that always switches the toggle off.
    off: Option<Source>,
}

/// What the rules do right now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Eval {
    pub target: Target,
    /// Bit n = SDL button n is hidden from the title.
    pub suppress_sdl: u32,
    /// Stick positions (-1..=1, y down) taken from a touchpad finger.
    pub left: Option<(f32, f32)>,
    pub right: Option<(f32, f32)>,
    /// Bit n = touchpad n is currently in mouse mode (rule matched, finger down).
    pub mouse_pads: u32,
    /// Bit n = touchpad n's own click (or touch) is what holds a mouse button.
    pub click_pads: u32,
    /// Bit n = touchpad n currently drives a stick.
    pub stick_pads: u32,
}

impl Eval {
    /// While the settings overlay is open nothing is injected, but hidden buttons stay hidden.
    fn hidden_only(self) -> Self {
        Self { suppress_sdl: self.suppress_sdl, ..Self::default() }
    }
}

/// What the game is doing right now, as `game.rs` reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameCtx {
    pub driving: bool,
    /// Pause / frontend / modal / weapon wheel (anything `world_blocked`).
    pub blocked: bool,
    pub radio: bool,
    pub wheel: bool,
    /// The game's state has not been read, so none of the above means anything.
    pub unknown: bool,
}

/// `mouse_sensitivity` etc. in `GyroRemap.ini`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseCfg {
    /// Pixels moved by sliding a finger across the whole pad, per 1.0 of sensitivity.
    pub sens_x: f32,
    pub sens_y: f32,
    pub invert_y: bool,
}

impl Default for MouseCfg {
    fn default() -> Self {
        Self { sens_x: 1.0, sens_y: 1.0, invert_y: false }
    }
}

/// Pixels for a full-width swipe at sensitivity 1.0.
const MOUSE_PX_PER_PAD: f32 = 1200.0;

impl GameCtx {
    pub const UNKNOWN: Self = Self { driving: false, blocked: false, radio: false, wheel: false, unknown: true };

    pub const fn to_bits(self) -> u8 {
        self.driving as u8
            | (self.blocked as u8) << 1
            | (self.radio as u8) << 2
            | (self.wheel as u8) << 3
            | (self.unknown as u8) << 4
    }

    pub const fn from_bits(b: u8) -> Self {
        Self {
            driving: b & 1 != 0,
            blocked: b & 2 != 0,
            radio: b & 4 != 0,
            wheel: b & 8 != 0,
            unknown: b & 16 != 0,
        }
    }

    /// Builds the context from the raw game state. `seat` is "in the driver
    /// seat", read even while the wheel has the game blocked. In this build the
    /// radio wheel is the same HUD component as the weapon wheel, so a wheel that
    /// opens while you are in the driver seat counts as the radio wheel
    /// (`radio` set, `wheel` and `blocked` cleared). A separately detected radio
    /// (`radio_hud`) is honoured too.
    pub fn from_state(seat: bool, driving: bool, paused: bool, radio_hud: bool, wheel_hud: bool) -> Self {
        let radio_by_seat = wheel_hud && seat;
        GameCtx {
            driving,
            blocked: paused && !radio_by_seat,
            radio: radio_hud || radio_by_seat,
            wheel: wheel_hud && !radio_by_seat,
            unknown: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RemapConfig {
    radio_hud: Option<u32>,
    probe_hud: bool,
    mouse: MouseCfg,
    /// `mouse_scale.<contexts> = 0.4`: multiplies the mouse sensitivity in those contexts (last match wins).
    mouse_scales: Vec<(CtxMatch, f32)>,
    tap_ms: u32,
    /// Jitter filter for trackpad positions (see `filter_touch`).
    smooth_ms: f32,
    deadzone: f32,
    /// Rumble strengths 0..=1 (0 = off), see `haptic_update`.
    haptic_click: f32,
    haptic_click_ms: u32,
    haptic_slide: f32,
    haptic_step: f32,
    /// 0 = trackpad actuators (falls back to rumble), 1 = rumble only, 2 = both.
    haptic_mode: u8,
    /// How far from the pad centre (0..1) a finger must be to press W/A/S/D.
    wasd_deadzone: f32,
    /// Mouse click steadying (see `click_step`).
    click_hold_ms: u32,
    click_drag: f32,
    click_settle_ms: u32,
    /// Bit n = SDL button n gives click feedback when it has an action.
    haptic_buttons: u32,
    shift: Option<Source>,
    rules: Vec<Rule>,
}

impl RemapConfig {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
    pub fn len(&self) -> usize {
        self.rules.len()
    }
}

pub fn context(g: GameCtx) -> Ctx {
    if g.unknown {
        Ctx::Unknown
    } else if g.wheel {
        Ctx::Wheel
    } else if g.blocked {
        Ctx::Menu
    } else if g.radio {
        Ctx::Radio
    } else if g.driving {
        Ctx::Driving
    } else {
        Ctx::Foot
    }
}

/// `driving+radio`, `any`, ...: Err carries the unknown name.
fn parse_ctx(raw: &str) -> Result<CtxMatch, String> {
    let mut mask = 0u8;
    let mut any = false;
    for name in raw.split('+') {
        match name.trim() {
            "any" => any = true,
            "foot" => mask |= ctx_bit(Ctx::Foot),
            "driving" => mask |= ctx_bit(Ctx::Driving),
            "radio" => mask |= ctx_bit(Ctx::Radio),
            "wheel" => mask |= ctx_bit(Ctx::Wheel),
            "menu" => mask |= ctx_bit(Ctx::Menu),
            other => return Err(other.to_string()),
        }
    }
    Ok(if any { CtxMatch::Any } else { CtxMatch::Set(mask) })
}

fn parse_source(raw: &str) -> Option<Source> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(n) = s.strip_prefix("btn") {
        return n.parse::<u8>().ok().filter(|&n| u32::from(n) < MAX_SDL_BUTTONS).map(Source::Btn);
    }
    if let Some(n) = s.strip_prefix("touch") {
        return n.parse::<u8>().ok().filter(|&n| u32::from(n) < MAX_TOUCHPADS).map(Source::Touch);
    }
    None
}

fn parse_target(raw: &str) -> Option<(Target, bool)> {
    let mut t = Target::default();
    let mut suppress = false;
    for part in raw.split('+') {
        match part.trim().to_ascii_uppercase().as_str() {
            "NONE" | "OFF" => suppress = true,
            "UP" => t.buttons |= XI_UP,
            "DOWN" => t.buttons |= XI_DOWN,
            "LEFT" => t.buttons |= XI_LEFT,
            "RIGHT" => t.buttons |= XI_RIGHT,
            "START" | "MENU" => t.buttons |= XI_START,
            "BACK" | "VIEW" => t.buttons |= XI_BACK,
            "LS" | "L3" => t.buttons |= XI_LS,
            "RS" | "R3" => t.buttons |= XI_RS,
            "LB" | "L1" => t.buttons |= XI_LB,
            "RB" | "R1" => t.buttons |= XI_RB,
            "A" => t.buttons |= XI_A,
            "B" => t.buttons |= XI_B,
            "X" => t.buttons |= XI_X,
            "Y" => t.buttons |= XI_Y,
            "WASD" => t.wasd = true,
            "ARROWS" => t.arrows = true,
            k if k.starts_with("KEY_") && key_index(&k[4..]).is_some() => t.keys |= key_bit(&k[4..]),
            "LSTICK" => t.lstick = true,
            "RSTICK" => t.rstick = true,
            "MOUSE" => t.mouse = true,
            "LMB" | "MOUSE1" => t.mbuttons |= 1,
            "RMB" | "MOUSE2" => t.mbuttons |= 2,
            "MMB" | "MOUSE3" => t.mbuttons |= 4,
            "LT" | "L2" => t.lt = true,
            "RT" | "R2" => t.rt = true,
            _ => return None,
        }
    }
    (t != Target::default() || suppress).then_some((t, suppress))
}

/// Parses `GyroRemap.ini`. Returns the config and one warning per bad line.
pub fn parse(text: &str) -> (RemapConfig, Vec<String>) {
    let mut cfg = RemapConfig {
        smooth_ms: 15.0,
        deadzone: 0.003,
        haptic_click: 0.6,
        haptic_click_ms: 40,
        haptic_slide: 0.15,
        haptic_step: 0.05,
        haptic_mode: 0,
        wasd_deadzone: 0.35,
        click_hold_ms: 50,
        click_drag: 0.04,
        click_settle_ms: 80,
        haptic_buttons: (1 << 20) | (1 << 21),
        ..RemapConfig::default()
    };
    let mut warnings = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            warnings.push(format!("line {}: expected key = value", n + 1));
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = val.trim();
        if key == "radio_hud" {
            let hex = val.trim_start_matches("0x").trim_start_matches("0X");
            match u32::from_str_radix(hex, 16).ok().filter(|&h| h != 0) {
                Some(h) => cfg.radio_hud = Some(h),
                None => warnings.push(format!("line {}: radio_hud must be a hex id like 0x1a2b3c4d", n + 1)),
            }
            continue;
        }
        if key == "probe_hud" {
            cfg.probe_hud = matches!(val.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
            continue;
        }
        if matches!(key.as_str(), "mouse_sensitivity" | "mouse_sensitivity_x" | "mouse_sensitivity_y") {
            match val.parse::<f32>().ok().filter(|v| v.is_finite() && (0.01..=50.0).contains(v)) {
                Some(v) => {
                    if key != "mouse_sensitivity_y" {
                        cfg.mouse.sens_x = v;
                    }
                    if key != "mouse_sensitivity_x" {
                        cfg.mouse.sens_y = v;
                    }
                }
                None => warnings.push(format!("line {}: {key} must be a number from 0.01 to 50", n + 1)),
            }
            continue;
        }
        if key == "trackpad_smoothing_ms" {
            match val.parse::<f32>().ok().filter(|v| (0.0..=200.0).contains(v)) {
                Some(v) => cfg.smooth_ms = v,
                None => warnings.push(format!("line {}: trackpad_smoothing_ms must be 0 to 200", n + 1)),
            }
            continue;
        }
        if key == "trackpad_deadzone" {
            match val.parse::<f32>().ok().filter(|v| (0.0..=0.1).contains(v)) {
                Some(v) => cfg.deadzone = v,
                None => warnings.push(format!("line {}: trackpad_deadzone must be 0 to 0.1", n + 1)),
            }
            continue;
        }
        if matches!(key.as_str(), "haptic_click" | "haptic_slide") {
            match val.parse::<f32>().ok().filter(|v| (0.0..=1.0).contains(v)) {
                Some(v) if key == "haptic_click" => cfg.haptic_click = v,
                Some(v) => cfg.haptic_slide = v,
                None => warnings.push(format!("line {}: {key} must be 0 (off) to 1", n + 1)),
            }
            continue;
        }
        if matches!(key.as_str(), "mouse_click_hold_ms" | "mouse_click_settle_ms") {
            match val.parse::<u32>().ok().filter(|v| *v <= 500) {
                Some(v) if key == "mouse_click_hold_ms" => cfg.click_hold_ms = v,
                Some(v) => cfg.click_settle_ms = v,
                None => warnings.push(format!("line {}: {key} must be 0 to 500", n + 1)),
            }
            continue;
        }
        if key == "mouse_click_drag" {
            match val.parse::<f32>().ok().filter(|v| (0.0..=0.5).contains(v)) {
                Some(v) => cfg.click_drag = v,
                None => warnings.push(format!("line {}: mouse_click_drag must be 0 (off) to 0.5", n + 1)),
            }
            continue;
        }
        if key == "wasd_deadzone" {
            match val.parse::<f32>().ok().filter(|v| (0.05..=0.95).contains(v)) {
                Some(v) => cfg.wasd_deadzone = v,
                None => warnings.push(format!("line {}: wasd_deadzone must be 0.05 to 0.95", n + 1)),
            }
            continue;
        }
        if key == "haptic_mode" {
            match val.to_ascii_lowercase().as_str() {
                "trackpad" => cfg.haptic_mode = 0,
                "rumble" => cfg.haptic_mode = 1,
                "both" => cfg.haptic_mode = 2,
                _ => warnings.push(format!("line {}: haptic_mode must be trackpad, rumble or both", n + 1)),
            }
            continue;
        }
        if key == "haptic_click_ms" {
            match val.parse::<u32>().ok().filter(|v| (5..=500).contains(v)) {
                Some(v) => cfg.haptic_click_ms = v,
                None => warnings.push(format!("line {}: haptic_click_ms must be 5 to 500", n + 1)),
            }
            continue;
        }
        if key == "haptic_slide_step" {
            match val.parse::<f32>().ok().filter(|v| (0.005..=0.5).contains(v)) {
                Some(v) => cfg.haptic_step = v,
                None => warnings.push(format!("line {}: haptic_slide_step must be 0.005 to 0.5", n + 1)),
            }
            continue;
        }
        if key == "haptic_buttons" {
            let mut mask = 0u32;
            let mut ok = true;
            for part in val.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                match parse_source(part) {
                    Some(Source::Btn(b)) => mask |= 1u32 << b,
                    _ => ok = false,
                }
            }
            if ok {
                cfg.haptic_buttons = mask;
            } else {
                warnings.push(format!("line {}: haptic_buttons must be a list like btn20, btn21", n + 1));
            }
            continue;
        }
        if let Some(ctxs) = key.strip_prefix("mouse_scale.") {
            match (parse_ctx(ctxs), val.parse::<f32>().ok().filter(|v| v.is_finite() && (0.0..=20.0).contains(v))) {
                (Ok(c), Some(v)) => cfg.mouse_scales.push((c, v)),
                (Err(other), _) => warnings.push(format!("line {}: unknown context '{other}' in {key}", n + 1)),
                (_, None) => warnings.push(format!("line {}: {key} must be a number from 0 to 20 (1 = unchanged)", n + 1)),
            }
            continue;
        }
        if key == "tap_ms" {
            match val.parse::<u32>().ok().filter(|v| (10..=1000).contains(v)) {
                Some(v) => cfg.tap_ms = v,
                None => warnings.push(format!("line {}: tap_ms must be 10 to 1000", n + 1)),
            }
            continue;
        }
        if key == "mouse_invert_y" {
            cfg.mouse.invert_y = matches!(val.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
            continue;
        }
        if key == "shift" {
            match parse_source(val) {
                Some(s) => cfg.shift = Some(s),
                None => warnings.push(format!("line {}: bad shift source '{val}'", n + 1)),
            }
            continue;
        }
        let (shifted, rest) = match key.strip_prefix("shift+") {
            Some(r) => (true, r),
            None => (false, key.as_str()),
        };
        let Some((ctx, src)) = rest.split_once('.') else {
            warnings.push(format!("line {}: key must look like [shift+]<ctx>.<source>", n + 1));
            continue;
        };
        let ctx = match parse_ctx(ctx) {
            Ok(c) => c,
            Err(other) => {
                warnings.push(format!("line {}: unknown context '{other}' (any|foot|driving|radio|wheel|menu, join with +)", n + 1));
                continue;
            }
        };
        let lower = val.to_ascii_lowercase();
        let (mut tap, mut toggle, mut off, mut val) = (false, false, None, val);
        if lower.starts_with("tap:") {
            tap = true;
            val = val[4..].trim();
        } else if lower.starts_with("toggle") {
            let after = &lower[6..];
            let (src, skip) = if let Some(inner) = after.strip_prefix('(') {
                match inner.split_once("):") {
                    Some((src, _)) => (Some(src.trim().to_string()), 6 + 1 + src.len() + 2),
                    None => (None, 0),
                }
            } else if after.starts_with(':') {
                (Some(String::new()), 7)
            } else {
                (None, 0)
            };
            let Some(src) = src else {
                warnings.push(format!("line {}: toggle needs the form toggle:TARGET or toggle(btnN):TARGET", n + 1));
                continue;
            };
            if !src.is_empty() {
                match parse_source(&src) {
                    Some(o) => off = Some(o),
                    None => {
                        warnings.push(format!("line {}: bad toggle-off source '{src}'", n + 1));
                        continue;
                    }
                }
            }
            toggle = true;
            val = val[skip..].trim();
        }
        let (Some(source), Some((target, suppress))) = (parse_source(src), parse_target(val)) else {
            warnings.push(format!("line {}: bad source '{src}' or target '{val}'", n + 1));
            continue;
        };
        if (target.wasd || target.arrows) && !matches!(source, Source::Touch(_)) {
            warnings.push(format!("line {}: WASD / ARROWS need a touchN source", n + 1));
            continue;
        }
        if (target.lstick || target.rstick) && !matches!(source, Source::Touch(_)) {
            warnings.push(format!("line {}: LSTICK / RSTICK need a touchN source", n + 1));
            continue;
        }
        if target.mouse && !matches!(source, Source::Touch(_)) {
            warnings.push(format!("line {}: MOUSE needs a touchN source", n + 1));
            continue;
        }
        if suppress && !matches!(source, Source::Btn(_)) {
            warnings.push(format!("line {}: NONE only works on btnN sources", n + 1));
            continue;
        }
        if (tap || toggle) && (target.lstick || target.rstick || target.mouse || target.wasd || target.arrows || cfg.rules.len() >= 64) {
            warnings.push(format!("line {}: tap: / toggle: work on buttons and triggers only (and the first 64 rules)", n + 1));
            continue;
        }
        cfg.rules.push(Rule { ctx, shifted, source, target, suppress, tap, toggle, off });
    }
    (cfg, warnings)
}

fn pressed(source: Source, buttons: u32, touch: u32) -> bool {
    match source {
        Source::Btn(n) => buttons & (1u32 << n) != 0,
        Source::Touch(n) => touch & (1u32 << n) != 0,
    }
}

/// Pure core: the extra Xbox inputs to OR in, plus the SDL buttons to hide.
/// `foot` / `driving` rules never fire while a menu is open. A suppress
/// (`NONE`) rule applies whenever its context and shift layer are active,
/// whether or not the button is held.
pub fn evaluate(cfg: &RemapConfig, ctx: Ctx, sdl_buttons: u32, sdl_touch: u32) -> Eval {
    evaluate_xy(cfg, ctx, sdl_buttons, sdl_touch, &[(0.5, 0.5); MAX_TOUCHPADS as usize])
}

/// A touchpad position as a stick: centre is 0, the pad's edge is 1 (a
/// round pad's rim, clamped to the unit circle), and y grows downward like SDL's axes.
fn pad_to_stick((x, y): (f32, f32)) -> (f32, f32) {
    let (dx, dy) = ((x - 0.5) * 2.0, (y - 0.5) * 2.0);
    let len = dx.hypot(dy);
    if len > 1.0 { (dx / len, dy / len) } else { (dx, dy) }
}

fn axis_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

pub fn evaluate_xy(
    cfg: &RemapConfig,
    ctx: Ctx,
    sdl_buttons: u32,
    sdl_touch: u32,
    xy: &[(f32, f32); MAX_TOUCHPADS as usize],
) -> Eval {
    let shift_held = cfg.shift.is_some_and(|s| pressed(s, sdl_buttons, sdl_touch));
    let mut out = Eval::default();
    let taps = TAP_ACTIVE.load(Ordering::Acquire);
    for (idx, rule) in cfg.rules.iter().enumerate() {
        let ctx_ok = rule.ctx.matches(ctx);
        if !ctx_ok || rule.shifted != shift_held {
            continue;
        }
        if rule.suppress && let Source::Btn(n) = rule.source {
            out.suppress_sdl |= 1u32 << n;
        }
        let on = if rule.tap || rule.toggle { idx < 64 && taps & (1u64 << idx) != 0 } else { pressed(rule.source, sdl_buttons, sdl_touch) };
        if on {
            out.target.buttons |= rule.target.buttons;
            out.target.lt |= rule.target.lt;
            out.target.rt |= rule.target.rt;
            out.target.lstick |= rule.target.lstick;
            out.target.rstick |= rule.target.rstick;
            out.target.mouse |= rule.target.mouse;
            out.target.mbuttons |= rule.target.mbuttons;
            out.target.keys |= rule.target.keys;
            if rule.target.mbuttons != 0 {
                out.click_pads |= match rule.source {
                    Source::Btn(LEFT_PAD_CLICK) => 1,
                    Source::Btn(RIGHT_PAD_CLICK) => 1 << 1,
                    Source::Btn(_) => 0,
                    Source::Touch(n) => 1u32 << n,
                };
            }
            if let Source::Touch(n) = rule.source {
                if rule.target.mouse {
                    out.mouse_pads |= 1u32 << n;
                }
                if rule.target.lstick || rule.target.rstick || rule.target.wasd || rule.target.arrows {
                    out.stick_pads |= 1u32 << n;
                }
                let stick = pad_to_stick(xy[usize::from(n)]);
                if rule.target.wasd || rule.target.arrows {
                    let dz = cfg.wasd_deadzone;
                    let (up, down, left, right) = if rule.target.wasd { ("W", "S", "A", "D") } else { ("UP", "DOWN", "LEFT", "RIGHT") };
                    if stick.1 < -dz {
                        out.target.keys |= key_bit(up);
                    }
                    if stick.1 > dz {
                        out.target.keys |= key_bit(down);
                    }
                    if stick.0 < -dz {
                        out.target.keys |= key_bit(left);
                    }
                    if stick.0 > dz {
                        out.target.keys |= key_bit(right);
                    }
                }
                if rule.target.lstick {
                    out.left = Some(stick);
                }
                if rule.target.rstick {
                    out.right = Some(stick);
                }
            }
        }
    }
    out
}

static CONFIG: LazyLock<RwLock<RemapConfig>> = LazyLock::new(RwLock::default);
/// The rules file, once it has been loaded.
static RULES_PATH: OnceLock<PathBuf> = OnceLock::new();
static LOADED_MTIME: LazyLock<RwLock<Option<SystemTime>>> = LazyLock::new(RwLock::default);

/// The rules file as text; a missing file is empty ("no remapping"). Bytes that
/// aren't UTF-8 (an accent in a comment saved as ANSI) don't lose the rest.
fn read_rules(path: &Path) -> std::io::Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Loads (or reloads) the rules. When the file exists but can't be read (say, an
/// editor has it locked) the current rules stay and the next check tries again.
pub fn load(path: &Path) {
    RULES_PATH.get_or_init(|| path.to_path_buf());
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let text = match read_rules(path) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(%err, path = %path.display(), "GyroAim could not read the remap rules; keeping the current ones");
            return;
        }
    };
    let (cfg, warnings) = parse(&text);
    for w in warnings {
        tracing::warn!("GyroRemap.ini {w}");
    }
    tracing::info!(rules = cfg.len(), path = %path.display(), "GyroAim loaded remap rules");
    // Held until the per-rule state is reset too, so new rules never run on old state.
    let mut live = CONFIG.write().unwrap_or_else(|e| e.into_inner());
    *live = cfg;
    *TAPS.lock().unwrap_or_else(|e| e.into_inner()) = TapState::all_down();
    TAP_ACTIVE.store(0, Ordering::Release);
    FILTER.lock().unwrap_or_else(|e| e.into_inner()).pos = [None; MAX_TOUCHPADS as usize];
    *CLICKS.lock().unwrap_or_else(|e| e.into_inner()) = ClickState::new();
    *HAPTICS.lock().unwrap_or_else(|e| e.into_inner()) = HapticState::new();
    *LOADED_MTIME.write().unwrap_or_else(|e| e.into_inner()) = mtime;
}

/// Called when a Steam Controller connects: gives a new install its default rules.
/// An existing `GyroRemap.ini` is never touched, even an empty one.
pub fn steam_controller_connected() {
    if let Some(path) = RULES_PATH.get()
        && create_first_rules(path)
    {
        tracing::info!(path = %path.display(), "GyroAim created GyroRemap.ini with the Steam Controller defaults");
        load(path);
    }
}

fn create_first_rules(path: &Path) -> bool {
    use std::io::Write;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut f) => match f.write_all(edit::first_rules().as_bytes()) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(%err, "GyroAim could not write the default remap rules");
                false
            }
        },
        Err(err) => {
            if err.kind() != std::io::ErrorKind::AlreadyExists {
                tracing::warn!(%err, "GyroAim could not create GyroRemap.ini");
            }
            false
        }
    }
}

/// Number of loaded rules.
pub fn rule_count() -> usize {
    CONFIG.read().unwrap_or_else(|e| e.into_inner()).len()
}

/// Buttons and touched trackpads held right now, before any remapping.
pub fn raw_inputs() -> (u32, u32) {
    (SDL_BUTTONS.load(Ordering::Acquire), SDL_TOUCH.load(Ordering::Acquire))
}

/// Buttons that were pressed in the settings overlay and not released since.
static OVERLAY_HELD: AtomicU32 = AtomicU32::new(0);

/// Whether the overlay keeps this button from the game: always while it is open,
/// and after that until the button is let go (so the B that closes it isn't a B in the game).
pub fn overlay_holds(button: i32, real: bool, open: bool) -> bool {
    let Some(bit) = u32::try_from(button).ok().and_then(|b| 1u32.checked_shl(b)) else {
        return open;
    };
    if open {
        if real {
            OVERLAY_HELD.fetch_or(bit, Ordering::AcqRel);
        }
        return true;
    }
    if real {
        return OVERLAY_HELD.load(Ordering::Acquire) & bit != 0;
    }
    if OVERLAY_HELD.load(Ordering::Acquire) & bit != 0 {
        OVERLAY_HELD.fetch_and(!bit, Ordering::AcqRel);
    }
    false
}

/// Reloads the rules when the file changed on disk since the last load.
pub fn reload_if_changed(path: &Path) {
    let now = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if now != *LOADED_MTIME.read().unwrap_or_else(|e| e.into_inner()) {
        load(path);
    }
}

/// Hides `NONE` sources from an XInput gamepad and ORs the mapped inputs in.
/// Returns `true` when that changed anything.
/// (Stick targets work only on the SDL path, which is what VODKA uses.)
pub fn apply(buttons: &mut u16, lt: &mut u8, rt: &mut u8, g: GameCtx) -> bool {
    let cfg = CONFIG.read().unwrap_or_else(|e| e.into_inner());
    if cfg.is_empty() {
        return false;
    }
    let ev = evaluate(&cfg, context(g), SDL_BUTTONS.load(Ordering::Acquire), SDL_TOUCH.load(Ordering::Acquire));
    let t = ev.target;
    let hidden = SDL_BUTTON_TO_XI
        .iter()
        .filter(|(b, _)| ev.suppress_sdl & (1u32 << b) != 0)
        .fold(0u16, |acc, (_, xi)| acc | xi);
    let before = (*buttons, *lt, *rt);
    *buttons = (*buttons & !hidden) | t.buttons;
    if t.lt {
        *lt = 255;
    }
    if t.rt {
        *rt = 255;
    }
    before != (*buttons, *lt, *rt)
}

/// `SDL_GamepadButton` index -> the Xbox bit VODKA gives the title for it.
const SDL_BUTTON_TO_XI: [(i32, u16); 14] = [
    (0, XI_A),
    (1, XI_B),
    (2, XI_X),
    (3, XI_Y),
    (4, XI_BACK),
    (6, XI_START),
    (7, XI_LS),
    (8, XI_RS),
    (9, XI_LB),
    (10, XI_RB),
    (11, XI_UP),
    (12, XI_DOWN),
    (13, XI_LEFT),
    (14, XI_RIGHT),
];

fn current_eval(g: GameCtx) -> Option<Eval> {
    let cfg = CONFIG.read().unwrap_or_else(|e| e.into_inner());
    (!cfg.is_empty()).then(|| {
        let xy = *TOUCH_XY.lock().unwrap_or_else(|e| e.into_inner());
        let ev = evaluate_xy(
            &cfg,
            context(g),
            SDL_BUTTONS.load(Ordering::Acquire),
            SDL_TOUCH.load(Ordering::Acquire),
            &xy,
        );
        if crate::menu::is_open() { ev.hidden_only() } else { ev }
    })
}

/// Answer for the title's `SDL_GetGamepadButton(pad, button)`: injected
/// presses win, then hidden buttons, else the real state.
pub fn sdl_button(button: i32, real: bool, g: GameCtx) -> bool {
    let Some(ev) = current_eval(g) else {
        return real;
    };
    if let Some(&(_, xi)) = SDL_BUTTON_TO_XI.iter().find(|(b, _)| *b == button)
        && ev.target.buttons & xi != 0
    {
        return true;
    }
    if (0..32).contains(&button) && ev.suppress_sdl & (1u32 << button) != 0 {
        return false;
    }
    real
}

/// Answer for the title's `SDL_GetGamepadAxis(pad, axis)`: 0..=3 are the
/// sticks (a touchpad rule replaces them while the finger is down), 4 and 5 the triggers.
pub fn sdl_axis(axis: i32, real: i16, g: GameCtx) -> i16 {
    if !(0..=5).contains(&axis) {
        return real;
    }
    let Some(ev) = current_eval(g) else {
        return real;
    };
    match axis {
        0..=3 => {
            let (pair, i) = if axis < 2 { (ev.left, axis) } else { (ev.right, axis - 2) };
            match pair {
                Some((x, y)) => axis_i16(if i == 0 { x } else { y }),
                None => real,
            }
        }
        4 if ev.target.lt => i16::MAX,
        5 if ev.target.rt => i16::MAX,
        _ => real,
    }
}

/// Bit i = tap rule i is inside its pulse right now.
static TAP_ACTIVE: AtomicU64 = AtomicU64::new(0);

struct TapState {
    /// Was the rule's source down last tick (whether or not the rule applied)?
    was: u64,
    /// Was a toggle rule's off-button down last tick?
    off_was: u64,
    /// Toggle rules currently switched on.
    latched: u64,
    until: [Option<Instant>; 64],
}

impl TapState {
    const fn new() -> Self {
        Self { was: 0, off_was: 0, latched: 0, until: [None; 64] }
    }

    /// Treats every source as already down, so a button held right now needs a
    /// release before it counts as a press.
    const fn all_down() -> Self {
        Self { was: u64::MAX, off_was: u64::MAX, latched: 0, until: [None; 64] }
    }
}

static TAPS: Mutex<TapState> = Mutex::new(TapState::new());

/// `(sources down, off-buttons down)` of the tap / toggle rules, as rule bitsets.
fn rule_sources(cfg: &RemapConfig, buttons: u32, touch: u32) -> (u64, u64) {
    let (mut down, mut off) = (0u64, 0u64);
    for (i, r) in cfg.rules.iter().enumerate().take(64).filter(|(_, r)| r.tap || r.toggle) {
        if pressed(r.source, buttons, touch) {
            down |= 1 << i;
        }
        if r.off.is_some_and(|o| pressed(o, buttons, touch)) {
            off |= 1 << i;
        }
    }
    (down, off)
}

/// Pure core of `tap:` / `toggle:` rules: a new press starts a `tap_ms` pulse or
/// flips the latch. Returns the bitset of rules whose target is on at `now`.
/// Only a real press counts: a button already held when the rule starts to
/// apply (new context or shift layer) does nothing until it is pressed again.
fn tap_update(
    st: &mut TapState,
    cfg: &RemapConfig,
    ctx: Ctx,
    buttons: u32,
    touch: u32,
    now: Instant,
) -> u64 {
    let shift_held = cfg.shift.is_some_and(|s| pressed(s, buttons, touch));
    let dur = Duration::from_millis(u64::from(if cfg.tap_ms == 0 { 60 } else { cfg.tap_ms }));
    let (down, off) = rule_sources(cfg, buttons, touch);
    let (fresh, off_fresh) = (down & !st.was, off & !st.off_was);
    (st.was, st.off_was) = (down, off);
    let mut active = 0u64;
    for (i, r) in cfg.rules.iter().enumerate().take(64) {
        if !r.tap && !r.toggle {
            continue;
        }
        let bit = 1u64 << i;
        let applies = r.ctx.matches(ctx) && r.shifted == shift_held;
        if r.toggle {
            if !applies || off_fresh & bit != 0 {
                // Leaving the rule's context or shift layer (e.g. getting out of the car) drops the hold.
                st.latched &= !bit;
            } else if fresh & bit != 0 {
                st.latched ^= bit;
            }
            active |= st.latched & bit;
            continue;
        }
        if applies && fresh & bit != 0 {
            st.until[i] = Some(now + dur);
        }
        if st.until[i].is_some_and(|u| now < u) {
            active |= bit;
        } else {
            st.until[i] = None;
        }
    }
    active
}

/// `tap_update` while the settings overlay is open: presses are noticed but do
/// nothing, pulses end, and latched toggles are kept for when it closes.
fn tap_pause(st: &mut TapState, cfg: &RemapConfig, buttons: u32, touch: u32) -> u64 {
    (st.was, st.off_was) = rule_sources(cfg, buttons, touch);
    st.until = [None; 64];
    st.latched
}

struct HapticState {
    click_was: u32,
    last: [Option<(f32, f32)>; MAX_TOUCHPADS as usize],
    acc: [f32; MAX_TOUCHPADS as usize],
}

impl HapticState {
    const fn new() -> Self {
        Self { click_was: 0, last: [None; MAX_TOUCHPADS as usize], acc: [0.0; MAX_TOUCHPADS as usize] }
    }
}

static HAPTICS: Mutex<HapticState> = Mutex::new(HapticState::new());
/// One haptic pulse the SDL thread should play.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pulse {
    /// 0 = left trackpad, 1 = right trackpad, 2 = both.
    pub side: u8,
    /// A click (strong) rather than a tick (light).
    pub click: bool,
    /// 0..=1.
    pub strength: f32,
    /// Length for the plain-rumble fallback.
    pub ms: u32,
}

/// Pulses asked for since the SDL thread last took them.
static HAPTIC_OUT: Mutex<Vec<Pulse>> = Mutex::new(Vec::new());

/// Takes the pending pulses (called by the SDL poll thread).
pub fn take_haptic() -> Vec<Pulse> {
    std::mem::take(&mut *HAPTIC_OUT.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Rumble motors for the fallback: `(low, high)` 0..=65535.
pub fn rumble_levels(p: &Pulse) -> (u16, u16) {
    let v = p.strength.clamp(0.0, 1.0) * f32::from(u16::MAX);
    (if p.click { (v * 0.7) as u16 } else { 0 }, v as u16)
}

/// Whether a pulse should also (or instead) go to the rumble motors. SDL plays
/// one rumble at a time, so each pulse cuts off the game's own: the constant
/// slide ticks only do that when the ini asks for rumble, clicks also when the
/// trackpad actuators can't be reached.
pub fn wants_rumble(mode: u8, click: bool, pad_ok: bool) -> bool {
    mode != 0 || (click && !pad_ok)
}

/// Pure core of the trackpad haptics. Returns the pulses to play when
/// (a) a click source (`haptic_buttons`, default the trackpad clicks) was
/// just pressed AND some rule in the current context gives it an action, or
/// (b) a finger on a pad that drives MOUSE / LSTICK / RSTICK has slid another
/// `haptic_slide_step` of the pad (a light tick, like a detent).
fn haptic_update(
    st: &mut HapticState,
    cfg: &RemapConfig,
    ctx: Ctx,
    buttons: u32,
    touch: u32,
    xy: &[(f32, f32); MAX_TOUCHPADS as usize],
    ev: &Eval,
) -> Vec<Pulse> {
    let mut out = Vec::new();
    // Click feedback: btn20 is the left trackpad, btn21 the right one; other sources use both.
    let shift_held = cfg.shift.is_some_and(|s| pressed(s, buttons, touch));
    let down = buttons & cfg.haptic_buttons;
    let fresh = down & !st.click_was;
    st.click_was = down;
    if fresh != 0 && cfg.haptic_click > 0.0 {
        for b in 0..32u8 {
            if fresh & (1u32 << b) == 0 {
                continue;
            }
            let has_action = cfg.rules.iter().any(|r| {
                r.source == Source::Btn(b) && r.ctx.matches(ctx) && r.shifted == shift_held && r.target != Target::default()
            });
            if has_action {
                let side = match b {
                    LEFT_PAD_CLICK => 0,
                    RIGHT_PAD_CLICK => 1,
                    _ => 2,
                };
                out.push(Pulse { side, click: true, strength: cfg.haptic_click, ms: cfg.haptic_click_ms });
            }
        }
    }
    // Slide feedback
    let active = ev.mouse_pads | ev.stick_pads;
    for n in 0..MAX_TOUCHPADS as usize {
        if active & (1 << n) == 0 || touch & (1 << n) == 0 {
            st.last[n] = None;
            st.acc[n] = 0.0;
            continue;
        }
        if let Some(l) = st.last[n] {
            st.acc[n] += (xy[n].0 - l.0).hypot(xy[n].1 - l.1);
            if st.acc[n] >= cfg.haptic_step && cfg.haptic_slide > 0.0 {
                st.acc[n] %= cfg.haptic_step;
                out.push(Pulse { side: if n < 2 { n as u8 } else { 2 }, click: false, strength: cfg.haptic_slide, ms: 12 });
            }
        }
        st.last[n] = Some(xy[n]);
    }
    out
}

/// Steadies real mouse clicks made with a trackpad click. Pressing a pad moves
/// the finger a little, which the map reads as a drag (or a click that never
/// happened), so: (1) a click is held down for at least `click_hold_ms`, even if
/// the pad's click bit lets go sooner (it can flicker); (2) mouse movement is
/// frozen from the press until the finger has travelled `click_drag` of the pad,
/// i.e. until it is a deliberate drag; (3) movement stays frozen `click_settle_ms`
/// after release, for the finger's lift-off wobble. (2) and (3) are only for clicks
/// made with the pad that moves the mouse; firing with a grip must not stop the aim.
struct ClickState {
    down_since: [Option<Instant>; 3],
    eff: u8,
    anchor: Option<(usize, (f32, f32))>,
    drag_free: bool,
    settle_until: Option<Instant>,
}

impl ClickState {
    const fn new() -> Self {
        Self { down_since: [None; 3], eff: 0, anchor: None, drag_free: false, settle_until: None }
    }
}

static CLICKS: Mutex<ClickState> = Mutex::new(ClickState::new());

/// Returns the mouse buttons to hold and whether finger movement must be ignored right now.
/// `pads` = touchpads that both move the mouse and hold a mouse button with their own click.
fn click_step(
    st: &mut ClickState,
    cfg: &RemapConfig,
    want: u8,
    pads: u32,
    touch: u32,
    xy: &[(f32, f32); MAX_TOUCHPADS as usize],
    now: Instant,
) -> (u8, bool) {
    let hold = Duration::from_millis(u64::from(cfg.click_hold_ms));
    let had = st.eff;
    let mut eff = 0u8;
    for b in 0..3usize {
        if want & (1 << b) != 0 {
            st.down_since[b].get_or_insert(now);
            eff |= 1 << b;
        } else if let Some(t) = st.down_since[b] {
            if now < t + hold {
                eff |= 1 << b;
            } else {
                st.down_since[b] = None;
            }
        }
    }
    st.eff = eff;
    if eff != 0 && had == 0 {
        st.settle_until = None;
        st.anchor = (0..MAX_TOUCHPADS as usize)
            .find(|n| pads & (1 << n) != 0 && touch & (1 << n) != 0)
            .map(|n| (n, xy[n]));
        st.drag_free = cfg.click_drag <= 0.0 || st.anchor.is_none();
    }
    if eff != 0 {
        if !st.drag_free && let Some((n, a)) = st.anchor {
            if touch & (1 << n) == 0 || (xy[n].0 - a.0).hypot(xy[n].1 - a.1) >= cfg.click_drag {
                st.drag_free = true;
            }
        }
        return (eff, !st.drag_free);
    }
    if had != 0 {
        st.settle_until = (!st.drag_free).then(|| now + Duration::from_millis(u64::from(cfg.click_settle_ms)));
        st.anchor = None;
    }
    let settling = st.settle_until.is_some_and(|u| now < u);
    if !settling {
        st.settle_until = None;
    }
    (0, settling)
}

struct MouseState {
    prev: [Option<(f32, f32)>; MAX_TOUCHPADS as usize],
    frac: (f32, f32),
}

static MOUSE: LazyLock<Mutex<MouseState>> =
    LazyLock::new(|| Mutex::new(MouseState { prev: [None; MAX_TOUCHPADS as usize], frac: (0.0, 0.0) }));

/// Pure core of the mouse mode: turns this tick's finger positions into
/// whole-pixel mouse deltas, carrying the sub-pixel remainder.
fn mouse_delta(
    st: &mut MouseState,
    cfg: MouseCfg,
    pads: u32,
    touch: u32,
    xy: &[(f32, f32); MAX_TOUCHPADS as usize],
) -> (i32, i32) {
    let (mut dx, mut dy) = (0.0f32, 0.0f32);
    for n in 0..MAX_TOUCHPADS as usize {
        let active = pads & (1 << n) != 0 && touch & (1 << n) != 0;
        if !active {
            st.prev[n] = None;
            continue;
        }
        if let Some(p) = st.prev[n] {
            dx += (xy[n].0 - p.0) * MOUSE_PX_PER_PAD * cfg.sens_x;
            let sy = if cfg.invert_y { -1.0 } else { 1.0 };
            dy += (xy[n].1 - p.1) * MOUSE_PX_PER_PAD * cfg.sens_y * sy;
        }
        st.prev[n] = Some(xy[n]);
    }
    if pads == 0 && touch == 0 {
        st.frac = (0.0, 0.0);
    }
    let fx = st.frac.0 + dx;
    let fy = st.frac.1 + dy;
    let (ix, iy) = (fx.trunc(), fy.trunc());
    st.frac = (fx - ix, fy - iy);
    (ix as i32, iy as i32)
}

/// Called every SDL poll tick: moves the real mouse by the finger's movement
/// on pads that have an active `MOUSE` rule. Only while the game window is in front.
pub fn mouse_step(g: GameCtx) {
    let cfg = CONFIG.read().unwrap_or_else(|e| e.into_inner());
    if cfg.is_empty() {
        send_mouse_buttons(0);
        send_keys(0);
        return;
    }
    let touch = SDL_TOUCH.load(Ordering::Acquire);
    if crate::menu::is_open() {
        // The overlay has the controller: let go of everything and forget the
        // finger positions, so nothing jumps when it closes.
        let buttons = SDL_BUTTONS.load(Ordering::Acquire);
        let latched = tap_pause(&mut TAPS.lock().unwrap_or_else(|e| e.into_inner()), &cfg, buttons, touch);
        TAP_ACTIVE.store(latched, Ordering::Release);
        *CLICKS.lock().unwrap_or_else(|e| e.into_inner()) = ClickState::new();
        *HAPTICS.lock().unwrap_or_else(|e| e.into_inner()) = HapticState::new();
        MOUSE.lock().unwrap_or_else(|e| e.into_inner()).prev = [None; MAX_TOUCHPADS as usize];
        send_mouse_buttons(0);
        send_keys(0);
        return;
    }
    let switched = TOUCH_SWITCHED.load(Ordering::Acquire);
    forget_positions(&mut HAPTICS.lock().unwrap_or_else(|e| e.into_inner()).last, switched);
    forget_positions(&mut MOUSE.lock().unwrap_or_else(|e| e.into_inner()).prev, switched);
    TAP_ACTIVE.store(
        tap_update(
            &mut TAPS.lock().unwrap_or_else(|e| e.into_inner()),
            &cfg,
            context(g),
            SDL_BUTTONS.load(Ordering::Acquire),
            touch,
            Instant::now(),
        ),
        Ordering::Release,
    );
    let xy = *TOUCH_XY.lock().unwrap_or_else(|e| e.into_inner());
    let ev = evaluate_xy(&cfg, context(g), SDL_BUTTONS.load(Ordering::Acquire), touch, &xy);
    let pulses = haptic_update(
        &mut HAPTICS.lock().unwrap_or_else(|e| e.into_inner()),
        &cfg,
        context(g),
        SDL_BUTTONS.load(Ordering::Acquire),
        touch,
        &xy,
        &ev,
    );
    if !pulses.is_empty() {
        let mut slot = HAPTIC_OUT.lock().unwrap_or_else(|e| e.into_inner());
        if slot.len() < 32 {
            slot.extend(pulses);
        }
    }
    let (eff_buttons, freeze) = click_step(
        &mut CLICKS.lock().unwrap_or_else(|e| e.into_inner()),
        &cfg,
        ev.target.mbuttons,
        ev.mouse_pads & ev.click_pads,
        touch,
        &xy,
        Instant::now(),
    );
    send_mouse_buttons(eff_buttons);
    send_keys(ev.target.keys);
    let mut mcfg = cfg.mouse;
    if let Some((_, k)) = cfg.mouse_scales.iter().rev().find(|(c, _)| c.matches(context(g))) {
        mcfg.sens_x *= k;
        mcfg.sens_y *= k;
    }
    let (dx, dy) = mouse_delta(&mut MOUSE.lock().unwrap_or_else(|e| e.into_inner()), mcfg, ev.mouse_pads, touch, &xy);
    if (dx != 0 || dy != 0) && !freeze && game_in_front() {
        send_mouse_move(dx, dy);
    }
}

static KEYS_HELD: Mutex<u128> = Mutex::new(0);

/// Presses / releases keyboard keys so they match `want` (bit = index into
/// `KEYS`). Keys are let go whenever the game window is not in front.
fn send_keys(want: u128) {
    let want = if want != 0 && game_in_front() { want } else { 0 };
    let mut held = KEYS_HELD.lock().unwrap_or_else(|e| e.into_inner());
    let had = std::mem::replace(&mut *held, want);
    drop(held);
    for (i, (_, scan, ext)) in KEYS.iter().enumerate() {
        let (was, is) = (had & (1u128 << i) != 0, want & (1u128 << i) != 0);
        if was != is {
            send_key(*scan, *ext, is);
        }
    }
}

#[cfg(windows)]
fn send_key(scan: u16, extended: bool, down: bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, SendInput,
    };
    let mut flags = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn send_key(_scan: u16, _extended: bool, _down: bool) {}

static MOUSE_BTNS: AtomicU32 = AtomicU32::new(0);

/// Presses / releases the real mouse buttons so they match `want`
/// (bit 0 left, 1 right, 2 middle). Buttons are let go whenever the game window
/// is not in front, so nothing stays stuck down.
fn send_mouse_buttons(want: u8) {
    let want = if want != 0 && game_in_front() { u32::from(want) } else { 0 };
    let had = MOUSE_BTNS.swap(want, Ordering::AcqRel);
    for bit in 0..3u32 {
        let (was, is) = (had & (1 << bit) != 0, want & (1 << bit) != 0);
        if was != is {
            send_mouse_button(bit as u8, is);
        }
    }
}

#[cfg(windows)]
fn send_mouse_button(which: u8, down: bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT, SendInput,
    };
    let flags = match (which, down) {
        (0, true) => MOUSEEVENTF_LEFTDOWN,
        (0, false) => MOUSEEVENTF_LEFTUP,
        (1, true) => MOUSEEVENTF_RIGHTDOWN,
        (1, false) => MOUSEEVENTF_RIGHTUP,
        (_, true) => MOUSEEVENTF_MIDDLEDOWN,
        (_, false) => MOUSEEVENTF_MIDDLEUP,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn send_mouse_button(_which: u8, _down: bool) {}

#[cfg(windows)]
fn game_in_front() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid == GetCurrentProcessId()
    }
}

#[cfg(windows)]
fn send_mouse_move(dx: i32, dy: i32) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE, time: 0, dwExtraInfo: 0 },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn game_in_front() -> bool {
    false
}

#[cfg(not(windows))]
fn send_mouse_move(_dx: i32, _dy: i32) {}

/// `haptic_mode`: 0 trackpad (rumble if unavailable), 1 rumble, 2 both.
pub fn haptic_mode() -> u8 {
    CONFIG.read().unwrap_or_else(|e| e.into_inner()).haptic_mode
}

/// `(radio_hud, probe_hud)` from the loaded ini.
pub fn hud_settings() -> (Option<u32>, bool) {
    let cfg = CONFIG.read().unwrap_or_else(|e| e.into_inner());
    (cfg.radio_hud, cfg.probe_hud)
}

/// Human-readable list of pressed bit indexes, for the probe log.
pub fn describe_bits(bits: u32) -> String {
    (0..32).filter(|i| bits & (1 << i) != 0).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    static TAP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use super::*;

    fn g(driving: bool, blocked: bool, radio: bool, wheel: bool) -> GameCtx {
        GameCtx { driving, blocked, radio, wheel, unknown: false }
    }

    const INI: &str = "\
# comment
[remap]
shift = btn19
driving.btn16 = LB
foot.btn16 = X
shift+foot.btn16 = RS
any.touch0 = LT+A   # trigger and A
menu.btn17 = B
bogus line
foot.btn99 = A
nope.btn1 = A
";

    #[test]
    fn parses_rules_and_reports_bad_lines() {
        let (cfg, warns) = parse(INI);
        assert_eq!(cfg.len(), 5);
        assert_eq!(warns.len(), 3, "{warns:?}");
    }

    #[test]
    fn same_button_does_different_things_per_context() {
        let (cfg, _) = parse(INI);
        let grip = 1 << 16;
        assert_eq!(evaluate(&cfg, Ctx::Foot, grip, 0).target.buttons, XI_X);
        assert_eq!(evaluate(&cfg, Ctx::Driving, grip, 0).target.buttons, XI_LB);
        assert_eq!(evaluate(&cfg, Ctx::Menu, grip, 0), Eval::default());
    }

    #[test]
    fn shift_swaps_the_layer() {
        let (cfg, _) = parse(INI);
        let both = (1 << 16) | (1 << 19);
        // With shift held only the shifted rule fires, not the plain foot rule.
        assert_eq!(evaluate(&cfg, Ctx::Foot, both, 0).target.buttons, XI_RS);
        // Shift held but no shifted rule for driving: nothing fires.
        assert_eq!(evaluate(&cfg, Ctx::Driving, both, 0), Eval::default());
    }

    #[test]
    fn touch_sources_and_triggers_work_in_any_context() {
        let (cfg, _) = parse(INI);
        for ctx in [Ctx::Foot, Ctx::Driving, Ctx::Menu] {
            let t = evaluate(&cfg, ctx, 0, 1).target;
            assert_eq!(t, Target { buttons: XI_A, lt: true, ..Target::default() });
        }
    }

    #[test]
    fn radio_context_and_hud_settings_parse() {
        let (cfg, warns) = parse(
            "radio_hud = 0x2c790e9c\nprobe_hud = true\nradio.btn16 = DOWN\ndriving.btn16 = LB\nradio_hud\nradio_hud = zz\n",
        );
        assert_eq!(warns.len(), 2, "{warns:?}");
        assert_eq!((cfg.radio_hud, cfg.probe_hud), (Some(0x2c79_0e9c), true));
        let grip = 1 << 16;
        // Radio wheel up while driving: only the radio rule fires.
        assert_eq!(evaluate(&cfg, context(g(true, false, true, false)), grip, 0).target.buttons, XI_DOWN);
        assert_eq!(evaluate(&cfg, context(g(true, false, false, false)), grip, 0).target.buttons, XI_LB);
        assert_eq!(evaluate(&cfg, context(g(true, true, true, false)), grip, 0), Eval::default());
    }

    #[test]
    fn pad_position_becomes_a_clamped_stick() {
        let (cfg, _) = parse("wheel.touch1 = RSTICK\n");
        let mut xy = [(0.5, 0.5); 8];
        xy[1] = (0.5, 0.0); // top edge
        let top = evaluate_xy(&cfg, Ctx::Wheel, 0, 1 << 1, &xy);
        let (x, y) = top.right.unwrap();
        assert!(x.abs() < 1e-6 && (y + 1.0).abs() < 1e-6, "{x} {y}");
        assert_eq!(top.left, None);
        xy[1] = (1.0, 1.0); // square corner: clamped to the unit circle
        let (x, y) = evaluate_xy(&cfg, Ctx::Wheel, 0, 1 << 1, &xy).right.unwrap();
        assert!((x.hypot(y) - 1.0).abs() < 1e-5 && x > 0.0 && y > 0.0);
        // Not in the wheel, or finger up: nothing.
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 1 << 1, &xy).right, None);
        assert_eq!(evaluate_xy(&cfg, Ctx::Wheel, 0, 0, &xy).right, None);
    }

    #[test]
    fn context_priority_blocked_beats_driving() {
        assert_eq!(context(g(true, true, true, false)), Ctx::Menu);
        assert_eq!(context(g(true, false, false, false)), Ctx::Driving);
        assert_eq!(context(g(false, false, false, false)), Ctx::Foot);
        assert_eq!(context(g(true, false, true, false)), Ctx::Radio);
        // The weapon wheel is also `blocked`, but gets its own context.
        assert_eq!(context(g(false, true, false, true)), Ctx::Wheel);
        assert_eq!(context(g(true, true, true, true)), Ctx::Wheel);
        assert_eq!(context(g(false, false, true, false)), Ctx::Radio);
    }

    #[test]
    fn none_hides_the_source_and_can_also_remap_it() {
        let (cfg, warns) = parse("any.btn20 = NONE\nfoot.btn21 = NONE+Y\nfoot.touch0 = NONE\n");
        assert_eq!(warns.len(), 1, "{warns:?}"); // NONE on a touch source
        // Hidden even though the button is not held; Y only when btn21 is held.
        let idle = evaluate(&cfg, Ctx::Foot, 0, 0);
        assert_eq!(idle.suppress_sdl, (1 << 20) | (1 << 21));
        assert_eq!(idle.target, Target::default());
        let held = evaluate(&cfg, Ctx::Foot, 1 << 21, 0);
        assert_eq!(held.target.buttons, XI_Y);
        // Driving: only the `any` rule hides btn20; btn21 is untouched.
        assert_eq!(evaluate(&cfg, Ctx::Driving, 0, 0).suppress_sdl, 1 << 20);
    }

    #[test]
    fn sdl_answers_and_xinput_apply_use_the_global_rules() {
        // This is the only test that touches the global config and SDL state.
        let (mut b, mut lt, mut rt) = (0u16, 0u8, 0u8);
        assert!(!apply(&mut b, &mut lt, &mut rt, GameCtx::default()), "no rules -> no-op");
        assert_eq!((b, lt, rt), (0, 0, 0));
        let (cfg, _) = parse("foot.btn16 = A+LT\nany.btn20 = NONE\n");
        *CONFIG.write().unwrap() = cfg;
        publish_sdl(1 << 16, 0, [(0.5, 0.5); 8], 0);
        // A injected, real state of other buttons untouched.
        assert!(sdl_button(0, false, g(false, false, false, false)));
        assert!(!sdl_button(1, false, g(false, false, false, false)));
        assert!(sdl_button(1, true, g(false, false, false, false)));
        // Touchpad click (20) hidden even when really pressed.
        assert!(!sdl_button(20, true, g(false, false, false, false)));
        // LT forced down on foot, not while driving.
        assert_eq!(sdl_axis(4, 0, g(false, false, false, false)), i16::MAX);
        assert_eq!(sdl_axis(4, 123, g(true, false, false, false)), 123);
        assert_eq!(sdl_axis(5, 7, g(false, false, false, false)), 7);
        // The XInput path sees the same rule.
        assert!(apply(&mut b, &mut lt, &mut rt, GameCtx::default()));
        assert_eq!((b, lt), (XI_A, 255));
        // NONE hides the source on the XInput path as well, and that counts as a change.
        let (none_cfg, _) = parse("foot.btn0 = NONE+Y\nany.btn4 = NONE\n");
        *CONFIG.write().unwrap() = none_cfg;
        publish_sdl(1, 0, [(0.5, 0.5); 8], 0);
        let mut b = XI_A | XI_BACK | XI_B;
        assert!(apply(&mut b, &mut lt, &mut rt, GameCtx::default()));
        assert_eq!(b, XI_Y | XI_B);
        publish_sdl(0, 0, [(0.5, 0.5); 8], 0);
        assert!(!apply(&mut b, &mut lt, &mut rt, GameCtx::default()), "nothing left to hide or add");
        // A left-trackpad rule drives the left stick only inside the weapon wheel.
        let (stick_cfg, warns) = parse("wheel.touch0 = LSTICK\nfoot.btn1 = LSTICK\n");
        assert_eq!(warns.len(), 1, "{warns:?}"); // LSTICK needs a touch source
        *CONFIG.write().unwrap() = stick_cfg;
        let mut xy = [(0.5, 0.5); 8];
        xy[0] = (1.0, 0.5); // finger on the right edge, vertically centred
        publish_sdl(0, 1, xy, 0);
        let wheel = g(false, true, false, true);
        assert_eq!(sdl_axis(0, 5, wheel), i16::MAX);
        assert_eq!(sdl_axis(1, 5, wheel), 0);
        assert_eq!(sdl_axis(2, 9, wheel), 9, "right stick untouched");
        assert_eq!(sdl_axis(0, 5, GameCtx::default()), 5, "real stick outside the wheel");
        publish_sdl(0, 0, xy, 0); // finger lifted
        assert_eq!(sdl_axis(0, 5, wheel), 5);
        *CONFIG.write().unwrap() = RemapConfig::default();
        publish_sdl(0, 0, [(0.5, 0.5); 8], 0);
    }


    #[test]
    fn mouse_rule_moves_by_finger_delta_with_sensitivity() {
        let (cfg, warns) = parse("mouse_sensitivity = 2\nany.touch1 = MOUSE\nany.btn1 = MOUSE\n");
        assert_eq!(warns.len(), 1, "{warns:?}"); // MOUSE needs a touch source
        let mut st = MouseState { prev: [None; 8], frac: (0.0, 0.0) };
        let mut xy = [(0.5, 0.5); 8];
        let ev = evaluate_xy(&cfg, Ctx::Foot, 0, 2, &xy);
        assert_eq!(ev.mouse_pads, 2);
        assert_eq!(mouse_delta(&mut st, cfg.mouse, ev.mouse_pads, 2, &xy), (0, 0)); // first contact
        xy[1] = (0.51, 0.5);
        let (dx, dy) = mouse_delta(&mut st, cfg.mouse, 2, 2, &xy); // 0.01 * 1200 * 2 = 24 (float rounding)
        assert!((23..=24).contains(&dx) && dy == 0, "{dx} {dy}");
        let ev = evaluate_xy(&cfg, Ctx::Foot, 0, 0, &xy);
        assert_eq!(ev.mouse_pads, 0); // finger lifted
        assert_eq!(mouse_delta(&mut st, cfg.mouse, 0, 0, &xy), (0, 0));
        xy[1] = (0.9, 0.9);
        assert_eq!(mouse_delta(&mut st, cfg.mouse, 2, 2, &xy), (0, 0)); // new touch, no jump
    }

    #[test]
    fn tap_pulses_once_per_press_and_hold_stays_held() {
        let _g = TAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (cfg, warns) = parse("tap_ms = 50\nany.btn16 = tap:A\nany.btn17 = B\nany.touch1 = tap:MOUSE\n");
        assert_eq!(warns.len(), 1, "{warns:?}"); // tap:MOUSE rejected
        let mut st = TapState::new();
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let grip = 1u32 << 16;
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, 0, 0, at(0)), 0);
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, grip, 0, at(10)), 1); // press -> pulse starts
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, grip, 0, at(40)), 1); // still held, still inside pulse
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, grip, 0, at(80)), 0); // held on: pulse over, no repeat
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, 0, 0, at(90)), 0);
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, grip, 0, at(100)), 1); // new press, new pulse
        TAP_ACTIVE.store(1, Ordering::Release);
        assert_eq!(evaluate(&cfg, Ctx::Foot, 0, 0).target.buttons, XI_A); // pulse outputs A even after release
        assert_eq!(evaluate(&cfg, Ctx::Foot, 1 << 17, 0).target.buttons, XI_A | XI_B); // hold rule follows the real button
        TAP_ACTIVE.store(0, Ordering::Release);
    }

    #[test]
    fn toggle_latches_until_pressed_again_or_off_button_or_context_change() {
        let _g = TAP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (cfg, warns) = parse(
            "foot.btn16 = toggle:A\nany.btn17 = toggle(btn19):B\nany.btn18 = toggle(bogus):X\nany.touch1 = toggle:RSTICK\n",
        );
        assert_eq!(warns.len(), 2, "{warns:?}");
        let mut st = TapState::new();
        let t = Instant::now();
        let (g16, g17, g19) = (1u32 << 16, 1u32 << 17, 1u32 << 19);
        let run = |st: &mut TapState, ctx, b| tap_update(st, &cfg, ctx, b, 0, t);
        assert_eq!(run(&mut st, Ctx::Foot, 0), 0);
        assert_eq!(run(&mut st, Ctx::Foot, g16), 1); // press: on
        assert_eq!(run(&mut st, Ctx::Foot, g16), 1); // still held: no flip
        assert_eq!(run(&mut st, Ctx::Foot, 0), 1); // released: stays on
        assert_eq!(run(&mut st, Ctx::Foot, g16), 0); // press again: off
        assert_eq!(run(&mut st, Ctx::Foot, 0), 0);
        assert_eq!(run(&mut st, Ctx::Foot, g16), 1);
        assert_eq!(run(&mut st, Ctx::Driving, 0), 0); // left the context: dropped
        assert_eq!(run(&mut st, Ctx::Foot, 0), 0);
        assert_eq!(run(&mut st, Ctx::Foot, g17), 2); // second rule on
        assert_eq!(run(&mut st, Ctx::Foot, 0), 2);
        assert_eq!(run(&mut st, Ctx::Foot, g19), 0); // its off button
        assert_eq!(run(&mut st, Ctx::Foot, 0), 0);
        assert_eq!(run(&mut st, Ctx::Foot, g17), 2);
        TAP_ACTIVE.store(2, Ordering::Release);
        assert_eq!(evaluate(&cfg, Ctx::Foot, 0, 0).target.buttons, XI_B); // stays pressed after release
        TAP_ACTIVE.store(0, Ordering::Release);
    }

    #[test]
    fn wheel_opened_in_the_driver_seat_is_the_radio() {
        // on foot, weapon wheel
        assert_eq!(context(GameCtx::from_state(false, false, true, false, true)), Ctx::Wheel);
        // driving, wheel opens (game is blocked, driving flag drops): radio
        assert_eq!(context(GameCtx::from_state(true, false, true, false, true)), Ctx::Radio);
        // driving, nothing open
        assert_eq!(context(GameCtx::from_state(true, true, false, false, false)), Ctx::Driving);
        // pause menu in the car stays a menu
        assert_eq!(context(GameCtx::from_state(true, false, true, false, false)), Ctx::Menu);
        // a separately detected radio still works
        assert_eq!(context(GameCtx::from_state(true, true, false, true, false)), Ctx::Radio);
    }

    #[test]
    fn rules_can_span_several_contexts_and_toggles_survive_between_them() {
        let (cfg, warns) = parse("driving+radio.btn16 = toggle:A\nfoot+bogus.btn17 = B\n");
        assert_eq!(warns.len(), 1, "{warns:?}");
        let mut st = TapState::new();
        let t = Instant::now();
        let run = |st: &mut TapState, ctx, b| tap_update(st, &cfg, ctx, b, 0, t);
        let g16 = 1u32 << 16;
        assert_eq!(run(&mut st, Ctx::Driving, g16), 1);
        assert_eq!(run(&mut st, Ctx::Driving, 0), 1);
        assert_eq!(run(&mut st, Ctx::Radio, 0), 1); // radio wheel opens: still held
        assert_eq!(run(&mut st, Ctx::Driving, 0), 1);
        assert_eq!(run(&mut st, Ctx::Radio, g16), 0); // pressed again inside the radio wheel: off
        assert_eq!(evaluate(&parse("driving+radio.btn1 = X\n").0, Ctx::Radio, 1 << 1, 0).target.buttons, XI_X);
        assert_eq!(evaluate(&parse("driving+radio.btn1 = X\n").0, Ctx::Foot, 1 << 1, 0).target.buttons, 0);
        assert_eq!(run(&mut st, Ctx::Foot, g16), 0); // outside both contexts: nothing
    }

    #[test]
    fn jitter_filter_swallows_noise_but_follows_real_movement() {
        let mut st = FilterState { pos: [None; 8], last: None };
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut raw = [(0.5, 0.5); 8];
        let f = |st: &mut FilterState, raw, ms| filter_touch(st, 15.0, 0.003, 1 << 1, raw, at(ms))[1];
        assert_eq!(f(&mut st, raw, 0), (0.5, 0.5)); // snaps on touch down
        // +-0.002 noise around the same spot barely moves it
        for (i, j) in [0.002f32, -0.002, 0.0015, -0.0025, 0.002].iter().enumerate() {
            raw[1] = (0.5 + j, 0.5 - j);
            let p = f(&mut st, raw, 4 * (i as u64 + 1));
            assert!((p.0 - 0.5).abs() < 5e-4 && (p.1 - 0.5).abs() < 5e-4, "{p:?}");
        }
        // a real swipe to 0.8 is followed (within ~0.003 + smoothing lag), without overshooting
        raw[1] = (0.8, 0.5);
        let mut p = (0.5, 0.5);
        for i in 0..40 {
            p = f(&mut st, raw, 100 + 4 * i);
            assert!(p.0 <= 0.8 + 1e-6);
        }
        assert!((p.0 - 0.797).abs() < 0.004, "{p:?}");
        // lifting resets, untouched pads pass through
        let out = filter_touch(&mut st, 15.0, 0.003, 0, raw, at(400));
        assert_eq!(out[1], raw[1]);
        assert_eq!(st.pos[1], None);
        // smoothing 0 and deadzone 0 = raw
        let mut st2 = FilterState { pos: [None; 8], last: None };
        filter_touch(&mut st2, 0.0, 0.0, 2, raw, at(0));
        raw[1] = (0.123, 0.9);
        assert_eq!(filter_touch(&mut st2, 0.0, 0.0, 2, raw, at(4))[1], (0.123, 0.9));
    }

    #[test]
    fn haptics_fire_on_assigned_clicks_and_on_slide_steps() {
        let (cfg, warns) = parse(
            "any.btn20 = NONE\nfoot.btn21 = A\ndriving.btn21 = tap:B\nany.touch1 = MOUSE\nhaptic_slide_step = 0.1\nhaptic_buttons = btn20, btn21\nhaptic_mode = both\n",
        );
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!(cfg.haptic_mode, 2);
        let mut st = HapticState::new();
        let xy = [(0.5, 0.5); 8];
        let step = |st: &mut HapticState, ctx, b, t, xy: &[(f32, f32); 8]| {
            let e = evaluate_xy(&cfg, ctx, b, t, xy);
            haptic_update(st, &cfg, ctx, b, t, xy, &e)
        };
        // btn20 is only hidden (NONE): no action, no click feedback
        assert!(step(&mut st, Ctx::Foot, 1 << 20, 0, &xy).is_empty());
        assert!(step(&mut st, Ctx::Foot, 0, 0, &xy).is_empty());
        // btn21 has an action on foot: one click pulse on the right pad, not again while held
        let p = step(&mut st, Ctx::Foot, 1 << 21, 0, &xy);
        assert_eq!(p.len(), 1);
        assert!(p[0].click && p[0].side == 1);
        assert!(step(&mut st, Ctx::Foot, 1 << 21, 0, &xy).is_empty());
        // menu context has no rule for btn21: no pulse
        step(&mut st, Ctx::Menu, 0, 0, &xy);
        assert!(step(&mut st, Ctx::Menu, 1 << 21, 0, &xy).is_empty());
        // sliding on the MOUSE pad: first contact silent, then a tick per 0.1 of travel
        let mut pos = xy;
        assert!(step(&mut st, Ctx::Foot, 0, 2, &pos).is_empty());
        let mut ticks = 0;
        for i in 1..=10 {
            pos[1] = (0.5 + 0.05 * i as f32, 0.5);
            let p = step(&mut st, Ctx::Foot, 0, 2, &pos);
            ticks += p.len();
            assert!(p.iter().all(|t| !t.click && t.side == 1));
        }
        assert_eq!(ticks, 5, "0.5 of travel at step 0.1");
        // off switches
        let (off, _) = parse("haptic_click = 0\nhaptic_slide = 0\nfoot.btn21 = A\nany.touch1 = MOUSE\n");
        let mut st = HapticState::new();
        let e = evaluate_xy(&off, Ctx::Foot, 1 << 21, 2, &xy);
        assert!(haptic_update(&mut st, &off, Ctx::Foot, 1 << 21, 2, &xy, &e).is_empty());
    }

    #[test]
    fn mouse_button_targets_parse_and_follow_the_source() {
        let (cfg, warns) = parse("any.btn21 = NONE+LMB\nfoot.btn20 = rmb+mouse3\nany.touch0 = LMB\n");
        assert!(warns.is_empty(), "{warns:?}");
        let held = evaluate(&cfg, Ctx::Foot, 1 << 21, 0);
        assert_eq!(held.target.mbuttons, 1);
        assert_eq!(held.suppress_sdl, 1 << 21);
        assert_eq!(evaluate(&cfg, Ctx::Foot, 1 << 20, 0).target.mbuttons, 6);
        assert_eq!(evaluate(&cfg, Ctx::Driving, 1 << 20, 0).target.mbuttons, 0);
        assert_eq!(evaluate(&cfg, Ctx::Foot, 0, 1).target.mbuttons, 1);
        assert_eq!(evaluate(&cfg, Ctx::Foot, 0, 0).target.mbuttons, 0);
    }

    #[test]
    fn mouse_scale_per_context_and_combined_contexts() {
        let (cfg, warns) = parse(
            "mouse_scale.menu = 0.4\nmouse_scale.foot+driving+wheel = 1.5\nmouse_scale.bogus = 2\nmouse_scale.menu = x\nfoot+driving+wheel.btn16 = A\n",
        );
        assert_eq!(warns.len(), 2, "{warns:?}");
        let k = |c: Ctx| cfg.mouse_scales.iter().rev().find(|(m, _)| m.matches(c)).map(|(_, k)| *k);
        assert_eq!(k(Ctx::Menu), Some(0.4));
        assert_eq!(k(Ctx::Wheel), Some(1.5));
        assert_eq!(k(Ctx::Driving), Some(1.5));
        assert_eq!(k(Ctx::Radio), None);
        for c in [Ctx::Foot, Ctx::Driving, Ctx::Wheel] {
            assert_eq!(evaluate(&cfg, c, 1 << 16, 0).target.buttons, XI_A);
        }
        assert_eq!(evaluate(&cfg, Ctx::Menu, 1 << 16, 0).target.buttons, 0);
    }

    #[test]
    fn a_grip_click_never_freezes_the_trackpad_mouse() {
        let (cfg, _) = parse("any.touch1 = MOUSE\nany.btn16 = LMB\nany.btn21 = LMB\n");
        let xy = [(0.5, 0.5); 8];
        let t = Instant::now();
        let step = |buttons: u32, touch: u32| {
            let ev = evaluate_xy(&cfg, Ctx::Foot, buttons, touch, &xy);
            let mut st = ClickState::new();
            click_step(&mut st, &cfg, ev.target.mbuttons, ev.mouse_pads & ev.click_pads, touch, &xy, t)
        };
        assert_eq!(step(1 << 16, 1 << 1), (1, false), "grip, finger already on the pad");
        assert_eq!(step(1 << 21, 1 << 1), (1, true), "the pad's own click is steadied");
        // Grip pressed first, finger put down later: the pointer is free all along.
        let mut st = ClickState::new();
        assert_eq!(click_step(&mut st, &cfg, 1, 0, 0, &xy, t), (1, false));
        assert_eq!(click_step(&mut st, &cfg, 1, 0, 1 << 1, &xy, t), (1, false));
    }

    #[test]
    fn a_button_held_across_a_context_or_shift_change_is_not_a_press() {
        let (cfg, _) = parse("shift = btn19\nfoot.btn16 = Y\ndriving.btn16 = toggle:RT\ndriving.btn17 = tap:A\nshift+driving.btn18 = toggle:B\n");
        let t = Instant::now();
        let run = |st: &mut TapState, ctx, b| tap_update(st, &cfg, ctx, b, 0, t);
        let (g16, g17, g18, shift) = (1u32 << 16, 1u32 << 17, 1u32 << 18, 1u32 << 19);
        let mut st = TapState::new();
        assert_eq!(run(&mut st, Ctx::Foot, g16 | g17), 0);
        assert_eq!(run(&mut st, Ctx::Driving, g16 | g17), 0, "held while getting in");
        assert_eq!(run(&mut st, Ctx::Driving, 0), 0);
        assert_eq!(run(&mut st, Ctx::Driving, g16), 1 << 1, "a real press still works");
        let mut st = TapState::new();
        assert_eq!(run(&mut st, Ctx::Driving, g18), 0);
        assert_eq!(run(&mut st, Ctx::Driving, g18 | shift), 0, "shift pressed second");
        // After a reload, buttons already down need a release first.
        let mut st = TapState::all_down();
        assert_eq!(run(&mut st, Ctx::Driving, g16), 0);
        assert_eq!(run(&mut st, Ctx::Driving, 0), 0);
        assert_eq!(run(&mut st, Ctx::Driving, g16), 1 << 1);
    }

    #[test]
    fn the_overlay_pauses_rules_but_keeps_latches_and_hidden_buttons() {
        let (cfg, _) = parse("any.btn16 = toggle:RT\nany.btn17 = toggle:A\nany.btn20 = NONE+LMB\n");
        let t = Instant::now();
        let mut st = TapState::new();
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, 1 << 16, 0, t), 1);
        assert_eq!(tap_pause(&mut st, &cfg, 1 << 17, 0), 1, "presses do nothing");
        assert_eq!(tap_update(&mut st, &cfg, Ctx::Foot, 1 << 17, 0, t), 1, "nor when it closes with the button held");
        let ev = evaluate(&cfg, Ctx::Foot, 1 << 20, 0).hidden_only();
        assert_eq!((ev.target, ev.suppress_sdl), (Target::default(), 1 << 20));
    }

    #[test]
    fn unknown_game_state_applies_only_any_rules() {
        let (cfg, _) = parse("foot.btn16 = X\nfoot+driving+radio+wheel+menu.btn16 = Y\nany.btn16 = A\n");
        assert_eq!(evaluate(&cfg, context(GameCtx::UNKNOWN), 1 << 16, 0).target.buttons, XI_A);
        for bits in 0..32 {
            assert_eq!(GameCtx::from_bits(bits).to_bits(), bits);
        }
        assert_eq!(GameCtx::from_bits(GameCtx::UNKNOWN.to_bits()), GameCtx::UNKNOWN);
    }

    #[test]
    fn switching_fingers_is_not_movement() {
        let mut filter = FilterState { pos: [None; 8], last: None };
        let mut mouse = MouseState { prev: [None; 8], frac: (0.0, 0.0) };
        let t0 = Instant::now();
        let mut raw = [(0.5, 0.5); 8];
        raw[0] = (0.2, 0.5);
        let xy = filter_touch(&mut filter, 15.0, 0.003, 1, raw, t0);
        assert_eq!(mouse_delta(&mut mouse, MouseCfg::default(), 1, 1, &xy), (0, 0));
        raw[0] = (0.8, 0.5); // the first finger lifted, the other one is reported now
        for i in 1..20u64 {
            let switched = u32::from(i == 1);
            forget_positions(&mut filter.pos, switched);
            forget_positions(&mut mouse.prev, switched);
            let xy = filter_touch(&mut filter, 15.0, 0.003, 1, raw, t0 + Duration::from_millis(4 * i));
            assert_eq!(mouse_delta(&mut mouse, MouseCfg::default(), 1, 1, &xy), (0, 0));
        }
    }

    #[test]
    fn slide_ticks_use_rumble_only_when_asked() {
        assert!(!wants_rumble(0, false, false));
        assert!(wants_rumble(0, true, false));
        assert!(!wants_rumble(0, true, true));
        assert!(wants_rumble(1, false, false) && wants_rumble(2, false, true));
    }

    #[test]
    fn rules_file_survives_ansi_bom_and_missing_but_reports_other_errors() {
        let dir = std::env::temp_dir().join(format!("gyroaim-remap-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("GyroRemap.ini");
        assert_eq!(read_rules(&file).unwrap(), "");
        assert!(create_first_rules(&file), "a new install gets the defaults");
        assert_eq!(parse(&read_rules(&file).unwrap()).0.len(), 1);
        std::fs::write(&file, "").unwrap();
        assert!(!create_first_rules(&file), "an existing file is left alone, even when empty");
        assert_eq!(read_rules(&file).unwrap(), "");
        std::fs::write(&file, b"\xef\xbb\xbfany.btn16 = A # caf\xe9\r\n").unwrap();
        let (cfg, warns) = parse(&read_rules(&file).unwrap());
        assert_eq!((cfg.len(), warns.len()), (1, 0));
        assert!(read_rules(&dir).is_err(), "a directory can't be read as a file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trackpad_to_wasd_and_keyboard_keys() {
        let (cfg, warns) = parse(
            "any.touch0 = WASD\nany.touch1 = ARROWS\nany.btn1 = key_space+KEY_SHIFT\nany.btn2 = WASD\nany.btn3 = KEY_NOPE\nwasd_deadzone = 0.3\n",
        );
        assert_eq!(warns.len(), 2, "{warns:?}"); // WASD on a button, unknown key
        let mut xy = [(0.5, 0.5); 8];
        let k = |name: &str| key_bit(name);
        // centre: nothing
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 1, &xy).target.keys, 0);
        // up (y small) = W; up-left = W + A
        xy[0] = (0.5, 0.1);
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 1, &xy).target.keys, k("W"));
        xy[0] = (0.1, 0.1);
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 1, &xy).target.keys, k("W") | k("A"));
        xy[0] = (0.9, 0.5);
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 1, &xy).target.keys, k("D"));
        xy[0] = (0.5, 0.95);
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 1, &xy).target.keys, k("S"));
        // finger lifted: nothing, even off-centre
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 0, &xy).target.keys, 0);
        // right pad as arrows; button as space + shift
        xy[1] = (0.5, 0.05);
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 0, 2, &xy).target.keys, k("UP"));
        assert_eq!(evaluate_xy(&cfg, Ctx::Foot, 1 << 1, 0, &xy).target.keys, k("SPACE") | k("SHIFT"));
        assert!(KEYS.len() < 128);
    }

    #[test]
    fn clicks_are_held_long_enough_and_freeze_the_pointer_until_a_real_drag() {
        let (cfg, warns) = parse("any.touch1 = MOUSE\nany.btn21 = NONE+LMB\nmouse_click_hold_ms = 50\nmouse_click_drag = 0.04\nmouse_click_settle_ms = 80\n");
        assert!(warns.is_empty(), "{warns:?}");
        let mut st = ClickState::new();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut xy = [(0.5, 0.5); 8];
        let pads = 1u32 << 1;
        // no click: not frozen, nothing held
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(0)), (0, false));
        // press: held, frozen
        assert_eq!(click_step(&mut st, &cfg, 1, pads, pads, &xy, at(10)), (1, true));
        // finger wobbles 0.02 (under the 0.04 drag threshold): still frozen
        xy[1] = (0.52, 0.5);
        assert_eq!(click_step(&mut st, &cfg, 1, pads, pads, &xy, at(30)), (1, true));
        // click bit flickers off after 30 ms: held for the full 50 ms anyway
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(40)), (1, true));
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(55)), (1, true));
        // 50 ms after the press it lets go, but movement stays frozen for the settle time
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(65)), (0, true));
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(140)), (0, true));
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(160)), (0, false));
        // a deliberate drag (travel >= 0.04) unfreezes at once and does not settle afterwards
        xy[1] = (0.5, 0.5);
        assert_eq!(click_step(&mut st, &cfg, 1, pads, pads, &xy, at(300)), (1, true));
        xy[1] = (0.6, 0.5);
        assert_eq!(click_step(&mut st, &cfg, 1, pads, pads, &xy, at(320)), (1, false));
        assert_eq!(click_step(&mut st, &cfg, 0, pads, pads, &xy, at(400)), (0, false));
        // feature off
        let (off, _) = parse("any.touch1 = MOUSE\nany.btn21 = LMB\nmouse_click_drag = 0\nmouse_click_hold_ms = 0\n");
        let mut st = ClickState::new();
        assert_eq!(click_step(&mut st, &off, 1, pads, pads, &xy, at(0)), (1, false));
        assert_eq!(click_step(&mut st, &off, 0, pads, pads, &xy, at(1)), (0, false));
    }

    #[test]
    fn overlay_presses_stay_out_of_the_game_until_released() {
        assert!(!overlay_holds(30, true, false));
        assert!(overlay_holds(30, true, true));
        assert!(overlay_holds(30, false, true));
        assert!(overlay_holds(30, true, true));
        assert!(overlay_holds(30, true, false), "still held when the overlay closed");
        assert!(!overlay_holds(30, false, false));
        assert!(!overlay_holds(30, true, false), "a new press counts");
    }
}

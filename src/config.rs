// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuration loaded from `GyroAim.ini` beside `GyroAim.dll`, with
//! optional `LARP_DS_GYRO_*` environment-variable overrides.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};

pub const DEFAULT_MENU_KEY: &str = "F4";
pub const DEFAULT_MENU_VK: u32 = 0x73; // VK_F4

pub const DEFAULT_SMOOTHING_MS: f32 = 10.0;
pub const DEFAULT_TIGHTENING_DPS: f32 = 3.0;
pub const DEFAULT_DEADZONE_DPS: f32 = 0.5;
pub const DEFAULT_ACCEL_MAX: f32 = 1.0;
pub const DEFAULT_ACCEL_MIN_DPS: f32 = 5.0;
pub const DEFAULT_ACCEL_MAX_DPS: f32 = 75.0;
pub const DEFAULT_STEERING_SENS: f32 = 1.0;
pub const DEFAULT_STEERING_DEADZONE_DEG: f32 = 1.5;
pub const DEFAULT_STEERING_LOCK_DEG: f32 = 45.0;
const MIN_STEERING_SPAN_DEG: f32 = 5.0;
const DEFAULT_PLANE_DEADZONE_DEG: f32 = 2.0;
const DEFAULT_PLANE_ROLL_LOCK_DEG: f32 = 35.0;
const DEFAULT_PLANE_PITCH_LOCK_DEG: f32 = 25.0;

pub const DEFAULT_INI: &str = include_str!("../GyroAim.ini.example");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivationMode {
    #[default]
    L2Hold,
    WeaponHeld,
    L2OrWeapon,
    AlwaysOn,
    L2AndWeapon,
    Off,
}

impl ActivationMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "weapon" | "weapon_held" | "armed" => Self::WeaponHeld,
            "l2_or_weapon" | "l2_weapon" | "weapon_or_l2" | "aim_or_weapon" => Self::L2OrWeapon,
            "l2_and_weapon" => Self::L2AndWeapon,
            "always" | "always_on" | "on" => Self::AlwaysOn,
            "off" | "disabled" => Self::Off,
            _ => Self::L2Hold,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::L2Hold => "l2_hold",
            Self::WeaponHeld => "weapon",
            Self::L2OrWeapon => "l2_or_weapon",
            Self::AlwaysOn => "always",
            Self::L2AndWeapon => "l2_and_weapon",
            Self::Off => "off",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::L2Hold => "Hold L2",
            Self::WeaponHeld => "Weapon Held",
            Self::L2OrWeapon => "L2 or Weapon",
            Self::AlwaysOn => "Always On",
            Self::L2AndWeapon => "L2 and Weapon",
            Self::Off => "Off",
        }
    }

    pub const fn menu_index(self) -> i32 {
        match self {
            Self::L2Hold => 0,
            Self::WeaponHeld => 1,
            Self::L2OrWeapon => 2,
            Self::L2AndWeapon => 3,
            Self::AlwaysOn => 4,
            Self::Off => 5,
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [ActivationMode; 6] = [
            ActivationMode::L2Hold,
            ActivationMode::WeaponHeld,
            ActivationMode::L2OrWeapon,
            ActivationMode::L2AndWeapon,
            ActivationMode::AlwaysOn,
            ActivationMode::Off,
        ];
        ALL[(self.menu_index() as usize + dir.rem_euclid(ALL.len() as i32) as usize) % ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FreezeMode {
    #[default]
    SniperRifles,
    ScopedWeapons,
    AllWeapons,
}

impl FreezeMode {
    pub const fn from_index(index: u32) -> Self {
        match index {
            1 => Self::ScopedWeapons,
            2 => Self::AllWeapons,
            _ => Self::SniperRifles,
        }
    }

    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "scoped_weapons" => Self::ScopedWeapons,
            "all_weapons" => Self::AllWeapons,
            _ => Self::SniperRifles,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::SniperRifles => "sniper_rifles",
            Self::ScopedWeapons => "scoped_weapons",
            Self::AllWeapons => "all_weapons",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GyroSpace {
    #[default]
    Player,
    World,
    Local,
}

impl GyroSpace {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "world" => Self::World,
            "local" => Self::Local,
            _ => Self::Player,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::World => "world",
            Self::Local => "local",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Player => "Player Space",
            Self::World => "World Space",
            Self::Local => "Local Pad",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        const ALL: [GyroSpace; 3] = [GyroSpace::Player, GyroSpace::World, GyroSpace::Local];
        let idx = match self {
            Self::Player => 0,
            Self::World => 1,
            Self::Local => 2,
        };
        ALL[(idx + dir.rem_euclid(3) as usize) % 3]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrivingMode {
    #[default]
    R3Toggle,
    Off,
}

impl DrivingMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            // Retired L2 bindings must never turn braking into camera motion.
            "l2_hold" | "same" | "hold" | "off" | "disabled" => Self::Off,
            _ => Self::R3Toggle,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::R3Toggle => "r3_toggle",
            Self::Off => "off",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::R3Toggle => "R3 Toggle",
            Self::Off => "Off",
        }
    }

    pub const fn cycle(self, dir: i32) -> Self {
        [Self::R3Toggle, Self::Off][(self as usize + dir.rem_euclid(2) as usize) % 2]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchGate {
    #[default]
    Off,
    WhileTouched,
    PauseWhileTouched,
}

impl TouchGate {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "while_touched" => Self::WhileTouched,
            "pause_while_touched" => Self::PauseWhileTouched,
            value => parse_bool(value).unwrap_or_default().into(),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "false",
            Self::WhileTouched => "true",
            Self::PauseWhileTouched => "pause_while_touched",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WhileTouched => "Enable on Touch",
            Self::PauseWhileTouched => "Pause on Touch",
        }
    }

    pub fn cycle(self, direction: i32) -> Self {
        const MODES: [TouchGate; 3] = [TouchGate::Off, TouchGate::WhileTouched, TouchGate::PauseWhileTouched];
        MODES[(self as usize + direction.rem_euclid(3) as usize) % MODES.len()]
    }

    pub fn allows(self, touched: bool) -> bool {
        match self {
            Self::Off => true,
            Self::WhileTouched => touched,
            Self::PauseWhileTouched => !touched,
        }
    }
}

impl From<bool> for TouchGate {
    fn from(enabled: bool) -> Self {
        if enabled { Self::WhileTouched } else { Self::Off }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecenterGesture {
    Off,
    #[default]
    DoubleTap,
    TwoFingerTap,
}

impl RecenterGesture {
    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => Self::Off,
            "two_finger_tap" => Self::TwoFingerTap,
            _ => Self::DoubleTap,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::DoubleTap => "double_tap",
            Self::TwoFingerTap => "two_finger_tap",
        }
    }

    pub(crate) fn from_index(index: i32) -> Self {
        match index {
            0 => Self::Off,
            2 => Self::TwoFingerTap,
            _ => Self::DoubleTap,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SteeringMode {
    Wheel,
    SideTilt,
    #[default]
    Auto,
}

impl SteeringMode {
    const ALL: [Self; 3] = [Self::Wheel, Self::SideTilt, Self::Auto];

    pub fn from_index(index: i32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    fn key(self) -> &'static str {
        match self {
            Self::Wheel => "wheel",
            Self::SideTilt => "side_tilt",
            Self::Auto => "auto",
        }
    }

    fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|mode| value.eq_ignore_ascii_case(mode.key())).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AimProfile {
    #[default]
    Custom,
    Precision,
    Balanced,
    Responsive,
}

impl AimProfile {
    const ALL: [Self; 4] = [Self::Custom, Self::Precision, Self::Balanced, Self::Responsive];

    pub fn from_index(index: i32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    fn key(self) -> &'static str {
        match self {
            Self::Custom => "custom",
            Self::Precision => "precision",
            Self::Balanced => "balanced",
            Self::Responsive => "responsive",
        }
    }

    fn parse(raw: &str) -> Self {
        Self::ALL.into_iter().find(|p| raw.trim().eq_ignore_ascii_case(p.key())).unwrap_or_default()
    }

    pub(crate) fn factory(self) -> AimTuning {
        let (fine, fast, start, end) = match self {
            Self::Custom => (1.0, DEFAULT_ACCEL_MAX, DEFAULT_ACCEL_MIN_DPS, DEFAULT_ACCEL_MAX_DPS),
            Self::Precision => (0.55, 1.00, 8.0, 60.0),
            Self::Balanced => (0.80, 1.25, 5.0, 50.0),
            Self::Responsive => (1.00, 1.60, 3.0, 38.0),
        };
        AimTuning { x: 1.0, y: 1.0, fine, fast, start, end }
    }
}

/// Each aim profile owns its two axis gains and speed response. Speed is in
/// degrees per second, measured before axis sensitivity and zoom correction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AimTuning {
    pub x: f32,
    pub y: f32,
    pub fine: f32,
    pub fast: f32,
    pub start: f32,
    pub end: f32,
}

impl AimTuning {
    pub(crate) fn scale(self, speed: f32, profile: AimProfile) -> f32 {
        if !speed.is_finite() || speed <= self.start || self.fine == self.fast { return self.fine; }
        let span = self.end - self.start;
        if span <= 1e-3 { return self.fast; }
        let t = ((speed - self.start) / span).clamp(0.0, 1.0);
        // Keep Custom linear so existing acceleration settings retain their feel.
        let delta = (self.fast - self.fine) * t;
        self.fine + if profile == AimProfile::Custom { delta } else { delta * t * (3.0 - 2.0 * t) }
    }

    pub(crate) fn set_start(&mut self, value: f32) { self.start = value.min((self.end - 1.0).max(0.0)); }
    pub(crate) fn set_end(&mut self, value: f32) { self.end = value.max(self.start + 1.0); }

    fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split(',');
        let mut next = || fields.next()?.trim().parse::<f32>().ok().filter(|v| v.is_finite());
        let tuning = Self {
            x: next()?.clamp(0.01, 3.0), y: next()?.clamp(0.01, 3.0),
            fine: next()?.clamp(0.1, 1.0), fast: next()?.clamp(1.0, 4.0),
            start: next()?.clamp(0.0, 100.0), end: next()?.clamp(0.0, 300.0),
        };
        fields.next().is_none().then_some(tuning)
    }

    fn encode(self) -> String {
        [self.x, self.y, self.fine, self.fast, self.start, self.end]
            .map(|v| v.to_string()).join(", ")
    }
}

// One optional INI row per edited profile. The order follows AimProfile::ALL.
const AIM_KEYS: [[&str; 4]; 2] = [
    ["aim_custom", "aim_precision", "aim_balanced", "aim_responsive"],
    ["sniper_custom", "sniper_precision", "sniper_balanced", "sniper_responsive"],
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SteeringProfile {
    // INIs without a selected profile store their tuning in the Custom sliders.
    // New files select a profile explicitly for each vehicle type.
    #[default]
    Custom,
    Responsive,
    Balanced,
    Comfort,
}

impl SteeringProfile {
    const ALL: [Self; 4] = [Self::Custom, Self::Responsive, Self::Balanced, Self::Comfort];

    pub fn from_index(index: i32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    fn key(self) -> &'static str {
        match self {
            Self::Custom => "custom",
            Self::Responsive => "responsive",
            Self::Balanced => "balanced",
            Self::Comfort => "comfort",
        }
    }

    fn tuning(self) -> SteeringTuning {
        let (sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening) = match self {
            Self::Custom => (DEFAULT_STEERING_SENS, DEFAULT_STEERING_DEADZONE_DEG, DEFAULT_STEERING_LOCK_DEG, 0.0, 20.0, 0.0),
            Self::Responsive => (1.1, 1.0, 40.0, 0.25, 10.0, 0.10),
            Self::Balanced => (1.0, 1.5, 45.0, 0.55, 20.0, 0.25),
            Self::Comfort => (1.0, 2.0, 50.0, 0.65, 30.0, 0.40),
        };
        SteeringTuning { sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SteeringTuning {
    pub sensitivity: f32,
    pub deadzone_deg: f32,
    pub lock_deg: f32,
    pub expo: f32,
    pub smoothing_ms: f32,
    pub speed_softening: f32,
}

macro_rules! tuning_keys {
    ($base:literal, $profile:literal) => {[
        concat!($base, $profile, "_sensitivity"),
        concat!($base, $profile, "_deadzone_deg"),
        concat!($base, $profile, "_lock_deg"),
        concat!($base, $profile, "_expo"),
        concat!($base, $profile, "_smoothing_ms"),
        concat!($base, $profile, "_speed_softening"),
    ]};
    ($base:literal) => {[
        tuning_keys!($base, ""),
        tuning_keys!($base, "_responsive"),
        tuning_keys!($base, "_balanced"),
        tuning_keys!($base, "_comfort"),
    ]};
}

const STEERING_KEYS: [[&str; 6]; 4] = tuning_keys!("steering");
const STEERING_ENV: [&str; 6] = [
    "LARP_DS_GYRO_STEERING_SENS", "LARP_DS_GYRO_STEERING_DEADZONE", "LARP_DS_GYRO_STEERING_LOCK",
    "LARP_DS_GYRO_STEERING_EXPO", "LARP_DS_GYRO_STEERING_SMOOTHING", "LARP_DS_GYRO_STEERING_SPEED_SOFTENING",
];
const STEERING_RANGES: [(f32, f32); 6] = [(0.2, 5.0), (0.0, 15.0), (10.0, 90.0), (0.0, 1.0), (0.0, 100.0), (0.0, 0.8)];

impl SteeringTuning {
    fn values(self) -> [f32; 6] {
        [self.sensitivity, self.deadzone_deg, self.lock_deg, self.expo, self.smoothing_ms, self.speed_softening]
    }

    fn from_values([sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening]: [f32; 6]) -> Self {
        let deadzone_deg = deadzone_deg.min(lock_deg - MIN_STEERING_SPAN_DEG);
        Self { sensitivity, deadzone_deg, lock_deg, expo, smoothing_ms, speed_softening }
    }

    pub(crate) fn set_deadzone(&mut self, value: f32) {
        self.deadzone_deg = value.min(self.lock_deg - MIN_STEERING_SPAN_DEG);
    }

    pub(crate) fn set_lock(&mut self, value: f32) {
        self.lock_deg = value.max(self.deadzone_deg + MIN_STEERING_SPAN_DEG);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LateralSettings {
    pub enabled: bool,
    pub mode: SteeringMode,
    pub invert: bool,
    pub touch_gate: TouchGate,
    pub recenter_gesture: RecenterGesture,
    pub profile: SteeringProfile,
    profiles: [SteeringTuning; 4],
}

impl LateralSettings {
    fn new(profile: SteeringProfile) -> Self {
        Self {
            enabled: false,
            mode: SteeringMode::Auto,
            invert: false,
            touch_gate: TouchGate::Off,
            recenter_gesture: RecenterGesture::default(),
            profile,
            profiles: SteeringProfile::ALL.map(SteeringProfile::tuning),
        }
    }

    pub(crate) fn tuning(&self) -> &SteeringTuning {
        &self.profiles[self.profile as usize]
    }

    pub(crate) fn tuning_mut(&mut self) -> &mut SteeringTuning {
        &mut self.profiles[self.profile as usize]
    }

    pub(crate) fn reset_profile(&mut self) {
        *self.tuning_mut() = self.profile.tuning();
    }

    fn read(map: &HashMap<String, String>, keys: &LateralKeys) -> Self {
        Self::read_with_defaults(map, keys, Self::new(SteeringProfile::Custom))
    }

    fn read_override(map: &HashMap<String, String>, keys: &LateralKeys, shared: Self) -> Option<Self> {
        keys.names()
            .any(|key| map.contains_key(key))
            .then(|| Self::read_with_defaults(map, keys, shared))
    }

    fn read_with_defaults(map: &HashMap<String, String>, keys: &LateralKeys, shared: Self) -> Self {
        let get = |key| map.get(key).map(String::as_str);
        let profile = get(keys.profile)
            .and_then(|value| SteeringProfile::ALL.into_iter().find(|profile| value.eq_ignore_ascii_case(profile.key())))
            .unwrap_or(shared.profile);
        let profiles = SteeringProfile::ALL.map(|profile| {
            let defaults = shared.profiles[profile as usize].values();
            SteeringTuning::from_values(std::array::from_fn(|i| {
                let (min, max) = STEERING_RANGES[i];
                get(keys.tuning[profile as usize][i]).and_then(|value| value.parse::<f32>().ok())
                    .filter(|value| value.is_finite())
                    .unwrap_or(defaults[i])
                    .clamp(min, max)
            }))
        });
        Self {
            enabled: get(keys.enabled).and_then(parse_bool).unwrap_or(shared.enabled),
            mode: get(keys.mode).map_or(shared.mode, SteeringMode::parse),
            invert: get(keys.invert).and_then(parse_bool).unwrap_or(shared.invert),
            touch_gate: get(keys.touch_gate).map_or(shared.touch_gate, TouchGate::parse),
            recenter_gesture: get(keys.recenter_gesture).map_or(shared.recenter_gesture, RecenterGesture::parse),
            profile,
            profiles,
        }
    }

    fn write(self, values: &mut Vec<(&'static str, String)>, keys: &LateralKeys) {
        values.extend([
            (keys.enabled, self.enabled.to_string()),
            (keys.mode, self.mode.key().into()),
            (keys.invert, self.invert.to_string()),
            (keys.touch_gate, self.touch_gate.as_str().into()),
            (keys.recenter_gesture, self.recenter_gesture.key().into()),
            (keys.profile, self.profile.key().into()),
        ]);
        for (fields, tuning) in keys.tuning.into_iter().zip(self.profiles) {
            values.extend(fields.into_iter().zip(tuning.values().map(|value| format!("{value:?}"))));
        }
    }
}

struct LateralKeys {
    enabled: &'static str,
    mode: &'static str,
    invert: &'static str,
    touch_gate: &'static str,
    recenter_gesture: &'static str,
    profile: &'static str,
    tuning: [[&'static str; 6]; 4],
}

impl LateralKeys {
    fn names(&self) -> impl Iterator<Item = &'static str> {
        [self.enabled, self.mode, self.invert, self.touch_gate, self.recenter_gesture, self.profile]
            .into_iter().chain(self.tuning.into_iter().flatten())
    }
}

macro_rules! lateral_keys {
    ($prefix:literal) => { LateralKeys {
        enabled: $prefix,
        mode: concat!($prefix, "_mode"),
        invert: concat!($prefix, "_invert"),
        touch_gate: concat!($prefix, "_touch_gate"),
        recenter_gesture: concat!($prefix, "_recenter_gesture"),
        profile: concat!($prefix, "_profile"),
        tuning: tuning_keys!($prefix),
    } };
}

const MOTORCYCLE_KEYS: LateralKeys = lateral_keys!("motorcycle");
const BOAT_KEYS: LateralKeys = lateral_keys!("boat");
const QUAD_KEYS: LateralKeys = lateral_keys!("quad");
const BICYCLE_KEYS: LateralKeys = lateral_keys!("bicycle");
const WATERCRAFT_KEYS: LateralKeys = lateral_keys!("watercraft");

// Map each whole number on the optic to its position between the two
// measured image sizes. The engine can keep reporting zoom input after
// the image has stopped growing.
const fn zoom_levels<const N: usize>(max_size: f32) -> [f32; N] {
    let mut levels = [1.0; N];
    let mut i = 1;
    while i < N - 1 {
        levels[i] = 1.0 + (max_size - 1.0) * (i as f32 / (N - 1) as f32);
        i += 1;
    }
    levels[N - 1] = max_size;
    levels
}

pub(crate) const AFTERMATH_LEVELS: [f32; 7] = zoom_levels(2.133_332); // 3x through 9x
pub(crate) const CONVERT_LEVELS: [f32; 9] = zoom_levels(2.338_892); // 4x through 12x

pub(crate) fn interpolate_zoom<const N: usize>(points: &[f32; N], levels: &[f32; N], size: f32) -> f32 {
    let right = levels.partition_point(|&level| level < size);
    if right == 0 { return points[0]; }
    if right == N { return points[N - 1]; }
    let left = right - 1;
    let mix = (size - levels[left]) / (levels[right] - levels[left]);
    points[left] + (points[right] - points[left]) * mix
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AimMultipliers {
    pub shoulder: f32,
    pub close_shoulder: f32,
    pub sight: f32,
    pub scope: f32,
    pub zoom_3_9: [f32; AFTERMATH_LEVELS.len()],
    pub zoom_4_12: [f32; CONVERT_LEVELS.len()],
}

impl Default for AimMultipliers {
    fn default() -> Self {
        Self {
            shoulder: 1.0, close_shoulder: 1.0, sight: 1.0, scope: 1.0,
            zoom_3_9: [1.0; AFTERMATH_LEVELS.len()], zoom_4_12: [1.0; CONVERT_LEVELS.len()],
        }
    }
}

fn parse_zoom_curve<const N: usize>(raw: Option<&String>) -> [f32; N] {
    let mut points = [1.0; N];
    if let Some(raw) = raw {
        for (point, s) in points.iter_mut().zip(raw.split(',')) {
            if let Ok(value) = s.trim().parse::<f32>() && value.is_finite() {
                *point = value.clamp(0.5, 1.5);
            }
        }
    }
    points
}

/// Prefer the whole-number curve. Import earlier settings in memory and
/// keep the original keys on disk, even after the first edit.
fn read_zoom<const N: usize, const M: usize>(
    map: &HashMap<String, String>, key: &str, levels: &[f32; N], previous: [f32; M], slope: f32,
) -> [f32; N] {
    if let Some(raw) = map.get(&format!("{key}_levels")) {
        return parse_zoom_curve(Some(raw));
    }
    if let Some(raw) = map.get(&format!("{key}_magnification")) {
        let old = parse_zoom_curve(Some(raw));
        return levels.map(|size| interpolate_zoom(&old, &previous, size));
    }
    // Original travel curves have eleven points. Use the user's full-zoom
    // value for the entire plateau at the end of the camera's optical range.
    let travel = map.get(key);
    let old = parse_zoom_curve::<11>(travel);
    std::array::from_fn(|i| {
        if i == N - 1 { return old[10]; }
        let x = ((levels[i] - 1.0) * 10.0 / slope).clamp(0.0, 10.0);
        let left = (x as usize).min(9);
        old[left] + (old[left + 1] - old[left]) * (x - left as f32)
    })
}

fn format_zoom_curve(points: &[f32]) -> String {
    points.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub gain_x: f32,
    pub gain_y: f32,
    /// Gains while aiming a sniper rifle. Always positive: the signs of `gain_x` and
    /// `gain_y` (`invert_x`, `invert_y`) apply to them too, see [`Settings::gains`].
    pub sniper_gain_x: f32,
    pub sniper_gain_y: f32,
    pub smoothing_ms: f32,
    pub tightening_dps: f32,
    pub deadzone_dps: f32,
    pub accel_max: f32,
    pub accel_min_dps: f32,
    pub accel_max_dps: f32,
    pub activation: ActivationMode,
    pub custom_l2_threshold: bool,
    pub l2_threshold: f32,
    pub passenger_activation: ActivationMode,
    pub passenger_custom_l2_threshold: bool,
    pub passenger_l2_threshold: f32,
    pub space: GyroSpace,
    pub driving: DrivingMode,
    pub driver_aim_priority: bool,
    /// Freeze and precision are independent bits so old freeze-only profiles keep their behavior.
    pub sniper_r2_freeze: bool,
    pub r2_precision: bool,
    pub r2_precision_gain: f32,
    pub r2_freeze_fallback: f32,
    pub r2_require_l2: bool,
    pub r2_use_fallback: bool,
    pub r2_precision_threshold: f32,
    pub r2_freeze_mode: FreezeMode,
    pub sniper_r2_threshold: f32,
    pub scope_matching: f32,
    pub aim_multipliers: AimMultipliers,
    pub aim_profile: AimProfile,
    pub sniper_profile: AimProfile,
    /// General and sniper overrides. Untouched slots use the original INI axis
    /// sensitivities and Custom acceleration, including in older profiles.
    pub aim_tunings: [[Option<AimTuning>; 4]; 2],
    pub auto_calibrate: bool,
    pub touch_gate: TouchGate,
    pub shoulder_clutch: bool,
    /// Tilt-based gyro steering wheel while driving.
    pub steering: bool,
    pub steering_mode: SteeringMode,
    pub steering_profile: SteeringProfile,
    pub steering_profiles: [SteeringTuning; 4],
    pub steering_invert: bool,
    pub steering_touch_gate: TouchGate,
    pub steering_recenter_gesture: RecenterGesture,
    pub adaptive_vehicle_response: bool,
    pub vehicle_response_strength: f32,
    pub response_toggle_key: Option<u32>,
    pub response_toggle_pad: ResponseTogglePad,
    pub plane: PlaneSettings,
    pub helicopter: PlaneSettings,
    pub motorcycle: LateralSettings,
    pub boat: LateralSettings,
    /// When an INI omits all keys for a quad or bicycle, it follows motorcycle settings.
    pub quad: Option<LateralSettings>,
    pub bicycle: Option<LateralSettings>,
    /// Jet skis follow boat settings when the INI has no watercraft keys.
    pub watercraft: Option<LateralSettings>,
    /// Virtual-key code to toggle the live settings menu (`None` = disabled). Default: `VK_F4` (`0x73`).
    pub menu_vk: Option<u32>,
    /// Leave the configured key intact when its shortcut is switched off.
    pub keyboard_menu: bool,
    /// Allow the standalone overlay's bumper and D-pad shortcut.
    pub controller_menu: bool,
    /// Register a native Settings page when the VISE host supports it.
    pub native_menu: bool,
    /// Check GitHub once per session for a newer GyroAim release.
    pub check_updates: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneSettings {
    pub enabled: bool,
    pub roll_sensitivity: f32,
    pub pitch_sensitivity: f32,
    pub deadzone_deg: f32,
    pub roll_lock_deg: f32,
    pub pitch_lock_deg: f32,
    pub invert_roll: bool,
    pub invert_pitch: bool,
    pub touch_gate: TouchGate,
    pub recenter_gesture: RecenterGesture,
}

impl Default for PlaneSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            roll_sensitivity: 1.0,
            pitch_sensitivity: 1.0,
            deadzone_deg: DEFAULT_PLANE_DEADZONE_DEG,
            roll_lock_deg: DEFAULT_PLANE_ROLL_LOCK_DEG,
            pitch_lock_deg: DEFAULT_PLANE_PITCH_LOCK_DEG,
            invert_roll: false,
            invert_pitch: false,
            touch_gate: TouchGate::Off,
            recenter_gesture: RecenterGesture::default(),
        }
    }
}

impl PlaneSettings {
    fn with_valid_deadzone(mut self) -> Self {
        self.set_deadzone(self.deadzone_deg);
        self
    }

    pub(crate) fn set_deadzone(&mut self, value: f32) {
        self.deadzone_deg = value.min(self.roll_lock_deg.min(self.pitch_lock_deg) - MIN_STEERING_SPAN_DEG);
    }

    pub(crate) fn set_roll_lock(&mut self, value: f32) {
        self.roll_lock_deg = value.max(self.deadzone_deg + MIN_STEERING_SPAN_DEG);
    }

    pub(crate) fn set_pitch_lock(&mut self, value: f32) {
        self.pitch_lock_deg = value.max(self.deadzone_deg + MIN_STEERING_SPAN_DEG);
    }
}

static LIVE_SETTINGS: LazyLock<RwLock<Settings>> = LazyLock::new(|| RwLock::new(Settings::default()));
static SETTINGS_REV: AtomicU64 = AtomicU64::new(1);
static INI: Mutex<Option<IniFile>> = Mutex::new(None);

// A first slider edit saves all six values. Do not copy temporary environment
// overrides into the untouched fields of that new profile.
fn preserve_aim_seeds(edits: &mut BTreeMap<&str, Option<String>>, file: &Settings, loaded: &Settings) {
    if file == loaded { return; }
    for (sniper, keys) in [false, true].into_iter().zip(AIM_KEYS) {
        for (profile, key) in AimProfile::ALL.into_iter().zip(keys) {
            let Some(Some(raw)) = edits.get_mut(key) else { continue };
            let Some(mut edited) = AimTuning::parse(raw) else { continue };
            if edited == profile.factory() { continue; }
            let seed = loaded.tuning_for(sniper, profile);
            let original = file.tuning_for(sniper, profile);
            if edited.x == seed.x { edited.x = original.x; }
            if edited.y == seed.y { edited.y = original.y; }
            if edited.fast == seed.fast { edited.fast = original.fast; }
            if edited.start == seed.start { edited.start = original.start; }
            if edited.end == seed.end { edited.end = original.end; }
            *raw = edited.encode();
        }
    }
}

#[derive(Default)]
struct IniEdits(BTreeMap<&'static str, Option<String>>);

impl IniEdits {
    fn record(&mut self, before: Settings, after: Settings) {
        let before_values: BTreeMap<_, _> = before.ini_values(true).into_iter().collect();
        for (key, value) in after.ini_values(false) {
            if before_values.get(key) != Some(&value) {
                self.0.insert(key, Some(value));
            }
        }
        for ((key, old), (_, new)) in before.aim_slots().zip(after.aim_slots()) {
            if old.is_some() && new.is_none() { self.0.insert(key, None); }
        }
        for ((old, _), (new, keys)) in before.lateral_overrides().into_iter().zip(after.lateral_overrides()) {
            if old.is_some() && new.is_none() {
                self.0.extend(keys.names().map(|key| (key, None)));
            }
        }
    }

    fn apply(&self, existing: &str) -> String {
        self.apply_with_env(existing, |_| None)
    }

    fn apply_with_env(&self, existing: &str, env: impl Fn(&str) -> Option<String>) -> String {
        let mut edits = self.0.clone();
        let keys = parse_ini(existing);
        let file = Settings::parse_with_env(existing, |_| None);
        if AIM_KEYS.iter().flatten().any(|key| edits.contains_key(key)) {
            let loaded = Settings::parse_with_env(existing, env);
            preserve_aim_seeds(&mut edits, &file, &loaded);
        }
        for (group, parent, effective) in [
            (&QUAD_KEYS, &MOTORCYCLE_KEYS, file.quad()),
            (&BICYCLE_KEYS, &MOTORCYCLE_KEYS, file.bicycle()),
            (&WATERCRAFT_KEYS, &BOAT_KEYS, file.watercraft()),
        ] {
            let has_edit = group.names().any(|key| edits.get(key).is_some_and(Option::is_some));
            let has_override = group.names().any(|key| keys.contains_key(key));
            let parent_edited = parent.names().any(|key| edits.contains_key(key));
            if has_edit || (has_override && parent_edited) {
                let mut values = Vec::new();
                effective.write(&mut values, group);
                for ((key, value), parent_key) in values.into_iter().zip(parent.names()) {
                    if !keys.contains_key(key) && (has_edit || edits.contains_key(parent_key)) {
                        edits.entry(key).or_insert(Some(value));
                    }
                }
            }
        }
        // Older files used the on-foot mode in passenger seats. Keep that
        // original choice when the on-foot mode is edited first.
        if edits.contains_key("activation") && !keys.contains_key("passenger_activation") {
            edits.entry("passenger_activation").or_insert_with(|| Some(file.passenger_activation.as_str().into()));
        }
        // Give older files their own sniper values before editing shared axes.
        for (aim, sniper, value) in [
            ("sensitivity_x", "sniper_sensitivity_x", file.sniper_gain_x),
            ("sensitivity_y", "sniper_sensitivity_y", file.sniper_gain_y),
        ] {
            if edits.contains_key(aim) && !keys.contains_key(sniper) {
                edits.entry(sniper).or_insert_with(|| Some(gain_percent(value)));
            }
        }
        edit_ini(existing, edits)
    }

    fn apply_to_settings(&self, settings: Settings) -> Settings {
        let text = settings.ini_values(false).into_iter()
            .map(|(key, value)| format!("{key} = {value}\n"))
            .collect::<String>();
        Settings::parse_with_env(&self.apply(&text), |_| None)
    }
}

struct IniFile {
    path: PathBuf,
    pending: IniEdits,
    read_failed: bool,
}

impl IniFile {
    fn new(path: &Path) -> Self {
        Self { path: path.to_owned(), pending: IniEdits::default(), read_failed: false }
    }

    fn read(&mut self) -> io::Result<(String, bool)> {
        let result = read_or_create_ini(&self.path);
        self.read_failed = result.is_err();
        if let Err(err) = &result {
            tracing::warn!(%err, path = %self.path.display(), "GyroAim failed to read INI");
        }
        result
    }

    fn save_pending(&mut self, existing: String) -> String {
        if self.pending.0.is_empty() { return existing; }
        let text = self.pending.apply_with_env(&existing, |key| std::env::var(key).ok());
        if text != existing && let Err(err) = save_text(&self.path, &text) {
            tracing::warn!(%err, path = %self.path.display(), "GyroAim failed to save INI");
        } else {
            self.pending.0.clear();
        }
        text
    }

    fn apply_edits(
        &mut self, edits: IniEdits, live: Settings, env: impl Fn(&str) -> Option<String>,
    ) -> (Settings, Option<String>) {
        self.pending.0.extend(edits.0);
        let recovering = self.read_failed;
        let Ok((existing, _)) = self.read() else { return (live, None); };
        let recovered = recovering.then(|| self.pending.apply_to_settings(Settings::parse_with_env(&existing, env)));
        let edited = self.save_pending(existing);
        (recovered.unwrap_or(live), recovering.then_some(edited))
    }
}

fn read_or_create_ini(path: &Path) -> io::Result<(String, bool)> {
    match std::fs::read_to_string(path) {
        Ok(text) => return Ok((text, false)),
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        Err(err) => match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(err),
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            Err(_) => {}
        },
    }
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::File::create_new(path) {
        Ok(mut file) => {
            file.write_all(DEFAULT_INI.as_bytes())?;
            Ok((DEFAULT_INI.to_string(), true))
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::read_to_string(path).map(|text| (text, false))
        }
        Err(err) => Err(err),
    }
}

pub fn current() -> Settings {
    *LIVE_SETTINGS.read().unwrap_or_else(|e| e.into_inner())
}

pub fn revision() -> u64 {
    SETTINGS_REV.load(Ordering::Acquire)
}

pub fn set_live(settings: Settings) {
    *LIVE_SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = settings;
    SETTINGS_REV.fetch_add(1, Ordering::Release);
}

pub fn update_and_save(before: Settings, after: Settings) -> Settings {
    let mut ini = INI.lock().unwrap_or_else(|e| e.into_inner());
    let mut edits = IniEdits::default();
    edits.record(before, after);
    if edits.0.is_empty() { return current(); }
    let live = current();
    let next = if live == before { after } else { edits.apply_to_settings(live) };
    let (next, _recovered) = match ini.as_mut() {
        Some(file) => file.apply_edits(edits, next, |key| std::env::var(key).ok()),
        None => (next, None),
    };
    set_live(next);
    drop(ini);
    #[cfg(pengvin)]
    if let Some(text) = _recovered {
        sync_to_host(Settings::parse_with_env(&text, |_| None));
    } else {
        sync_changed_to_host(after, before);
    }
    next
}

pub fn reload_from_disk() -> Option<Settings> {
    let mut ini = INI.lock().unwrap_or_else(|e| e.into_inner());
    let file = ini.as_mut()?;
    let (existing, _) = file.read().ok()?;
    let text = file.save_pending(existing);
    let next = Settings::parse_with_env(&text, |key| std::env::var(key).ok());
    set_live(next);
    drop(ini);
    #[cfg(pengvin)]
    sync_to_host(Settings::parse_with_env(&text, |_| None));
    Some(next)
}

#[cfg(pengvin)]
fn reset_and_save() {
    let mut ini = INI.lock().unwrap_or_else(|e| e.into_inner());
    let defaults = Settings::default();
    if let Some(file) = ini.as_mut() {
        let edits = IniEdits(defaults.ini_values(false).into_iter()
            .map(|(key, value)| (key, Some(value)))
            .chain(AIM_KEYS.into_iter().flatten().map(|key| (key, None))).collect());
        file.apply_edits(edits, defaults, |key| std::env::var(key).ok());
    }
    set_live(defaults);
    drop(ini);
    sync_to_host(defaults);
}

/// Writes `text` to `path` by replacing a temporary file, so a failed write
/// never truncates the user's existing configuration.
pub(crate) fn save_text(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.ini".into());
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn parse_vk(raw: &str) -> Option<u32> {
    let s = raw.trim().to_ascii_uppercase();
    if s.is_empty() || matches!(s.as_str(), "NONE" | "OFF" | "0" | "DISABLED") {
        return None;
    }
    if let Some(hex) = s.strip_prefix("0X") {
        return u32::from_str_radix(hex, 16).ok().filter(|&v| v > 0 && v < 256);
    }
    match s.as_str() {
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PGUP" | "PAGEUP" | "PAGE_UP" => Some(0x21),
        "PGDN" | "PAGEDOWN" | "PAGE_DOWN" => Some(0x22),
        "SCROLLLOCK" | "SCROLL_LOCK" => Some(0x91),
        "PAUSE" => Some(0x13),
        _ => None,
    }
}

pub fn format_vk(vk: Option<u32>) -> String {
    match vk {
        None => "none".into(),
        Some(0x70..=0x7B) => format!("F{}", vk.unwrap() - 0x6F),
        Some(0x2D) => "Insert".into(),
        Some(0x2E) => "Delete".into(),
        Some(0x24) => "Home".into(),
        Some(0x23) => "End".into(),
        Some(0x21) => "PgUp".into(),
        Some(0x22) => "PgDn".into(),
        Some(0x91) => "ScrollLock".into(),
        Some(0x13) => "Pause".into(),
        Some(v) => format!("0x{v:02X}"),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponseTogglePad {
    #[default]
    Unbound,
    HoldTouchpadEdge,
    RightStickLeft,
}

impl ResponseTogglePad {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::HoldTouchpadEdge,
            2 => Self::RightStickLeft,
            _ => Self::Unbound,
        }
    }

    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "hold_touchpad_edge" | "hold_create" | "create_left" | "create_right" => Self::HoldTouchpadEdge,
            "r3_left" => Self::RightStickLeft,
            _ => Self::Unbound,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Unbound => "none",
            Self::HoldTouchpadEdge => "hold_touchpad_edge",
            Self::RightStickLeft => "r3_left",
        }
    }
}

impl Settings {
    const RESPONSE_KEYS: [Option<u32>; 15] = [
        None, Some(0x24), Some(0x23), Some(0x70), Some(0x71), Some(0x72), Some(0x73),
        Some(0x74), Some(0x75), Some(0x76), Some(0x77), Some(0x78), Some(0x79), Some(0x7A), Some(0x7B),
    ];

    pub fn response_hotkey(&self) -> Option<u32> {
        self.response_toggle_key.filter(|&vk| self.menu_hotkey() != Some(vk))
    }

    pub fn response_key_index(&self) -> i32 {
        Self::RESPONSE_KEYS.iter().position(|&key| key == self.response_toggle_key).unwrap_or(0) as i32
    }

    pub fn set_response_key_index(&mut self, index: i32) {
        self.response_toggle_key = Self::RESPONSE_KEYS.get(index as usize).copied().flatten();
    }

    pub fn menu_hotkey(self) -> Option<u32> {
        self.menu_vk.filter(|_| self.keyboard_menu)
    }

    pub fn set_keyboard_menu(&mut self, enabled: bool) {
        self.keyboard_menu = enabled;
        if enabled && self.menu_vk.is_none() {
            self.menu_vk = Some(DEFAULT_MENU_VK);
        }
    }
}

#[test]
fn automatic_response_preserves_the_old_opt_out_and_strength() {
    let legacy = Settings::parse_with_env("adaptive_car_response = false\ncar_response_strength = 0.8\n", |_| None);
    assert!(!legacy.adaptive_vehicle_response);
    assert_eq!(legacy.vehicle_response_strength, 0.8);
    let current = Settings::parse_with_env(
        "adaptive_car_response = false\ncar_response_strength = 0.8\nadaptive_vehicle_response = true\nvehicle_response_strength = 0.35\n",
        |_| None,
    );
    assert!(current.adaptive_vehicle_response);
    assert_eq!(current.vehicle_response_strength, 0.35);
}

#[test]
fn response_hotkey_is_opt_in_and_yields_to_the_menu_hotkey() {
    let mut settings = Settings::parse_with_env("menu_key = Home\nkeyboard_menu = true\n", |_| None);
    assert_eq!(settings.response_hotkey(), None);
    settings.set_response_key_index(1);
    assert_eq!(settings.response_hotkey(), None);
    settings.set_keyboard_menu(false);
    assert_eq!(settings.response_hotkey(), Some(0x24));

    let supported = settings.render_ini("", |_| None);
    assert_eq!(Settings::parse_with_env(&supported, |_| None).response_hotkey(), Some(0x24));
    let unsupported = Settings::parse_with_env("response_toggle_key = Pause\n", |_| None);
    assert_eq!(unsupported.response_hotkey(), None);
}

#[test]
fn response_gesture_preserves_an_existing_opt_in() {
    for key in ["hold_touchpad_edge", "hold_create", "create_left", "create_right"] {
        let settings = Settings::parse_with_env(&format!("response_toggle_pad = {key}\n"), |_| None);
        assert_eq!(settings.response_toggle_pad, ResponseTogglePad::HoldTouchpadEdge);
        assert!(settings.render_ini("", |_| None).contains("response_toggle_pad = hold_touchpad_edge\n"));
    }
    let unbound = Settings::parse_with_env("response_toggle_pad = none\n", |_| None);
    assert_eq!(unbound.response_toggle_pad, ResponseTogglePad::Unbound);
    let chord = Settings::parse_with_env("response_toggle_pad = r3_left\n", |_| None);
    assert_eq!(chord.response_toggle_pad, ResponseTogglePad::RightStickLeft);
    assert!(chord.render_ini("", |_| None).contains("response_toggle_pad = r3_left\n"));
}

#[test]
fn steering_mode_round_trips_independently_of_the_tuning_profile() {
    let text = "steering_profile = balanced\nsteering_balanced_smoothing_ms = 31\n";
    let mut settings = Settings::parse_with_env(text, |_| None);
    let tuning = settings.steering_tuning();
    assert_eq!(settings.steering_mode, SteeringMode::Auto);
    for mode in [SteeringMode::Wheel, SteeringMode::SideTilt, SteeringMode::Auto] {
        settings.steering_mode = mode;
        let rendered = settings.render_ini(text, |_| None);
        let loaded = Settings::parse_with_env(&rendered, |_| None);
        assert_eq!(loaded.steering_mode, mode);
        assert_eq!(loaded.steering_profile, SteeringProfile::Balanced);
        assert_eq!(loaded.steering_tuning(), tuning);
    }
}

#[test]
fn default_steering_profile_and_tuning_can_override_saved_values() {
    let existing = "steering_profile = comfort\nsteering_sensitivity = 1.8\n";
    let env = |key: &str| match key {
        "LARP_DS_GYRO_STEERING_PROFILE" => Some("custom".into()),
        "LARP_DS_GYRO_STEERING_SENS" => Some("1.0".into()),
        _ => None,
    };
    let settings = Settings::parse_with_env(existing, env);
    assert_eq!(settings.steering_profile, SteeringProfile::Custom);
    assert_eq!(settings.steering_tuning().sensitivity, 1.0);
    let saved = settings.render_ini(existing, env);
    let restored = Settings::parse_with_env(&saved, |_| None);
    assert_eq!(restored.steering_profile, SteeringProfile::Comfort);
    assert_eq!(restored.steering_profiles[SteeringProfile::Custom as usize].sensitivity, 1.8);
}

#[test]
fn vehicle_recenter_gestures_keep_separate_choices_when_saved() {
    let existing = "steering_touch_gate = pause_while_touched\n";
    let mut settings = Settings::parse_with_env(existing, |_| None);
    assert_eq!(settings.steering_recenter_gesture, RecenterGesture::TwoFingerTap);
    settings.motorcycle.recenter_gesture = RecenterGesture::Off;
    settings.boat.recenter_gesture = RecenterGesture::TwoFingerTap;
    settings.plane.recenter_gesture = RecenterGesture::TwoFingerTap;
    settings.helicopter.recenter_gesture = RecenterGesture::Off;
    let saved = settings.render_ini(existing, |_| None);
    assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
}

#[test]
fn touch_gates_round_trip_independently_and_accept_legacy_booleans() {
    let old = Settings::parse_with_env("touch_gate = true\n", |_| None);
    assert_eq!(old.touch_gate, TouchGate::WhileTouched);
    assert_eq!(old.steering_touch_gate, TouchGate::Off);
    let explicitly_off = Settings::parse_with_env("steering_touch_gate = false\n", |_| None);
    assert_eq!(explicitly_off.steering_touch_gate, TouchGate::Off);
    assert_eq!(old.plane.touch_gate, TouchGate::Off);
    let settings = Settings::parse_with_env(
        "touch_gate = true\nsteering_touch_gate = pause_while_touched\nplane_touch_gate = false\n",
        |_| None,
    );
    assert!(settings.touch_gate.allows(true));
    assert!(!settings.touch_gate.allows(false));
    assert!(!settings.steering_touch_gate.allows(true));
    assert!(settings.steering_touch_gate.allows(false));
    let saved = settings.render_ini("touch_gate = true\n", |_| None);
    assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
}

#[test]
fn profiles_preserve_legacy_custom_edits_and_restore_only_the_selected_profile() {
    let existing = "steering_expo = 0.30\nsteering_sensitivity = 1.40\nsteering_touch_gate = pause_while_touched\n";
    let mut settings = Settings::parse_with_env(existing, |_| None);
    assert_eq!(settings.steering_profile, SteeringProfile::Custom);
    assert_eq!(settings.steering_tuning().sensitivity, 1.4);
    settings.steering_profile = SteeringProfile::Responsive;
    settings.steering_tuning_mut().smoothing_ms = 25.0;
    settings.steering_profile = SteeringProfile::Comfort;
    settings.steering_tuning_mut().speed_softening = 0.55;

    let saved = settings.render_ini(existing, |_| None);
    let mut loaded = Settings::parse_with_env(&saved, |_| None);
    assert_eq!(loaded.steering_profile, SteeringProfile::Comfort);
    assert_eq!(loaded.steering_tuning().speed_softening, 0.55);
    loaded.reset_steering_profile();
    assert_eq!(loaded.steering_tuning(), SteeringProfile::Comfort.tuning());
    loaded.steering_profile = SteeringProfile::Responsive;
    assert_eq!(loaded.steering_tuning().smoothing_ms, 25.0);
    loaded.steering_profile = SteeringProfile::Custom;
    assert_eq!(loaded.steering_tuning().sensitivity, 1.4);
    assert_eq!(loaded.steering_tuning().expo, 0.3);
    assert_eq!(loaded.steering_touch_gate, TouchGate::PauseWhileTouched);
}

#[test]
fn changing_profile_does_not_save_a_temporary_tuning_override() {
    let existing = "steering_profile = balanced\nsteering_balanced_smoothing_ms = 30\n";
    let env = |key: &str| (key == "LARP_DS_GYRO_STEERING_SMOOTHING").then(|| "65".into());
    let mut settings = Settings::parse_with_env(existing, env);
    assert_eq!(settings.steering_tuning().smoothing_ms, 65.0);
    settings.steering_profile = SteeringProfile::Comfort;
    let saved = settings.render_ini(existing, env);
    let mut restored = Settings::parse_with_env(&saved, |_| None);
    assert_eq!(restored.steering_profile, SteeringProfile::Comfort);
    restored.steering_profile = SteeringProfile::Balanced;
    assert_eq!(restored.steering_tuning().smoothing_ms, 30.0);
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            gain_x: 1.0,
            gain_y: 1.0,
            sniper_gain_x: 1.0,
            sniper_gain_y: 1.0,
            smoothing_ms: DEFAULT_SMOOTHING_MS,
            tightening_dps: DEFAULT_TIGHTENING_DPS,
            deadzone_dps: DEFAULT_DEADZONE_DPS,
            accel_max: DEFAULT_ACCEL_MAX,
            accel_min_dps: DEFAULT_ACCEL_MIN_DPS,
            accel_max_dps: DEFAULT_ACCEL_MAX_DPS,
            activation: ActivationMode::L2Hold,
            custom_l2_threshold: false,
            l2_threshold: 100.0,
            passenger_activation: ActivationMode::L2Hold,
            passenger_custom_l2_threshold: false,
            passenger_l2_threshold: 100.0,
            space: GyroSpace::Player,
            driving: DrivingMode::R3Toggle,
            driver_aim_priority: false,
            sniper_r2_freeze: true,
            r2_precision: true,
            r2_precision_gain: 15.0,
            r2_freeze_fallback: 35.0,
            r2_require_l2: true,
            r2_use_fallback: false,
            r2_precision_threshold: 3.0,
            r2_freeze_mode: FreezeMode::default(),
            sniper_r2_threshold: 3.0,
            scope_matching: 100.0,
            aim_multipliers: AimMultipliers::default(),
            aim_profile: AimProfile::Balanced,
            sniper_profile: AimProfile::Precision,
            aim_tunings: [[None; 4]; 2],
            auto_calibrate: true,
            touch_gate: TouchGate::Off,
            shoulder_clutch: false,
            steering: false,
            steering_mode: SteeringMode::default(),
            steering_profile: SteeringProfile::Balanced,
            steering_profiles: SteeringProfile::ALL.map(SteeringProfile::tuning),
            steering_invert: false,
            steering_touch_gate: TouchGate::Off,
            steering_recenter_gesture: RecenterGesture::default(),
            adaptive_vehicle_response: true,
            vehicle_response_strength: 0.5,
            response_toggle_key: None,
            response_toggle_pad: ResponseTogglePad::default(),
            plane: PlaneSettings::default(),
            helicopter: PlaneSettings::default(),
            motorcycle: LateralSettings::new(SteeringProfile::Balanced),
            boat: LateralSettings::new(SteeringProfile::Comfort),
            quad: Some(LateralSettings::new(SteeringProfile::Responsive)),
            bicycle: Some(LateralSettings::new(SteeringProfile::Responsive)),
            watercraft: Some(LateralSettings::new(SteeringProfile::Balanced)),
            menu_vk: Some(DEFAULT_MENU_VK),
            keyboard_menu: true,
            controller_menu: true,
            native_menu: true,
            check_updates: true,
        }
    }
}

impl Settings {
    pub(crate) fn quad(&self) -> &LateralSettings { self.quad.as_ref().unwrap_or(&self.motorcycle) }
    pub(crate) fn bicycle(&self) -> &LateralSettings { self.bicycle.as_ref().unwrap_or(&self.motorcycle) }
    pub(crate) fn watercraft(&self) -> &LateralSettings { self.watercraft.as_ref().unwrap_or(&self.boat) }

    pub(crate) fn quad_mut(&mut self) -> &mut LateralSettings { self.quad.get_or_insert(self.motorcycle) }
    pub(crate) fn bicycle_mut(&mut self) -> &mut LateralSettings { self.bicycle.get_or_insert(self.motorcycle) }
    pub(crate) fn watercraft_mut(&mut self) -> &mut LateralSettings { self.watercraft.get_or_insert(self.boat) }

    pub(crate) fn motorcycle(&self) -> &LateralSettings { &self.motorcycle }
    pub(crate) fn motorcycle_mut(&mut self) -> &mut LateralSettings { &mut self.motorcycle }
    pub(crate) fn boat(&self) -> &LateralSettings { &self.boat }
    pub(crate) fn boat_mut(&mut self) -> &mut LateralSettings { &mut self.boat }

    pub fn steering_tuning(&self) -> SteeringTuning {
        self.steering_profiles[self.steering_profile as usize]
    }

    pub fn steering_tuning_mut(&mut self) -> &mut SteeringTuning {
        &mut self.steering_profiles[self.steering_profile as usize]
    }

    pub fn reset_steering_profile(&mut self) {
        *self.steering_tuning_mut() = self.steering_profile.tuning();
    }

    #[cfg(not(pengvin))]
    pub fn load(ini_path: &Path) -> Self {
        Self::load_ini(ini_path).0
    }

    pub(crate) fn load_ini(ini_path: &Path) -> (Self, bool) {
        let mut ini = INI.lock().unwrap_or_else(|e| e.into_inner());
        let env = |key: &str| std::env::var(key).ok();
        let same_file = ini.as_ref().is_some_and(|file| file.path == ini_path);
        if !same_file {
            *ini = Some(IniFile::new(ini_path));
        }
        let file = ini.as_mut().unwrap();
        let (loaded, first_start) = match file.read() {
            Ok((text, created)) => (Self::parse_with_env(&file.save_pending(text), env), created),
            Err(_) if same_file => (current(), false),
            Err(_) => (Self::parse_with_env(DEFAULT_INI, env), false),
        };
        set_live(loaded);
        (loaded, first_start)
    }

    /// Writes these settings into `existing` INI text. Values are replaced in
    /// place, so comments, ordering and unknown keys survive; missing keys are
    /// appended. A setting that only differs from the file because a
    /// `LARP_DS_GYRO_*` environment variable overrides it keeps the file's
    /// value, so a temporary override never gets saved permanently.
    #[cfg(test)]
    pub fn render_ini(&self, existing: &str, env: impl Fn(&str) -> Option<String>) -> String {
        let file = Self::parse_with_env(existing, |_| None);
        let loaded = Self::parse_with_env(existing, env);
        let mut out = *self;
        macro_rules! keep_file_value {
            ($($($field:ident).+),* $(,)?) => {$(
                if self.$($field).+ == loaded.$($field).+ && loaded.$($field).+ != file.$($field).+ {
                    out.$($field).+ = file.$($field).+;
                }
            )*};
        }
        keep_file_value!(
            enabled, gain_x, gain_y, sniper_gain_x, sniper_gain_y, smoothing_ms, tightening_dps,
            driver_aim_priority,
            sniper_r2_freeze,
            r2_precision,
            r2_precision_gain,
            r2_freeze_fallback,
            r2_require_l2,
            r2_use_fallback,
            r2_precision_threshold,
            r2_freeze_mode,
            sniper_r2_threshold,
            scope_matching,
            aim_profile,
            sniper_profile,
            deadzone_dps, accel_max,
            accel_min_dps, accel_max_dps, activation, custom_l2_threshold, l2_threshold,
            passenger_activation, passenger_custom_l2_threshold, passenger_l2_threshold,
            space, driving, auto_calibrate, touch_gate, shoulder_clutch,
            steering, steering_invert, steering_touch_gate, steering_profile,
            plane.enabled, plane.roll_sensitivity, plane.pitch_sensitivity, plane.deadzone_deg,
            plane.roll_lock_deg, plane.pitch_lock_deg, plane.invert_roll, plane.invert_pitch, plane.touch_gate, menu_vk,
            keyboard_menu, controller_menu, native_menu, check_updates,
        );
        for index in 0..SteeringProfile::ALL.len() {
            let file = file.steering_profiles[index].values();
            let loaded = loaded.steering_profiles[index].values();
            let current = out.steering_profiles[index].values();
            out.steering_profiles[index] = SteeringTuning::from_values(std::array::from_fn(|i| {
                if current[i] == loaded[i] { file[i] } else { current[i] }
            }));
        }

        let file_values: BTreeMap<_, _> = file.ini_values(false).into_iter().collect();
        let existing_keys = parse_ini(existing);
        let mut edits: BTreeMap<_, _> = out.ini_values(false).into_iter()
            .filter(|(key, value)| file_values.get(key) != Some(value) || !existing_keys.contains_key(*key))
            .map(|(key, value)| (key, Some(value)))
            .collect();
        edits.extend(out.aim_slots().filter(|(_, t)| t.is_none()).map(|(key, _)| (key, None)));
        edits.extend(out.lateral_overrides().into_iter()
            .filter(|(settings, _)| settings.is_none())
            .flat_map(|(_, keys)| keys.names())
            .map(|key| (key, None)));
        preserve_aim_seeds(&mut edits, &file, &loaded);
        edit_ini(existing, edits)
    }

    fn lateral_overrides(&self) -> [(Option<LateralSettings>, &'static LateralKeys); 3] {
        [(self.quad, &QUAD_KEYS), (self.bicycle, &BICYCLE_KEYS), (self.watercraft, &WATERCRAFT_KEYS)]
    }

    fn ini_values(&self, include_inherited: bool) -> Vec<(&'static str, String)> {
        let mut values = vec![
            ("enabled", self.enabled.to_string()),
            ("menu_key", format_vk(self.menu_vk)),
            ("keyboard_menu", self.keyboard_menu.to_string()),
            ("controller_menu", self.controller_menu.to_string()),
            ("menu_ui", if self.native_menu { "auto" } else { "standalone" }.into()),
            ("check_updates", self.check_updates.to_string()),
            ("sensitivity_x", gain_percent(self.gain_x)),
            ("sensitivity_y", gain_percent(self.gain_y)),
            ("sniper_sensitivity_x", gain_percent(self.sniper_gain_x)),
            ("sniper_sensitivity_y", gain_percent(self.sniper_gain_y)),
            ("invert_x", (self.gain_x < 0.0).to_string()),
            ("invert_y", (self.gain_y < 0.0).to_string()),
            ("activation", self.activation.as_str().to_string()),
            ("custom_l2_threshold", self.custom_l2_threshold.to_string()),
            ("l2_threshold", self.l2_threshold.to_string()),
            ("passenger_activation", self.passenger_activation.as_str().to_string()),
            ("passenger_custom_l2_threshold", self.passenger_custom_l2_threshold.to_string()),
            ("passenger_l2_threshold", self.passenger_l2_threshold.to_string()),
            ("driving", self.driving.as_str().to_string()),
            ("space", self.space.as_str().to_string()),
            ("smoothing_ms", format!("{:?}", self.smoothing_ms)),
            ("tightening_dps", format!("{:?}", self.tightening_dps)),
            ("deadzone_dps", format!("{:?}", self.deadzone_dps)),
            ("accel", format!("{:?}", self.accel_max)),
            ("accel_min_dps", format!("{:?}", self.accel_min_dps)),
            ("accel_max_dps", format!("{:?}", self.accel_max_dps)),
            ("driver_aim_priority", self.driver_aim_priority.to_string()),
            ("sniper_r2_freeze", self.sniper_r2_freeze.to_string()),
            ("r2_precision", self.r2_precision.to_string()),
            ("r2_precision_gain", self.r2_precision_gain.to_string()),
            ("r2_freeze_fallback", self.r2_freeze_fallback.to_string()),
            ("r2_require_l2", self.r2_require_l2.to_string()),
            ("r2_use_fallback", self.r2_use_fallback.to_string()),
            ("r2_precision_threshold", self.r2_precision_threshold.to_string()),
            ("r2_freeze_mode", self.r2_freeze_mode.as_str().to_string()),
            ("sniper_r2_threshold", self.sniper_r2_threshold.to_string()),
            ("scope_matching", self.scope_matching.to_string()),
            ("aim_shoulder", self.aim_multipliers.shoulder.to_string()),
            ("aim_close_shoulder", self.aim_multipliers.close_shoulder.to_string()),
            ("aim_sight", self.aim_multipliers.sight.to_string()),
            ("aim_scope", self.aim_multipliers.scope.to_string()),
            ("zoom_3_9_levels", format_zoom_curve(&self.aim_multipliers.zoom_3_9)),
            ("zoom_4_12_levels", format_zoom_curve(&self.aim_multipliers.zoom_4_12)),
            ("aim_profile", self.aim_profile.key().to_string()),
            ("sniper_profile", self.sniper_profile.key().to_string()),
            ("auto_calibrate", self.auto_calibrate.to_string()),
            ("touch_gate", self.touch_gate.as_str().into()),
            ("shoulder_clutch", self.shoulder_clutch.to_string()),
            ("steering", self.steering.to_string()),
            ("steering_mode", self.steering_mode.key().into()),
            ("steering_profile", self.steering_profile.key().into()),
            ("steering_invert", self.steering_invert.to_string()),
            ("steering_touch_gate", self.steering_touch_gate.as_str().into()),
            ("steering_recenter_gesture", self.steering_recenter_gesture.key().into()),
            ("adaptive_vehicle_response", self.adaptive_vehicle_response.to_string()),
            ("vehicle_response_strength", format!("{:?}", self.vehicle_response_strength)),
            ("response_toggle_key", format_vk(self.response_toggle_key)),
            ("response_toggle_pad", self.response_toggle_pad.name().to_owned()),
        ];
        macro_rules! flight_values {
            ($field:ident, $prefix:literal) => {[
                ($prefix, self.$field.enabled.to_string()),
                (concat!($prefix, "_roll_sensitivity"), format!("{:?}", self.$field.roll_sensitivity)),
                (concat!($prefix, "_pitch_sensitivity"), format!("{:?}", self.$field.pitch_sensitivity)),
                (concat!($prefix, "_deadzone_deg"), format!("{:?}", self.$field.deadzone_deg)),
                (concat!($prefix, "_roll_lock_deg"), format!("{:?}", self.$field.roll_lock_deg)),
                (concat!($prefix, "_pitch_lock_deg"), format!("{:?}", self.$field.pitch_lock_deg)),
                (concat!($prefix, "_invert_roll"), self.$field.invert_roll.to_string()),
                (concat!($prefix, "_invert_pitch"), self.$field.invert_pitch.to_string()),
                (concat!($prefix, "_touch_gate"), self.$field.touch_gate.as_str().into()),
                (concat!($prefix, "_recenter_gesture"), self.$field.recenter_gesture.key().into()),
            ]};
        }
        values.extend(flight_values!(plane, "plane"));
        values.extend(flight_values!(helicopter, "helicopter"));
        for (keys, tuning) in STEERING_KEYS.into_iter().zip(self.steering_profiles) {
            values.extend(keys.into_iter().zip(tuning.values().map(|value| format!("{value:?}"))));
        }
        for (key, tuning) in self.aim_slots() {
            if let Some(tuning) = tuning { values.push((key, tuning.encode())); }
        }
        self.motorcycle.write(&mut values, &MOTORCYCLE_KEYS);
        self.boat.write(&mut values, &BOAT_KEYS);
        for (stored, inherited, keys) in [
            (self.quad, self.quad(), &QUAD_KEYS),
            (self.bicycle, self.bicycle(), &BICYCLE_KEYS),
            (self.watercraft, self.watercraft(), &WATERCRAFT_KEYS),
        ] {
            let settings = if include_inherited { Some(*inherited) } else { stored };
            if let Some(settings) = settings { settings.write(&mut values, keys); }
        }
        values
    }

    pub fn parse_with_env(ini: &str, env: impl Fn(&str) -> Option<String>) -> Self {
        let map = parse_ini(ini);
        let get = |ini_key: &str, env_key: &str| -> Option<String> {
            (!env_key.is_empty()).then(|| env(env_key)).flatten()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| map.get(ini_key).cloned())
        };
        let get_bool = |ini_key: &str, env_key: &str, default: bool| -> bool {
            get(ini_key, env_key)
                .and_then(|v| parse_bool(&v))
                .unwrap_or(default)
        };
        let get_f32 = |ini_key: &str, env_key: &str, default: f32, min: f32, max: f32| -> f32 {
            get(ini_key, env_key)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(default)
                .clamp(min, max)
        };
        let get_gain = |ini_key: &str, env_key: &str, default: f32| -> f32 {
            get(ini_key, env_key)
                .and_then(|v| v.trim().parse::<i32>().ok())
                .map_or(default, |pct| pct.clamp(1, 300) as f32 / 100.0)
        };

        let enabled = get_bool("enabled", "LARP_DS_GYRO", true);
        let invert_x = get_bool("invert_x", "LARP_DS_GYRO_INVERT_X", false);
        let invert_y = get_bool("invert_y", "LARP_DS_GYRO_INVERT_Y", false);
        let gain_x = get_gain("sensitivity_x", "LARP_DS_GYRO_X", 1.0);
        let gain_y = get_gain("sensitivity_y", "LARP_DS_GYRO_Y", 1.0);
        // Files from before these settings keep aiming snipers as they did.
        let sniper_gain_x = get_gain("sniper_sensitivity_x", "LARP_DS_GYRO_SNIPER_X", gain_x);
        let sniper_gain_y = get_gain("sniper_sensitivity_y", "LARP_DS_GYRO_SNIPER_Y", gain_y);
        let gain_x = if invert_x { -gain_x } else { gain_x };
        let gain_y = if invert_y { -gain_y } else { gain_y };
        let smoothing_ms = parse_smoothing_ms(get("smoothing_ms", "LARP_DS_GYRO_SMOOTHING").as_deref());
        let tightening_dps = get_f32("tightening_dps", "LARP_DS_GYRO_TIGHTENING", DEFAULT_TIGHTENING_DPS, 0.0, 20.0);
        let deadzone_dps = get_f32("deadzone_dps", "LARP_DS_GYRO_DEADZONE", DEFAULT_DEADZONE_DPS, 0.0, 5.0);
        let accel_max = get_f32("accel", "LARP_DS_GYRO_ACCEL", DEFAULT_ACCEL_MAX, 1.0, 4.0);
        let accel_min_dps = get_f32("accel_min_dps", "LARP_DS_GYRO_ACCEL_MIN", DEFAULT_ACCEL_MIN_DPS, 0.0, 100.0);
        let accel_max_dps = get_f32("accel_max_dps", "LARP_DS_GYRO_ACCEL_MAX", DEFAULT_ACCEL_MAX_DPS, 0.0, 300.0);
        let activation = get("activation", "LARP_DS_GYRO_ACTIVATION")
            .map(|v| ActivationMode::parse(&v))
            .unwrap_or_default();
        let custom_l2_threshold = get_bool("custom_l2_threshold", "LARP_DS_GYRO_CUSTOM_L2_THRESHOLD", false);
        let l2_threshold = get_f32("l2_threshold", "LARP_DS_GYRO_L2_THRESHOLD", 100.0, 0.0, 100.0).round();
        let passenger_activation = get("passenger_activation", "LARP_DS_GYRO_PASSENGER_ACTIVATION")
            .map(|v| ActivationMode::parse(&v))
            .unwrap_or(activation);
        let passenger_custom_l2_threshold = get_bool(
            "passenger_custom_l2_threshold", "LARP_DS_GYRO_PASSENGER_CUSTOM_L2_THRESHOLD", false,
        );
        let passenger_l2_threshold = get_f32(
            "passenger_l2_threshold", "LARP_DS_GYRO_PASSENGER_L2_THRESHOLD", 100.0, 0.0, 100.0,
        ).round();
        let space = get("space", "LARP_DS_GYRO_SPACE")
            .map(|v| GyroSpace::parse(&v))
            .unwrap_or_default();
        let driving = get("driving", "LARP_DS_GYRO_DRIVING")
            .map(|v| DrivingMode::parse(&v))
            .unwrap_or_default();
        let driver_aim_priority = get_bool("driver_aim_priority", "LARP_DS_GYRO_DRIVER_AIM_PRIORITY", false);
        // A new installation gets both flags from DEFAULT_INI. Old files
        // may have neither flag or only the original freeze switch.
        let r2_precision = get_bool("r2_precision", "LARP_DS_GYRO_R2_PRECISION", false);
        let r2_precision_gain = get_f32("r2_precision_gain", "LARP_DS_GYRO_R2_PRECISION_GAIN", 15.0, 1.0, 100.0);
        let r2_freeze_fallback = get_f32("r2_freeze_fallback", "LARP_DS_GYRO_R2_FREEZE_FALLBACK", 35.0, 1.0, 100.0);
        let r2_require_l2 = get_bool("r2_require_l2", "LARP_DS_GYRO_R2_REQUIRE_L2", true);
        let r2_use_fallback = get_bool("r2_use_fallback", "LARP_DS_GYRO_R2_USE_FALLBACK", false);
        let r2_precision_threshold = get_f32("r2_precision_threshold", "LARP_DS_GYRO_R2_PRECISION_THRESHOLD", 3.0, 0.0, 100.0);
        let r2_freeze_mode = get("r2_freeze_mode", "LARP_DS_GYRO_R2_FREEZE_MODE")
            .map(|s| FreezeMode::parse(&s)).unwrap_or_default();
        let sniper_r2_freeze = get_bool("sniper_r2_freeze", "LARP_DS_GYRO_SNIPER_R2_FREEZE", false);
        let aim_multipliers = AimMultipliers {
            shoulder: get_f32("aim_shoulder", "", 1.0, 0.5, 1.5),
            close_shoulder: get_f32("aim_close_shoulder", "", 1.0, 0.5, 1.5),
            sight: get_f32("aim_sight", "", 1.0, 0.5, 1.5),
            scope: get_f32("aim_scope", "", 1.0, 0.5, 1.5),
            zoom_3_9: read_zoom(
                &map, "zoom_3_9", &AFTERMATH_LEVELS,
                [1.0, 1.25, 1.5, 1.75, 2.0, AFTERMATH_LEVELS[6]], 1.916_67,
            ),
            zoom_4_12: read_zoom(
                &map, "zoom_4_12", &CONVERT_LEVELS,
                [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, CONVERT_LEVELS[8]], 1.924_46,
            ),
        };
        let scope_matching = get_f32("scope_matching", "LARP_DS_GYRO_SCOPE_MATCHING", 0.0, 0.0, 100.0);
        let sniper_r2_threshold = get_f32("sniper_r2_threshold", "LARP_DS_GYRO_SNIPER_R2_THRESHOLD", 3.0, 0.0, 100.0);
        let aim_profile = get("aim_profile", "LARP_DS_GYRO_AIM_PROFILE").map_or_else(AimProfile::default, |value| AimProfile::parse(&value));
        let sniper_profile = get("sniper_profile", "LARP_DS_GYRO_SNIPER_PROFILE").map_or_else(AimProfile::default, |value| AimProfile::parse(&value));
        let auto_calibrate = get_bool("auto_calibrate", "LARP_DS_GYRO_AUTOCAL", true);
        let get_touch_gate = |key, env_key| get(key, env_key).map_or_else(TouchGate::default, |value| TouchGate::parse(&value));
        let touch_gate = get_touch_gate("touch_gate", "LARP_DS_GYRO_TOUCH");
        let shoulder_clutch = get_bool("shoulder_clutch", "LARP_DS_GYRO_SHOULDER_CLUTCH", false);
        let steering = get_bool("steering", "LARP_DS_GYRO_STEERING", false);
        let steering_mode = map.get("steering_mode").map_or_else(SteeringMode::default, |value| SteeringMode::parse(value));
        let steering_profile = get("steering_profile", "LARP_DS_GYRO_STEERING_PROFILE").and_then(|value| {
            SteeringProfile::ALL.into_iter().find(|profile| value.trim().eq_ignore_ascii_case(profile.key()))
        }).unwrap_or_default();
        let steering_profiles = SteeringProfile::ALL.map(|profile| {
            let defaults = profile.tuning().values();
            SteeringTuning::from_values(std::array::from_fn(|i| {
                let key = STEERING_KEYS[profile as usize][i];
                let value = if profile == steering_profile { get(key, STEERING_ENV[i]) } else { map.get(key).cloned() };
                let (min, max) = STEERING_RANGES[i];
                value.and_then(|v| v.trim().parse::<f32>().ok())
                    .filter(|number| number.is_finite())
                    .unwrap_or(defaults[i])
                    .clamp(min, max)
            }))
        });
        let steering_invert = get_bool("steering_invert", "LARP_DS_GYRO_STEERING_INVERT", false);
        let steering_touch_gate = get_touch_gate("steering_touch_gate", "LARP_DS_GYRO_STEERING_TOUCH");
        // Files from before these settings only supported a two-finger tap.
        let recenter_gesture = |key, missing| map.get(key).map_or(missing, |value| RecenterGesture::parse(value));
        let plane = PlaneSettings {
            enabled: get_bool("plane", "LARP_DS_GYRO_PLANE", false),
            roll_sensitivity: get_f32("plane_roll_sensitivity", "LARP_DS_GYRO_PLANE_ROLL_SENS", 1.0, 0.2, 5.0),
            pitch_sensitivity: get_f32("plane_pitch_sensitivity", "LARP_DS_GYRO_PLANE_PITCH_SENS", 1.0, 0.2, 5.0),
            deadzone_deg: get_f32("plane_deadzone_deg", "LARP_DS_GYRO_PLANE_DEADZONE", DEFAULT_PLANE_DEADZONE_DEG, 0.0, 15.0),
            roll_lock_deg: get_f32("plane_roll_lock_deg", "LARP_DS_GYRO_PLANE_ROLL_LOCK", DEFAULT_PLANE_ROLL_LOCK_DEG, 10.0, 90.0),
            pitch_lock_deg: get_f32("plane_pitch_lock_deg", "LARP_DS_GYRO_PLANE_PITCH_LOCK", DEFAULT_PLANE_PITCH_LOCK_DEG, 10.0, 90.0),
            invert_roll: get_bool("plane_invert_roll", "LARP_DS_GYRO_PLANE_INVERT_ROLL", false),
            invert_pitch: get_bool("plane_invert_pitch", "LARP_DS_GYRO_PLANE_INVERT_PITCH", false),
            touch_gate: get_touch_gate("plane_touch_gate", "LARP_DS_GYRO_PLANE_TOUCH"),
            recenter_gesture: recenter_gesture("plane_recenter_gesture", RecenterGesture::TwoFingerTap),
        }.with_valid_deadzone();
        let helicopter = PlaneSettings {
            enabled: get_bool("helicopter", "", false),
            roll_sensitivity: get_f32("helicopter_roll_sensitivity", "", 1.0, 0.2, 5.0),
            pitch_sensitivity: get_f32("helicopter_pitch_sensitivity", "", 1.0, 0.2, 5.0),
            deadzone_deg: get_f32("helicopter_deadzone_deg", "", DEFAULT_PLANE_DEADZONE_DEG, 0.0, 15.0),
            roll_lock_deg: get_f32("helicopter_roll_lock_deg", "", DEFAULT_PLANE_ROLL_LOCK_DEG, 10.0, 90.0),
            pitch_lock_deg: get_f32("helicopter_pitch_lock_deg", "", DEFAULT_PLANE_PITCH_LOCK_DEG, 10.0, 90.0),
            invert_roll: get_bool("helicopter_invert_roll", "", false),
            invert_pitch: get_bool("helicopter_invert_pitch", "", false),
            touch_gate: get_touch_gate("helicopter_touch_gate", ""),
            recenter_gesture: recenter_gesture("helicopter_recenter_gesture", RecenterGesture::default()),
        }.with_valid_deadzone();
        let menu_vk = get("menu_key", "LARP_DS_GYRO_MENU_KEY")
            .map(|v| parse_vk(&v))
            .unwrap_or(Some(DEFAULT_MENU_VK));
        let keyboard_menu = get_bool("keyboard_menu", "LARP_DS_GYRO_KEYBOARD_MENU", true);
        let controller_menu = get_bool("controller_menu", "LARP_DS_GYRO_CONTROLLER_MENU", true);
        let check_updates = get_bool("check_updates", "LARP_DS_GYRO_UPDATES", true);
        let native_menu = get("menu_ui", "LARP_DS_GYRO_MENU_UI")
            .is_none_or(|value| !value.eq_ignore_ascii_case("standalone"));

        let motorcycle = LateralSettings::read(&map, &MOTORCYCLE_KEYS);
        let boat = LateralSettings::read(&map, &BOAT_KEYS);
        Self {
            enabled,
            gain_x,
            gain_y,
            sniper_gain_x,
            sniper_gain_y,
            smoothing_ms,
            tightening_dps,
            deadzone_dps,
            accel_max,
            accel_min_dps,
            accel_max_dps,
            activation,
            custom_l2_threshold,
            l2_threshold,
            passenger_activation,
            passenger_custom_l2_threshold,
            passenger_l2_threshold,
            space,
            driving,
            driver_aim_priority,
            sniper_r2_freeze,
            r2_precision,
            r2_precision_gain,
            r2_freeze_fallback,
            r2_require_l2,
            r2_use_fallback,
            r2_precision_threshold,
            r2_freeze_mode,
            sniper_r2_threshold,
            scope_matching,
            aim_multipliers,
            aim_profile,
            sniper_profile,
            aim_tunings: AIM_KEYS.map(|keys| keys.map(|key| map.get(key).and_then(|v| AimTuning::parse(v)))),
            auto_calibrate,
            touch_gate,
            shoulder_clutch,
            steering,
            steering_mode,
            steering_profile,
            steering_profiles,
            steering_invert,
            steering_touch_gate,
            steering_recenter_gesture: recenter_gesture("steering_recenter_gesture", RecenterGesture::TwoFingerTap),
            adaptive_vehicle_response: get_bool("adaptive_vehicle_response", "",
                get_bool("adaptive_car_response", "", true)),
            vehicle_response_strength: get_f32("vehicle_response_strength", "",
                get_f32("car_response_strength", "", 0.5, 0.0, 1.0), 0.0, 1.0),
            response_toggle_key: get("response_toggle_key", "")
                .and_then(|key| parse_vk(&key))
                .filter(|&key| Self::RESPONSE_KEYS.contains(&Some(key))),
            response_toggle_pad: get("response_toggle_pad", "")
                .map_or_else(ResponseTogglePad::default, |value| ResponseTogglePad::parse(&value)),
            plane,
            helicopter,
            motorcycle,
            boat,
            quad: LateralSettings::read_override(&map, &QUAD_KEYS, motorcycle),
            bicycle: LateralSettings::read_override(&map, &BICYCLE_KEYS, motorcycle),
            watercraft: LateralSettings::read_override(&map, &WATERCRAFT_KEYS, boat),
            menu_vk,
            keyboard_menu,
            controller_menu,
            native_menu,
            check_updates,
        }
    }

    pub(crate) fn r2_assist(&self) -> bool {
        self.sniper_r2_freeze || self.r2_precision
    }

    pub(crate) fn r2_start_pct(&self) -> f32 {
        if self.r2_precision { self.r2_precision_threshold } else { self.sniper_r2_threshold }
    }

    /// Keep a usable precision range even with a high start threshold.
    pub(crate) fn r2_second_stage(&self) -> f32 {
        self.r2_freeze_fallback.max(self.r2_precision_threshold + 1.0).min(100.0)
    }

    /// Keep a small gap between freezing and resuming precision. When the
    /// thresholds are close, preserve at least half the precision range.
    pub(crate) fn r2_resume_pct(&self, stop: f32) -> f32 {
        (stop - 2.0).max((stop + self.r2_precision_threshold.min(stop)) * 0.5)
    }

    /// Release below the press threshold to avoid chatter near the trigger stop.
    pub(crate) fn trigger_release_pct(press: f32) -> f32 {
        (press * 0.5).max(press - 2.0)
    }

    fn aim_slots(&self) -> impl Iterator<Item = (&'static str, Option<AimTuning>)> + '_ {
        AIM_KEYS.into_iter().flatten().zip(self.aim_tunings.iter().flatten().copied())
    }

    pub(crate) fn selected_aim(&self, sniper: bool) -> AimProfile {
        if sniper { self.sniper_profile } else { self.aim_profile }
    }

    pub fn aim_tuning(&self, sniper: bool) -> AimTuning {
        self.tuning_for(sniper, self.selected_aim(sniper))
    }

    fn tuning_for(&self, sniper: bool, profile: AimProfile) -> AimTuning {
        if let Some(tuning) = self.aim_tunings[sniper as usize][profile as usize] { return tuning; }
        let mut tuning = profile.factory();
        (tuning.x, tuning.y) = if sniper {
            (self.sniper_gain_x, self.sniper_gain_y)
        } else {
            (self.gain_x.abs(), self.gain_y.abs())
        };
        if profile == AimProfile::Custom {
            (tuning.fast, tuning.start, tuning.end) = (self.accel_max, self.accel_min_dps, self.accel_max_dps);
        }
        tuning
    }

    pub(crate) fn aim_tuning_mut(&mut self, sniper: bool) -> &mut AimTuning {
        let profile = self.selected_aim(sniper);
        let current = self.aim_tuning(sniper);
        self.aim_tunings[sniper as usize][profile as usize].get_or_insert(current)
    }

    pub(crate) fn restore_aim(&mut self, sniper: bool) {
        *self.aim_tuning_mut(sniper) = self.selected_aim(sniper).factory();
    }

    /// Horizontal and vertical gain, negative where inverted.
    #[inline]
    pub fn gains(&self, sniper: bool) -> [f32; 2] {
        let tuning = self.aim_tuning(sniper);
        [tuning.x.copysign(self.gain_x), tuning.y.copysign(self.gain_y)]
    }

    #[inline]
    pub fn aim_scale(&self, speed_dps: f32, sniper: bool) -> f32 {
        self.aim_tuning(sniper).scale(speed_dps, self.selected_aim(sniper))
    }
}

#[cfg(pengvin)]
mod host_config {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{LazyLock, RwLock};

    use crate::pengvin::abi::{self, Config, ConfigId, Utf8};

    use super::{ActivationMode, AimProfile, DrivingMode, FreezeMode, GyroSpace, Settings, TouchGate, update_and_save};

    // PengVIn persists these indices. Keep Always On at 3 regardless of the overlay order.
    const ACTIVATION_OPTIONS: [Utf8; 6] = [
        Utf8::new("Hold L2"),
        Utf8::new("Weapon Held"),
        Utf8::new("L2 or Weapon"),
        Utf8::new("Always On"),
        Utf8::new("L2 and Weapon"),
        Utf8::new("Off"),
    ];
    const FREEZE_OPTIONS: [Utf8; 3] = [
        Utf8::new("Sniper Rifles"),
        Utf8::new("Scoped Weapons"),
        Utf8::new("All Weapons"),
    ];
    const DRIVING_OPTIONS: [Utf8; 2] = [
        Utf8::new("R3 Toggle"),
        Utf8::new("Off"),
    ];
    const SPACE_OPTIONS: [Utf8; 3] = [
        Utf8::new("Player Space"),
        Utf8::new("World Space"),
        Utf8::new("Local Pad"),
    ];
    const TOUCH_GATE_OPTIONS: [Utf8; 3] = [
        Utf8::new(TouchGate::Off.label()),
        Utf8::new(TouchGate::WhileTouched.label()),
        Utf8::new(TouchGate::PauseWhileTouched.label()),
    ];

    #[derive(Clone, Copy, Default)]
    pub struct ConfigIds {
        pub enabled: Option<ConfigId>,
        pub sensitivity_x: Option<ConfigId>,
        pub sensitivity_y: Option<ConfigId>,
        pub sniper_sensitivity_x: Option<ConfigId>,
        pub sniper_sensitivity_y: Option<ConfigId>,
        pub invert_x: Option<ConfigId>,
        pub invert_y: Option<ConfigId>,
        pub activation: Option<ConfigId>,
        pub custom_l2_threshold: Option<ConfigId>,
        pub l2_threshold: Option<ConfigId>,
        pub passenger_activation: Option<ConfigId>,
        pub passenger_custom_l2_threshold: Option<ConfigId>,
        pub passenger_l2_threshold: Option<ConfigId>,
        pub driving: Option<ConfigId>,
        pub space: Option<ConfigId>,
        pub smoothing_ms: Option<ConfigId>,
        pub tightening_dps: Option<ConfigId>,
        pub deadzone_dps: Option<ConfigId>,
        pub accel: Option<ConfigId>,
        pub accel_min_dps: Option<ConfigId>,
        pub accel_max_dps: Option<ConfigId>,
        pub driver_aim_priority: Option<ConfigId>,
        pub sniper_r2_freeze: Option<ConfigId>,
        pub r2_precision: Option<ConfigId>,
        pub r2_precision_gain: Option<ConfigId>,
        pub r2_freeze_fallback: Option<ConfigId>,
        pub r2_require_l2: Option<ConfigId>,
        pub r2_use_fallback: Option<ConfigId>,
        pub r2_precision_threshold: Option<ConfigId>,
        pub r2_freeze_mode: Option<ConfigId>,
        pub sniper_r2_threshold: Option<ConfigId>,
        pub aim_profile: Option<ConfigId>,
        pub sniper_profile: Option<ConfigId>,
        pub auto_calibrate: Option<ConfigId>,
        pub touch_gate: Option<ConfigId>,
        pub steering: Option<ConfigId>,
        pub steering_sensitivity: Option<ConfigId>,
        pub steering_deadzone_deg: Option<ConfigId>,
        pub steering_lock_deg: Option<ConfigId>,
    }

    static BINDING: LazyLock<RwLock<Option<(Config, ConfigIds)>>> = LazyLock::new(RwLock::default);

    pub fn clear_binding() {
        *BINDING.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn binding() -> Option<(Config, ConfigIds)> {
        *BINDING.read().unwrap_or_else(|e| e.into_inner())
    }

    impl ActivationMode {
        pub const fn from_index(idx: u32) -> Self {
            match idx {
                1 => Self::WeaponHeld,
                2 => Self::L2OrWeapon,
                3 => Self::AlwaysOn,
                4 => Self::L2AndWeapon,
                5 => Self::Off,
                _ => Self::L2Hold,
            }
        }
        pub const fn index(self) -> u32 {
            match self {
                Self::L2Hold => 0,
                Self::WeaponHeld => 1,
                Self::L2OrWeapon => 2,
                Self::AlwaysOn => 3,
                Self::L2AndWeapon => 4,
                Self::Off => 5,
            }
        }
    }

    impl DrivingMode {
        pub const fn from_index(idx: u32) -> Self {
            match idx {
                1 | 2 => Self::Off,
                _ => Self::R3Toggle,
            }
        }
        pub const fn index(self) -> u32 {
            match self {
                Self::R3Toggle => 0,
                Self::Off => 1,
            }
        }
    }

    impl GyroSpace {
        pub const fn from_index(idx: u32) -> Self {
            match idx {
                1 => Self::World,
                2 => Self::Local,
                _ => Self::Player,
            }
        }
        pub const fn index(self) -> u32 {
            match self {
                Self::Player => 0,
                Self::World => 1,
                Self::Local => 2,
            }
        }
    }

    impl Settings {
        fn sens_x_pct(self) -> i32 {
            (self.aim_tuning(false).x * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn sens_y_pct(self) -> i32 {
            (self.aim_tuning(false).y * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn sniper_sens_x_pct(self) -> i32 {
            (self.aim_tuning(true).x * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn sniper_sens_y_pct(self) -> i32 {
            (self.aim_tuning(true).y * 100.0).round().clamp(1.0, 300.0) as i32
        }
        fn invert_x(self) -> bool {
            self.gain_x < 0.0
        }
        fn invert_y(self) -> bool {
            self.gain_y < 0.0
        }
        fn set_sens_x_pct(&mut self, pct: i32) {
            let sign = if self.gain_x < 0.0 { -1.0 } else { 1.0 };
            self.gain_x = (pct.clamp(1, 300) as f32 / 100.0) * sign;
        }
        fn set_sens_y_pct(&mut self, pct: i32) {
            let sign = if self.gain_y < 0.0 { -1.0 } else { 1.0 };
            self.gain_y = (pct.clamp(1, 300) as f32 / 100.0) * sign;
        }
        fn set_sniper_sens_x_pct(&mut self, pct: i32) {
            self.sniper_gain_x = pct.clamp(1, 300) as f32 / 100.0;
        }
        fn set_sniper_sens_y_pct(&mut self, pct: i32) {
            self.sniper_gain_y = pct.clamp(1, 300) as f32 / 100.0;
        }
        fn set_invert_x(&mut self, invert: bool) {
            let mag = self.gain_x.abs().clamp(0.01, 3.0);
            self.gain_x = if invert { -mag } else { mag };
        }
        fn set_invert_y(&mut self, invert: bool) {
            let mag = self.gain_y.abs().clamp(0.01, 3.0);
            self.gain_y = if invert { -mag } else { mag };
        }
    }

    fn guard<T>(f: impl FnOnce() -> T) {
        let _ = catch_unwind(AssertUnwindSafe(f));
    }

    unsafe extern "C" fn on_enabled(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.enabled = v));
    }
    unsafe extern "C" fn on_sens_x(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(false).x = v.clamp(1, 300) as f32 / 100.0));
    }
    unsafe extern "C" fn on_sens_y(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(false).y = v.clamp(1, 300) as f32 / 100.0));
    }
    unsafe extern "C" fn on_sniper_sens_x(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(true).x = v.clamp(1, 300) as f32 / 100.0));
    }
    unsafe extern "C" fn on_sniper_sens_y(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(true).y = v.clamp(1, 300) as f32 / 100.0));
    }
    unsafe extern "C" fn on_invert_x(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.set_invert_x(v)));
    }
    unsafe extern "C" fn on_invert_y(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.set_invert_y(v)));
    }
    unsafe extern "C" fn on_activation(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.activation = ActivationMode::from_index(v)));
    }
    unsafe extern "C" fn on_custom_l2_threshold(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.custom_l2_threshold = v));
    }
    unsafe extern "C" fn on_l2_threshold(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.l2_threshold = v.clamp(0, 100) as f32));
    }
    unsafe extern "C" fn on_passenger_activation(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.passenger_activation = ActivationMode::from_index(v)));
    }
    unsafe extern "C" fn on_passenger_custom_l2_threshold(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.passenger_custom_l2_threshold = v));
    }
    unsafe extern "C" fn on_passenger_l2_threshold(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.passenger_l2_threshold = v.clamp(0, 100) as f32));
    }
    unsafe extern "C" fn on_driving(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.driving = DrivingMode::from_index(v)));
    }
    unsafe extern "C" fn on_space(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.space = GyroSpace::from_index(v)));
    }
    unsafe extern "C" fn on_smoothing(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.smoothing_ms = (v as f32).clamp(0.0, 50.0)));
    }
    unsafe extern "C" fn on_tightening(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.tightening_dps = (v as f32).clamp(0.0, 20.0)));
    }
    unsafe extern "C" fn on_deadzone(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.deadzone_dps = (v as f32).clamp(0.0, 5.0)));
    }
    unsafe extern "C" fn on_accel(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(false).fast = (v as f32).clamp(1.0, 4.0)));
    }
    unsafe extern "C" fn on_accel_min(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(false).set_start((v as f32).clamp(0.0, 100.0))));
    }
    unsafe extern "C" fn on_accel_max(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.aim_tuning_mut(false).set_end((v as f32).clamp(0.0, 300.0))));
    }
    unsafe extern "C" fn on_driver_aim_priority(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.driver_aim_priority = v));
    }
    unsafe extern "C" fn on_sniper_r2_freeze(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.sniper_r2_freeze = v));
    }
    unsafe extern "C" fn on_r2_precision(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.r2_precision = v));
    }
    unsafe extern "C" fn on_r2_precision_gain(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.r2_precision_gain = v.clamp(1, 100) as f32));
    }
    unsafe extern "C" fn on_r2_freeze_fallback(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.r2_freeze_fallback = v.clamp(1, 100) as f32));
    }
    unsafe extern "C" fn on_r2_require_l2(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.r2_require_l2 = v));
    }
    unsafe extern "C" fn on_r2_use_fallback(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.r2_use_fallback = v));
    }
    unsafe extern "C" fn on_r2_precision_threshold(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.r2_precision_threshold = v.clamp(0, 100) as f32));
    }
    unsafe extern "C" fn on_r2_freeze_mode(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.r2_freeze_mode = FreezeMode::from_index(v)));
    }
    unsafe extern "C" fn on_sniper_r2_threshold(_: usize, _: ConfigId, v: i64) {
        guard(|| mutate_and_persist(|s| s.sniper_r2_threshold = v.clamp(0, 100) as f32));
    }
    unsafe extern "C" fn on_aim_profile(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.aim_profile = AimProfile::from_index(v as i32)));
    }
    unsafe extern "C" fn on_sniper_profile(_: usize, _: ConfigId, v: u32) {
        guard(|| mutate_and_persist(|s| s.sniper_profile = AimProfile::from_index(v as i32)));
    }
    unsafe extern "C" fn on_auto_calibrate(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.auto_calibrate = v));
    }
    unsafe extern "C" fn on_touch_gate(_: usize, _: ConfigId, index: u32) {
        guard(|| mutate_and_persist(|s| s.touch_gate = TouchGate::Off.cycle(index as i32)));
    }
    unsafe extern "C" fn on_steering(_: usize, _: ConfigId, v: bool) {
        guard(|| mutate_and_persist(|s| s.steering = v));
    }
    unsafe extern "C" fn on_steering_sens(_: usize, _: ConfigId, v: f64) {
        guard(|| mutate_and_persist(|s| s.steering_tuning_mut().sensitivity = (v as f32).clamp(0.2, 5.0)));
    }
    unsafe extern "C" fn on_steering_dz(_: usize, _: ConfigId, v: f64) {
        guard(|| {
            let s = mutate_and_persist(|s| s.steering_tuning_mut().set_deadzone((v as f32).clamp(0.0, 15.0)));
            if let Some((cfg, ids)) = binding()
                && let Some(id) = ids.steering_deadzone_deg
                && s.steering_tuning().deadzone_deg as f64 != v
            {
                cfg.set_float(id, f64::from(s.steering_tuning().deadzone_deg));
            }
        });
    }
    unsafe extern "C" fn on_steering_lock(_: usize, _: ConfigId, v: f64) {
        guard(|| {
            let s = mutate_and_persist(|s| s.steering_tuning_mut().set_lock((v as f32).clamp(10.0, 90.0)));
            if let Some((cfg, ids)) = binding()
                && let Some(id) = ids.steering_lock_deg
                && s.steering_tuning().lock_deg as f64 != v
            {
                cfg.set_float(id, f64::from(s.steering_tuning().lock_deg));
            }
        });
    }
    unsafe extern "C" fn on_recenter_button(_: usize, _: ConfigId) {
        guard(crate::steering::request_recenter);
    }
    unsafe extern "C" fn on_reset_button(_: usize, _: ConfigId) {
        guard(super::reset_and_save);
    }

    fn mutate_and_persist(f: impl FnOnce(&mut Settings)) -> Settings {
        let before = super::current();
        let mut after = before;
        f(&mut after);
        update_and_save(before, after)
    }

    /// Registers GyroAim settings with PengVIn's `ConfigApi` so they appear in
    /// Pause -> Settings -> PengVIn -> Mods -> GyroAim and stay in sync with
    /// `GyroAim.ini`. `first_start`: that file did not exist before this start.
    /// Returns the settings to use live.
    pub fn register(host: &abi::Host, first_start: bool) -> Settings {
        let Some(cfg) = host.config else {
            return super::current();
        };
        let d = Settings::default();
        let aim_profiles = ["Custom", "Precision", "Balanced", "Responsive"].map(Utf8::new);
        // Registration is the only way to get a setting ID in ConfigApi v1.
        // A saved choice wins over its registration default, including Off.
        let legacy_gate = first_start && cfg.register_bool(
            "touch_gate",
            "Aiming Touchpad Gate (Legacy Import)",
            "Imported on first start. Change Aiming Touchpad Gate to control gyro aiming.",
            false, None, 0,
        ).is_some_and(|id| cfg.get_bool(id));
        let initial_gate = TouchGate::from(legacy_gate);
        let tuning = d.steering_tuning();
        let mut saved_activation = d.passenger_activation;
        let old_ids = ConfigIds {
            enabled: cfg.register_bool(
                "enabled",
                "Enable GyroAim",
                "Enable or disable 6-DOF gyro aiming.",
                d.enabled,
                Some(on_enabled),
                0,
            ),
            sensitivity_x: cfg.register_int(
                "sensitivity_x",
                "Horizontal Sensitivity (%)",
                "Horizontal gyro sensitivity multiplier in percent (1-300).",
                i64::from(d.sens_x_pct()),
                1,
                300,
                5,
                Some(on_sens_x),
                0,
            ),
            sensitivity_y: cfg.register_int(
                "sensitivity_y",
                "Vertical Sensitivity (%)",
                "Vertical gyro sensitivity multiplier in percent (1-300).",
                i64::from(d.sens_y_pct()),
                1,
                300,
                5,
                Some(on_sens_y),
                0,
            ),
            sniper_sensitivity_x: cfg.register_int(
                "sniper_sensitivity_x",
                "Sniper Horizontal Sensitivity (%)",
                "Horizontal gyro sensitivity while aiming a sniper rifle (1-300).",
                i64::from(d.sniper_sens_x_pct()),
                1,
                300,
                5,
                Some(on_sniper_sens_x),
                0,
            ),
            sniper_sensitivity_y: cfg.register_int(
                "sniper_sensitivity_y",
                "Sniper Vertical Sensitivity (%)",
                "Vertical gyro sensitivity while aiming a sniper rifle (1-300).",
                i64::from(d.sniper_sens_y_pct()),
                1,
                300,
                5,
                Some(on_sniper_sens_y),
                0,
            ),
            invert_x: cfg.register_bool(
                "invert_x",
                "Invert Horizontal Axis",
                "Invert horizontal gyro yaw movement.",
                d.invert_x(),
                Some(on_invert_x),
                0,
            ),
            invert_y: cfg.register_bool(
                "invert_y",
                "Invert Vertical Axis",
                "Invert vertical gyro pitch movement.",
                d.invert_y(),
                Some(on_invert_y),
                0,
            ),
            activation: {
                let id = cfg.register_choice(
                    "activation",
                    "On-Foot Activation",
                    "Choose when gyro aiming starts on foot. L2 and Weapon requires holding the left trigger with a weapon drawn.",
                    &ACTIVATION_OPTIONS,
                    d.activation.index(),
                    Some(on_activation),
                    0,
                );
                // On first start, passengers without a saved override inherit the saved on-foot activation.
                if first_start && let Some(id) = id {
                    saved_activation = ActivationMode::from_index(cfg.get_choice(id));
                }
                id
            },
            custom_l2_threshold: cfg.register_bool(
                "custom_l2_threshold", "On-Foot Custom L2 Threshold",
                "Use L2 Start for trigger-based gyro activation. Off restores the 15% press and 10% release thresholds.",
                d.custom_l2_threshold, Some(on_custom_l2_threshold), 0,
            ),
            l2_threshold: cfg.register_int(
                "l2_threshold", "On-Foot L2 Start (%)",
                "With Custom L2 Threshold on, pull L2 / LT this far to start gyro aim. 100% requires a full pull.",
                d.l2_threshold as i64, 0, 100, 1, Some(on_l2_threshold), 0,
            ),
            passenger_activation: cfg.register_choice(
                "passenger_activation",
                "Passenger Activation",
                "Choose when gyro aiming starts as a passenger. L2 and Weapon requires holding the left trigger with a weapon drawn.",
                &ACTIVATION_OPTIONS,
                saved_activation.index(),
                Some(on_passenger_activation),
                0,
            ),
            passenger_custom_l2_threshold: cfg.register_bool(
                "passenger_custom_l2_threshold", "Passenger Custom L2 Threshold",
                "Use L2 Start for trigger-based gyro activation. Off restores the 15% press and 10% release thresholds.",
                d.passenger_custom_l2_threshold, Some(on_passenger_custom_l2_threshold), 0,
            ),
            passenger_l2_threshold: cfg.register_int(
                "passenger_l2_threshold", "Passenger L2 Start (%)",
                "With Custom L2 Threshold on, pull L2 / LT this far to start gyro aim. 100% requires a full pull.",
                d.passenger_l2_threshold as i64, 0, 100, 1, Some(on_passenger_l2_threshold), 0,
            ),
            driving: cfg.register_choice(
                "driving",
                "Driving Mode",
                "Use R3 or disable the camera shortcut as a driver or pilot. Braking never activates gyro aim.",
                &DRIVING_OPTIONS,
                d.driving.index(),
                Some(on_driving),
                0,
            ),
            space: cfg.register_choice(
                "space",
                "Gyro Space",
                "Coordinate projection space for gyro yaw and pitch.",
                &SPACE_OPTIONS,
                d.space.index(),
                Some(on_space),
                0,
            ),
            smoothing_ms: cfg.register_float(
                "smoothing_ms",
                "Smoothing (ms)",
                "Low-pass smoothing window in milliseconds (0 disables smoothing).",
                f64::from(d.smoothing_ms),
                0.0,
                50.0,
                1.0,
                Some(on_smoothing),
                0,
            ),
            tightening_dps: cfg.register_float(
                "tightening_dps",
                "Tightening (deg/s)",
                "Small-movement stabilization threshold in degrees per second.",
                f64::from(d.tightening_dps),
                0.0,
                20.0,
                0.5,
                Some(on_tightening),
                0,
            ),
            deadzone_dps: cfg.register_float(
                "deadzone_dps",
                "Deadzone (deg/s)",
                "Speed deadzone in degrees per second.",
                f64::from(d.deadzone_dps),
                0.0,
                5.0,
                0.1,
                Some(on_deadzone),
                0,
            ),
            accel: cfg.register_float(
                "accel",
                "General Aim Fast Movement Gain",
                "Multiplier for quick turns in the selected general aim profile.",
                f64::from(d.accel_max),
                1.0,
                4.0,
                0.1,
                Some(on_accel),
                0,
            ),
            accel_min_dps: cfg.register_float(
                "accel_min_dps",
                "Accel Min Speed (deg/s)",
                "Angular speed where acceleration starts ramping.",
                f64::from(d.accel_min_dps),
                0.0,
                100.0,
                1.0,
                Some(on_accel_min),
                0,
            ),
            accel_max_dps: cfg.register_float(
                "accel_max_dps",
                "Accel Max Speed (deg/s)",
                "Angular speed where acceleration reaches its maximum.",
                f64::from(d.accel_max_dps),
                0.0,
                300.0,
                5.0,
                Some(on_accel_max),
                0,
            ),
            // Registered early so saved old aiming settings can seed new defaults.
            auto_calibrate: cfg.register_bool(
                "auto_calibrate",
                "Auto-Calibrate Rest Bias",
                "Learn sensor drift while the controller is still and camera gyro is idle. Sony HID aiming, steering and flight share the correction.",
                d.auto_calibrate,
                Some(on_auto_calibrate),
                0,
            ),
            ..ConfigIds::default()
        };
        // Old saved aiming settings default unsaved new keys to old-file behavior.
        let saved_old_aiming = first_start && host_has_saved_old_aiming(cfg, old_ids, d);
        let r2_default = !saved_old_aiming;
        let (aim_default, sniper_default) = if saved_old_aiming {
            (AimProfile::Custom, AimProfile::Custom)
        } else {
            (d.aim_profile, d.sniper_profile)
        };
        let ids = ConfigIds {
            driver_aim_priority: cfg.register_bool(
                "driver_aim_priority",
                "Aim When Armed",
                "While driving with a weapon drawn, use the gyro for aiming and the stick for steering.",
                d.driver_aim_priority,
                Some(on_driver_aim_priority),
                0,
            ),
            sniper_r2_freeze: cfg.register_bool(
                "sniper_r2_freeze",
                "Freeze on R2",
                "Pause camera gyro when R2 Assist applies. The trigger and stick still work.",
                d.sniper_r2_freeze && r2_default,
                Some(on_sniper_r2_freeze),
                0,
            ),
            r2_precision: cfg.register_bool(
                "r2_precision", "R2 Precision",
                "Reduce gyro speed during a light pull. Combine with Freeze on R2 for a second stage.",
                d.r2_precision && r2_default, Some(on_r2_precision), 0,
            ),
            r2_precision_gain: cfg.register_int(
                "r2_precision_gain", "Precision Speed (%)",
                "Fraction of slow movement gain in precision mode. Fast turns are limited.",
                d.r2_precision_gain.round() as i64, 1, 100, 1, Some(on_r2_precision_gain), 0,
            ),
            r2_use_fallback: cfg.register_bool(
                "r2_use_fallback", "Use R2 Fallback",
                "Use the R2 travel slider instead of trigger resistance for Precision + Freeze.",
                d.r2_use_fallback, Some(on_r2_use_fallback), 0,
            ),
            r2_freeze_fallback: cfg.register_int(
                "r2_freeze_fallback", "R2 Fallback (%)",
                "Freeze at this travel when Use R2 Fallback is on or the pad reports no adaptive stop. Ease back to resume precision.",
                d.r2_freeze_fallback.round() as i64, 1, 100, 1, Some(on_r2_freeze_fallback), 0,
            ),
            r2_require_l2: cfg.register_bool(
                "r2_require_l2", "Require L2",
                "Hold L2 or LT for R2 Assist. Turn off to use the weapon filter whenever camera gyro is active.",
                d.r2_require_l2, Some(on_r2_require_l2), 0,
            ),
            r2_precision_threshold: cfg.register_int(
                "r2_precision_threshold", "Precision Start (%)",
                "Trigger travel that starts precision in either precision mode. Leave room before the adaptive stop.",
                d.r2_precision_threshold.round() as i64, 0, 100, 1, Some(on_r2_precision_threshold), 0,
            ),
            r2_freeze_mode: cfg.register_choice(
                "r2_freeze_mode",
                "R2 Weapon Filter",
                "Choose sniper rifles, the active magnified scope view or all weapons. Binoculars are excluded.",
                &FREEZE_OPTIONS,
                d.r2_freeze_mode as u32,
                Some(on_r2_freeze_mode),
                0,
            ),
            sniper_r2_threshold: cfg.register_int(
                "sniper_r2_threshold",
                "Freeze Start (%)",
                "Trigger travel for Freeze alone. Precision + Freeze uses the stop or fallback instead.",
                d.sniper_r2_threshold.round() as i64,
                0,
                100,
                1,
                Some(on_sniper_r2_threshold),
                0,
            ),
            aim_profile: cfg.register_choice(
                "aim_profile",
                "Aim Profile",
                "Select six independent general aim settings. Open the overlay to edit the full curve or restore the profile.",
                &aim_profiles,
                aim_default as u32,
                Some(on_aim_profile),
                0,
            ),
            sniper_profile: cfg.register_choice(
                "sniper_profile",
                "Sniper Profile",
                "Select six independent sniper settings. Open the overlay to edit the curve or restore the profile.",
                &aim_profiles,
                sniper_default as u32,
                Some(on_sniper_profile),
                0,
            ),
            touch_gate: cfg.register_choice(
                "touch_gate_mode",
                "Aiming Touchpad Gate",
                "Choose how contact with the DualSense or DualShock 4 touchpad gates gyro aiming.",
                &TOUCH_GATE_OPTIONS,
                initial_gate as u32,
                Some(on_touch_gate),
                0,
            ),
            steering: cfg.register_bool(
                "steering",
                "Tilt Steering While Driving",
                "Tilt the controller left/right to steer while driving (pauses gyro aiming while driving).",
                d.steering,
                Some(on_steering),
                0,
            ),
            steering_sensitivity: cfg.register_float(
                "steering_sensitivity",
                "Steering Sensitivity",
                "Tilt steering sensitivity multiplier.",
                f64::from(tuning.sensitivity),
                0.2,
                5.0,
                0.1,
                Some(on_steering_sens),
                0,
            ),
            steering_deadzone_deg: cfg.register_float(
                "steering_deadzone_deg",
                "Steering Deadzone (deg)",
                "Center tilt deadzone in degrees for steering.",
                f64::from(tuning.deadzone_deg),
                0.0,
                15.0,
                0.5,
                Some(on_steering_dz),
                0,
            ),
            steering_lock_deg: cfg.register_float(
                "steering_lock_deg",
                "Steering Lock Angle (deg)",
                "Tilt angle in degrees for full steering lock.",
                f64::from(tuning.lock_deg),
                10.0,
                90.0,
                5.0,
                Some(on_steering_lock),
                0,
            ),
            ..old_ids
        };
        let _ = cfg.register_button(
            "recenter_steering",
            "Recenter Tilt Steering",
            "Set the current controller angle as straight ahead for tilt steering.",
            Some(on_recenter_button),
            0,
        );
        let _ = cfg.register_button(
            "reset_defaults",
            "Reset Settings to Defaults",
            "Restore all GyroAim settings to their default values.",
            Some(on_reset_button),
            0,
        );
        *BINDING.write().unwrap_or_else(|e| e.into_inner()) = Some((cfg, ids));

        // PengVIn restores saved values without firing callbacks. They only win over a
        // `GyroAim.ini` that was just created (settings kept from the community port).
        // Later every change is saved to the INI too, so the INI is never older, and it
        // may have been edited by hand since: then it seeds the host config.
        let saved_steering = first_start && host_has_saved_steering(cfg, ids, d);
        if first_start && (saved_steering || host_has_saved_aiming(cfg, ids, d) || (ids.touch_gate.is_none() && legacy_gate)) {
            // The host stores steering sliders without a profile. Preserve their original linear response.
            let mut initial = Settings { touch_gate: initial_gate, ..d };
            if saved_steering {
                initial.steering_profile = super::SteeringProfile::Custom;
            }
            if saved_old_aiming {
                initial.scope_matching = 0.0;
            }
            let s = read_host(cfg, ids, initial);
            let mut ini = super::INI.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(file) = ini.as_mut()
                && let Ok((text, _)) = file.read()
                && text == super::DEFAULT_INI
            {
                let mut edits = super::IniEdits::default();
                edits.record(d, s);
                file.pending.0.extend(edits.0);
                let text = file.save_pending(text);
                let loaded = Settings::parse_with_env(&text, |key| std::env::var(key).ok());
                super::set_live(loaded);
                drop(ini);
                sync_to_host(Settings::parse_with_env(&text, |_| None));
                return loaded;
            }
        }
        super::reload_from_disk().unwrap_or_else(super::current)
    }

    fn host_has_saved_old_aiming(cfg: Config, ids: ConfigIds, d: Settings) -> bool {
        ids.enabled.is_some_and(|id| cfg.get_bool(id) != d.enabled)
            || ids.sensitivity_x.is_some_and(|id| cfg.get_int(id) != i64::from(d.sens_x_pct()))
            || ids.sensitivity_y.is_some_and(|id| cfg.get_int(id) != i64::from(d.sens_y_pct()))
            || ids
                .sniper_sensitivity_x
                .is_some_and(|id| cfg.get_int(id) != i64::from(d.sniper_sens_x_pct()))
            || ids
                .sniper_sensitivity_y
                .is_some_and(|id| cfg.get_int(id) != i64::from(d.sniper_sens_y_pct()))
            || ids.invert_x.is_some_and(|id| cfg.get_bool(id) != d.invert_x())
            || ids.invert_y.is_some_and(|id| cfg.get_bool(id) != d.invert_y())
            || ids.activation.is_some_and(|id| cfg.get_choice(id) != d.activation.index())
            || ids.driving.is_some_and(|id| cfg.get_choice(id) != d.driving.index())
            || ids.space.is_some_and(|id| cfg.get_choice(id) != d.space.index())
            || ids.smoothing_ms.is_some_and(|id| cfg.get_float(id) != f64::from(d.smoothing_ms))
            || ids.tightening_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.tightening_dps))
            || ids.deadzone_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.deadzone_dps))
            || ids.accel.is_some_and(|id| cfg.get_float(id) != f64::from(d.accel_max))
            || ids.accel_min_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.accel_min_dps))
            || ids.accel_max_dps.is_some_and(|id| cfg.get_float(id) != f64::from(d.accel_max_dps))
            || ids.auto_calibrate.is_some_and(|id| cfg.get_bool(id) != d.auto_calibrate)
    }

    fn host_has_saved_aiming(cfg: Config, ids: ConfigIds, d: Settings) -> bool {
        host_has_saved_old_aiming(cfg, ids, d)
            || ids.custom_l2_threshold.is_some_and(|id| cfg.get_bool(id) != d.custom_l2_threshold)
            || ids.l2_threshold.is_some_and(|id| cfg.get_int(id) != d.l2_threshold as i64)
            || ids.passenger_activation.is_some_and(|id| cfg.get_choice(id) != d.passenger_activation.index())
            || ids.passenger_custom_l2_threshold.is_some_and(|id| cfg.get_bool(id) != d.passenger_custom_l2_threshold)
            || ids.passenger_l2_threshold.is_some_and(|id| cfg.get_int(id) != d.passenger_l2_threshold as i64)
            || ids.driver_aim_priority.is_some_and(|id| cfg.get_bool(id) != d.driver_aim_priority)
            || ids.sniper_r2_freeze.is_some_and(|id| cfg.get_bool(id) != d.sniper_r2_freeze)
            || ids.r2_precision.is_some_and(|id| cfg.get_bool(id) != d.r2_precision)
            || ids.r2_precision_gain.is_some_and(|id| cfg.get_int(id) != d.r2_precision_gain.round() as i64)
            || ids.r2_freeze_fallback.is_some_and(|id| cfg.get_int(id) != d.r2_freeze_fallback.round() as i64)
            || ids.r2_require_l2.is_some_and(|id| cfg.get_bool(id) != d.r2_require_l2)
            || ids.r2_use_fallback.is_some_and(|id| cfg.get_bool(id) != d.r2_use_fallback)
            || ids.r2_precision_threshold.is_some_and(|id| cfg.get_int(id) != d.r2_precision_threshold.round() as i64)
            || ids.r2_freeze_mode.is_some_and(|id| cfg.get_choice(id) != d.r2_freeze_mode as u32)
            || ids.sniper_r2_threshold.is_some_and(|id| cfg.get_int(id) != d.sniper_r2_threshold.round() as i64)
            || ids.aim_profile.is_some_and(|id| cfg.get_choice(id) != d.aim_profile as u32)
            || ids.sniper_profile.is_some_and(|id| cfg.get_choice(id) != d.sniper_profile as u32)
            || ids.touch_gate.is_some_and(|id| cfg.get_choice(id) != d.touch_gate as u32)
    }

    fn host_has_saved_steering(cfg: Config, ids: ConfigIds, d: Settings) -> bool {
        let tuning = d.steering_tuning();
        ids.steering.is_some_and(|id| cfg.get_bool(id) != d.steering)
            || ids
                .steering_sensitivity
                .is_some_and(|id| cfg.get_float(id) != f64::from(tuning.sensitivity))
            || ids
                .steering_deadzone_deg
                .is_some_and(|id| cfg.get_float(id) != f64::from(tuning.deadzone_deg))
            || ids
                .steering_lock_deg
                .is_some_and(|id| cfg.get_float(id) != f64::from(tuning.lock_deg))
    }

    fn read_host(cfg: Config, ids: ConfigIds, d: Settings) -> Settings {
        let mut s = d;
        if let Some(id) = ids.enabled {
            s.enabled = cfg.get_bool(id);
        }
        if let Some(id) = ids.sensitivity_x {
            s.set_sens_x_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.sensitivity_y {
            s.set_sens_y_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.sniper_sensitivity_x {
            s.set_sniper_sens_x_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.sniper_sensitivity_y {
            s.set_sniper_sens_y_pct(cfg.get_int(id).clamp(1, 300) as i32);
        }
        if let Some(id) = ids.invert_x {
            s.set_invert_x(cfg.get_bool(id));
        }
        if let Some(id) = ids.invert_y {
            s.set_invert_y(cfg.get_bool(id));
        }
        if let Some(id) = ids.activation {
            s.activation = ActivationMode::from_index(cfg.get_choice(id));
        }
        if let Some(id) = ids.custom_l2_threshold {
            s.custom_l2_threshold = cfg.get_bool(id);
        }
        if let Some(id) = ids.l2_threshold {
            s.l2_threshold = cfg.get_int(id).clamp(0, 100) as f32;
        }
        if let Some(id) = ids.passenger_activation {
            s.passenger_activation = ActivationMode::from_index(cfg.get_choice(id));
        }
        if let Some(id) = ids.passenger_custom_l2_threshold {
            s.passenger_custom_l2_threshold = cfg.get_bool(id);
        }
        if let Some(id) = ids.passenger_l2_threshold {
            s.passenger_l2_threshold = cfg.get_int(id).clamp(0, 100) as f32;
        }
        if let Some(id) = ids.driving {
            s.driving = DrivingMode::from_index(cfg.get_choice(id));
        }
        if let Some(id) = ids.space {
            s.space = GyroSpace::from_index(cfg.get_choice(id));
        }
        let f32_field = |id: Option<ConfigId>, fallback: f32, min: f32, max: f32| {
            id.map(|id| cfg.get_float(id) as f32)
                .filter(|v| v.is_finite())
                .unwrap_or(fallback)
                .clamp(min, max)
        };
        s.smoothing_ms = f32_field(ids.smoothing_ms, d.smoothing_ms, 0.0, 50.0);
        s.tightening_dps = f32_field(ids.tightening_dps, d.tightening_dps, 0.0, 20.0);
        s.deadzone_dps = f32_field(ids.deadzone_dps, d.deadzone_dps, 0.0, 5.0);
        s.accel_max = f32_field(ids.accel, d.accel_max, 1.0, 4.0);
        s.accel_min_dps = f32_field(ids.accel_min_dps, d.accel_min_dps, 0.0, 100.0);
        s.accel_max_dps = f32_field(ids.accel_max_dps, d.accel_max_dps, 0.0, 300.0);
        if let Some(id) = ids.driver_aim_priority {
            s.driver_aim_priority = cfg.get_bool(id);
        }
        if let Some(id) = ids.sniper_r2_freeze {
            s.sniper_r2_freeze = cfg.get_bool(id);
        }
        if let Some(id) = ids.r2_precision {
            s.r2_precision = cfg.get_bool(id);
        }
        if let Some(id) = ids.r2_precision_gain {
            s.r2_precision_gain = cfg.get_int(id).clamp(1, 100) as f32;
        }
        if let Some(id) = ids.r2_freeze_fallback {
            s.r2_freeze_fallback = cfg.get_int(id).clamp(1, 100) as f32;
        }
        if let Some(id) = ids.r2_require_l2 {
            s.r2_require_l2 = cfg.get_bool(id);
        }
        if let Some(id) = ids.r2_use_fallback {
            s.r2_use_fallback = cfg.get_bool(id);
        }
        if let Some(id) = ids.r2_precision_threshold {
            s.r2_precision_threshold = cfg.get_int(id).clamp(0, 100) as f32;
        }
        if let Some(id) = ids.r2_freeze_mode {
            s.r2_freeze_mode = FreezeMode::from_index(cfg.get_choice(id));
        }
        if let Some(id) = ids.sniper_r2_threshold {
            s.sniper_r2_threshold = cfg.get_int(id).clamp(0, 100) as f32;
        }
        if let Some(id) = ids.aim_profile {
            s.aim_profile = AimProfile::from_index(cfg.get_choice(id) as i32);
        }
        if let Some(id) = ids.sniper_profile {
            s.sniper_profile = AimProfile::from_index(cfg.get_choice(id) as i32);
        }
        if let Some(id) = ids.auto_calibrate {
            s.auto_calibrate = cfg.get_bool(id);
        }
        if let Some(id) = ids.touch_gate {
            s.touch_gate = TouchGate::Off.cycle(cfg.get_choice(id) as i32);
        }
        if let Some(id) = ids.steering {
            s.steering = cfg.get_bool(id);
        }
        let defaults = d.steering_tuning();
        let tuning = s.steering_tuning_mut();
        tuning.sensitivity = f32_field(ids.steering_sensitivity, defaults.sensitivity, 0.2, 5.0);
        tuning.deadzone_deg = f32_field(ids.steering_deadzone_deg, defaults.deadzone_deg, 0.0, 15.0);
        tuning.lock_deg = f32_field(ids.steering_lock_deg, defaults.lock_deg, 10.0, 90.0);
        tuning.set_deadzone(tuning.deadzone_deg);
        s
    }

    /// Pushes every registered setting to the host (used when seeding a new
    /// PengVIn config from `GyroAim.ini` and on Reset to Defaults).
    pub fn sync_to_host(s: Settings) {
        let Some((cfg, ids)) = binding() else {
            return;
        };
        if let Some(id) = ids.enabled {
            cfg.set_bool(id, s.enabled);
        }
        if let Some(id) = ids.sensitivity_x {
            cfg.set_int(id, i64::from(s.sens_x_pct()));
        }
        if let Some(id) = ids.sensitivity_y {
            cfg.set_int(id, i64::from(s.sens_y_pct()));
        }
        if let Some(id) = ids.sniper_sensitivity_x {
            cfg.set_int(id, i64::from(s.sniper_sens_x_pct()));
        }
        if let Some(id) = ids.sniper_sensitivity_y {
            cfg.set_int(id, i64::from(s.sniper_sens_y_pct()));
        }
        if let Some(id) = ids.invert_x {
            cfg.set_bool(id, s.invert_x());
        }
        if let Some(id) = ids.invert_y {
            cfg.set_bool(id, s.invert_y());
        }
        if let Some(id) = ids.activation {
            cfg.set_choice(id, s.activation.index());
        }
        if let Some(id) = ids.custom_l2_threshold {
            cfg.set_bool(id, s.custom_l2_threshold);
        }
        if let Some(id) = ids.l2_threshold {
            cfg.set_int(id, s.l2_threshold as i64);
        }
        if let Some(id) = ids.passenger_activation {
            cfg.set_choice(id, s.passenger_activation.index());
        }
        if let Some(id) = ids.passenger_custom_l2_threshold {
            cfg.set_bool(id, s.passenger_custom_l2_threshold);
        }
        if let Some(id) = ids.passenger_l2_threshold {
            cfg.set_int(id, s.passenger_l2_threshold as i64);
        }
        if let Some(id) = ids.driving {
            cfg.set_choice(id, s.driving.index());
        }
        if let Some(id) = ids.space {
            cfg.set_choice(id, s.space.index());
        }
        if let Some(id) = ids.smoothing_ms {
            cfg.set_float(id, f64::from(s.smoothing_ms));
        }
        if let Some(id) = ids.tightening_dps {
            cfg.set_float(id, f64::from(s.tightening_dps));
        }
        if let Some(id) = ids.deadzone_dps {
            cfg.set_float(id, f64::from(s.deadzone_dps));
        }
        let aim = s.aim_tuning(false);
        if let Some(id) = ids.accel {
            cfg.set_float(id, f64::from(aim.fast));
        }
        if let Some(id) = ids.accel_min_dps {
            cfg.set_float(id, f64::from(aim.start));
        }
        if let Some(id) = ids.accel_max_dps {
            cfg.set_float(id, f64::from(aim.end));
        }
        if let Some(id) = ids.driver_aim_priority {
            cfg.set_bool(id, s.driver_aim_priority);
        }
        if let Some(id) = ids.sniper_r2_freeze {
            cfg.set_bool(id, s.sniper_r2_freeze);
        }
        if let Some(id) = ids.r2_precision {
            cfg.set_bool(id, s.r2_precision);
        }
        if let Some(id) = ids.r2_precision_gain {
            cfg.set_int(id, s.r2_precision_gain.round() as i64);
        }
        if let Some(id) = ids.r2_freeze_fallback {
            cfg.set_int(id, s.r2_freeze_fallback.round() as i64);
        }
        if let Some(id) = ids.r2_require_l2 {
            cfg.set_bool(id, s.r2_require_l2);
        }
        if let Some(id) = ids.r2_use_fallback {
            cfg.set_bool(id, s.r2_use_fallback);
        }
        if let Some(id) = ids.r2_precision_threshold {
            cfg.set_int(id, s.r2_precision_threshold.round() as i64);
        }
        if let Some(id) = ids.r2_freeze_mode {
            cfg.set_choice(id, s.r2_freeze_mode as u32);
        }
        if let Some(id) = ids.sniper_r2_threshold {
            cfg.set_int(id, s.sniper_r2_threshold.round() as i64);
        }
        if let Some(id) = ids.aim_profile {
            cfg.set_choice(id, s.aim_profile as u32);
        }
        if let Some(id) = ids.sniper_profile {
            cfg.set_choice(id, s.sniper_profile as u32);
        }
        if let Some(id) = ids.auto_calibrate {
            cfg.set_bool(id, s.auto_calibrate);
        }
        if let Some(id) = ids.touch_gate {
            cfg.set_choice(id, s.touch_gate as u32);
        }
        if let Some(id) = ids.steering {
            cfg.set_bool(id, s.steering);
        }
        let tuning = s.steering_tuning();
        if let Some(id) = ids.steering_sensitivity {
            cfg.set_float(id, f64::from(tuning.sensitivity));
        }
        if let Some(id) = ids.steering_deadzone_deg {
            cfg.set_float(id, f64::from(tuning.deadzone_deg));
        }
        if let Some(id) = ids.steering_lock_deg {
            cfg.set_float(id, f64::from(tuning.lock_deg));
        }
    }

    /// Pushes only settings that changed relative to the INI file, so a
    /// `LARP_DS_GYRO_*` override on an untouched setting is never baked in.
    pub fn sync_changed_to_host(new: Settings, old: Settings) {
        let Some((cfg, ids)) = binding() else {
            return;
        };
        let new_aim = new.aim_tuning(false);
        let old_aim = old.aim_tuning(false);
        let new_tuning = new.steering_tuning();
        let old_tuning = old.steering_tuning();
        macro_rules! changed {
            ($($id:ident => ($cmp:expr, $set:ident, $val:expr)),* $(,)?) => {$(
                if $cmp
                    && let Some(id) = ids.$id
                {
                    cfg.$set(id, $val);
                }
            )*};
        }
        changed!(
            enabled => (new.enabled != old.enabled, set_bool, new.enabled),
            sensitivity_x => (new.sens_x_pct() != old.sens_x_pct(), set_int, i64::from(new.sens_x_pct())),
            sensitivity_y => (new.sens_y_pct() != old.sens_y_pct(), set_int, i64::from(new.sens_y_pct())),
            sniper_sensitivity_x => (new.sniper_sens_x_pct() != old.sniper_sens_x_pct(), set_int, i64::from(new.sniper_sens_x_pct())),
            sniper_sensitivity_y => (new.sniper_sens_y_pct() != old.sniper_sens_y_pct(), set_int, i64::from(new.sniper_sens_y_pct())),
            invert_x => (new.invert_x() != old.invert_x(), set_bool, new.invert_x()),
            invert_y => (new.invert_y() != old.invert_y(), set_bool, new.invert_y()),
            activation => (new.activation != old.activation, set_choice, new.activation.index()),
            custom_l2_threshold => (new.custom_l2_threshold != old.custom_l2_threshold, set_bool, new.custom_l2_threshold),
            l2_threshold => (new.l2_threshold != old.l2_threshold, set_int, new.l2_threshold as i64),
            passenger_activation => (new.passenger_activation != old.passenger_activation, set_choice, new.passenger_activation.index()),
            passenger_custom_l2_threshold => (new.passenger_custom_l2_threshold != old.passenger_custom_l2_threshold, set_bool, new.passenger_custom_l2_threshold),
            passenger_l2_threshold => (new.passenger_l2_threshold != old.passenger_l2_threshold, set_int, new.passenger_l2_threshold as i64),
            driving => (new.driving != old.driving, set_choice, new.driving.index()),
            space => (new.space != old.space, set_choice, new.space.index()),
            smoothing_ms => (new.smoothing_ms != old.smoothing_ms, set_float, f64::from(new.smoothing_ms)),
            tightening_dps => (new.tightening_dps != old.tightening_dps, set_float, f64::from(new.tightening_dps)),
            deadzone_dps => (new.deadzone_dps != old.deadzone_dps, set_float, f64::from(new.deadzone_dps)),
            accel => (new_aim.fast != old_aim.fast, set_float, f64::from(new_aim.fast)),
            accel_min_dps => (new_aim.start != old_aim.start, set_float, f64::from(new_aim.start)),
            accel_max_dps => (new_aim.end != old_aim.end, set_float, f64::from(new_aim.end)),
            driver_aim_priority => (new.driver_aim_priority != old.driver_aim_priority, set_bool, new.driver_aim_priority),
            sniper_r2_freeze => (new.sniper_r2_freeze != old.sniper_r2_freeze, set_bool, new.sniper_r2_freeze),
            r2_precision => (new.r2_precision != old.r2_precision, set_bool, new.r2_precision),
            r2_precision_gain => (new.r2_precision_gain != old.r2_precision_gain, set_int, new.r2_precision_gain.round() as i64),
            r2_freeze_fallback => (new.r2_freeze_fallback != old.r2_freeze_fallback, set_int, new.r2_freeze_fallback.round() as i64),
            r2_require_l2 => (new.r2_require_l2 != old.r2_require_l2, set_bool, new.r2_require_l2),
            r2_use_fallback => (new.r2_use_fallback != old.r2_use_fallback, set_bool, new.r2_use_fallback),
            r2_precision_threshold => (new.r2_precision_threshold != old.r2_precision_threshold, set_int, new.r2_precision_threshold.round() as i64),
            r2_freeze_mode => (new.r2_freeze_mode != old.r2_freeze_mode, set_choice, new.r2_freeze_mode as u32),
            sniper_r2_threshold => (new.sniper_r2_threshold != old.sniper_r2_threshold, set_int, new.sniper_r2_threshold.round() as i64),
            aim_profile => (new.aim_profile != old.aim_profile, set_choice, new.aim_profile as u32),
            sniper_profile => (new.sniper_profile != old.sniper_profile, set_choice, new.sniper_profile as u32),
            auto_calibrate => (new.auto_calibrate != old.auto_calibrate, set_bool, new.auto_calibrate),
            touch_gate => (new.touch_gate != old.touch_gate, set_choice, new.touch_gate as u32),
            steering => (new.steering != old.steering, set_bool, new.steering),
            steering_sensitivity => (new_tuning.sensitivity != old_tuning.sensitivity, set_float, f64::from(new_tuning.sensitivity)),
            steering_deadzone_deg => (new_tuning.deadzone_deg != old_tuning.deadzone_deg, set_float, f64::from(new_tuning.deadzone_deg)),
            steering_lock_deg => (new_tuning.lock_deg != old_tuning.lock_deg, set_float, f64::from(new_tuning.lock_deg)),
        );
    }
}

#[cfg(pengvin)]
pub fn register_pengvin(host: &crate::pengvin::abi::Host, first_start: bool) -> Settings {
    host_config::register(host, first_start)
}

#[cfg(pengvin)]
fn sync_to_host(s: Settings) {
    host_config::sync_to_host(s);
}

#[cfg(pengvin)]
fn sync_changed_to_host(new: Settings, old: Settings) {
    host_config::sync_changed_to_host(new, old);
}

#[cfg(pengvin)]
pub fn clear_host_binding() {
    host_config::clear_binding();
}

fn gain_percent(value: f32) -> String {
    ((value.abs() * 100.0).round() as i32).to_string()
}

fn edit_ini(existing: &str, edits: BTreeMap<&str, Option<String>>) -> String {
    let mut found = std::collections::BTreeSet::new();
    let mut text = String::with_capacity(existing.len() + edits.len() * 24);
    for line in existing.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let trimmed = body.trim_start();
        if !trimmed.starts_with(['#', ';', '['])
            && let Some((key, rest)) = trimmed.split_once('=')
            && let Some((key, value)) = edits.get_key_value(key.trim().to_ascii_lowercase().as_str())
        {
            found.insert(*key);
            let indent = &body[..body.len() - trimmed.len()];
            let ending = &line[body.len()..];
            let comment = rest.find(['#', ';']).map(|at| &rest[at..]);
            if let Some(value) = value {
                text.push_str(&format!("{indent}{key} = {value}"));
                if let Some(comment) = comment {
                    text.push_str("  ");
                    text.push_str(comment);
                }
                text.push_str(ending);
            } else if let Some(comment) = comment {
                text.push_str(indent);
                text.push_str(comment);
                text.push_str(ending);
            }
        } else {
            text.push_str(line);
        }
    }
    let ending = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    for (key, value) in edits {
        if let Some(value) = value && !found.contains(key) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push_str(ending);
            }
            text.push_str(&format!("{key} = {value}{ending}"));
        }
    }
    text
}

fn parse_ini(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            let val = val.split(['#', ';']).next().unwrap_or(val).trim();
            out.insert(key.trim().to_ascii_lowercase(), val.to_string());
        }
    }
    out
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_smoothing_ms(raw: Option<&str>) -> f32 {
    let Some(val) = raw.map(str::trim) else {
        return DEFAULT_SMOOTHING_MS;
    };
    match val.to_ascii_lowercase().as_str() {
        "" => DEFAULT_SMOOTHING_MS,
        "off" => 0.0,
        "low" => 8.0,
        "medium" => 16.0,
        "high" => 32.0,
        _ => val
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(DEFAULT_SMOOTHING_MS)
            .clamp(0.0, 50.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempIni(PathBuf);

    impl TempIni {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            Self(std::env::temp_dir().join(format!(
                "gviro-ini-{}-{}.ini", std::process::id(), NEXT_ID.fetch_add(1, Ordering::Relaxed)
            )))
        }
    }

    impl Drop for TempIni {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    const PRECISE_INI: &str = concat!(
        "adaptive_vehicle_response = true  # enabled by choice\r\n",
        "vehicle_response_strength = 0.2340\r\n",
        "  Helicopter_Deadzone_deg = 1.240  # precision matters\r\n",
        "motorcycle = true\r\n",
        "motorcycle_sensitivity = 1.2345\r\n",
        "quad = false\r\n",
        "quad_sensitivity = 2.5\r\n",
        "smoothing_ms = high\r\n",
        "plane_touch_gate = future_value\r\n",
        "unknown_key = 42",
    );

    fn save_edit(file: &mut IniFile, before: Settings, after: Settings) -> Settings {
        let mut edits = IniEdits::default();
        edits.record(before, after);
        file.apply_edits(edits, after, |_| None).0
    }

    #[test]
    fn startup_only_creates_missing_ini_files() {
        let path = TempIni::new();
        let mut file = IniFile::new(&path.0);
        assert_eq!(file.read().unwrap(), (DEFAULT_INI.to_string(), true));
        assert_eq!(file.read().unwrap(), (DEFAULT_INI.to_string(), false));

        let bad_bytes = b"\xff\xfe\xff";
        std::fs::write(&path.0, bad_bytes).unwrap();
        assert_eq!(file.read().unwrap_err().kind(), io::ErrorKind::InvalidData);
        let before = Settings::default();
        let after = Settings { adaptive_vehicle_response: false, ..before };
        assert_eq!(save_edit(&mut file, before, after), after);
        assert_eq!(std::fs::read(&path.0).unwrap(), bad_bytes);
        assert_eq!(file.pending.0.len(), 1);
    }

    #[test]
    fn response_switch_only_edits_its_own_line() {
        let path = TempIni::new();
        let mut file = IniFile::new(&path.0);
        std::fs::write(&path.0, PRECISE_INI).unwrap();
        let before = Settings::parse_with_env(PRECISE_INI, |_| None);
        let after = Settings { adaptive_vehicle_response: false, ..before };
        assert_eq!(save_edit(&mut file, before, after), after);
        let saved = std::fs::read_to_string(&path.0).unwrap();
        assert_eq!(saved, PRECISE_INI.replacen(" = true", " = false", 1));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), after);
    }

    #[cfg(windows)]
    #[test]
    fn locked_ini_recovers_on_a_switch_edit_or_reload() {
        use std::os::windows::fs::OpenOptionsExt;
        for edit_while_locked in [false, true] {
            let path = TempIni::new();
            let mut file = IniFile::new(&path.0);
            std::fs::write(&path.0, PRECISE_INI).unwrap();
            let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path.0).unwrap();
            assert_eq!(file.read().unwrap_err().raw_os_error(), Some(32));

            let before = Settings::default();
            let after = Settings { adaptive_vehicle_response: false, ..before };
            if edit_while_locked {
                assert_eq!(save_edit(&mut file, before, after), after);
                assert_eq!(file.pending.0.len(), 1);
            }
            drop(lock);
            assert_eq!(std::fs::read_to_string(&path.0).unwrap(), PRECISE_INI);
            let recovered = if edit_while_locked {
                let (text, _) = file.read().unwrap();
                Settings::parse_with_env(&file.save_pending(text), |_| None)
            } else {
                save_edit(&mut file, before, after)
            };
            let expected = PRECISE_INI.replacen(" = true", " = false", 1);
            assert_eq!(std::fs::read_to_string(&path.0).unwrap(), expected);
            assert_eq!(recovered, Settings::parse_with_env(&expected, |_| None));
            assert!(file.pending.0.is_empty());
        }
    }

    #[test]
    fn saving_child_edits_snapshots_inherited_profiles_once() {
        let path = TempIni::new();
        let mut file = IniFile::new(&path.0);
        let original = "motorcycle_sensitivity = 2.345\nboat_sensitivity = 3.456\n";
        std::fs::write(&path.0, original).unwrap();
        let before = Settings::parse_with_env(original, |_| None);
        let mut parents = before;
        parents.motorcycle.enabled = true;
        parents.boat.enabled = true;
        save_edit(&mut file, before, parents);
        let load = || Settings::parse_with_env(&std::fs::read_to_string(&path.0).unwrap(), |_| None);
        assert_eq!(load(), parents);
        assert!(parents.quad.is_none() && parents.bicycle.is_none() && parents.watercraft.is_none());

        let mut children = parents;
        children.quad_mut().invert = true;
        children.bicycle_mut().enabled = false;
        children.watercraft_mut().invert = true;
        save_edit(&mut file, parents, children);
        assert_eq!(load(), children);

        let mut reedited = children;
        reedited.motorcycle.tuning_mut().sensitivity = 1.0;
        reedited.boat.tuning_mut().sensitivity = 1.0;
        save_edit(&mut file, children, reedited);
        assert_eq!(load(), reedited);
        assert_eq!(reedited.quad().tuning().sensitivity, 2.345);
        assert_eq!(reedited.bicycle().tuning().sensitivity, 2.345);
        assert_eq!(reedited.watercraft().tuning().sensitivity, 3.456);
    }

    #[test]
    fn saving_parent_edits_preserves_existing_partial_child_profiles() {
        let path = TempIni::new();
        let mut file = IniFile::new(&path.0);
        let original = concat!(
            "motorcycle = true\nmotorcycle_sensitivity = 2.345\nquad_invert = true\n",
            "boat = true\nboat_balanced_lock_deg = 25.678\nwatercraft = false\n",
        );
        std::fs::write(&path.0, original).unwrap();
        let before = Settings::parse_with_env(original, |_| None);
        let mut after = before;
        after.motorcycle.tuning_mut().sensitivity = 1.0;
        after.boat.profile = SteeringProfile::Balanced;
        after.boat.tuning_mut().lock_deg = 60.0;
        save_edit(&mut file, before, after);

        let saved = std::fs::read_to_string(&path.0).unwrap();
        let restored = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(restored, after);
        assert!(saved.contains("quad_sensitivity = 2.345\n"));
        assert!(saved.contains("watercraft_balanced_lock_deg = 25.678\n"));
        assert!(restored.bicycle.is_none());
    }

    #[test]
    fn ini_and_environment_angles_leave_five_degrees_on_every_vehicle_axis() {
        let mut ini = String::new();
        let profiles = ["", "_responsive", "_balanced", "_comfort"];
        for vehicle in ["steering", "motorcycle", "quad", "bicycle", "boat", "watercraft"] {
            for profile in profiles {
                ini.push_str(&format!("{vehicle}{profile}_deadzone_deg = 15\n{vehicle}{profile}_lock_deg = 10\n"));
            }
        }
        ini.push_str(concat!(
            "plane_deadzone_deg = 15\nplane_roll_lock_deg = 10\nplane_pitch_lock_deg = 25\n",
            "helicopter_deadzone_deg = 15\nhelicopter_roll_lock_deg = 35\nhelicopter_pitch_lock_deg = 10\n",
        ));
        let s = Settings::parse_with_env(&ini, |key| match key {
            "LARP_DS_GYRO_STEERING_DEADZONE" | "LARP_DS_GYRO_PLANE_DEADZONE" => Some("14.5".into()),
            _ => None,
        });
        for profiles in [
            s.steering_profiles, s.motorcycle.profiles, s.quad().profiles, s.bicycle().profiles,
            s.boat.profiles, s.watercraft().profiles,
        ] {
            for tuning in profiles {
                assert_eq!((tuning.deadzone_deg, tuning.lock_deg), (5.0, 10.0));
            }
        }
        assert_eq!((s.plane.deadzone_deg, s.plane.roll_lock_deg, s.plane.pitch_lock_deg), (5.0, 10.0, 25.0));
        assert_eq!((s.helicopter.deadzone_deg, s.helicopter.roll_lock_deg, s.helicopter.pitch_lock_deg), (5.0, 35.0, 10.0));
    }

    #[test]
    fn restoring_inheritance_removes_optional_overrides_and_preserves_comments() {
        let ini = concat!(
            "[Settings]\n",
            "motorcycle = true\n",
            "boat = true\n",
            "# Quad notes\n",
            "  QUAD = true # Keep this note\n",
            "quad_lock_deg = 33\n",
            "quad_balanced_expo = 0.13\n",
            "quad_third_party_key = enabled\n",
            "bicycle = true\n",
            "watercraft = true\n",
        );
        let shared = Settings { quad: None, bicycle: None, watercraft: None, ..Settings::default() };
        let edited = shared.render_ini(ini, |_| None);
        let reset = Settings::parse_with_env(&edited, |_| None);
        assert!(reset.quad.is_none() && reset.bicycle.is_none() && reset.watercraft.is_none());
        assert_eq!((*reset.quad(), *reset.bicycle(), *reset.watercraft()),
            (reset.motorcycle, reset.motorcycle, reset.boat));
        assert!(edited.contains("# Quad notes\n  # Keep this note\n"));
        assert!(edited.contains("quad_third_party_key = enabled\n"));
        assert!(!edited.contains("quad_balanced_expo"));

        let existing = Settings::parse_with_env(ini, |_| None);
        let saved = existing.render_ini(ini, |_| None);
        let reloaded = Settings::parse_with_env(&saved, |_| None);
        assert_eq!((reloaded.quad, reloaded.bicycle, reloaded.watercraft),
            (existing.quad, existing.bicycle, existing.watercraft));

        let changed_parent = edited.replace("motorcycle = false", "motorcycle = true")
            .replace("boat = false", "boat = true");
        let inherited = Settings::parse_with_env(&changed_parent, |_| None);
        assert!(inherited.quad().enabled && inherited.bicycle().enabled && inherited.watercraft().enabled);
    }

    #[test]
    fn new_vehicle_profiles_survive_parent_edits_and_reload() {
        let path = TempIni::new();
        let mut file = IniFile::new(&path.0);
        let (ini, created) = file.read().unwrap();
        assert!(created);
        let fresh = Settings::parse_with_env(&ini, |_| None);
        assert_eq!(fresh.quad().profile, SteeringProfile::Responsive);
        assert_eq!(fresh.bicycle().profile, SteeringProfile::Responsive);
        assert_eq!(fresh.watercraft().profile, SteeringProfile::Balanced);
        assert!(!fresh.quad().enabled && !fresh.bicycle().enabled && !fresh.watercraft().enabled);

        let mut changed = fresh;
        changed.motorcycle.enabled = true;
        changed.motorcycle.profile = SteeringProfile::Comfort;
        changed.boat.enabled = true;
        changed.boat.profile = SteeringProfile::Responsive;
        changed.boat.tuning_mut().sensitivity = 1.8;
        save_edit(&mut file, fresh, changed);
        let reloaded = Settings::parse_with_env(&file.read().unwrap().0, |_| None);
        assert_eq!(reloaded, changed);
        assert_eq!(reloaded.quad(), fresh.quad());
        assert_eq!(reloaded.bicycle(), fresh.bicycle());
        assert_eq!(reloaded.watercraft(), fresh.watercraft());
    }

    #[test]
    fn new_vehicle_sections_inherit_existing_settings_until_edited() {
        let old = "motorcycle = true\nmotorcycle_mode = side_tilt\nboat = true\nboat_invert = true\n";
        let mut settings = Settings::parse_with_env(old, |_| None);
        assert_eq!(settings.quad(), settings.motorcycle());
        assert_eq!(settings.bicycle(), settings.motorcycle());
        assert_eq!(settings.watercraft(), settings.boat());
        let saved = settings.render_ini(old, |_| None);
        for prefix in ["quad", "bicycle", "watercraft"] {
            assert!(!saved.lines().any(|line| line.starts_with(prefix)));
        }

        settings.quad_mut().enabled = false;
        settings.watercraft_mut().invert = false;
        let saved = settings.render_ini(old, |_| None);
        let restored = Settings::parse_with_env(&saved, |_| None);
        assert!(!restored.quad().enabled);
        assert!(restored.motorcycle().enabled);
        assert_eq!(restored.bicycle(), restored.motorcycle());
        assert!(!restored.watercraft().invert);
        assert!(restored.boat().invert);
    }

    #[test]
    fn motorcycle_profiles_round_trip_and_restore_independently() {
        let ini = "steering_lock_deg = 61\nmotorcycle = true\nmotorcycle_mode = side_tilt\nmotorcycle_profile = balanced\nmotorcycle_balanced_lock_deg = 32\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert!(settings.motorcycle.enabled);
        assert_eq!(settings.motorcycle.mode, SteeringMode::SideTilt);
        assert_eq!(settings.motorcycle.tuning().lock_deg, 32.0);
        settings.motorcycle.profile = SteeringProfile::Custom;
        settings.motorcycle.tuning_mut().lock_deg = 33.0;
        settings.motorcycle.profile = SteeringProfile::Balanced;
        settings.motorcycle.reset_profile();
        assert_eq!(settings.motorcycle.tuning().lock_deg, 45.0);
        assert_eq!(settings.steering_tuning().lock_deg, 61.0);
        settings.motorcycle.profile = SteeringProfile::Custom;
        assert_eq!(settings.motorcycle.tuning().lock_deg, 33.0);
        let saved = settings.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
        assert!(!Settings::default().motorcycle.enabled);
    }

    #[test]
    fn boat_uses_separate_ini_keys_and_profiles() {
        let ini = "boat = true\nboat_profile = balanced\nboat_balanced_lock_deg = 29\nmotorcycle_balanced_lock_deg = 38\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert!(settings.boat.enabled);
        assert_eq!(settings.boat.tuning().lock_deg, 29.0);
        settings.boat.reset_profile();
        assert_eq!(settings.boat.tuning().lock_deg, 45.0);
        settings.motorcycle.profile = SteeringProfile::Balanced;
        assert_eq!(settings.motorcycle.tuning().lock_deg, 38.0);
        let saved = settings.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
        assert!(!Settings::default().boat.enabled);
    }

    #[test]
    fn helicopter_uses_separate_ini_settings_from_plane() {
        let ini = "helicopter = true\nhelicopter_pitch_lock_deg = 33\nhelicopter_invert_roll = true\nplane_pitch_lock_deg = 48\n";
        let settings = Settings::parse_with_env(ini, |_| None);
        assert!(settings.helicopter.enabled);
        assert!(!settings.plane.enabled);
        assert_eq!(settings.helicopter.pitch_lock_deg, 33.0);
        assert_eq!(settings.plane.pitch_lock_deg, 48.0);
        assert!(settings.helicopter.invert_roll);
        assert!(!settings.plane.invert_roll);
        let saved = settings.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), settings);
        assert!(!Settings::default().helicopter.enabled);
    }

    #[test]
    fn plane_opt_in_and_axis_settings_round_trip_without_changing_car_controls() {
        let ini = "steering = true\nsteering_sensitivity = 2.30\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert!(!settings.plane.enabled);
        settings.plane.enabled = true;
        settings.plane.pitch_lock_deg = 33.0;
        settings.plane.invert_pitch = true;
        let saved = settings.render_ini(ini, |_| None);
        let restored = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(restored, settings);
        assert_eq!(restored.steering_tuning().sensitivity, 2.30);
    }

    #[test]
    fn keyboard_menu_switch_keeps_the_custom_hotkey() {
        let ini = "menu_key = F7\ncontroller_menu = false\n";
        let mut settings = Settings::parse_with_env(ini, |_| None);
        assert_eq!(settings.menu_hotkey(), Some(0x76));
        assert!(!settings.controller_menu);
        settings.set_keyboard_menu(false);
        let saved = settings.render_ini(ini, |_| None);
        let mut restored = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(restored.menu_hotkey(), None);
        restored.set_keyboard_menu(true);
        assert_eq!(restored.menu_hotkey(), Some(0x76));
    }

    #[test]
    fn parses_ini_and_env_overrides() {
        let ini = r#"
            [gyro]
            enabled = true
            sensitivity_x = 150
            sensitivity_y = 120
            invert_y = true
            activation = weapon
            driving = l2_hold
            space = world
            smoothing_ms = high
            tightening_dps = 4.5
            deadzone_dps = 0.8
            accel = 2.0
            auto_calibrate = false
        "#;
        let s = Settings::parse_with_env(ini, |k| match k {
            "LARP_DS_GYRO_X" => Some("200".into()),
            "LARP_DS_GYRO_SPACE" => Some("local".into()),
            _ => None,
        });
        assert!(s.enabled);
        assert_eq!(s.gain_x, 2.0);
        assert!((s.gain_y + 1.2).abs() < 1e-6);
        assert_eq!(s.activation, ActivationMode::WeaponHeld);
        assert_eq!(s.driving, DrivingMode::Off);
        assert_eq!(s.space, GyroSpace::Local);
        assert_eq!(s.smoothing_ms, 32.0);
        assert_eq!(s.tightening_dps, 4.5);
        assert_eq!(s.deadzone_dps, 0.8);
        assert_eq!(s.accel_max, 2.0);
        assert!(!s.auto_calibrate);
    }

    #[test]
    fn new_files_use_balanced_and_precision_without_changing_old_settings() {
        for s in [Settings::default(), Settings::parse_with_env(DEFAULT_INI, |_| None)] {
            assert_eq!(s.aim_profile, AimProfile::Balanced);
            assert_eq!(s.sniper_profile, AimProfile::Precision);
            assert_eq!(s.aim_tuning(false), AimProfile::Balanced.factory());
            assert_eq!(s.aim_tuning(true), AimProfile::Precision.factory());
            assert_eq!(s.scope_matching, 100.0);
            assert_eq!(s.aim_multipliers, AimMultipliers::default());
        }
        let old = "sniper_profile=balanced\nsniper_sensitivity_x=65\naccel=1.8\n";
        let s = Settings::parse_with_env(old, |_| None);
        assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Custom, AimProfile::Balanced));
        assert_eq!(s.aim_tuning(false).fast, 1.8);
        assert_eq!(s.aim_tuning(true).x, 0.65);
        assert_eq!(s.aim_tuning(true).fast, 1.25);
        assert_eq!(s.aim_tuning(true).fine, 0.8);
    }

    #[test]
    fn new_files_enable_two_stage_sniper_assist_without_opting_in_existing_files() {
        for s in [Settings::default(), Settings::parse_with_env(DEFAULT_INI, |_| None)] {
            assert!(s.r2_precision && s.sniper_r2_freeze && s.r2_require_l2);
            assert_eq!(s.r2_freeze_mode, FreezeMode::SniperRifles);
            assert_eq!((s.r2_start_pct(), s.r2_precision_gain), (3.0, 15.0));
            assert!(!s.r2_use_fallback);
            assert_eq!((s.r2_second_stage(), s.sniper_r2_threshold), (35.0, 3.0));
        }
        for ini in ["[gyro]\nenabled=true", "r2_precision=false\nsniper_r2_freeze=false"] {
            assert!(!Settings::parse_with_env(ini, |_| None).r2_assist());
        }
        let old = Settings::parse_with_env("sniper_r2_freeze=true\nsniper_r2_threshold=7", |_| None);
        assert!(old.sniper_r2_freeze && !old.r2_precision);
        assert_eq!(old.r2_start_pct(), 7.0);
        let custom = Settings::parse_with_env("r2_precision=true\nr2_precision_threshold=12", |_| None);
        assert!(custom.r2_precision && !custom.sniper_r2_freeze);
        assert_eq!(custom.r2_start_pct(), 12.0);
    }

    #[test]
    fn edited_curves_persist_across_all_eight_slots_and_reset_in_isolation() {
        let old = "sensitivity_x=137\nsniper_sensitivity_y=82\naccel=2\ninvert_x=true\nother=keep\n";
        let mut text = old.to_string();
        let mut s = Settings::parse_with_env(old, |_| None);
        let save = |text: &mut String, before: Settings, after: Settings| {
            let mut delta = IniEdits::default();
            delta.record(before, after);
            *text = delta.apply(text);
            let loaded = Settings::parse_with_env(text, |_| None);
            assert_eq!(loaded, after);
            loaded
        };
        for sniper in [false, true] {
            for profile in AimProfile::ALL {
                let before = s;
                if sniper { s.sniper_profile = profile; } else { s.aim_profile = profile; }
                let t = s.aim_tuning_mut(sniper);
                t.x = 0.5 + 0.1 * profile as u8 as f32;
                t.y = if sniper { 1.25 } else { 1.5 };
                t.fine = 0.4;
                t.fast = 1.75;
                t.set_start(4.0);
                t.set_end(47.0);
                s = save(&mut text, before, s);
                assert_eq!(s.aim_scale(2.0, sniper), 0.4);
                assert_eq!(s.aim_scale(50.0, sniper), 1.75);
                assert!(s.gains(sniper)[0] < 0.0);
            }
        }
        for sniper in [false, true] {
            for profile in AimProfile::ALL {
                let before = s;
                if sniper { s.sniper_profile = profile; } else { s.aim_profile = profile; }
                assert_eq!(s.aim_tuning(sniper).fast, 1.75);
                let mut expected = s;
                expected.aim_tunings[sniper as usize][profile as usize] = Some(profile.factory());
                s.restore_aim(sniper);
                assert_eq!(s, expected);
                s = save(&mut text, before, s);
            }
        }
        assert!(text.contains("other=keep") && text.contains("sensitivity_x=137"));
    }

    #[test]
    fn editing_one_slider_never_copies_temporary_axis_or_acceleration_overrides() {
        let old = "sensitivity_x=135\naccel=1.5\n";
        let env = |name: &str| match name {
            "LARP_DS_GYRO_X" => Some("190".into()),
            "LARP_DS_GYRO_ACCEL" => Some("2".into()),
            _ => None,
        };
        let before = Settings::parse_with_env(old, env);
        let mut after = before;
        after.aim_tuning_mut(false).fine = 0.75;
        let mut delta = IniEdits::default();
        delta.record(before, after);
        for text in [delta.apply_with_env(old, env), after.render_ini(old, env)] {
            let saved = Settings::parse_with_env(&text, |_| None).aim_tuning(false);
            assert_eq!((saved.x, saved.fine, saved.fast), (1.35, 0.75, 1.5));
        }
    }

    #[test]
    fn invalid_tuning_cannot_poison_the_gyro() {
        for bad in ["1,1,NaN,1,5,50", "1, 0", "1,1,1,1,1,1,2"] {
            assert!(AimTuning::parse(bad).is_none());
        }
        let mut t = AimTuning::parse("9,0,-1,100,999,1").unwrap();
        assert_eq!((t.x, t.y, t.fine, t.fast), (3.0, 0.01, 0.1, 4.0));
        t.set_end(40.0);
        assert_eq!(t.end, 101.0);
        t.set_start(30.0);
        t.set_end(50.0);
        t.set_start(90.0);
        assert_eq!(t.start, 49.0);
    }

    #[test]
    fn old_aiming_settings_are_unchanged_until_an_option_is_selected() {
        let ini = "[gyro]\nsensitivity_x = 144\nsniper_sensitivity_x = 53\naccel = 2.2\n";
        let mut s = Settings::parse_with_env(ini, |_| None);
        assert_eq!((s.aim_profile, s.sniper_profile), (AimProfile::Custom, AimProfile::Custom));
        assert_eq!(s.scope_matching, 0.0);
        assert!(!s.driver_aim_priority && !s.sniper_r2_freeze);
        for rate in [1.0, 10.0, 30.0, 90.0] {
            let expected = 1.0 + 1.2 * ((rate - 5.0_f32) / 70.0).clamp(0.0, 1.0);
            assert!((s.aim_scale(rate, false) - expected).abs() < 1e-5);
        }
        s.aim_profile = AimProfile::Responsive;
        s.sniper_profile = AimProfile::Precision;
        s.driver_aim_priority = true;
        s.sniper_r2_freeze = true;
        s.sniper_r2_threshold = 7.0;
        s.scope_matching = 85.0;
        let saved = s.render_ini(ini, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), s);
        assert_eq!((s.gain_x, s.sniper_gain_x, s.accel_max), (1.44, 0.53, 2.2));
    }

    #[test]
    fn l2_threshold_is_opt_in_and_saves_independently_of_activation() {
        let old = "[gyro]\nactivation = l2_and_weapon\nunknown = 7\n";
        let initial = Settings::parse_with_env(old, |_| None);
        for settings in [initial, Settings::default(), Settings::parse_with_env(DEFAULT_INI, |_| None)] {
            assert!(!settings.custom_l2_threshold);
            assert_eq!(settings.l2_threshold, 100.0);
        }
        let edited = Settings { custom_l2_threshold: true, l2_threshold: 72.0, ..initial };
        let mut delta = IniEdits::default();
        delta.record(initial, edited);
        let saved = delta.apply(old);
        assert!(saved.contains("unknown = 7") && saved.contains("activation = l2_and_weapon"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), edited);
        let env = |name: &str| match name {
            "LARP_DS_GYRO_CUSTOM_L2_THRESHOLD" => Some("false".into()),
            "LARP_DS_GYRO_L2_THRESHOLD" => Some("150".into()),
            _ => None,
        };
        let temporary = Settings::parse_with_env(&saved, env);
        assert!(!temporary.custom_l2_threshold);
        assert_eq!(temporary.l2_threshold, 100.0);
        assert_eq!(Settings::parse_with_env(&temporary.render_ini(&saved, env), |_| None), edited);
        for (input, expected) in [("-1", 0.0), ("43.8", 44.0), ("NaN", 100.0)] {
            assert_eq!(Settings::parse_with_env(&format!("l2_threshold={input}"), |_| None).l2_threshold, expected);
        }
    }

    #[test]
    fn upgrading_preserves_the_passenger_mode_across_the_first_on_foot_edit() {
        let ini = "activation = weapon\ndriving = l2_hold\n";
        let initial = Settings::parse_with_env(ini, |_| None);
        assert_eq!(initial.passenger_activation, ActivationMode::WeaponHeld);
        assert_eq!(initial.driving, DrivingMode::Off);
        let mut edited = initial;
        edited.activation = ActivationMode::L2AndWeapon;
        edited.custom_l2_threshold = true;
        let mut edits = IniEdits::default();
        edits.record(initial, edited);
        let saved = edits.apply(ini);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), edited);
        let passenger = Settings {
            passenger_activation: ActivationMode::L2Hold, passenger_custom_l2_threshold: true,
            passenger_l2_threshold: 75.0, ..edited
        };
        let mut edits = IniEdits::default();
        edits.record(edited, passenger);
        assert_eq!(Settings::parse_with_env(&edits.apply(&saved), |_| None), passenger);
    }

    #[test]
    fn magnification_curves_only_save_edited_keys() {
        let old = "[gyro]\ncustom_thing = 7\nscope_matching = 65\nzoom_edit_index = 7\n";
        // An older editing cursor has no bearing on the saved curves.
        assert_eq!(Settings::parse_with_env(old, |_| None),
            Settings::parse_with_env("[gyro]\nscope_matching = 65\n", |_| None));
        let before = Settings::parse_with_env(old, |_| None);
        let mut edited = before;
        edited.aim_multipliers.sight = 0.9;
        edited.aim_multipliers.zoom_3_9[4] = 0.65;
        edited.aim_multipliers.zoom_4_12[5] = 1.15;
        let mut delta = IniEdits::default();
        delta.record(before, edited);
        let saved = delta.apply(old);
        assert!(saved.contains("custom_thing = 7") && !saved.contains("aim_shoulder"));
        assert!(saved.contains("zoom_edit_index = 7"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), edited);
        assert_eq!(Settings::parse_with_env(DEFAULT_INI, |_| None).scope_matching, 100.0);

        let bad = "zoom_3_9_levels=nan, 0, , 2, 1.2\naim_sight=inf";
        let s = Settings::parse_with_env(bad, |_| None);
        assert_eq!(&s.aim_multipliers.zoom_3_9[..6], &[1.0, 0.5, 1.0, 1.5, 1.2, 1.0]);
        assert_eq!(s.aim_multipliers.sight, 1.0);
    }

    #[test]
    fn old_travel_curves_are_sampled_in_memory_and_survive_new_slider_edits() {
        let old = "[gyro]\nzoom_3_9 = 0.6,0.7,0.8,0.9,1,1.1,1.2,1.3,1.4,1.5,0.8\nzoom_4_12 = 1.5,1.4,1.3,1.2,1.1,1,0.9,0.8,0.7,0.6,0.5\n";
        let initial = Settings::parse_with_env(old, |_| None);
        let m = initial.aim_multipliers;
        assert_eq!((m.zoom_3_9[0], m.zoom_3_9[6]), (0.6, 0.8));
        assert_eq!((m.zoom_4_12[0], m.zoom_4_12[8]), (1.5, 0.5));
        assert!((m.zoom_3_9[1] - 0.69855).abs() < 0.0001);
        assert!((m.zoom_4_12[5] - 1.06517).abs() < 0.0001);
        let mut edited = initial;
        edited.aim_multipliers.zoom_3_9[2] = 0.75;
        let mut delta = IniEdits::default();
        delta.record(initial, edited);
        let saved = delta.apply(old);
        for line in old.lines() { assert!(saved.contains(line)); }
        assert!(saved.contains("zoom_3_9_levels"));
        assert!(!saved.contains("zoom_4_12_levels"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), edited);
    }

    #[test]
    fn relative_zoom_edits_take_priority_over_travel_and_survive_a_round_trip() {
        let old = "[gyro]\nzoom_3_9 = 1,1,1,1,1,1,1,1,1,1,1\nzoom_3_9_magnification = 0.5,0.75,1,1.25,1.5,0.7\nzoom_4_12_magnification = 1.5,1.25,1,0.75,0.5,0.5,1.2\n";
        let initial = Settings::parse_with_env(old, |_| None);
        let m = initial.aim_multipliers;
        assert_eq!((m.zoom_3_9[0], m.zoom_3_9[6]), (0.5, 0.7));
        assert_eq!((m.zoom_4_12[0], m.zoom_4_12[8]), (1.5, 1.2));
        assert!((m.zoom_3_9[3] - 1.066666).abs() < 0.00001);
        assert!((m.zoom_4_12[4] - 0.830554).abs() < 0.00001);
        let mut edited = initial;
        edited.aim_multipliers.zoom_4_12[8] = 0.9;
        let mut delta = IniEdits::default();
        delta.record(initial, edited);
        let saved = delta.apply(old);
        for line in old.lines() { assert!(saved.contains(line)); }
        assert!(saved.contains("zoom_4_12_levels"));
        assert!(!saved.contains("zoom_3_9_levels"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), edited);
    }

    #[test]
    fn aim_profiles_are_monotonic_and_independent_of_custom_acceleration() {
        let mut s = Settings { accel_max: 4.0, ..Settings::default() };
        for profile in [AimProfile::Precision, AimProfile::Balanced, AimProfile::Responsive] {
            s.aim_profile = profile;
            let mut last = 0.0;
            for step in 0..=1000 {
                let current = s.aim_scale(step as f32 * 0.1, false);
                assert!(current >= last && current <= 1.61);
                last = current;
            }
            assert!(s.aim_scale(0.1, false) < last);
        }
        let invalid = "aim_profile=unknown\nsniper_r2_threshold=-1\nscope_matching=NaN";
        let s = Settings::parse_with_env(invalid, |_| None);
        assert_eq!(s.aim_profile, AimProfile::Custom);
        assert_eq!((s.scope_matching, s.sniper_r2_threshold), (0.0, 0.0));
    }

    #[test]
    fn sniper_sensitivity_is_separate_and_follows_the_normal_one_until_set() {
        // A file from an older version: snipers keep aiming as before.
        let old = "sensitivity_x = 150\nsensitivity_y = 80\ninvert_y = true\n";
        let s = Settings::parse_with_env(old, |_| None);
        assert_eq!(s.gains(true), [1.5, -0.8]);
        assert_eq!(s.gains(true), s.gains(false));
        // Changing the normal one in the menu then leaves the sniper one alone.
        let saved = Settings { gain_x: 2.0, ..s }.render_ini(old, |_| None);
        let s = Settings::parse_with_env(&saved, |_| None);
        assert_eq!((s.gain_x, s.sniper_gain_x), (2.0, 1.5));

        let own = "sensitivity_x = 150\nsniper_sensitivity_x = 40\nsniper_sensitivity_y = 999\ninvert_y = true\n";
        let s = Settings::parse_with_env(own, |_| None);
        assert_eq!(s.gains(false), [1.5, -1.0]);
        assert_eq!(s.gains(true), [0.4, -3.0]);
        let s = Settings::parse_with_env(own, |k| (k == "LARP_DS_GYRO_SNIPER_X").then(|| "25".into()));
        assert_eq!(s.sniper_gain_x, 0.25);
    }

    #[test]
    fn each_axis_inverts_on_its_own_for_snipers_too() {
        let ini = "sensitivity_x = 150\nsniper_sensitivity_x = 40\ninvert_x = true\n";
        let s = Settings::parse_with_env(ini, |_| None);
        assert_eq!(s.gains(false), [-1.5, 1.0]);
        assert_eq!(s.gains(true), [-0.4, 1.0]);
        // Saving keeps the percentages positive and the inversion separate.
        let saved = s.render_ini(ini, |_| None);
        assert!(saved.contains("sensitivity_x = 150\n") && saved.contains("invert_x = true\n"));
        assert_eq!(Settings::parse_with_env(&saved, |_| None), s);
        let s = Settings::parse_with_env(ini, |k| (k == "LARP_DS_GYRO_INVERT_X").then(|| "off".into()));
        assert_eq!(s.gains(false), [1.5, 1.0]);
    }

    #[test]
    fn new_steering_profiles_preserve_unprofiled_ini_tuning() {
        let fresh = Settings::parse_with_env(DEFAULT_INI, |_| None);
        assert_eq!(fresh.steering_profile, SteeringProfile::Balanced);
        assert_eq!(fresh.motorcycle.profile, SteeringProfile::Balanced);
        assert_eq!(fresh.boat.profile, SteeringProfile::Comfort);
        assert!(!fresh.steering && !fresh.motorcycle.enabled && !fresh.boat.enabled);

        let existing = "steering_lock_deg = 58\nmotorcycle_sensitivity = 1.7\nboat_expo = 0.42\n";
        let saved = Settings::parse_with_env(existing, |_| None);
        assert_eq!(saved.steering_profile, SteeringProfile::Custom);
        assert_eq!(saved.motorcycle.profile, SteeringProfile::Custom);
        assert_eq!(saved.boat.profile, SteeringProfile::Custom);
        assert_eq!(saved.steering_tuning().lock_deg, 58.0);
        assert_eq!(saved.motorcycle.tuning().sensitivity, 1.7);
        assert_eq!(saved.boat.tuning().expo, 0.42);
    }

    #[test]
    fn default_ini_example_is_valid() {
        let s = Settings::parse_with_env(DEFAULT_INI, |_| None);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn saving_keeps_comments_and_never_persists_env_overrides() {
        let ini = "# my notes\n[gyro]\nsensitivity_x = 150   # tuned for sniping\nsmoothing_ms = 10\ncustom_thing = 1\n";
        let env = |k: &str| (k == "LARP_DS_GYRO_SMOOTHING").then(|| "40".to_string());
        let mut live = Settings::parse_with_env(ini, env);
        assert_eq!(live.smoothing_ms, 40.0);
        // The user changes horizontal sens in the menu; smoothing is untouched.
        live.gain_x = 1.75;
        let saved = live.render_ini(ini, env);
        assert!(saved.starts_with("# my notes\n[gyro]\n"));
        assert!(saved.contains("sensitivity_x = 175  # tuned for sniping\n"));
        assert!(saved.contains("custom_thing = 1\n"));
        // The env override (40) is not written; the file value stays.
        assert!(saved.contains("smoothing_ms = 10\n"));
        // Keys missing from the file are appended.
        assert!(saved.contains("check_updates = true\n"));
        let reread = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(reread.gain_x, 1.75);
        assert_eq!(reread.smoothing_ms, 10.0);
        // Changing the overridden setting itself in the menu does save it.
        live.smoothing_ms = 20.0;
        assert!(live.render_ini(ini, env).contains("smoothing_ms = 20.0\n"));
    }

    #[test]
    fn old_ini_without_recenter_keys_keeps_two_finger_tap_for_cars_and_planes() {
        let old = "adaptive_vehicle_response = true\nsteering_touch_gate = pause_while_touched\nplane = true\n";
        let loaded = Settings::parse_with_env(old, |_| None);
        assert_eq!(loaded.steering_recenter_gesture, RecenterGesture::TwoFingerTap);
        assert_eq!(loaded.plane.recenter_gesture, RecenterGesture::TwoFingerTap);
        assert_eq!(loaded.motorcycle.recenter_gesture, RecenterGesture::DoubleTap);
        assert_eq!(loaded.boat.recenter_gesture, RecenterGesture::DoubleTap);
        assert_eq!(loaded.helicopter.recenter_gesture, RecenterGesture::DoubleTap);

        for (raw, expected) in [
            ("off", RecenterGesture::Off),
            ("double_tap", RecenterGesture::DoubleTap),
            ("two_finger_tap", RecenterGesture::TwoFingerTap),
            ("unknown_gesture", RecenterGesture::DoubleTap),
        ] {
            let explicit = format!("steering_recenter_gesture = {raw}\nplane_recenter_gesture = {raw}\n");
            let s = Settings::parse_with_env(&explicit, |_| None);
            assert_eq!(s.steering_recenter_gesture, expected, "steering {raw}");
            assert_eq!(s.plane.recenter_gesture, expected, "plane {raw}");
        }

        let fresh = Settings::parse_with_env(DEFAULT_INI, |_| None);
        assert_eq!(fresh.steering_recenter_gesture, RecenterGesture::DoubleTap);
        assert_eq!(fresh.plane.recenter_gesture, RecenterGesture::DoubleTap);

        let path = TempIni::new();
        let mut file = IniFile::new(&path.0);
        std::fs::write(&path.0, old).unwrap();
        let before = Settings::parse_with_env(old, |_| None);
        let after = Settings { adaptive_vehicle_response: false, ..before };
        save_edit(&mut file, before, after);
        let saved = std::fs::read_to_string(&path.0).unwrap();
        assert_eq!(saved, old.replacen("adaptive_vehicle_response = true", "adaptive_vehicle_response = false", 1));
        let reloaded = Settings::parse_with_env(&saved, |_| None);
        assert_eq!(reloaded.steering_recenter_gesture, RecenterGesture::TwoFingerTap);
        assert_eq!(reloaded.plane.recenter_gesture, RecenterGesture::TwoFingerTap);
        assert_eq!(reloaded.motorcycle.recenter_gesture, RecenterGesture::DoubleTap);
        assert_eq!(reloaded.boat.recenter_gesture, RecenterGesture::DoubleTap);
        assert_eq!(reloaded.helicopter.recenter_gesture, RecenterGesture::DoubleTap);
    }

    #[test]
    fn saving_the_default_file_round_trips() {
        let saved = Settings::default().render_ini(DEFAULT_INI, |_| None);
        assert_eq!(Settings::parse_with_env(&saved, |_| None), Settings::default());
        assert_eq!(saved.lines().filter(|l| l.starts_with('#')).count(), DEFAULT_INI.lines().filter(|l| l.starts_with('#')).count());
    }
}

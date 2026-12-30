// SPDX-License-Identifier: GPL-3.0-or-later
//! What the settings overlay shows and changes, shared by the Windows drawing
//! (`menu.rs`) and the PengVIn one (`pengvin/overlay.rs`): the settings, and the
//! remapping pages (`remap/pages.rs`) that the last row opens.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::config::{self, Settings};
use crate::remap;
use crate::remap::pages::{Act, Kind, Pages, Row};

/// Settings rows, and also how many rows of a longer page fit.
pub const ITEM_COUNT: usize = 22;
/// The row that opens the remapping pages.
const REMAP_ITEM: usize = 21;

/// The selected settings row.
static SELECTED: AtomicUsize = AtomicUsize::new(0);
/// The remapping pages while they are open, and the first row shown.
static PAGES: Mutex<Option<(Pages, usize)>> = Mutex::new(None);

/// Runs `f` on the remapping pages; `None` when they aren't open.
/// `f` must not use this module's other functions.
fn with_pages<R>(f: impl FnOnce(&mut Pages) -> R) -> Option<R> {
    PAGES.lock().unwrap_or_else(PoisonError::into_inner).as_mut().map(|(pages, _)| f(pages))
}

fn set_pages(pages: Option<Pages>) {
    *PAGES.lock().unwrap_or_else(PoisonError::into_inner) = pages.map(|p| (p, 0));
}

pub fn close_pages() {
    set_pages(None);
}

pub fn in_pages() -> bool {
    with_pages(|_| ()).is_some()
}

/// Whether a page waits for a button to be pressed.
pub fn capturing() -> bool {
    with_pages(|p| p.capturing()) == Some(true)
}

/// Gives a waiting page the inputs held now (none unless the game is in front).
/// `true` when it stopped waiting.
pub fn poll_capture(in_front: bool, now: Instant) -> bool {
    let (buttons, touch) = if in_front { remap::raw_inputs() } else { (0, 0) };
    with_pages(|p| p.poll_capture(buttons, touch, now)) == Some(true)
}

/// Reads `GyroRemap.ini` again for the open page.
pub fn refresh_pages() {
    with_pages(|p| {
        if !p.capturing() {
            p.refresh();
        }
    });
}

pub fn move_selection(delta: i32) {
    if with_pages(|p| p.move_selection(delta)).is_none() {
        let sel = SELECTED.load(Ordering::Acquire) as i32;
        SELECTED.store((sel + delta).rem_euclid(ITEM_COUNT as i32) as usize, Ordering::Release);
    }
}

pub fn select(index: usize) {
    if with_pages(|p| p.select(index)).is_none() {
        SELECTED.store(index.min(ITEM_COUNT - 1), Ordering::Release);
    }
}

/// Changes or opens the selected row.
pub fn act(act: Act) {
    if with_pages(|p| p.act(act)).is_some() {
        return;
    }
    let sel = SELECTED.load(Ordering::Acquire);
    if sel != REMAP_ITEM {
        let mut next = config::current();
        adjust_item(&mut next, sel, if act == Act::Left { -1 } else { 1 });
        config::update_and_save(next);
    } else if act == Act::Go {
        set_pages(Pages::open());
    }
}

/// Goes back one page. `false` when the overlay should close.
pub fn back() -> bool {
    match with_pages(Pages::back) {
        Some(true) => true,
        Some(false) => {
            close_pages();
            true
        }
        None => false,
    }
}

/// What the open page shows.
pub struct View {
    pub remap: bool,
    pub title: String,
    pub status: String,
    pub warn: bool,
    pub rows: Vec<Row>,
    pub sel: usize,
    /// First row on screen.
    pub top: usize,
}

/// First row to show so that `sel` stays on screen, moving as little as possible.
fn scroll(top: usize, sel: usize, count: usize) -> usize {
    top.clamp((sel + 1).saturating_sub(ITEM_COUNT), sel).min(count.saturating_sub(ITEM_COUNT))
}

/// The open page. `status` is the line under the title of the settings page.
pub fn view(status: impl FnOnce() -> String) -> View {
    if let Some((pages, top)) = PAGES.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        let (rows, sel, (status, warn)) = (pages.rows(), pages.selected(), pages.status());
        *top = scroll(*top, sel, rows.len());
        return View { remap: true, title: pages.title(), status, warn, rows, sel, top: *top };
    }
    let settings = config::current();
    View {
        remap: false,
        title: "GyroAim  Live Settings".into(),
        status: status(),
        warn: false,
        rows: (0..ITEM_COUNT)
            .map(|i| {
                let (label, value) = item_row(&settings, i);
                Row { label: label.into(), value, kind: if i == REMAP_ITEM { Kind::Link } else { Kind::Value } }
            })
            .collect(),
        sel: SELECTED.load(Ordering::Acquire),
        top: 0,
    }
}

pub fn item_row(settings: &Settings, index: usize) -> (&'static str, String) {
    let on_off = |b: bool| if b { "On".to_string() } else { "Off".to_string() };
    match index {
        0 => ("Gyro Aiming", on_off(settings.enabled)),
        1 => ("Horizontal Sens", format!("{}%", (settings.gain_x.abs() * 100.0).round() as i32)),
        2 => ("Vertical Sens", format!("{}%", (settings.gain_y.abs() * 100.0).round() as i32)),
        3 => ("Sniper Horizontal", format!("{}%", (settings.sniper_gain_x * 100.0).round() as i32)),
        4 => ("Sniper Vertical", format!("{}%", (settings.sniper_gain_y * 100.0).round() as i32)),
        5 => ("Invert Horizontal", on_off(settings.gain_x < 0.0)),
        6 => ("Invert Vertical", on_off(settings.gain_y < 0.0)),
        7 => ("Activation", settings.activation.label().to_string()),
        8 => ("Driving Gyro", settings.driving.label().to_string()),
        9 => ("Gyro Space", settings.space.label().to_string()),
        10 => ("Smoothing", format!("{:.0} ms", settings.smoothing_ms)),
        11 => ("Stabilization", format!("{:.1} deg/s", settings.tightening_dps)),
        12 => ("Deadzone", format!("{:.1} deg/s", settings.deadzone_dps)),
        13 => ("Acceleration", format!("{:.2}x", settings.accel_max)),
        14 => ("Auto Calibrate", on_off(settings.auto_calibrate)),
        15 => ("Touchpad Gate", on_off(settings.touch_gate)),
        16 => ("Gyro Steering", on_off(settings.steering)),
        17 => ("Steering Sens", format!("{:.2}x", settings.steering_sensitivity)),
        18 => ("Steering Deadzone", format!("{:.1} deg", settings.steering_deadzone_deg)),
        19 => ("Check for Updates", on_off(settings.check_updates)),
        20 => ("Scope on Rifles", on_off(settings.scope_on_rifles)),
        REMAP_ITEM => ("Button Remapping", match remap::rule_count() {
            0 => "Off".to_string(),
            1 => "1 rule".to_string(),
            n => format!("{n} rules"),
        }),
        _ => ("", String::new()),
    }
}

pub fn adjust_item(settings: &mut Settings, index: usize, dir: i32) {
    let step_f = |v: f32, delta: f32, min: f32, max: f32| (v + delta * dir as f32).clamp(min, max);
    let step_gain = |gain: f32| {
        let pct = ((gain.abs() * 100.0).round() as i32 + dir * 5).clamp(1, 300);
        (pct as f32 / 100.0).copysign(gain)
    };
    match index {
        0 => settings.enabled = !settings.enabled,
        1 => settings.gain_x = step_gain(settings.gain_x),
        2 => settings.gain_y = step_gain(settings.gain_y),
        3 => settings.sniper_gain_x = step_gain(settings.sniper_gain_x),
        4 => settings.sniper_gain_y = step_gain(settings.sniper_gain_y),
        5 => settings.gain_x = -settings.gain_x,
        6 => settings.gain_y = -settings.gain_y,
        7 => settings.activation = settings.activation.cycle(dir),
        8 => settings.driving = settings.driving.cycle(dir),
        9 => settings.space = settings.space.cycle(dir),
        10 => settings.smoothing_ms = step_f(settings.smoothing_ms, 2.0, 0.0, 50.0),
        11 => settings.tightening_dps = step_f(settings.tightening_dps, 0.5, 0.0, 20.0),
        12 => settings.deadzone_dps = step_f(settings.deadzone_dps, 0.1, 0.0, 5.0),
        13 => settings.accel_max = step_f(settings.accel_max, 0.1, 1.0, 4.0),
        14 => settings.auto_calibrate = !settings.auto_calibrate,
        15 => settings.touch_gate = !settings.touch_gate,
        16 => settings.steering = !settings.steering,
        17 => settings.steering_sensitivity = step_f(settings.steering_sensitivity, 0.1, 0.2, 5.0),
        18 => settings.steering_deadzone_deg = step_f(settings.steering_deadzone_deg, 0.5, 0.0, 15.0),
        19 => settings.check_updates = !settings.check_updates,
        20 => settings.scope_on_rifles = !settings.scope_on_rifles,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_adjusts_and_formats_all_items() {
        let mut s = Settings::default();
        for i in 0..ITEM_COUNT {
            let (label, value) = item_row(&s, i);
            assert!(!label.is_empty());
            assert!(!value.is_empty());
        }
        adjust_item(&mut s, 0, 1);
        assert!(!s.enabled);
        adjust_item(&mut s, 1, 2);
        assert!((s.gain_x - 1.10).abs() < 1e-5);
        adjust_item(&mut s, 6, 1);
        adjust_item(&mut s, 3, -1);
        adjust_item(&mut s, 4, -2);
        assert_eq!(s.gains(true), [0.95, -0.9]);
        assert_eq!(s.gains(false), [1.1, -1.0]);
        // Inverting keeps the shown sensitivity, which still steps the right way.
        adjust_item(&mut s, 5, 1);
        adjust_item(&mut s, 1, 1);
        assert_eq!(s.gains(false), [-1.15, -1.0]);
        assert_eq!(s.gains(true), [-0.95, -0.9]);
        assert_eq!(item_row(&s, 1).1, "115%");
        assert_eq!(item_row(&s, 5).1, "On");
        adjust_item(&mut s, 7, 1);
        assert_eq!(s.activation, crate::config::ActivationMode::WeaponHeld);
        adjust_item(&mut s, 15, 1);
        assert!(s.touch_gate);
        adjust_item(&mut s, 16, 1);
        assert!(s.steering);
        adjust_item(&mut s, 19, 1);
        assert!(!s.check_updates);
        adjust_item(&mut s, 20, 1);
        assert!(s.scope_on_rifles);
    }

    #[test]
    fn long_pages_scroll_just_enough() {
        assert_eq!(scroll(0, 5, 10), 0);
        assert_eq!(scroll(0, ITEM_COUNT - 1, 70), 0);
        assert_eq!(scroll(0, ITEM_COUNT, 70), 1);
        assert_eq!(scroll(20, 19, 70), 19);
        assert_eq!(scroll(0, 69, 70), 70 - ITEM_COUNT);
        assert_eq!(scroll(52, 0, 70), 0);
        assert_eq!(scroll(30, 2, 5), 0);
    }
}

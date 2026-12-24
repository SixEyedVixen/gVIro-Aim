// SPDX-License-Identifier: GPL-3.0-or-later
//! The remapping pages of the in-game menu: rule list, rule editor, action
//! pickers and trackpad / mouse settings. This is the logic only; `menu.rs`
//! draws the rows and passes the input on.
//!
//! Every change is written to `GyroRemap.ini` and applied at once. A new rule is
//! written as soon as it does something.

use std::path::PathBuf;

use super::edit::{Doc, Group, TEMPLATE, actions, ctx_label, num, source_label};
use super::*;

/// Grip and stick touch sensors: they change all the time, so they can't be picked by pressing.
const SENSOR_BITS: u32 = 0b1111 << 22;
/// A finger resting this long on a trackpad means "touch"; clicking sooner means "click".
const TOUCH_PICK: Duration = Duration::from_millis(600);
const CAPTURE_FOR: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Left,
    Right,
    /// A / Enter / click.
    Go,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Opens something with `Go`.
    Link,
    /// Changes with left / right too.
    Value,
    Danger,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    NewRule,
    Source,
    Off,
    Shift,
}

#[derive(Clone, Debug)]
struct Capture {
    pick: Pick,
    started: Instant,
    /// Inputs already held, which must be released before they count.
    held: (u32, u32),
    touch: Option<(u8, Instant)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    List,
    Rule,
    Actions(Group),
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleRow {
    Source,
    Actions(Group),
    Finger,
    Mode,
    Off,
    Hide,
    Shift,
    Everywhere,
    In(Ctx, &'static str),
    Delete,
}

/// The rule being edited. `line` is where it is in the file, once it is there.
#[derive(Clone, Debug)]
struct Draft {
    rule: Rule,
    line: Option<(usize, String)>,
}

pub struct Pages {
    path: PathBuf,
    /// Apply saved rules to the running remapper (off in tests).
    live: bool,
    backed_up: bool,
    doc: Doc,
    cfg: RemapConfig,
    bad_lines: usize,
    stack: Vec<(Page, usize)>,
    draft: Option<Draft>,
    capture: Option<Capture>,
    delete_armed: bool,
    message: Option<String>,
}

type NumSetting = (&'static str, &'static str, fn(&RemapConfig) -> f32, f32, f32, f32, fn(f32) -> String);

/// `(ini key, label, current value, step, min, max, how to show it)`.
const NUMBERS: [NumSetting; 11] = [
    ("mouse_click_drag", "Click: ignore movement under", |c| c.click_drag, 0.01, 0.0, 0.5, pct),
    ("mouse_click_hold_ms", "Click: shortest press", |c| c.click_hold_ms as f32, 10.0, 0.0, 500.0, ms),
    ("mouse_click_settle_ms", "Click: hold still after", |c| c.click_settle_ms as f32, 10.0, 0.0, 500.0, ms),
    ("trackpad_deadzone", "Jitter: ignore movement under", |c| c.deadzone, 0.001, 0.0, 0.1, pct),
    ("trackpad_smoothing_ms", "Jitter: smoothing", |c| c.smooth_ms, 5.0, 0.0, 200.0, ms),
    ("wasd_deadzone", "WASD / arrows deadzone", |c| c.wasd_deadzone, 0.05, 0.05, 0.95, pct),
    ("haptic_click", "Haptics: click strength", |c| c.haptic_click, 0.05, 0.0, 1.0, pct_off),
    ("haptic_slide", "Haptics: slide strength", |c| c.haptic_slide, 0.05, 0.0, 1.0, pct_off),
    ("haptic_slide_step", "Haptics: slide tick every", |c| c.haptic_step, 0.005, 0.005, 0.5, pct),
    ("haptic_click_ms", "Haptics: rumble length", |c| c.haptic_click_ms as f32, 5.0, 5.0, 500.0, ms),
    ("tap_ms", "Tap length", |c| if c.tap_ms == 0 { 60.0 } else { c.tap_ms as f32 }, 10.0, 10.0, 1000.0, ms),
];

/// Rows of the settings page before `NUMBERS`.
const SHIFT_ROW: usize = 0;
const MOUSE_X: usize = 1;
const MOUSE_Y: usize = 2;
const MOUSE_INVERT: usize = 3;
const SCALES: usize = 4;
const HAPTIC_MODE: usize = SCALES + SCALE_ROWS.len();
const FIRST_NUMBER: usize = HAPTIC_MODE + 1;

const SCALE_ROWS: [(Ctx, &str); 5] = [
    (Ctx::Foot, "Mouse speed on foot"),
    (Ctx::Driving, "Mouse speed driving"),
    (Ctx::Radio, "Mouse speed in radio wheel"),
    (Ctx::Wheel, "Mouse speed in weapon wheel"),
    (Ctx::Menu, "Mouse speed in menus and map"),
];

fn pct(v: f32) -> String {
    format!("{}%", num(v * 100.0))
}
fn pct_off(v: f32) -> String {
    if v <= 0.0 { "Off".into() } else { pct(v) }
}
fn ms(v: f32) -> String {
    format!("{v:.0} ms")
}
fn on_off(b: bool) -> String {
    if b { "On".into() } else { "Off".into() }
}

/// Next step up or down, landing on a multiple of `step`.
fn stepped(v: f32, dir: f32, step: f32, min: f32, max: f32) -> f32 {
    (((v / step).round() + dir) * step).clamp(min, max)
}

impl Pages {
    /// Opens the rule list of the loaded `GyroRemap.ini`.
    pub fn open() -> Option<Self> {
        RULES_PATH.get().map(|p| Self::at(p.clone(), true))
    }

    fn at(path: PathBuf, live: bool) -> Self {
        let mut p = Self {
            path,
            live,
            backed_up: false,
            doc: Doc::new(""),
            cfg: RemapConfig::default(),
            bad_lines: 0,
            stack: vec![(Page::List, 0)],
            draft: None,
            capture: None,
            delete_armed: false,
            message: None,
        };
        p.refresh();
        p
    }

    fn page(&self) -> Page {
        self.stack.last().map_or(Page::List, |s| s.0)
    }

    pub fn selected(&self) -> usize {
        self.stack.last().map_or(0, |s| s.1)
    }

    pub fn select(&mut self, index: usize) {
        let last = self.rows().len().saturating_sub(1);
        if let Some(s) = self.stack.last_mut() {
            if s.1 != index {
                self.delete_armed = false;
            }
            s.1 = index.min(last);
        }
    }

    pub fn move_selection(&mut self, delta: i32) {
        let n = self.rows().len().max(1) as i32;
        self.message = None;
        self.select((self.selected() as i32 + delta).rem_euclid(n) as usize);
    }

    fn push(&mut self, page: Page) {
        self.delete_armed = false;
        self.stack.push((page, 0));
    }

    /// Goes back one page. `false` when this was the first one.
    pub fn back(&mut self) -> bool {
        self.message = None;
        self.delete_armed = false;
        if self.capture.take().is_some() {
            return true;
        }
        if self.stack.len() <= 1 {
            return false;
        }
        self.stack.pop();
        if self.page() == Page::List {
            self.draft = None;
        }
        let sel = self.selected();
        self.select(sel);
        true
    }

    /// Reads the file again (it may have been edited outside the game).
    pub fn refresh(&mut self) {
        match read_rules(&self.path) {
            Ok(text) => self.take(Doc::new(&text)),
            Err(err) => self.message = Some(format!("Can't read GyroRemap.ini: {err}")),
        }
    }

    fn take(&mut self, doc: Doc) {
        if doc != self.doc {
            let (cfg, warnings) = parse(&doc.text());
            self.cfg = cfg;
            self.bad_lines = warnings.len();
            self.doc = doc;
        } else if self.doc.lines.is_empty() {
            self.cfg = parse("").0;
        }
        let sel = self.selected();
        self.select(sel);
    }

    /// Changes the file: reads it, applies `f`, checks the result, writes it and loads it.
    /// `f` returns `None` when what it wants to change is gone.
    fn change<R>(&mut self, f: impl FnOnce(&mut Doc) -> Option<R>) -> Option<R> {
        self.message = None;
        let exists = self.path.exists();
        let old = match read_rules(&self.path) {
            Ok(t) if exists => t,
            Ok(_) => TEMPLATE.to_string(),
            Err(err) => {
                self.message = Some(format!("Can't read GyroRemap.ini: {err}"));
                return None;
            }
        };
        let mut doc = Doc::new(&old);
        let Some(result) = f(&mut doc) else {
            self.take(Doc::new(&old));
            self.message = Some("That rule was changed outside the game; go back and try again".into());
            return None;
        };
        let text = doc.text();
        if parse(&text).1.len() > parse(&old).1.len() {
            // E.g. tap / toggle beyond the 64th rule.
            self.message = Some("Not saved: tap and toggle only work in the first 64 rules".into());
            return None;
        }
        if exists && !self.backed_up {
            let _ = std::fs::copy(&self.path, self.path.with_extension("ini.bak"));
        }
        self.backed_up = true;
        if let Err(err) = std::fs::write(&self.path, &text) {
            tracing::warn!(%err, path = %self.path.display(), "GyroAim failed to save the remap rules");
            self.message = Some(format!("Can't save GyroRemap.ini: {err}"));
            return None;
        }
        if self.live {
            load(&self.path);
        }
        self.take(doc);
        Some(result)
    }

    /// Writes the draft if it does something.
    fn save_draft(&mut self) {
        let Some(d) = self.draft.clone() else { return };
        let empty = d.rule.target == Target::default();
        if empty && (!d.rule.suppress || d.line.is_none()) {
            return;
        }
        let rule = d.rule;
        let at = match d.line {
            Some((i, original)) => self.change(|doc| doc.replace_rule(i, &original, &rule)),
            None => self.change(|doc| Some(doc.add_rule(&rule))),
        };
        if let (Some(i), Some(draft)) = (at, &mut self.draft) {
            draft.line = self.doc.lines.get(i).map(|l| (i, l.clone()));
        }
    }

    fn edit(&mut self, f: impl FnOnce(&mut Rule)) {
        if let Some(d) = &mut self.draft {
            f(&mut d.rule);
        }
        self.save_draft();
    }

    pub fn title(&self) -> String {
        match self.page() {
            Page::List => "Remapping".into(),
            Page::Settings => "Trackpad, mouse and haptics".into(),
            Page::Rule => self.draft.as_ref().map_or("Rule".into(), |d| source_label(d.rule.source)),
            Page::Actions(g) => {
                let what = match g {
                    Group::Pad => "controller buttons",
                    Group::Keys => "keyboard keys",
                    Group::Mouse | Group::Trackpad => "mouse buttons",
                };
                let src = self.draft.as_ref().map(|d| source_label(d.rule.source)).unwrap_or_default();
                format!("{src}: {what}")
            }
        }
    }

    /// The line under the title, and whether it needs attention.
    pub fn status(&self) -> (String, bool) {
        if let Some(c) = &self.capture {
            let left = CAPTURE_FOR.saturating_sub(c.started.elapsed()).as_secs() + 1;
            return (format!("Press a button or grip, click a trackpad, or rest a finger on it   ({left})"), true);
        }
        if let Some(m) = &self.message {
            return (m.clone(), true);
        }
        match (self.page(), &self.draft) {
            (Page::List, _) if self.bad_lines > 0 => {
                (format!("{} line(s) in GyroRemap.ini not understood: see GyroAim.log", self.bad_lines), true)
            }
            (Page::List, _) => (format!("{} rule(s) in GyroRemap.ini", self.cfg.len()), false),
            (Page::Rule | Page::Actions(_), Some(d)) => match &d.line {
                None => ("Not saved yet: choose what it should do".into(), true),
                Some(_) if d.rule.target == Target::default() && !d.rule.suppress => {
                    ("Not saved: choose at least one action, or delete the rule".into(), true)
                }
                Some((_, line)) => (format!("Saved:  {}", line.split(['#', ';']).next().unwrap_or("").trim()), false),
            },
            _ => ("Changes apply and save right away".into(), false),
        }
    }

    fn rule_rows(&self) -> Vec<RuleRow> {
        let Some(r) = self.draft.as_ref().map(|d| d.rule) else {
            return Vec::new();
        };
        let mut v = vec![
            RuleRow::Source,
            RuleRow::Actions(Group::Pad),
            RuleRow::Actions(Group::Keys),
            RuleRow::Actions(Group::Mouse),
        ];
        if matches!(r.source, Source::Touch(_)) {
            v.push(RuleRow::Finger);
        }
        v.push(RuleRow::Mode);
        if r.toggle {
            v.push(RuleRow::Off);
        }
        if matches!(r.source, Source::Btn(_)) {
            v.push(RuleRow::Hide);
        }
        if r.shifted || self.cfg.shift.is_some() {
            v.push(RuleRow::Shift);
        }
        v.extend([
            RuleRow::Everywhere,
            RuleRow::In(Ctx::Foot, "Active on foot"),
            RuleRow::In(Ctx::Driving, "Active while driving"),
            RuleRow::In(Ctx::Radio, "Active in radio wheel"),
            RuleRow::In(Ctx::Wheel, "Active in weapon wheel"),
            RuleRow::In(Ctx::Menu, "Active in menus and map"),
            RuleRow::Delete,
        ]);
        v
    }

    fn scale(&self, c: Ctx) -> f32 {
        self.cfg.mouse_scales.iter().rev().find(|(m, _)| m.matches(c)).map_or(1.0, |(_, k)| *k)
    }

    pub fn rows(&self) -> Vec<Row> {
        let row = |label: &str, value: String, kind: Kind| Row { label: label.into(), value, kind };
        let waiting = |p: Pick| self.capture.as_ref().is_some_and(|c| c.pick == p);
        let press = |p: Pick, v: String| if waiting(p) { "press it now".into() } else { v };
        match self.page() {
            Page::List => {
                let mut v = vec![
                    row("+  Add a rule", press(Pick::NewRule, "press a button".into()), Kind::Link),
                    row("Trackpad, mouse and haptics", String::new(), Kind::Link),
                ];
                v.extend(self.doc.rules().iter().map(|(_, r)| {
                    let shift = if r.shifted { "Shift + " } else { "" };
                    let label = format!("{shift}{}   ·   {}", source_label(r.source), ctx_label(r.ctx));
                    row(&label, r.summary(), Kind::Link)
                }));
                v
            }
            Page::Rule => {
                let Some(r) = self.draft.as_ref().map(|d| d.rule) else {
                    return Vec::new();
                };
                let list = |g: Group| {
                    let names = r.names(g);
                    if names.is_empty() { "None".into() } else { names.join(" + ") }
                };
                self.rule_rows()
                    .into_iter()
                    .map(|k| match k {
                        RuleRow::Source => row("When I press", press(Pick::Source, source_label(r.source)), Kind::Link),
                        RuleRow::Actions(Group::Pad) => row("Controller buttons", list(Group::Pad), Kind::Link),
                        RuleRow::Actions(Group::Keys) => row("Keyboard keys", list(Group::Keys), Kind::Link),
                        RuleRow::Actions(_) => row("Mouse buttons", list(Group::Mouse), Kind::Link),
                        RuleRow::Finger => row("Finger moves", list(Group::Trackpad), Kind::Value),
                        RuleRow::Mode => {
                            let m = if r.tap {
                                "One tap"
                            } else if r.toggle {
                                "Toggle on / off"
                            } else {
                                "While held"
                            };
                            row("Works as", m.into(), Kind::Value)
                        }
                        RuleRow::Off => {
                            let v = r.off.map_or("Same button".into(), source_label);
                            row("Turn off with", press(Pick::Off, v), Kind::Link)
                        }
                        RuleRow::Hide => row("Hide its normal action", on_off(r.suppress), Kind::Value),
                        RuleRow::Shift => row("Only while shift is held", on_off(r.shifted), Kind::Value),
                        RuleRow::Everywhere => row("Active everywhere", on_off(r.ctx == CtxMatch::Any), Kind::Value),
                        RuleRow::In(c, label) => {
                            let on = matches!(r.ctx, CtxMatch::Set(_)) && r.ctx.matches(c);
                            row(label, on_off(on), Kind::Value)
                        }
                        RuleRow::Delete if self.delete_armed => row("Delete this rule", "press again".into(), Kind::Danger),
                        RuleRow::Delete => row("Delete this rule", String::new(), Kind::Danger),
                    })
                    .collect()
            }
            Page::Actions(g) => {
                let t = self.draft.as_ref().map(|d| d.rule.target).unwrap_or_default();
                actions(g).iter().map(|a| row(&a.label, on_off(t.has(&a.bit)), Kind::Value)).collect()
            }
            Page::Settings => {
                let c = &self.cfg;
                let shift = c.shift.map_or("None".into(), source_label);
                let mut v = vec![
                    row("Shift button", press(Pick::Shift, shift), Kind::Link),
                    row("Mouse sensitivity, sideways", format!("{}x", num(c.mouse.sens_x)), Kind::Value),
                    row("Mouse sensitivity, up / down", format!("{}x", num(c.mouse.sens_y)), Kind::Value),
                    row("Invert up / down", on_off(c.mouse.invert_y), Kind::Value),
                ];
                v.extend(SCALE_ROWS.iter().map(|(ctx, label)| row(label, format!("{}x", num(self.scale(*ctx))), Kind::Value)));
                let mode = ["Trackpad", "Rumble", "Both"][usize::from(c.haptic_mode.min(2))];
                v.push(row("Haptics: felt in", mode.into(), Kind::Value));
                v.extend(NUMBERS.iter().map(|(_, label, get, _, _, _, show)| row(label, show(get(c)), Kind::Value)));
                v
            }
        }
    }

    pub fn act(&mut self, act: Act) {
        if self.capture.is_some() {
            return;
        }
        let sel = self.selected();
        match self.page() {
            Page::List => self.act_list(sel, act),
            Page::Rule => self.act_rule(sel, act),
            Page::Actions(g) => {
                if let Some(a) = actions(g).get(sel) {
                    let bit = a.bit;
                    self.edit(|r| {
                        let on = !r.target.has(&bit);
                        r.target.set(&bit, on);
                    });
                }
            }
            Page::Settings => self.act_settings(sel, act),
        }
    }

    fn act_list(&mut self, sel: usize, act: Act) {
        if act != Act::Go {
            return;
        }
        match sel {
            0 => self.start_capture(Pick::NewRule),
            1 => self.push(Page::Settings),
            n => {
                if let Some(&(i, rule)) = self.doc.rules().get(n - 2) {
                    self.draft = Some(Draft { rule, line: Some((i, self.doc.lines[i].clone())) });
                    self.push(Page::Rule);
                }
            }
        }
    }

    fn act_rule(&mut self, sel: usize, act: Act) {
        let Some(&what) = self.rule_rows().get(sel) else { return };
        let step = if act == Act::Left { -1i32 } else { 1 };
        match what {
            RuleRow::Source if act == Act::Go => self.start_capture(Pick::Source),
            RuleRow::Off if act == Act::Go => self.start_capture(Pick::Off),
            RuleRow::Off if act == Act::Left => self.edit(|r| r.off = None),
            RuleRow::Actions(g) if act == Act::Go => self.push(Page::Actions(g)),
            RuleRow::Finger => self.edit(|r| {
                let all = actions(Group::Trackpad);
                let now = all.iter().position(|a| r.target.has(&a.bit)).map_or(0, |i| i as i32 + 1);
                let next = (now + step).rem_euclid(all.len() as i32 + 1);
                r.target.drop_finger_modes();
                if next > 0 {
                    r.target.set(&all[next as usize - 1].bit, true);
                    (r.tap, r.toggle, r.off) = (false, false, None);
                }
            }),
            RuleRow::Mode => {
                if self.draft.as_ref().is_some_and(|d| d.rule.target.follows_finger()) {
                    self.message = Some("Finger movement always works while touching".into());
                    return;
                }
                self.edit(|r| {
                    let now = if r.tap { 1 } else { i32::from(r.toggle) * 2 };
                    let next = (now + step).rem_euclid(3);
                    (r.tap, r.toggle) = (next == 1, next == 2);
                    if !r.toggle {
                        r.off = None;
                    }
                });
            }
            RuleRow::Hide => self.edit(|r| r.suppress = !r.suppress),
            RuleRow::Shift => self.edit(|r| r.shifted = !r.shifted),
            RuleRow::Everywhere => self.edit(|r| r.ctx = CtxMatch::Any),
            RuleRow::In(c, _) => self.edit(|r| r.ctx = r.ctx.toggled(c)),
            RuleRow::Delete if act == Act::Go => {
                if !std::mem::replace(&mut self.delete_armed, true) {
                    return;
                }
                let gone = match self.draft.as_ref().and_then(|d| d.line.clone()) {
                    Some((i, original)) => self.change(|doc| doc.remove_rule(i, &original)).is_some(),
                    None => true,
                };
                if gone {
                    self.back();
                }
            }
            _ => {}
        }
        // Rows come and go with the mode and source: keep the same one selected.
        if let Some(i) = self.rule_rows().iter().position(|r| *r == what)
            && self.page() == Page::Rule
        {
            let armed = self.delete_armed;
            self.select(i);
            self.delete_armed = armed && what == RuleRow::Delete;
        }
    }

    fn act_settings(&mut self, sel: usize, act: Act) {
        let dir = if act == Act::Left { -1.0 } else { 1.0 };
        let m = self.cfg.mouse;
        let sens = |v: f32| stepped(v, dir, 0.05, 0.05, 50.0);
        let _: Option<()> = match sel {
            SHIFT_ROW => {
                match act {
                    Act::Go => self.start_capture(Pick::Shift),
                    Act::Left => {
                        self.change(|d| {
                            d.unset("shift");
                            Some(())
                        });
                    }
                    Act::Right => {}
                }
                return;
            }
            MOUSE_X => self.change(|d| {
                d.set_mouse_sensitivity(sens(m.sens_x), m.sens_y);
                Some(())
            }),
            MOUSE_Y => self.change(|d| {
                d.set_mouse_sensitivity(m.sens_x, sens(m.sens_y));
                Some(())
            }),
            MOUSE_INVERT => self.change(|d| {
                d.set("mouse_invert_y", if m.invert_y { "false" } else { "true" });
                Some(())
            }),
            HAPTIC_MODE => {
                let next = (i32::from(self.cfg.haptic_mode) + dir as i32).rem_euclid(3) as usize;
                self.change(|d| {
                    d.set("haptic_mode", ["trackpad", "rumble", "both"][next]);
                    Some(())
                })
            }
            n if (SCALES..HAPTIC_MODE).contains(&n) => {
                let ctx = SCALE_ROWS[n - SCALES].0;
                let v = stepped(self.scale(ctx), dir, 0.05, 0.0, 20.0);
                self.change(|d| {
                    d.set_mouse_scale(ctx, v);
                    Some(())
                })
            }
            n => {
                let Some(&(key, _, get, step, min, max, _)) = NUMBERS.get(n - FIRST_NUMBER) else { return };
                let v = stepped(get(&self.cfg), dir, step, min, max);
                self.change(|d| {
                    d.set(key, &num(v));
                    Some(())
                })
            }
        };
    }

    fn start_capture(&mut self, pick: Pick) {
        self.message = None;
        self.capture = Some(Capture { pick, started: Instant::now(), held: (u32::MAX, u32::MAX), touch: None });
    }

    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    /// Feeds the raw pad state to a running "press a button". Returns `true` when it ended.
    pub fn poll_capture(&mut self, buttons: u32, touch: u32, now: Instant) -> bool {
        let Some(c) = &mut self.capture else { return false };
        if now.saturating_duration_since(c.started) >= CAPTURE_FOR {
            self.capture = None;
            self.message = Some("Nothing pressed. This needs a Steam Controller or similar pad, with Steam closed".into());
            return true;
        }
        let buttons = buttons & !SENSOR_BITS;
        c.held = (c.held.0 & buttons, c.held.1 & touch);
        let fresh = (buttons & !c.held.0, touch & !c.held.1);
        let picked = if fresh.0 != 0 {
            Some(Source::Btn(fresh.0.trailing_zeros() as u8))
        } else {
            match c.touch {
                // Lifted, or resting long enough: the touch itself.
                Some((n, since)) if fresh.1 & (1 << n) == 0 || now.saturating_duration_since(since) >= TOUCH_PICK => {
                    Some(Source::Touch(n))
                }
                Some(_) => None,
                None => {
                    if fresh.1 != 0 {
                        c.touch = Some((fresh.1.trailing_zeros() as u8, now));
                    }
                    None
                }
            }
        };
        let Some(source) = picked else { return false };
        let pick = c.pick;
        self.capture = None;
        self.picked(pick, source);
        true
    }

    fn picked(&mut self, pick: Pick, source: Source) {
        match pick {
            Pick::NewRule => {
                // Grips do nothing on their own; anything else would do its usual job as well.
                let suppress = matches!(source, Source::Btn(b) if !(16..=19).contains(&b));
                let rule = Rule {
                    ctx: CtxMatch::Any,
                    shifted: false,
                    source,
                    target: Target::default(),
                    suppress,
                    tap: false,
                    toggle: false,
                    off: None,
                };
                self.draft = Some(Draft { rule, line: None });
                self.push(Page::Rule);
                self.select(1);
            }
            Pick::Source => self.edit(|r| {
                r.source = source;
                match source {
                    Source::Touch(_) => r.suppress = false,
                    Source::Btn(_) => r.target.drop_finger_modes(),
                }
            }),
            Pick::Off => {
                if self.draft.as_ref().is_some_and(|d| d.rule.source == source) {
                    self.edit(|r| r.off = None);
                } else {
                    self.edit(|r| r.off = Some(source));
                }
            }
            Pick::Shift => {
                let name = match source {
                    Source::Btn(n) => format!("btn{n}"),
                    Source::Touch(n) => format!("touch{n}"),
                };
                self.change(|d| {
                    d.set("shift", &name);
                    Some(())
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pages(name: &str, text: Option<&str>) -> (Pages, Tmp) {
        let dir = std::env::temp_dir().join(format!("gyroaim-pages-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("GyroRemap.ini");
        if let Some(t) = text {
            std::fs::write(&file, t).unwrap();
        }
        (Pages::at(file, false), Tmp(dir))
    }

    /// The saved file. A new one starts from the example, which has Windows line
    /// endings when git checked it out that way.
    fn file(p: &Pages) -> String {
        std::fs::read_to_string(&p.path).unwrap_or_default().replace("\r\n", "\n")
    }

    fn go(p: &mut Pages, label: &str, act: Act) {
        let i = p.rows().iter().position(|r| r.label.starts_with(label)).unwrap_or_else(|| panic!("no row {label}: {:?}", p.rows()));
        p.select(i);
        p.act(act);
    }

    fn value(p: &Pages, label: &str) -> String {
        p.rows().into_iter().find(|r| r.label.starts_with(label)).map(|r| r.value).unwrap_or_default()
    }

    /// Presses one SDL button for the running capture.
    fn press(p: &mut Pages, b: u32) {
        let t = Instant::now();
        assert!(!p.poll_capture(1, 0, t), "the A press that started it is still held");
        assert!(!p.poll_capture(0, 0, t));
        assert!(!p.poll_capture(1 << 24, 0, t), "grip sensors are ignored");
        assert!(p.poll_capture(1 << b, 0, t));
    }

    #[test]
    fn a_rule_can_be_made_changed_and_deleted_without_a_file() {
        let (mut p, _tmp) = pages("new", None);
        go(&mut p, "+", Act::Go);
        assert!(p.capturing());
        press(&mut p, 17);
        assert_eq!(p.title(), "L4");
        assert_eq!(file(&p), "", "nothing is written until the rule does something");
        go(&mut p, "Controller", Act::Go);
        go(&mut p, "LB", Act::Go);
        assert!(file(&p).starts_with("# GyroRemap.ini"), "a new file gets the documentation");
        assert!(file(&p).ends_with("any.btn17 = LB\n"));
        assert!(p.back());
        go(&mut p, "Active while driving", Act::Right);
        go(&mut p, "Active in radio", Act::Right);
        go(&mut p, "Works as", Act::Left);
        assert_eq!(value(&p, "Works as"), "Toggle on / off");
        go(&mut p, "Turn off", Act::Go);
        press(&mut p, 19);
        assert!(file(&p).ends_with("driving+radio.btn17 = toggle(btn19):LB\n"), "{}", file(&p));
        assert!(!p.status().1, "{:?}", p.status());
        go(&mut p, "Delete", Act::Go);
        assert_eq!(value(&p, "Delete"), "press again");
        p.act(Act::Go);
        assert_eq!(p.title(), "Remapping");
        assert_eq!(p.rows().len(), 2);
        assert!(parse(&file(&p)).0.is_empty());
        assert!(!p.back());
    }

    #[test]
    fn trackpads_pick_click_or_touch_and_follow_the_finger() {
        let (mut p, _tmp) = pages("pad", Some(""));
        let t = Instant::now();
        // Clicking: the finger lands first, the click follows.
        go(&mut p, "+", Act::Go);
        assert!(!p.poll_capture(0, 0, t));
        assert!(!p.poll_capture(0, 2, t));
        assert!(p.poll_capture(1 << 21, 2, t + Duration::from_millis(200)));
        assert_eq!(p.title(), "Right pad click");
        assert_eq!(value(&p, "Hide"), "On");
        assert_eq!(value(&p, "Finger"), "");
        go(&mut p, "Mouse buttons", Act::Go);
        go(&mut p, "Left click", Act::Go);
        assert_eq!(file(&p), "any.btn21 = NONE+LMB\n");
        p.back();
        p.back();
        // Resting a finger: the touch.
        go(&mut p, "+", Act::Go);
        assert!(!p.poll_capture(0, 0, t));
        assert!(!p.poll_capture(0, 1, t));
        assert!(!p.poll_capture(0, 1, t + Duration::from_millis(500)));
        assert!(p.poll_capture(0, 1, t + Duration::from_millis(700)));
        assert_eq!(p.title(), "Left pad touch");
        for want in ["MOUSE", "LSTICK", "RSTICK", "WASD", "ARROWS"] {
            go(&mut p, "Finger", Act::Right);
            assert!(file(&p).ends_with(&format!("any.touch0 = {want}\n")), "{}", file(&p));
        }
        go(&mut p, "Works as", Act::Right);
        assert_eq!(value(&p, "Works as"), "While held");
        // Turning it into a button rule drops what only a finger can do.
        go(&mut p, "When", Act::Go);
        press(&mut p, 16);
        assert!(p.status().1, "no action left: {:?}", p.status());
        assert!(file(&p).ends_with("any.touch0 = ARROWS\n"), "the file keeps the last working rule");
    }

    #[test]
    fn capture_times_out_and_can_be_cancelled() {
        let (mut p, _tmp) = pages("timeout", Some("foot.btn16 = A\n"));
        go(&mut p, "+", Act::Go);
        assert!(p.back());
        assert!(!p.capturing());
        go(&mut p, "+", Act::Go);
        assert!(p.poll_capture(0, 0, Instant::now() + CAPTURE_FOR));
        assert!(p.status().0.starts_with("Nothing pressed"));
        assert_eq!(p.title(), "Remapping");
    }

    #[test]
    fn every_setting_steps_both_ways_and_stays_valid() {
        let (mut p, _tmp) = pages("settings", Some("any.touch1 = MOUSE\nmouse_scale.menu+wheel = 0.4 # slow\n"));
        go(&mut p, "Trackpad", Act::Go);
        assert_eq!(value(&p, "Mouse speed in menus"), "0.4x");
        go(&mut p, "Mouse speed in menus", Act::Left);
        assert_eq!(value(&p, "Mouse speed in menus"), "0.35x");
        assert_eq!(value(&p, "Mouse speed in weapon"), "0.4x");
        for i in 1..p.rows().len() {
            p.select(i);
            let before = p.rows()[i].value.clone();
            p.act(Act::Right);
            assert_ne!(p.rows()[i].value, before, "{}", p.rows()[i].label);
            assert!(p.status().0.starts_with("Changes apply"), "{:?}", p.status());
            p.act(Act::Left);
            assert_eq!(p.rows()[i].value, before, "{}", p.rows()[i].label);
            for _ in 0..100 {
                p.act(Act::Left);
            }
            assert_eq!(parse(&file(&p)).1, Vec::<String>::new(), "{}", p.rows()[i].label);
        }
        go(&mut p, "Shift", Act::Go);
        press(&mut p, 18);
        assert!(file(&p).contains("shift = btn18\n"));
        go(&mut p, "Shift", Act::Left);
        assert!(!file(&p).contains("shift = "));
        assert!(file(&p).contains("mouse_scale.menu+wheel = 0.4 # slow"));
    }

    #[test]
    fn outside_edits_are_never_overwritten() {
        let (mut p, tmp) = pages("outside", Some("foot.btn16 = A\n"));
        go(&mut p, "R4", Act::Go);
        std::fs::write(&p.path, "foot.btn16 = B\n").unwrap();
        go(&mut p, "Active while driving", Act::Right);
        assert_eq!(file(&p), "foot.btn16 = B\n");
        assert!(p.status().0.contains("outside the game"));
        p.back();
        go(&mut p, "R4", Act::Go);
        go(&mut p, "Active while driving", Act::Right);
        assert_eq!(file(&p), "foot+driving.btn16 = B\n");
        assert_eq!(std::fs::read_to_string(tmp.0.join("GyroRemap.ini.bak")).unwrap(), "foot.btn16 = B\n");
    }
}

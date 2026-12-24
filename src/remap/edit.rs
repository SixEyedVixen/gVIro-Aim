// SPDX-License-Identifier: GPL-3.0-or-later
//! Edits `GyroRemap.ini` as text for the in-game menu: one rule or setting is
//! changed at a time, and every other line (comments, order, lines this version
//! doesn't understand) stays as it was.

use super::*;

/// Written when there is no `GyroRemap.ini` yet: the documented example, which
/// has no active rules.
pub const TEMPLATE: &str = include_str!("../../GyroRemap.ini.example");

/// The first `GyroRemap.ini` of a Steam Controller: the example plus a rule that
/// makes the left trackpad do nothing (its click would open the map).
pub(super) fn first_rules() -> String {
    format!("{}\n# Left trackpad click: do nothing (otherwise it opens the map).\nany.btn20 = NONE\n", TEMPLATE.trim_end())
}

/// `(ini name, menu label, Xbox bit)`.
const PAD_BUTTONS: [(&str, &str, u16); 14] = [
    ("A", "A", XI_A),
    ("B", "B", XI_B),
    ("X", "X", XI_X),
    ("Y", "Y", XI_Y),
    ("LB", "LB", XI_LB),
    ("RB", "RB", XI_RB),
    ("LS", "L3 (left stick click)", XI_LS),
    ("RS", "R3 (right stick click)", XI_RS),
    ("UP", "D-pad up", XI_UP),
    ("DOWN", "D-pad down", XI_DOWN),
    ("LEFT", "D-pad left", XI_LEFT),
    ("RIGHT", "D-pad right", XI_RIGHT),
    ("START", "Menu / Start", XI_START),
    ("BACK", "View / Back", XI_BACK),
];

const CONTEXTS: [(&str, &str, Ctx); 5] = [
    ("foot", "Foot", Ctx::Foot),
    ("driving", "Driving", Ctx::Driving),
    ("radio", "Radio", Ctx::Radio),
    ("wheel", "Weapon wheel", Ctx::Wheel),
    ("menu", "Menus", Ctx::Menu),
];

/// One thing a rule can press: ini name, menu label, and the `Target` holding just that.
pub(super) struct Action {
    pub name: String,
    pub label: String,
    pub bit: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Pad,
    Keys,
    Mouse,
    /// Needs a finger position, so only `touchN` sources.
    Trackpad,
}

pub(super) fn actions(group: Group) -> Vec<Action> {
    let one = |name: &str, label: &str, bit: Target| Action { name: name.into(), label: label.into(), bit };
    let t = Target::default();
    match group {
        Group::Pad => {
            let mut v = vec![
                one("LT", "LT (left trigger)", Target { lt: true, ..t }),
                one("RT", "RT (right trigger)", Target { rt: true, ..t }),
            ];
            let at = 4; // after the face buttons
            let mut all: Vec<Action> =
                PAD_BUTTONS.iter().map(|(n, l, b)| one(n, l, Target { buttons: *b, ..t })).collect();
            all.splice(at..at, v.drain(..));
            all
        }
        Group::Keys => KEYS
            .iter()
            .enumerate()
            .map(|(i, (n, _, _))| one(&format!("KEY_{n}"), &key_label(n), Target { keys: 1 << i, ..t }))
            .collect(),
        Group::Mouse => vec![
            one("LMB", "Left click", Target { mbuttons: 1, ..t }),
            one("RMB", "Right click", Target { mbuttons: 2, ..t }),
            one("MMB", "Middle click", Target { mbuttons: 4, ..t }),
        ],
        Group::Trackpad => vec![
            one("MOUSE", "Mouse movement", Target { mouse: true, ..t }),
            one("LSTICK", "Left stick", Target { lstick: true, ..t }),
            one("RSTICK", "Right stick", Target { rstick: true, ..t }),
            one("WASD", "WASD keys", Target { wasd: true, ..t }),
            one("ARROWS", "Arrow keys", Target { arrows: true, ..t }),
        ],
    }
}

fn key_label(name: &str) -> String {
    match name {
        "UP" => "Up arrow".into(),
        "DOWN" => "Down arrow".into(),
        "LEFT" => "Left arrow".into(),
        "RIGHT" => "Right arrow".into(),
        n if n.len() > 1 && !n[1..].starts_with(|c: char| c.is_ascii_digit()) => {
            format!("{}{}", &n[..1], n[1..].to_ascii_lowercase())
        }
        n => n.into(),
    }
}

impl Target {
    /// Whether everything set in `bit` is set here too.
    pub(super) fn has(&self, bit: &Target) -> bool {
        let mut merged = *self;
        merged.set(bit, true);
        merged == *self
    }

    pub(super) fn set(&mut self, bit: &Target, on: bool) {
        fn flag(v: &mut bool, bit: bool, on: bool) {
            if bit {
                *v = on;
            }
        }
        if on {
            self.buttons |= bit.buttons;
            self.mbuttons |= bit.mbuttons;
            self.keys |= bit.keys;
        } else {
            self.buttons &= !bit.buttons;
            self.mbuttons &= !bit.mbuttons;
            self.keys &= !bit.keys;
        }
        flag(&mut self.lt, bit.lt, on);
        flag(&mut self.rt, bit.rt, on);
        flag(&mut self.lstick, bit.lstick, on);
        flag(&mut self.rstick, bit.rstick, on);
        flag(&mut self.mouse, bit.mouse, on);
        flag(&mut self.wasd, bit.wasd, on);
        flag(&mut self.arrows, bit.arrows, on);
    }

    /// Follows a finger, so it can't be tapped or toggled.
    pub(super) fn follows_finger(&self) -> bool {
        self.mouse || self.lstick || self.rstick || self.wasd || self.arrows
    }

    pub(super) fn drop_finger_modes(&mut self) {
        for a in actions(Group::Trackpad) {
            self.set(&a.bit, false);
        }
    }
}

fn source_name(s: Source) -> String {
    match s {
        Source::Btn(n) => format!("btn{n}"),
        Source::Touch(n) => format!("touch{n}"),
    }
}

/// Menu name of an input, e.g. `L4`.
pub(super) fn source_label(s: Source) -> String {
    let known = match s {
        Source::Btn(0) => "A",
        Source::Btn(1) => "B",
        Source::Btn(2) => "X",
        Source::Btn(3) => "Y",
        Source::Btn(4) => "View",
        Source::Btn(5) => "Guide",
        Source::Btn(6) => "Menu",
        Source::Btn(7) => "L3",
        Source::Btn(8) => "R3",
        Source::Btn(9) => "LB",
        Source::Btn(10) => "RB",
        Source::Btn(11) => "D-pad up",
        Source::Btn(12) => "D-pad down",
        Source::Btn(13) => "D-pad left",
        Source::Btn(14) => "D-pad right",
        Source::Btn(16) => "R4",
        Source::Btn(17) => "L4",
        Source::Btn(18) => "R5",
        Source::Btn(19) => "L5",
        Source::Btn(LEFT_PAD_CLICK) => "Left pad click",
        Source::Btn(RIGHT_PAD_CLICK) => "Right pad click",
        Source::Touch(0) => "Left pad touch",
        Source::Touch(1) => "Right pad touch",
        Source::Btn(n) => return format!("Button {n}"),
        Source::Touch(n) => return format!("Touchpad {n}"),
    };
    known.into()
}

pub(super) fn ctx_label(c: CtxMatch) -> String {
    match c {
        CtxMatch::Any => "Everywhere".into(),
        CtxMatch::Set(m) => CONTEXTS
            .iter()
            .filter(|(_, _, c)| m & ctx_bit(*c) != 0)
            .map(|(_, label, _)| *label)
            .collect::<Vec<_>>()
            .join(" + "),
    }
}

fn ctx_name(c: CtxMatch) -> String {
    match c {
        CtxMatch::Any => "any".into(),
        CtxMatch::Set(m) => CONTEXTS
            .iter()
            .filter(|(_, _, c)| m & ctx_bit(*c) != 0)
            .map(|(name, _, _)| *name)
            .collect::<Vec<_>>()
            .join("+"),
    }
}

impl CtxMatch {
    /// Adds or removes one context. "Everywhere" becomes just that context;
    /// removing the last one becomes "everywhere".
    pub(super) fn toggled(self, c: Ctx) -> Self {
        let mask = match self {
            CtxMatch::Any => ctx_bit(c),
            CtxMatch::Set(m) => m ^ ctx_bit(c),
        };
        if mask == 0 { CtxMatch::Any } else { CtxMatch::Set(mask) }
    }
}

impl Rule {
    /// The rule as an ini line.
    pub(super) fn to_line(&self) -> String {
        let mut names: Vec<String> = Vec::new();
        if self.suppress {
            names.push("NONE".into());
        }
        for g in [Group::Pad, Group::Keys, Group::Mouse, Group::Trackpad] {
            names.extend(actions(g).into_iter().filter(|a| self.target.has(&a.bit)).map(|a| a.name));
        }
        let mode = match (self.tap, self.toggle, self.off) {
            (true, _, _) => "tap:".to_string(),
            (_, true, Some(off)) => format!("toggle({}):", source_name(off)),
            (_, true, None) => "toggle:".to_string(),
            _ => String::new(),
        };
        format!(
            "{}{}.{} = {mode}{}",
            if self.shifted { "shift+" } else { "" },
            ctx_name(self.ctx),
            source_name(self.source),
            names.join("+")
        )
    }

    /// What it does, for the rule list: `LB + Key W (toggle)`.
    pub(super) fn summary(&self) -> String {
        let mut names: Vec<String> = Vec::new();
        for g in [Group::Pad, Group::Keys, Group::Mouse, Group::Trackpad] {
            names.extend(self.names(g));
        }
        if names.is_empty() {
            return if self.suppress { "Nothing".into() } else { "Nothing yet".into() };
        }
        let mode = if self.tap {
            " (tap)"
        } else if self.toggle {
            " (toggle)"
        } else {
            ""
        };
        format!("{}{mode}", names.join(" + "))
    }

    /// Short labels of the rule's actions in one group.
    pub(super) fn names(&self, group: Group) -> Vec<String> {
        actions(group)
            .into_iter()
            .filter(|a| self.target.has(&a.bit))
            .map(|a| match group {
                Group::Keys => format!("Key {}", a.label),
                _ => a.label.split(" (").next().unwrap_or_default().to_string(),
            })
            .collect()
    }
}

/// The part of a line before its comment.
fn active(line: &str) -> &str {
    line.split(['#', ';']).next().unwrap_or("").trim()
}

fn key_of(line: &str) -> Option<String> {
    active(line).split_once('=').map(|(k, _)| k.trim().to_ascii_lowercase())
}

/// Replaces a line's content but keeps its trailing comment.
fn keep_comment(old: &str, new: &str) -> String {
    match old.find(['#', ';']) {
        Some(i) => {
            let gap = &old[old[..i].trim_end().len()..];
            format!("{new}{gap}")
        }
        None => new.to_string(),
    }
}

/// `GyroRemap.ini` as lines.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Doc {
    pub lines: Vec<String>,
    crlf: bool,
}

impl Doc {
    pub(super) fn new(text: &str) -> Self {
        Self { lines: text.lines().map(str::to_string).collect(), crlf: text.contains("\r\n") }
    }

    pub(super) fn text(&self) -> String {
        let nl = if self.crlf { "\r\n" } else { "\n" };
        self.lines.iter().flat_map(|l| [l.as_str(), nl]).collect()
    }

    /// `(line index, rule)` of every line that is a valid rule.
    pub(super) fn rules(&self) -> Vec<(usize, Rule)> {
        self.lines.iter().enumerate().filter_map(|(i, l)| parse(l).0.rules.first().map(|r| (i, *r))).collect()
    }

    /// Where `original` is now: at `hint` if it hasn't moved, else its only other match.
    fn locate(&self, hint: usize, original: &str) -> Option<usize> {
        if self.lines.get(hint).is_some_and(|l| l == original) {
            return Some(hint);
        }
        let mut hits = self.lines.iter().enumerate().filter(|(_, l)| *l == original);
        match (hits.next(), hits.next()) {
            (Some((i, _)), None) => Some(i),
            _ => None,
        }
    }

    /// Rewrites one rule; `None` if that line is no longer in the file.
    pub(super) fn replace_rule(&mut self, hint: usize, original: &str, rule: &Rule) -> Option<usize> {
        let i = self.locate(hint, original)?;
        self.lines[i] = keep_comment(&self.lines[i], &rule.to_line());
        Some(i)
    }

    pub(super) fn add_rule(&mut self, rule: &Rule) -> usize {
        let at = self.rules().last().map_or(self.lines.len(), |(i, _)| i + 1);
        self.lines.insert(at, rule.to_line());
        at
    }

    pub(super) fn remove_rule(&mut self, hint: usize, original: &str) -> Option<()> {
        let i = self.locate(hint, original)?;
        self.lines.remove(i);
        Some(())
    }

    fn remove_keys(&mut self, keys: &[&str]) -> Option<usize> {
        let first = self.lines.iter().position(|l| key_of(l).is_some_and(|k| keys.contains(&k.as_str())))?;
        self.lines.retain(|l| !key_of(l).is_some_and(|k| keys.contains(&k.as_str())));
        Some(first)
    }

    /// Sets a plain `key = value`. The last line with the key counts, so that one changes.
    pub(super) fn set(&mut self, key: &str, value: &str) {
        let line = format!("{key} = {value}");
        match self.lines.iter().rposition(|l| key_of(l).as_deref() == Some(key)) {
            Some(i) => self.lines[i] = keep_comment(&self.lines[i], &line),
            None => self.lines.push(line),
        }
    }

    pub(super) fn unset(&mut self, key: &str) {
        self.remove_keys(&[key]);
    }

    pub(super) fn set_mouse_sensitivity(&mut self, x: f32, y: f32) {
        let at = self
            .remove_keys(&["mouse_sensitivity", "mouse_sensitivity_x", "mouse_sensitivity_y"])
            .unwrap_or(self.lines.len());
        let new = if num(x) == num(y) {
            vec![format!("mouse_sensitivity = {}", num(x))]
        } else {
            vec![format!("mouse_sensitivity_x = {}", num(x)), format!("mouse_sensitivity_y = {}", num(y))]
        };
        self.lines.splice(at..at, new);
    }

    /// Sets the mouse speed of one context. The last matching line wins, so it goes after the others.
    pub(super) fn set_mouse_scale(&mut self, c: Ctx, value: f32) {
        let key = format!("mouse_scale.{}", ctx_name(CtxMatch::Set(ctx_bit(c))));
        self.remove_keys(&[&key]);
        let at = self
            .lines
            .iter()
            .rposition(|l| key_of(l).is_some_and(|k| k.starts_with("mouse_scale.")))
            .map_or(self.lines.len(), |i| i + 1);
        self.lines.insert(at, format!("{key} = {}", num(value)));
    }
}

/// A number for the ini: at most three decimals, no trailing zeros.
pub(super) fn num(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_rule_survives_a_round_trip() {
        let mut lines: Vec<String> = [
            "any.btn20 = NONE",
            "foot.btn16 = X",
            "shift+driving+radio.btn17 = toggle(btn19):NONE+LB+RB",
            "foot+driving+radio+wheel+menu.btn18 = tap:KEY_W+KEY_SHIFT",
            "any.touch1 = MOUSE",
            "driving.touch0 = toggle(touch1):LT",
        ]
        .map(String::from)
        .to_vec();
        for g in [Group::Pad, Group::Keys, Group::Mouse, Group::Trackpad] {
            lines.extend(actions(g).iter().map(|a| format!("any.touch0 = {}", a.name)));
        }
        for l in &lines {
            let (cfg, warns) = parse(l);
            assert!(warns.is_empty(), "{l}: {warns:?}");
            assert_eq!(&cfg.rules[0].to_line(), l);
        }
        assert!(lines.len() > 80);
    }

    #[test]
    fn editing_one_rule_leaves_everything_else_alone() {
        let src = "# my rules\r\nfoot.btn16 = X   # jump\r\n\r\nnonsense here\r\nany.btn20 = NONE\r\ntap_ms = 80 ; quick\r\n";
        let mut d = Doc::new(src);
        assert_eq!(d.text(), src);
        let (i, mut r) = d.rules()[0];
        r.target = Target { buttons: XI_LB, ..Target::default() };
        assert_eq!(d.replace_rule(i, "foot.btn16 = X   # jump", &r), Some(1));
        d.set("tap_ms", "100");
        assert_eq!(d.text(), src.replace("btn16 = X ", "btn16 = LB ").replace("80", "100"));
        // Someone else changed the line meanwhile: refuse.
        assert_eq!(d.replace_rule(1, "foot.btn16 = X   # jump", &r), None);
        // It only moved: found again.
        d.lines.insert(0, "# new".into());
        assert_eq!(d.replace_rule(1, "foot.btn16 = LB   # jump", &r), Some(2));
        d.remove_rule(2, "foot.btn16 = LB   # jump").unwrap();
        assert_eq!(d.rules().len(), 1);
        // New rules go after the last rule.
        let at = d.add_rule(&r);
        assert_eq!(d.lines[at - 1], "any.btn20 = NONE");
    }

    #[test]
    fn settings_take_effect_whatever_was_in_the_file() {
        let mut d = Doc::new("mouse_sensitivity_x = 3\nany.touch1 = MOUSE\nmouse_sensitivity = 2\nmouse_scale.menu = 0.4\nmouse_scale.menu+wheel = 0.9\ntap_ms = 50\ntap_ms = 70\n");
        d.set_mouse_sensitivity(1.5, 1.2);
        d.set_mouse_scale(Ctx::Menu, 0.25);
        d.set("tap_ms", "90");
        let (cfg, warns) = parse(&d.text());
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!((cfg.mouse.sens_x, cfg.mouse.sens_y, cfg.tap_ms), (1.5, 1.2, 90));
        let k = |c: Ctx| cfg.mouse_scales.iter().rev().find(|(m, _)| m.matches(c)).map(|(_, k)| *k);
        assert_eq!((k(Ctx::Menu), k(Ctx::Wheel)), (Some(0.25), Some(0.9)));
        d.set_mouse_sensitivity(2.0, 2.0);
        assert_eq!(d.text().matches("mouse_sensitivity").count(), 1);
        assert_eq!((num(0.1 + 0.2), num(2.0), num(0.0), num(0.004)), ("0.3".into(), "2".into(), "0".into(), "0.004".into()));
    }

    #[test]
    fn the_template_is_valid_and_empty() {
        let (cfg, warns) = parse(TEMPLATE);
        assert!(cfg.is_empty() && warns.is_empty(), "{warns:?}");
        let (cfg, warns) = parse(&first_rules());
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!(cfg.rules.iter().map(Rule::to_line).collect::<Vec<_>>(), ["any.btn20 = NONE"]);
        assert_eq!(evaluate(&cfg, Ctx::Unknown, 1 << 20, 0).suppress_sdl, 1 << 20);
    }
}

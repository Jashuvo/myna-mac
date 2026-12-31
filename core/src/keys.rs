//! Shortcuts: a key with some of ⌃⌥⇧⌘ held.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chord {
    pub code: u16,
    pub ctrl: bool,
    pub opt: bool,
    pub shift: bool,
    pub cmd: bool,
}

const NAMES: [(u16, &str); 68] = [
    (0, "A"), (1, "S"), (2, "D"), (3, "F"), (4, "H"), (5, "G"), (6, "Z"), (7, "X"), (8, "C"), (9, "V"), (11, "B"), (12, "Q"), (13, "W"), (14, "E"), (15, "R"), (16, "Y"), (17, "T"),
    (18, "1"), (19, "2"), (20, "3"), (21, "4"), (22, "6"), (23, "5"), (24, "="), (25, "9"), (26, "7"), (27, "-"), (28, "8"), (29, "0"), (30, "]"), (31, "O"), (32, "U"), (33, "["),
    (34, "I"), (35, "P"), (37, "L"), (38, "J"), (39, "'"), (40, "K"), (41, ";"), (42, "\\"), (43, ","), (44, "/"), (45, "N"), (46, "M"), (47, "."), (49, "Space"), (50, "`"),
    (96, "F5"), (97, "F6"), (98, "F7"), (99, "F3"), (100, "F8"), (101, "F9"), (103, "F11"), (105, "F13"), (106, "F16"), (107, "F14"), (109, "F10"), (111, "F12"), (113, "F15"),
    (118, "F4"), (120, "F2"), (122, "F1"), (64, "F17"), (79, "F18"), (80, "F19"), (90, "F20"),
];

impl Chord {
    pub const fn all(code: u16) -> Chord {
        Chord { code, ctrl: true, opt: true, shift: false, cmd: true }
    }
    pub fn key(&self) -> Option<&'static str> {
        NAMES.iter().find(|n| n.0 == self.code).map(|n| n.1)
    }
    /// As menus write it: ⌃⌥⌘R.
    pub fn show(&self) -> String {
        let held = [(self.ctrl, "⌃"), (self.opt, "⌥"), (self.shift, "⇧"), (self.cmd, "⌘")];
        held.iter().filter(|h| h.0).map(|h| h.1).collect::<String>() + self.key().unwrap_or("?")
    }
    /// Why this can't be a shortcut for the whole Mac, if so.
    pub fn trouble(&self) -> Option<&'static str> {
        let f = self.key().is_some_and(|k| k.len() > 1 && k.starts_with('F'));
        if self.key().is_none() {
            Some("That key can't be used here.")
        } else if !f && !self.ctrl && !self.cmd && !self.opt {
            Some("Hold ⌃, ⌥ or ⌘ with it.")
        } else if !f && !self.ctrl && !self.cmd {
            Some("⌥ on its own types letters. Add ⌃ or ⌘.")
        } else if self.cmd && !self.ctrl && !self.opt {
            Some("Apps use ⌘ with a key themselves. Add ⌃ or ⌥.")
        } else {
            None
        }
    }
    pub fn write(&self) -> String {
        format!("{} {}{}{}{}", self.code, self.ctrl as u8, self.opt as u8, self.shift as u8, self.cmd as u8)
    }
    pub fn read(t: &str) -> Option<Chord> {
        let (c, m) = t.split_once(' ')?;
        let m: Vec<bool> = m.chars().map(|c| c == '1').collect();
        let c = Chord { code: c.parse().ok()?, ctrl: *m.first()?, opt: *m.get(1)?, shift: *m.get(2)?, cmd: *m.get(3)? };
        c.trouble().is_none().then_some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chords() {
        let c = Chord::all(15);
        assert_eq!(c.show(), "⌃⌥⌘R");
        assert_eq!(Chord::read(&c.write()), Some(c));
        assert!(c.trouble().is_none());
        assert!(Chord { cmd: true, ..Chord { code: 15, ..Default::default() } }.trouble().is_some());
        assert!(Chord { code: 15, ..Default::default() }.trouble().is_some());
        assert!(Chord { code: 111, ..Default::default() }.trouble().is_none());
        assert!(Chord { code: 53, ctrl: true, cmd: true, ..Default::default() }.trouble().is_some(), "Escape");
        assert_eq!(Chord::read("15 0001"), None);
    }
}

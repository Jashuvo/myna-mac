//! What a recording is called.

/// The time a recording began, as the clock on the wall had it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct When {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

/// Added to the name while the recording runs.
pub const RUNNING: &str = " (recording)";
/// Added to the name of a copy while other sound is put into it.
pub const JOINING: &str = " (adding sound)";

/// Nothing a disk or another computer could trip over, and not too long.
pub fn clean(t: &str) -> String {
    let mut out = String::new();
    for c in t.chars() {
        let c = match c {
            '/' | ':' | '\\' | '|' => '-',
            '<' | '>' | '"' | '?' | '*' => ' ',
            c if c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}') => continue,
            c => c,
        };
        if !(c.is_whitespace() && out.ends_with(' ')) {
            out.push(if c.is_whitespace() { ' ' } else { c });
        }
    }
    let mut t = out.trim_matches([' ', '.', '-']).to_string();
    while t.len() > 120 || t.chars().count() > 60 {
        t.pop();
    }
    t.trim_end().to_string()
}

pub fn file(title: &str, app: &str, w: When, part: u32) -> String {
    let t = clean(title);
    let t = if t.is_empty() { clean(app) } else { t };
    let t = if t.is_empty() { "Recording".to_string() } else { t };
    let part = if part > 1 { format!(" part {part}") } else { String::new() };
    format!("{t} {:04}-{:02}-{:02} at {:02}.{:02}{part}", w.year, w.month, w.day, w.hour, w.minute)
}

/// The first of name, name 2, name 3… that is not there yet, in neither form.
pub fn free(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let there = |n: &str| taken(&format!("{n}.mp4")) || taken(&format!("{n}{RUNNING}.mp4"));
    if !there(base) {
        return base.into();
    }
    (2..).map(|i| format!("{base} {i}")).find(|n| !there(n)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: When = When { year: 2026, month: 12, day: 9, hour: 17, minute: 5 };

    #[test]
    fn names() {
        assert_eq!(file("Zoom Meeting", "zoom.us", W, 1), "Zoom Meeting 2026-12-09 at 17.05");
        assert_eq!(file(" Q4: plan / budget? \n", "x", W, 2), "Q4- plan - budget 2026-12-09 at 17.05 part 2");
        assert_eq!(file("", "zoom.us", W, 1), "zoom.us 2026-12-09 at 17.05");
        assert_eq!(file("...", "", W, 1), "Recording 2026-12-09 at 17.05");
        assert_eq!(file("সাপ্তাহিক মিটিং", "", W, 1), "সাপ্তাহিক মিটিং 2026-12-09 at 17.05");
        assert!(file(&"ক".repeat(300), "", W, 1).len() < 200, "a disk takes 255 bytes");
        let there = ["a.mp4", "a 2 (recording).mp4"];
        assert_eq!(free("a", |n| there.contains(&n)), "a 3");
        assert_eq!(free("b", |n| there.contains(&n)), "b");
    }
}

//! What the person chose. Kept as plain lines, one for each choice; what makes no sense is passed over.
use crate::keys::Chord;
use crate::size::Quality;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Where recordings go. Empty: the Movies folder.
    pub folder: String,
    pub hevc: bool,
    pub quality: Quality,
    pub fps: u32,
    pub pointer: bool,
    /// Put the window out of sight when a recording starts.
    pub hide: bool,
    /// Stop when the meeting is over.
    pub ends: bool,
    pub record: Option<Chord>,
    pub pause: Option<Chord>,
    pub tuck: Option<Chord>,
    pub mark: Option<Chord>,
    /// Mute what is recorded for the person, and turn it up again.
    pub mute: Option<Chord>,
    /// Recordings begin with the app muted for the person.
    pub hush: bool,
    /// Offer to record when a meeting begins.
    pub offer: bool,
    /// Offer the sound of a call that begins in another app while recording.
    pub calls: bool,
    /// The app recorded last.
    pub last: String,
    /// Apps whose window only stays out of sight with nothing showing.
    pub shy: Vec<String>,
    /// The welcome has been seen.
    pub met: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            folder: String::new(),
            hevc: false,
            quality: Quality::Good,
            fps: 30,
            pointer: false,
            hide: false,
            ends: true,
            record: Some(Chord::all(15)),
            pause: Some(Chord::all(35)),
            tuck: Some(Chord::all(4)),
            mark: Some(Chord::all(46)),
            mute: Some(Chord::all(1)),
            hush: false,
            offer: true,
            calls: true,
            last: String::new(),
            shy: vec![],
            met: false,
        }
    }
}

impl Settings {
    pub fn write(&self) -> String {
        let q = match self.quality {
            Quality::Small => "small",
            Quality::Good => "good",
            Quality::Best => "best",
        };
        let c = |c: &Option<Chord>| c.map_or("none".into(), |c| c.write());
        let one = |s: &str| s.replace(['\n', '\r'], " ");
        format!(
            "folder={}\nhevc={}\nquality={q}\nfps={}\npointer={}\nhide={}\nends={}\nrecord={}\npause={}\ntuck={}\nmark={}\nmute={}\nhush={}\noffer={}\ncalls={}\nlast={}\nshy={}\nmet={}\n",
            one(&self.folder), self.hevc, self.fps, self.pointer, self.hide, self.ends, c(&self.record), c(&self.pause), c(&self.tuck), c(&self.mark), c(&self.mute), self.hush, self.offer, self.calls, one(&self.last), one(&self.shy.join(" ")), self.met
        )
    }

    pub fn read(t: &str) -> Settings {
        let mut s = Settings::default();
        for (k, v) in t.lines().filter_map(|l| l.split_once('=')) {
            let yes = |old: bool| v.parse().unwrap_or(old);
            let chord = |old: Option<Chord>| if v == "none" { None } else { Chord::read(v).or(old) };
            match k {
                "folder" => s.folder = v.into(),
                "hevc" => s.hevc = yes(s.hevc),
                "quality" => s.quality = match v { "small" => Quality::Small, "best" => Quality::Best, _ => Quality::Good },
                "fps" => s.fps = v.parse().ok().filter(|f| [15, 30, 60].contains(f)).unwrap_or(30),
                "pointer" => s.pointer = yes(s.pointer),
                "hide" => s.hide = yes(s.hide),
                "ends" => s.ends = yes(s.ends),
                "record" => s.record = chord(s.record),
                "pause" => s.pause = chord(s.pause),
                "tuck" => s.tuck = chord(s.tuck),
                "mark" => s.mark = chord(s.mark),
                "mute" => s.mute = chord(s.mute),
                "hush" => s.hush = yes(s.hush),
                "offer" => s.offer = yes(s.offer),
                "calls" => s.calls = yes(s.calls),
                "last" => s.last = v.into(),
                "shy" => s.shy = v.split_whitespace().map(String::from).collect(),
                "met" => s.met = yes(s.met),
                _ => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kept_as_written() {
        let s = Settings { folder: "/Volumes/Big = One/Rec".into(), hevc: true, quality: Quality::Best, fps: 60, pointer: true, hide: true, ends: false, record: None, mark: None, mute: None, hush: true, offer: false, calls: false, last: "us.zoom.xos".into(), shy: vec!["us.zoom.xos".into()], met: true, ..Default::default() };
        assert_eq!(Settings::read(&s.write()), s);
        assert_eq!(Settings::read(&Settings::default().write()), Settings::default());
        assert_eq!(Settings::read("fps=9000\nquality=?\nrecord=junk\nhide=maybe\nnonsense\n"), Settings::default());
    }
}

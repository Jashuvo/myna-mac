//! Puts coded pictures and sound into files. When a drive goes away in the middle, the recording goes on in a
//! new file somewhere else, and what was written before stays whole.
use crate::mp4::{made, Cut, Movie, Picture, Sound, TICKS};
use crate::names;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A file, as far as recordings need one.
pub trait Disk: Read + Write + Seek + Cut + Send {}
impl<T: Read + Write + Seek + Cut + Send> Disk for T {}
impl Cut for Box<dyn Disk> {
    fn cut(&mut self, at: u64) -> io::Result<()> {
        (**self).cut(at)
    }
    fn settle(&mut self) -> io::Result<()> {
        (**self).settle()
    }
}

/// What the rest of Myna is told while writing goes on.
#[derive(Default)]
pub struct Told {
    pub bytes: AtomicU64,
    /// The next picture has to stand on its own.
    pub key_wanted: AtomicBool,
    /// Nothing can be written any more.
    pub broken: AtomicBool,
    pub full: AtomicBool,
}

#[derive(Clone, Debug, Default)]
pub struct Written {
    pub files: Vec<PathBuf>,
    pub seconds: f64,
    pub bytes: u64,
    /// A file that could not be finished; it will be tried again at the next start.
    pub unfinished: bool,
}

/// What a pen needs from outside.
pub struct World {
    pub open: Box<dyn Fn(&Path) -> io::Result<Box<dyn Disk>> + Send>,
    /// Told of each file as it is begun.
    pub note: fn(&Path),
    pub log: fn(&str),
    /// Seconds since 1970.
    pub now: fn() -> i64,
    /// Where to go on when the chosen place fails.
    pub other: PathBuf,
}

pub fn plain_file(p: &Path) -> io::Result<Box<dyn Disk>> {
    Ok(Box::new(std::fs::File::options().read(true).write(true).create_new(true).open(p)?))
}

pub struct Pen {
    pub world: World,
    pub folder: PathBuf,
    pub title: String,
    pub app: String,
    pub when: names::When,
    /// Samples the sound encoder puts in front.
    pub lead: u32,
    pub bits: u32,
    pub part: u32,
    pub told: Arc<Told>,
    movie: Option<(Movie<Box<dyn Disk>>, PathBuf)>,
    spec: Option<Picture>,
    /// Where this file begins on the whole recording's line of time.
    base: u64,
    last: u64,
    begun: bool,
    early: Vec<Vec<u8>>,
    /// Marked before there was a file to mark in.
    marks: Vec<(u64, String)>,
    done: Written,
    settled: Instant,
}

/// Gives a finished file its name.
pub fn christen(p: &Path) -> io::Result<PathBuf> {
    let n = p.file_name().unwrap_or_default().to_string_lossy().replace(names::RUNNING, "");
    let mut to = p.with_file_name(n);
    if to == p {
        return Ok(to);
    }
    if to.exists() {
        let stem = to.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let dir = to.parent().unwrap_or(Path::new("/")).to_path_buf();
        to = dir.join(format!("{}.mp4", names::free(&stem, |n| dir.join(n).exists())));
    }
    std::fs::rename(p, &to)?;
    Ok(to)
}

/// Gives a recording another name, in the same place. A name another file has gets a number.
pub fn rename(p: &Path, title: &str) -> io::Result<PathBuf> {
    let t = names::clean(title);
    let ext = p.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    if t.is_empty() || p.file_stem().is_some_and(|s| s.to_string_lossy() == t) {
        return Ok(p.into());
    }
    let place = |n: &str| p.with_file_name(format!("{n}.{ext}"));
    // On most Macs a disk takes "a" and "A" for the same name, and then the file in the way is this one itself.
    let own = |q: &Path| q.file_name().map(|n| n.to_string_lossy().to_lowercase()) == p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let to = (1..).map(|i| place(&if i == 1 { t.clone() } else { format!("{t} {i}") })).find(|q| own(q) || !q.exists()).unwrap();
    std::fs::rename(p, &to)?;
    Ok(to)
}

/// Saves the sound of a finished recording as an M4A next to it.
pub fn sound_beside(p: &Path) -> io::Result<PathBuf> {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let to = (1..).map(|i| p.with_file_name(if i == 1 { format!("{stem}.m4a") } else { format!("{stem} {i}.m4a") })).find(|q| !q.exists()).unwrap();
    let mut from = io::BufReader::new(std::fs::File::open(p)?);
    let mut out = io::BufWriter::new(std::fs::File::options().write(true).create_new(true).open(&to)?);
    match crate::mp4::sound_only(&mut from, &mut out) {
        Ok(_) => Ok(to),
        Err(e) => {
            // Half a file helps nobody.
            drop(out);
            let _ = std::fs::remove_file(&to);
            Err(e)
        }
    }
}

impl Pen {
    pub fn new(world: World, folder: PathBuf, title: &str, app: &str, when: names::When, lead: u32, bits: u32, part: u32) -> Pen {
        Pen {
            world,
            folder,
            title: title.into(),
            app: app.into(),
            when,
            lead,
            bits,
            part,
            told: Default::default(),
            movie: None,
            spec: None,
            base: 0,
            last: 0,
            begun: false,
            early: vec![],
            marks: vec![],
            done: Written::default(),
            settled: Instant::now(),
        }
    }

    fn open(&mut self, spec: &Picture) -> io::Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        let name = names::free(&names::file(&self.title, &self.app, self.when, self.part), |n| self.folder.join(n).exists());
        let path = self.folder.join(format!("{name}{}.mp4", names::RUNNING));
        let f = (self.world.open)(&path)?;
        // Only the first file starts together with the sound encoder.
        let s = Sound { rate: 48_000, channels: 2, lead: if self.begun { 0 } else { self.lead }, bits_per_second: self.bits };
        (self.world.note)(&path);
        self.movie = Some((Movie::new(f, spec, Some(&s), made((self.world.now)()))?, path));
        Ok(())
    }

    pub fn picture(&mut self, at: u64, key: bool, data: Vec<u8>, spec: Option<Picture>) {
        if self.told.broken.load(SeqCst) {
            return;
        }
        if let Some(s) = spec {
            self.spec.get_or_insert(s);
        }
        if self.movie.is_none() {
            let Some(spec) = self.spec.clone().filter(|_| key) else {
                return self.told.key_wanted.store(true, SeqCst);
            };
            self.base = if self.begun { at } else { 0 };
            if let Err(e) = self.open(&spec) {
                return self.trouble(e);
            }
            self.begun = true;
            if let Some((m, _)) = &mut self.movie {
                for s in std::mem::take(&mut self.early) {
                    m.sound(&s);
                }
                for (at, name) in std::mem::take(&mut self.marks) {
                    m.mark(at.saturating_sub(self.base), &name);
                }
            }
        }
        let Some((m, _)) = &mut self.movie else { return };
        let r = m.picture(at - self.base, key, data);
        self.told.bytes.store(self.done.bytes + m.size(), SeqCst);
        if let Err(e) = r {
            return self.trouble(e);
        }
        self.last = at;
        if self.settled.elapsed() > Duration::from_secs(20) {
            self.settled = Instant::now();
            if let Some((m, _)) = &mut self.movie {
                let _ = m.file().settle();
            }
        }
    }

    /// Marks a moment on the recording's line of time.
    pub fn mark(&mut self, at: u64, name: &str) {
        match &mut self.movie {
            Some((m, _)) => m.mark(at.saturating_sub(self.base), name),
            None => self.marks.push((at, name.into())),
        }
    }

    pub fn sound(&mut self, s: Vec<u8>) {
        match &mut self.movie {
            Some((m, _)) => m.sound(&s),
            // Before the first picture is coded. Between two files, sound is left out.
            None if !self.begun && self.early.len() < 1000 => self.early.push(s),
            None => {}
        }
    }

    /// Everything onto the disk now.
    pub fn settle(&mut self) {
        if let Some((m, _)) = &mut self.movie {
            let _ = m.piece();
            let _ = m.file().settle();
        }
    }

    /// The disk said no. Saves what there is and goes on elsewhere, when there is an elsewhere.
    fn trouble(&mut self, e: io::Error) {
        (self.world.log)(&format!("writing failed: {:?} {:?}", e.kind(), e.raw_os_error()));
        let full = e.kind() == io::ErrorKind::StorageFull;
        self.close((self.last + TICKS as u64 / 30).saturating_sub(self.base), None);
        if full || self.world.other == self.folder || self.part > 20 {
            self.told.full.store(full, SeqCst);
            self.told.broken.store(true, SeqCst);
            return;
        }
        (self.world.log)("going on in the usual folder");
        self.folder = self.world.other.clone();
        self.part += 1;
        self.told.key_wanted.store(true, SeqCst);
    }

    fn close(&mut self, end: u64, heard: Option<u64>) {
        let Some((m, path)) = self.movie.take() else { return };
        match m.finish(end, heard) {
            Ok((mut f, seconds)) => {
                self.done.bytes += f.seek(io::SeekFrom::End(0)).unwrap_or(0);
                drop(f);
                self.done.seconds += seconds;
                self.done.files.push(christen(&path).unwrap_or_else(|e| {
                    (self.world.log)(&format!("the recording keeps its first name: {:?}", e.kind()));
                    path
                }));
            }
            Err(e) => {
                (self.world.log)(&format!("could not finish a file: {:?}", e.kind()));
                self.done.unfinished = true;
            }
        }
    }

    /// `heard`: samples of real sound in all.
    pub fn end(&mut self, at: u64, heard: Option<u64>) {
        let heard = heard.filter(|_| self.base == 0);
        self.close(at.saturating_sub(self.base), heard);
    }
    /// Without a word about the end: whatever there is gets finished.
    pub fn done(mut self) -> Written {
        self.end(self.last + TICKS as u64 / 30, None);
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::{mend, Codec, Mended};

    struct Fails {
        f: std::fs::File,
        left: i64,
        kind: io::ErrorKind,
        /// Nothing works any more, as when a drive is pulled out.
        dead: bool,
    }
    impl Fails {
        fn check(&self) -> io::Result<()> {
            if self.dead && self.left < 0 { Err(self.kind.into()) } else { Ok(()) }
        }
    }
    impl Write for Fails {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.left -= b.len() as i64;
            if self.left < 0 && (self.dead || self.left > -400_000) {
                return Err(self.kind.into());
            }
            self.f.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.check()
        }
    }
    impl Read for Fails {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.check()?;
            self.f.read(b)
        }
    }
    impl Seek for Fails {
        fn seek(&mut self, p: io::SeekFrom) -> io::Result<u64> {
            self.check()?;
            self.f.seek(p)
        }
    }
    impl Cut for Fails {
        fn cut(&mut self, at: u64) -> io::Result<()> {
            self.check()?;
            // Cutting makes room again.
            self.left = 1 << 40;
            self.f.set_len(at)
        }
        fn settle(&mut self) -> io::Result<()> {
            self.check()
        }
    }

    fn pen(name: &str, fail: Option<(i64, io::ErrorKind, bool)>) -> (Pen, PathBuf) {
        let d = std::env::temp_dir().join(format!("myna-pen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("drive"), d.join("movies"));
        let bad = a.clone();
        let open = move |p: &Path| -> io::Result<Box<dyn Disk>> {
            let f = std::fs::File::options().read(true).write(true).create_new(true).open(p)?;
            match fail {
                Some((left, kind, dead)) if p.starts_with(&bad) => Ok(Box::new(Fails { f, left, kind, dead })),
                _ => Ok(Box::new(f)),
            }
        };
        let w = World { open: Box::new(open), note: |_| {}, log: |_| {}, now: || 1_798_000_000, other: b };
        let when = names::When { year: 2026, month: 12, day: 29, hour: 17, minute: 5 };
        (Pen::new(w, a, "Zoom Meeting", "zoom.us", when, 2112, 128_000, 1), d)
    }
    fn spec() -> Option<Picture> {
        Some(Picture { codec: Codec::H264, width: 640, height: 360, config: vec![1, 100, 0, 30, 255, 224, 0] })
    }
    /// Feeds a recording the way the encoder does, with a picture that stands on its own whenever one is wanted.
    fn feed(p: &mut Pen, frames: u64) {
        for i in 0..frames {
            let key = i % 180 == 0 || p.told.key_wanted.swap(false, SeqCst);
            p.picture(i * 3000, key, vec![7; 10_000], if key { spec() } else { None });
            p.sound(vec![1; 300]);
        }
    }
    fn names_in(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn an_ordinary_recording() {
        let (mut p, d) = pen("plain", None);
        p.sound(vec![1; 300]);
        p.picture(0, false, vec![1], None);
        assert!(p.told.key_wanted.load(SeqCst), "it can only begin with a whole picture");
        feed(&mut p, 300);
        assert_eq!(names_in(&d.join("drive")), ["Zoom Meeting 2026-12-29 at 17.05 (recording).mp4"]);
        p.end(900_000, Some(480_000));
        let w = p.done();
        assert_eq!((w.files.len(), w.seconds, w.unfinished), (1, 10.0, false));
        assert_eq!(names_in(&d.join("drive")), ["Zoom Meeting 2026-12-29 at 17.05.mp4"]);
        assert_eq!(w.bytes, w.files[0].metadata().unwrap().len());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn marks_stay_with_their_file_and_names_can_change() {
        let (mut p, d) = pen("marks", Some((1_500_000, io::ErrorKind::Other, true)));
        p.mark(0, "Mark 1");
        feed(&mut p, 600);
        p.mark(1_700_000, "Mark 2");
        p.end(1_800_000, None);
        let w = p.done();
        let f = &w.files[0];
        let all = std::fs::read(f).unwrap();
        let has = |t: &str| all.windows(t.len()).any(|w| w == t.as_bytes());
        assert!(has("Mark 2") && !has("Mark 1"), "the first belongs to the file on the drive");
        let g = rename(f, " Budget / plan ").unwrap();
        assert_eq!(g.file_name().unwrap(), "Budget - plan.mp4");
        assert_eq!(rename(&g, "Budget - plan").unwrap(), g);
        assert_eq!(rename(&g, "  ").unwrap(), g);
        std::fs::write(d.join("movies/Weekly.mp4"), b"x").unwrap();
        assert_eq!(rename(&g, "Weekly").unwrap().file_name().unwrap(), "Weekly 2.mp4");
        let s = sound_beside(&d.join("movies/Weekly 2.mp4")).unwrap();
        assert_eq!(s.file_name().unwrap(), "Weekly 2.m4a");
        assert!(sound_beside(&d.join("movies/Weekly.mp4")).is_err());
        assert!(!d.join("movies/Weekly.m4a").exists(), "nothing half made stays");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_drive_that_is_pulled_out() {
        let (mut p, d) = pen("gone", Some((1_500_000, io::ErrorKind::Other, true)));
        feed(&mut p, 600);
        p.end(1_800_000, Some(960_000));
        let w = p.done();
        assert!(w.unfinished, "the first file could not be closed");
        assert_eq!(names_in(&d.join("movies")), ["Zoom Meeting 2026-12-29 at 17.05 part 2.mp4"]);
        // What is on the drive is mended when it comes back.
        let left = d.join("drive").join(&names_in(&d.join("drive"))[0]);
        let mut f = std::fs::File::options().read(true).write(true).open(&left).unwrap();
        let Mended::Saved { seconds, .. } = mend(&mut f).unwrap() else { panic!() };
        assert!((2.0..6.0).contains(&seconds));
        // Together they lack only the couple of seconds that were on their way.
        assert!(20.0 - seconds - w.seconds < 4.5, "{seconds} {}", w.seconds);
        assert_eq!(christen(&left).unwrap().file_name().unwrap().to_string_lossy(), "Zoom Meeting 2026-12-29 at 17.05.mp4");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_full_disk_ends_it_with_a_whole_file() {
        let (mut p, d) = pen("full", Some((1_500_000, io::ErrorKind::StorageFull, false)));
        feed(&mut p, 600);
        assert!(p.told.broken.load(SeqCst) && p.told.full.load(SeqCst));
        p.end(1_800_000, Some(960_000));
        let w = p.done();
        assert_eq!((w.files.len(), w.unfinished), (1, false));
        assert!(w.seconds >= 2.0);
        assert!(names_in(&d.join("movies")).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_folder_nobody_may_write_to() {
        let (mut p, d) = pen("shut", None);
        std::fs::create_dir_all(&d).unwrap();
        // A file stands where the folder should be.
        std::fs::write(d.join("drive"), b"x").unwrap();
        feed(&mut p, 90);
        p.end(270_000, None);
        let w = p.done();
        assert_eq!(w.files.len(), 1);
        assert!(w.files[0].starts_with(d.join("movies")) && w.seconds > 2.9, "{w:?}");
        std::fs::remove_dir_all(d).unwrap();
    }
}

//! Makes real recordings out of pictures and sound coded by ffmpeg, cuts them off in every way, and has
//! ffmpeg play what is left.
use myna_core::mp4::*;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::process::Command;

fn run(args: &[&str]) -> (bool, String) {
    let o = Command::new(args[0]).args(&args[1..]).output().expect("ffmpeg is needed for this test");
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

struct Made {
    spec: Picture,
    pictures: Vec<(bool, Vec<u8>)>,
    sound: Vec<Vec<u8>>,
}

/// Coded pictures with their size in front, as a Mac's encoder gives them, and the description box.
fn coded(dir: &str, hevc: bool, seconds: u32) -> Made {
    let (raw, aac) = (format!("{dir}/v.{}", if hevc { "hevc" } else { "h264" }), format!("{dir}/a.aac"));
    let src = format!("testsrc2=size=640x360:rate=30:duration={seconds}");
    let mut a = vec!["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", &src, "-pix_fmt", "yuv420p"];
    if hevc {
        a.extend(["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "bframes=0:keyint=60:log-level=none:repeat-headers=1:colorprim=bt709:transfer=bt709:colormatrix=bt709"]);
    } else {
        a.extend(["-c:v", "libx264", "-preset", "ultrafast", "-bf", "0", "-g", "60"]);
    }
    a.push(&raw);
    let (ok, said) = run(&a);
    assert!(ok, "{said}");
    let src = format!("sine=frequency=440:sample_rate=48000:duration={seconds}");
    let (ok, said) = run(&["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", &src, "-ac", "2", "-c:a", "aac", "-b:a", "128k", &aac]);
    assert!(ok, "{said}");
    let raw = std::fs::read(raw).unwrap();
    let mut units = vec![];
    let mut at: Vec<usize> = raw.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    at.push(raw.len());
    for w in at.windows(2) {
        let mut u = &raw[w[0] + 3..w[1]];
        while u.last() == Some(&0) {
            u = &u[..u.len() - 1];
        }
        units.push(u.to_vec());
    }
    let kind = |u: &[u8]| if hevc { u[0] >> 1 & 63 } else { u[0] & 31 };
    let (mut pictures, mut sets): (Vec<(bool, Vec<u8>)>, Vec<Vec<u8>>) = (vec![], vec![]);
    for u in units {
        let k = kind(&u);
        let set = if hevc { (32..=34).contains(&k) } else { k == 7 || k == 8 };
        if set {
            if !sets.contains(&u) {
                sets.push(u);
            }
            continue;
        }
        let slice = if hevc { k < 32 } else { (1..=5).contains(&k) };
        if !slice {
            continue;
        }
        // The first slice of a picture has its first bit set.
        let first = if hevc { u[2] & 0x80 != 0 } else { u[1] & 0x80 != 0 };
        let mut s = (u.len() as u32).to_be_bytes().to_vec();
        s.extend(&u);
        if first {
            pictures.push((if hevc { (16..=21).contains(&k) } else { k == 5 }, s));
        } else {
            pictures.last_mut().unwrap().1.extend(s);
        }
    }
    let mut config = vec![];
    if hevc {
        // Main profile, level taken from the stream.
        config.extend([1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 93, 0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0, 0x0F, sets.len() as u8]);
        for s in &sets {
            config.extend([0x80 | kind(s), 0, 1]);
            config.extend((s.len() as u16).to_be_bytes());
            config.extend(s);
        }
    } else {
        let (sps, pps) = (&sets.iter().find(|s| kind(s) == 7).unwrap(), &sets.iter().find(|s| kind(s) == 8).unwrap());
        config.extend([1, sps[1], sps[2], sps[3], 0xFF, 0xE1]);
        config.extend((sps.len() as u16).to_be_bytes());
        config.extend(sps.iter());
        config.push(1);
        config.extend((pps.len() as u16).to_be_bytes());
        config.extend(pps.iter());
    }
    let aac = std::fs::read(aac).unwrap();
    let (mut sound, mut i) = (vec![], 0);
    while i + 7 <= aac.len() {
        let n = (aac[i + 3] as usize & 3) << 11 | (aac[i + 4] as usize) << 3 | aac[i + 5] as usize >> 5;
        sound.push(aac[i + 7..i + n].to_vec());
        i += n;
    }
    Made { spec: Picture { codec: if hevc { Codec::Hevc } else { Codec::H264 }, width: 640, height: 360, config }, pictures, sound }
}

const SOUND: Sound = Sound { rate: 48_000, channels: 2, lead: 1024, bits_per_second: 128_000 };

fn fill<W: Write + Seek>(m: &mut Movie<W>, x: &Made, upto: usize) {
    let mut s = 0;
    for (i, (key, d)) in x.pictures.iter().take(upto).enumerate() {
        m.picture(i as u64 * 3000, *key, d.clone()).unwrap();
        while s < x.sound.len() && s * 1024 < (i + 1) * 1600 {
            m.sound(&x.sound[s]);
            s += 1;
        }
    }
}

struct Probe {
    video: f64,
    audio: f64,
    frames: usize,
    text: String,
}

/// Plays the whole file, strictly, and counts.
fn play(path: &str) -> Probe {
    let (ok, said) = run(&["ffmpeg", "-v", "warning", "-xerror", "-i", path, "-f", "null", "-"]);
    assert!(ok, "{path}: {said}");
    assert!(!said.to_lowercase().contains("error") && !said.contains("non monoton") && !said.contains("Invalid"), "{path}: {said}");
    let (_, text) = run(&["ffprobe", "-v", "error", "-count_frames", "-show_entries", "stream=codec_type,codec_tag_string,duration,nb_read_frames,nb_frames,avg_frame_rate,color_space,start_time:format=duration,format_name,size", "-of", "default", path]);
    let section = |k: &str| text.split("[/STREAM]").find(|s| s.contains(&format!("codec_type={k}"))).unwrap_or("").to_string();
    let num = |s: &str, k: &str| s.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).and_then(|v| v.parse::<f64>().ok()).unwrap_or(-1.0);
    let (v, a) = (section("video"), section("audio"));
    Probe { video: num(&v, "duration"), audio: num(&a, "duration"), frames: num(&v, "nb_read_frames") as usize, text }
}

fn folder(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("myna-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.to_string_lossy().to_string()
}

#[test]
fn a_finished_recording_is_an_ordinary_mp4() {
    for hevc in [false, true] {
        let d = folder(if hevc { "whole5" } else { "whole4" });
        let x = coded(&d, hevc, 7);
        let p = format!("{d}/out.mp4");
        let f = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        let mut m = Movie::new(f, &x.spec, Some(&SOUND), made(1_798_000_000)).unwrap();
        fill(&mut m, &x, 999);
        let (_, long) = m.finish(7 * 90_000, Some(7 * 48_000)).unwrap();
        assert!((long - 7.0).abs() < 0.001);
        let r = play(&p);
        assert_eq!(r.frames, 210, "{}", r.text);
        assert!((r.video - 7.0).abs() < 0.01 && (r.audio - 7.0).abs() < 0.03, "{}", r.text);
        assert!(r.text.contains(if hevc { "codec_tag_string=hvc1" } else { "codec_tag_string=avc1" }), "{}", r.text);
        assert!(r.text.contains("avg_frame_rate=30/1") && r.text.contains("color_space=bt709"), "{}", r.text);
        // A player that knows nothing of pieces sees one data box and one index after it.
        let whole = std::fs::read(&p).unwrap();
        let mut at = 0u64;
        let mut kinds = vec![];
        while (at as usize) < whole.len() {
            let b = &whole[at as usize..];
            let n = u32::from_be_bytes(b[..4].try_into().unwrap()) as u64;
            kinds.push(String::from_utf8_lossy(&b[4..8]).to_string());
            at += if n == 1 { u64::from_be_bytes(b[8..16].try_into().unwrap()) } else { n };
        }
        assert_eq!(kinds, ["ftyp", "mdat", "moov"]);
        assert_eq!(at as usize, whole.len());
        // Jumping into the middle works.
        let (ok, said) = run(&["ffmpeg", "-v", "warning", "-xerror", "-ss", "4.5", "-i", &p, "-frames:v", "5", "-f", "null", "-"]);
        assert!(ok && said.trim().is_empty(), "{said}");
        std::fs::remove_dir_all(d).unwrap();
    }
}

#[test]
fn a_recording_that_was_cut_off_plays_and_can_be_mended() {
    let d = folder("cut");
    let x = coded(&d, false, 11);
    let mut m = Movie::new(Cursor::new(vec![]), &x.spec, Some(&SOUND), made(1_798_000_000)).unwrap();
    fill(&mut m, &x, 999);
    let whole = m.into_inner().into_inner();
    // As it lies on the disk after a crash: plays as it is, all but the last two seconds or so.
    let p = format!("{d}/crash.mp4");
    std::fs::write(&p, &whole).unwrap();
    let r = play(&p);
    assert!(r.frames >= 330 - 62, "{}", r.text);
    // Cut at any byte whatever, it is mended or says there is nothing in it.
    let mut last = 0.0;
    let mut saved = 0;
    for i in 0..60 {
        let n = whole.len() * (i + 1) / 60;
        let mut f = Cursor::new(whole[..n].to_vec());
        match mend(&mut f) {
            Ok(Mended::Saved { seconds, lost }) => {
                assert!(seconds >= last, "{seconds} after {last}");
                assert!(lost < 1 << 20);
                last = seconds;
                saved += 1;
                assert_eq!(mend(&mut f).unwrap(), Mended::Fine);
                if i % 12 == 11 {
                    let p = format!("{d}/mended{i}.mp4");
                    std::fs::write(&p, f.get_ref()).unwrap();
                    let r = play(&p);
                    assert!((r.video - seconds).abs() < 0.01, "{seconds} {}", r.text);
                    assert_eq!(r.frames, (seconds * 30.0).round() as usize);
                    assert!((r.audio - seconds).abs() < 0.1, "{}", r.text);
                }
            }
            Ok(o) => panic!("{o:?}"),
            Err(e) => assert!(last == 0.0, "{e} at {n}"),
        }
    }
    assert!(saved > 45 && last > 8.0, "{saved} {last}");
    // Power loss can leave a stretch of zeros at the end.
    let mut z = whole.clone();
    z.resize(z.len() + 300_000, 0);
    assert!(matches!(mend(&mut Cursor::new(z)).unwrap(), Mended::Saved { seconds, lost } if seconds == last && lost == 300_000));
    // The stop itself cut short: half an index, before the head was changed.
    let mut m = Movie::new(Cursor::new(vec![]), &x.spec, Some(&SOUND), 0).unwrap();
    fill(&mut m, &x, 999);
    let (f, _) = m.finish(11 * 90_000, None).unwrap();
    let mut f = f.into_inner();
    let (kind, _) = cover_of(&f);
    assert_eq!(kind, b"mdat");
    f[32..48].copy_from_slice(b"\0\0\0\x10free\0\0\0\0\0\0\0\0");
    let half = f.len() - 700;
    f.truncate(half);
    assert!(matches!(mend(&mut Cursor::new(f)).unwrap(), Mended::Saved { seconds, .. } if (seconds - 11.0).abs() < 0.01));
    // Strangers' files are left alone.
    let other = b"\0\0\0\x20ftypmp42\0\0\0\x01mp42isomiso5avc1\0\0\0\x10wide\0\0\0\0\0\0\0\0hello, not a movie".to_vec();
    let mut c = Cursor::new(other.clone());
    assert!(mend(&mut c).is_err());
    assert_eq!(c.into_inner(), other);
    std::fs::remove_dir_all(d).unwrap();
}

/// What ffprobe reads as chapters: when each begins, and its name.
fn chapters(path: &str) -> Vec<(f64, String)> {
    let (_, t) = run(&["ffprobe", "-v", "error", "-show_entries", "chapter=start_time:chapter_tags=title", "-of", "csv=p=0", path]);
    t.lines().filter_map(|l| l.split_once(',')).map(|(a, b)| (a.parse().unwrap(), b.to_string())).collect()
}

#[test]
fn marked_moments_become_chapters_and_the_sound_comes_out_alone() {
    let d = folder("marks");
    let x = coded(&d, false, 9);
    let make = || {
        let mut m = Movie::new(Cursor::new(vec![]), &x.spec, Some(&SOUND), made(1_798_000_000)).unwrap();
        m.mark(6 * 90_000, "Mark 2");
        m.mark(270_000, "সিদ্ধান্ত");
        m.mark(99 * 90_000, "after the end");
        fill(&mut m, &x, 999);
        m
    };
    let (f, long) = make().finish(9 * 90_000, Some(9 * 48_000)).unwrap();
    let f = f.into_inner();
    let p = format!("{d}/marked.mp4");
    std::fs::write(&p, &f).unwrap();
    let r = play(&p);
    assert_eq!((r.frames, long), (270, 9.0));
    assert!((r.audio - 9.0).abs() < 0.03, "{}", r.text);
    let want = vec![(0.0, "Beginning".to_string()), (3.0, "সিদ্ধান্ত".to_string()), (6.0, "Mark 2".to_string())];
    assert_eq!(chapters(&p), want);
    assert_eq!(seconds(&mut Cursor::new(&f)).unwrap(), 9.0);
    if let Ok(keep) = std::env::var("KEEP") {
        std::fs::write(keep, &f).unwrap();
    }
    // A crash does not lose them.
    let crashed = make().into_inner().into_inner();
    std::fs::write(&p, &crashed).unwrap();
    play(&p);
    assert!(seconds(&mut Cursor::new(&crashed)).is_err());
    let mut c = Cursor::new(crashed);
    assert!(matches!(mend(&mut c).unwrap(), Mended::Saved { seconds, lost: 0 } if seconds > 6.5));
    std::fs::write(&p, c.get_ref()).unwrap();
    play(&p);
    assert_eq!(chapters(&p), want);
    // The sound alone, and it is the very same sound.
    let mut out = vec![];
    let long = sound_only(&mut Cursor::new(&f), &mut out).unwrap();
    assert!((long - 9.0).abs() < 0.03, "{long}");
    let q = format!("{d}/sound.m4a");
    std::fs::write(&q, &out).unwrap();
    let r = play(&q);
    assert!((r.audio - 9.0).abs() < 0.03 && !r.text.contains("codec_type=video"), "{}", r.text);
    std::fs::write(&p, &f).unwrap();
    let sum = |p: &str| run(&["ffmpeg", "-v", "error", "-i", p, "-map", "0:a", "-f", "md5", "-"]).1;
    assert_eq!(sum(&p), sum(&q));
    assert!(sound_only(&mut Cursor::new(vec![0u8; 4000]), &mut vec![]).is_err());
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_recording_gets_other_sound_and_keeps_everything_else() {
    let d = folder("resound");
    for hevc in [false, true] {
        let x = coded(&d, hevc, 8);
        let mut m = Movie::new(Cursor::new(vec![]), &x.spec, Some(&SOUND), made(1_798_000_000)).unwrap();
        m.mark(5 * 90_000, "Mark 2");
        m.mark(270_000, "সিদ্ধান্ত");
        fill(&mut m, &x, 999);
        let f = m.finish(8 * 90_000, Some(8 * 48_000)).unwrap().0.into_inner();
        let (p, q) = (format!("{d}/old.mp4"), format!("{d}/new.mp4"));
        std::fs::write(&p, &f).unwrap();
        assert_eq!(when(&mut Cursor::new(&f)).unwrap(), (1_798_000_000, 8.0));
        // Another tone, coded elsewhere.
        let tone = format!("{d}/b.aac");
        let (ok, said) = run(&["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=900:sample_rate=48000:duration=8", "-ac", "2", "-c:a", "aac", "-b:a", "128k", &tone]);
        assert!(ok, "{said}");
        let aac = std::fs::read(&tone).unwrap();
        std::fs::copy(&p, &q).unwrap();
        // Twice over: what came of it can get other sound again.
        for round in 0..2 {
            let g = std::fs::File::options().read(true).write(true).open(&q).unwrap();
            let mut r = Resound::new(g, &SOUND).unwrap();
            assert_eq!(r.samples(), 8 * 48_000);
            let mut i = 0;
            while i + 7 <= aac.len() {
                let n = (aac[i + 3] as usize & 3) << 11 | (aac[i + 4] as usize) << 3 | aac[i + 5] as usize >> 5;
                r.sound(&aac[i + 7..i + n]).unwrap();
                i += n;
            }
            assert_eq!(r.finish(8 * 48_000).unwrap(), 8.0);
            let t = play(&q);
            assert_eq!(t.frames, 240, "round {round} {}", t.text);
            assert!((t.video - 8.0).abs() < 0.01 && (t.audio - 8.0).abs() < 0.03, "{}", t.text);
            assert_eq!(chapters(&q), [(0.0, "Beginning".to_string()), (3.0, "সিদ্ধান্ত".to_string()), (5.0, "Mark 2".to_string())]);
            assert_eq!(when(&mut std::fs::File::open(&q).unwrap()).unwrap(), (1_798_000_000, 8.0));
        }
        let sum = |p: &str, what: &str| run(&["ffmpeg", "-v", "error", "-i", p, "-map", what, "-c", "copy", "-f", "md5", "-"]).1;
        assert_eq!(sum(&p, "0:v"), sum(&q, "0:v"));
        assert_ne!(sum(&p, "0:a"), sum(&q, "0:a"));
        let (ok, said) = run(&["ffmpeg", "-v", "warning", "-xerror", "-ss", "4.5", "-i", &q, "-frames:v", "5", "-f", "null", "-"]);
        assert!(ok && said.trim().is_empty(), "{said}");
        // Its sound alone is the new one.
        let mut out = vec![];
        assert!((sound_only(&mut std::fs::File::open(&q).unwrap(), &mut out).unwrap() - 8.0).abs() < 0.03);
    }
    assert!(Resound::new(Cursor::new(vec![0u8; 4000]), &SOUND).is_err());
    // What a phone writes into its files, with the list in front or at the end.
    for (name, more) in [("p.m4a", vec![]), ("q.m4a", vec!["-movflags", "+faststart"]), ("r.mov", vec![]), ("s.3gp", vec!["-c:a", "aac"])] {
        let q = format!("{d}/{name}");
        let mut a = vec!["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=1", "-metadata", "creation_time=2026-12-30T08:30:12Z"];
        a.extend(more);
        a.push(&q);
        let (ok, said) = run(&a);
        assert!(ok, "{said}");
        assert_eq!(stamp(&mut std::fs::File::open(&q).unwrap()), Some(1_798_619_412), "{name}");
    }
    assert_eq!(stamp(&mut Cursor::new(b"ID3\x04 not one of these, but long enough to look at".to_vec())), None);
    std::fs::remove_dir_all(d).unwrap();
}

/// A disk that is full after so many bytes.
struct Full(Cursor<Vec<u8>>, u64);
impl Write for Full {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let room = self.1.saturating_sub(self.0.position()).min(b.len() as u64) as usize;
        if room == 0 {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.0.write(&b[..room])
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for Full {
    fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(p)
    }
}
impl Read for Full {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Cut for Full {
    fn cut(&mut self, at: u64) -> std::io::Result<()> {
        self.0.cut(at)
    }
    fn settle(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_full_disk_loses_only_the_end() {
    let d = folder("full");
    let x = coded(&d, false, 11);
    let whole: usize = x.pictures.iter().map(|p| p.1.len()).sum();
    let mut m = Movie::new(Full(Cursor::new(vec![]), whole as u64 / 2), &x.spec, Some(&SOUND), 0).unwrap();
    let mut stopped = 0;
    for (i, (key, p)) in x.pictures.iter().enumerate() {
        m.sound(&x.sound[i]);
        if m.picture(i as u64 * 3000, *key, p.clone()).is_err() {
            stopped = i;
            break;
        }
    }
    assert!(stopped > 60);
    // The half-written piece makes way, and that is room enough for the index.
    let (f, long) = m.finish(stopped as u64 * 3000, None).unwrap();
    assert!(long >= 2.0 && long < stopped as f64 / 30.0);
    let p = format!("{d}/full.mp4");
    std::fs::write(&p, f.0.get_ref()).unwrap();
    assert!((play(&p).video - long).abs() < 0.01);
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn six_hours_stay_small_in_memory_and_quick_to_finish() {
    // Tiny pictures: only the bookkeeping counts here.
    let spec = Picture { codec: Codec::H264, width: 1920, height: 1080, config: vec![1, 0x64, 0, 40, 0xFF, 0xE0, 0] };
    struct Nowhere(u64, u64);
    impl Write for Nowhere {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len() as u64;
            self.1 = self.1.max(self.0);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Seek for Nowhere {
        fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
            if let SeekFrom::Start(p) = p {
                self.0 = p;
            }
            Ok(self.0)
        }
    }
    impl Cut for Nowhere {
        fn cut(&mut self, _: u64) -> std::io::Result<()> {
            Ok(())
        }
        fn settle(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut m = Movie::new(Nowhere(0, 0), &spec, Some(&SOUND), 0).unwrap();
    let (one, bit) = (vec![0u8; 16_000], vec![0u8; 340]);
    let frames = 6 * 3600 * 30u64;
    let mut s = 0u64;
    let t = std::time::Instant::now();
    for i in 0..frames {
        m.picture(i * 3000, i % 180 == 0, one.clone()).unwrap();
        while s * 1024 < (i + 1) * 1600 {
            m.sound(&bit);
            s += 1;
        }
    }
    let wrote = t.elapsed();
    let t = std::time::Instant::now();
    let (n, long) = m.finish(frames * 3000, None).unwrap();
    println!("6 h: {:.1} GB, writing took {wrote:?} in all, finishing {:?}", n.1 as f64 / 1e9, t.elapsed());
    assert_eq!(long, 21_600.0);
    assert!(n.1 > 10_000_000_000, "past the 4 GB mark");
    assert!(t.elapsed().as_millis() < 500);
}

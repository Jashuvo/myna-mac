//! Writes an MP4 that is safe at every moment. While recording, the file grows in short pieces that each say
//! what is in them, so whatever cuts a recording off, everything up to the last couple of seconds plays. At
//! the end one ordinary index is added and the pieces are hidden behind it, which makes it a plain MP4 that
//! any player takes. Nothing is copied or written twice. `mend` does the same to a file that was cut off.
use std::io::{self, Read, Seek, SeekFrom, Write};

/// Ticks a second on the picture track.
pub const TICKS: u32 = 90_000;
/// A piece is written after this many ticks of picture, or this many bytes, whichever is first.
const PIECE_TICKS: u64 = 2 * TICKS as u64;
const PIECE_BYTES: usize = 4 << 20;
const AAC_FRAME: u32 = 1024;
/// ftyp is 32 bytes, then 16 bytes that later turn into the head of the one big data box.
const COVER_AT: u64 = 32;
/// What a note about a marked moment begins with.
const MARK: &[u8; 8] = b"MynaMark";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub codec: Codec,
    pub width: u16,
    pub height: u16,
    /// The encoder's own description: the inside of an avcC or hvcC box.
    pub config: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Sound {
    pub rate: u32,
    pub channels: u16,
    /// Samples the encoder puts in front of the real ones.
    pub lead: u32,
    pub bits_per_second: u32,
}

// ---- boxes --------------------------------------------------------------------------------------------------

#[derive(Default)]
struct B(Vec<u8>);

impl B {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(b);
        self
    }
    fn zeros(&mut self, n: usize) -> &mut Self {
        self.0.resize(self.0.len() + n, 0);
        self
    }
    fn boxed(&mut self, kind: &[u8; 4], f: impl FnOnce(&mut B)) -> &mut Self {
        let at = self.0.len();
        self.u32(0).bytes(kind);
        f(self);
        let n = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&n.to_be_bytes());
        self
    }
    /// A box that starts with a version and flags.
    fn full(&mut self, kind: &[u8; 4], version: u8, flags: u32, f: impl FnOnce(&mut B)) -> &mut Self {
        self.boxed(kind, |b| {
            b.u32((version as u32) << 24 | flags);
            f(b);
        })
    }
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

fn picture_entry(p: &Picture) -> Vec<u8> {
    let mut b = B::default();
    let (entry, config) = match p.codec {
        Codec::H264 => (b"avc1", b"avcC"),
        Codec::Hevc => (b"hvc1", b"hvcC"),
    };
    b.boxed(entry, |b| {
        b.zeros(6).u16(1).zeros(16).u16(p.width).u16(p.height).u32(0x0048_0000).u32(0x0048_0000).u32(0).u16(1);
        b.zeros(32).u16(24).u16(0xFFFF);
        b.boxed(config, |b| {
            b.bytes(&p.config);
        });
        // HD colours, ordinary range.
        b.boxed(b"colr", |b| {
            b.bytes(b"nclx").u16(1).u16(1).u16(1).u8(0);
        });
        b.boxed(b"pasp", |b| {
            b.u32(1).u32(1);
        });
    });
    b.0
}

fn sound_entry(s: &Sound) -> Vec<u8> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let i = RATES.iter().position(|r| *r == s.rate).unwrap_or(3) as u16;
    // Plain AAC, this rate, this many channels.
    let kind = 2u16 << 11 | i << 7 | s.channels << 3;
    let mut b = B::default();
    b.boxed(b"mp4a", |b| {
        b.zeros(6).u16(1).zeros(8).u16(s.channels).u16(16).zeros(4).u32(s.rate << 16);
        b.full(b"esds", 0, 0, |b| {
            b.u8(3).u8(25).u16(0).u8(0);
            b.u8(4).u8(17).u8(0x40).u8(0x15).bytes(&[0, 0x18, 0]).u32(s.bits_per_second * 3 / 2).u32(s.bits_per_second);
            b.u8(5).u8(2).u16(kind);
            b.u8(6).u8(1).u8(2);
        });
    });
    b.0
}

// ---- tracks -------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Picture,
    Sound,
}

/// All that is kept in memory about a track: a few bytes for each picture or bit of sound.
#[derive(Debug)]
struct Track {
    kind: Kind,
    id: u32,
    ticks: u32,
    width: u16,
    height: u16,
    /// How the samples are coded, as a finished box.
    entry: Vec<u8>,
    lead: u32,
    sizes: Vec<u32>,
    /// How long samples last: how many in a row, and how long each.
    lasts: Vec<(u32, u32)>,
    /// Pictures that stand on their own, by number, from 1.
    keys: Vec<u32>,
    /// Where each run of samples lies in the file, and how many are in it.
    runs: Vec<(u64, u32)>,
    length: u64,
}

impl Track {
    fn new(kind: Kind, id: u32, ticks: u32, width: u16, height: u16, entry: Vec<u8>, lead: u32) -> Track {
        Track { kind, id, ticks, width, height, entry, lead, sizes: vec![], lasts: vec![], keys: vec![], runs: vec![], length: 0 }
    }
    fn add(&mut self, size: u32, lasts: u32, key: bool) {
        self.sizes.push(size);
        match self.lasts.last_mut() {
            Some((n, l)) if *l == lasts => *n += 1,
            _ => self.lasts.push((1, lasts)),
        }
        if key && self.kind == Kind::Picture {
            self.keys.push(self.sizes.len() as u32);
        }
        self.length += lasts as u64;
    }
    /// How long it plays, without what the encoder put in front.
    fn plays(&self) -> u64 {
        self.length.saturating_sub(self.lead as u64)
    }
}

/// Moments the person marked, as chapters: a track of short texts that players show in their chapter menu.
struct Chapters {
    /// Where the texts lie in the file.
    at: u64,
    /// When each begins, in thousandths of a second, and what it is called.
    each: Vec<(u64, String)>,
    /// The end of the last one.
    end: u64,
}

impl Chapters {
    /// `marks` in ticks of the picture track, in any order.
    fn new(marks: &[(u64, String)], length: u64) -> Option<Chapters> {
        let ms = |t: u64| t * 1000 / TICKS as u64;
        let end = ms(length);
        let mut each: Vec<(u64, String)> = marks.iter().map(|(t, n)| (ms(*t), n.clone())).filter(|m| m.0 < end).collect();
        each.sort_by_key(|m| m.0);
        each.dedup_by_key(|m| m.0);
        // Players want the first chapter at the very beginning.
        if each.first()?.0 > 0 {
            each.insert(0, (0, "Beginning".into()));
        }
        Some(Chapters { at: 0, each, end })
    }
    fn text(name: &str) -> Vec<u8> {
        let mut b = B::default();
        b.u16(name.len() as u16).bytes(name.as_bytes());
        // The text is UTF-8.
        b.boxed(b"encd", |b| {
            b.u32(0x100);
        });
        b.0
    }
    fn texts(&self) -> Vec<u8> {
        self.each.iter().flat_map(|e| Self::text(&e.1)).collect()
    }

    fn track(&self, b: &mut B, id: u32, made: u64) {
        b.boxed(b"trak", |b| {
            // In the movie, but not something to show by itself.
            b.full(b"tkhd", 1, 2, |b| {
                b.u64(made).u64(made).u32(id).u32(0).u64(self.end).zeros(16);
                for m in MATRIX {
                    b.u32(m);
                }
                b.u32(0).u32(0);
            });
            b.boxed(b"edts", |b| {
                b.full(b"elst", 1, 0, |b| {
                    b.u32(1).u64(self.end).u64(0).u16(1).u16(0);
                });
            });
            b.boxed(b"mdia", |b| {
                b.full(b"mdhd", 1, 0, |b| {
                    // English, since the names are. Some players list chapters only by a language they know.
                    b.u64(made).u64(made).u32(1000).u64(self.end).u16(0x15C7).u16(0);
                });
                b.full(b"hdlr", 0, 0, |b| {
                    b.u32(0).bytes(b"text").zeros(12).bytes(b"Chapters\0");
                });
                b.boxed(b"minf", |b| {
                    b.boxed(b"gmhd", |b| {
                        b.full(b"gmin", 0, 0, |b| {
                            b.u16(0x40).u16(0x8000).u16(0x8000).u16(0x8000).u32(0);
                        });
                        b.boxed(b"text", |b| {
                            for m in MATRIX {
                                b.u32(m);
                            }
                        });
                    });
                    b.boxed(b"dinf", |b| {
                        b.full(b"dref", 0, 0, |b| {
                            b.u32(1).full(b"url ", 0, 1, |_| {});
                        });
                    });
                    b.boxed(b"stbl", |b| {
                        b.full(b"stsd", 0, 0, |b| {
                            b.u32(1).boxed(b"text", |b| {
                                b.zeros(6).u16(1);
                                // Flags, alignment, colours, box, style, and a table with one font without a name.
                                b.u32(1).u32(1).zeros(6).zeros(8).zeros(4).u16(1).zeros(8);
                                b.boxed(b"ftab", |b| {
                                    b.u16(1).u16(1).u8(0);
                                });
                            });
                        });
                        b.full(b"stts", 0, 0, |b| {
                            b.u32(self.each.len() as u32);
                            for (i, e) in self.each.iter().enumerate() {
                                let next = self.each.get(i + 1).map_or(self.end, |n| n.0);
                                b.u32(1).u32((next - e.0) as u32);
                            }
                        });
                        b.full(b"stsc", 0, 0, |b| {
                            b.u32(1).u32(1).u32(self.each.len() as u32).u32(1);
                        });
                        b.full(b"stsz", 0, 0, |b| {
                            b.u32(0).u32(self.each.len() as u32);
                            for e in &self.each {
                                b.u32(Self::text(&e.1).len() as u32);
                            }
                        });
                        b.full(b"co64", 0, 0, |b| {
                            b.u32(1).u64(self.at);
                        });
                    });
                });
            });
        });
    }

    /// The same list the way many other players look for it.
    fn list(&self, b: &mut B) {
        b.boxed(b"udta", |b| {
            b.full(b"chpl", 1, 0, |b| {
                let n = self.each.len().min(255);
                b.u32(0).u8(n as u8);
                for (at, name) in &self.each[..n] {
                    let mut l = name.len().min(255);
                    while !name.is_char_boundary(l) {
                        l -= 1;
                    }
                    b.u64(at * 10_000).u8(l as u8).bytes(&name.as_bytes()[..l]);
                }
            });
        });
    }
}

/// The index. While recording it only says what kinds of track there are (`whole` false).
fn index(tracks: &[Track], whole: bool, made: u64, plays: Option<&[u64]>, marks: Option<&Chapters>) -> Vec<u8> {
    const MOVIE: u64 = 1000;
    let mark_id = tracks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
    let long = |i: usize, t: &Track| -> u64 {
        if !whole {
            return 0;
        }
        let l = plays.map_or(t.plays(), |p| p[i].min(t.plays()));
        (l * MOVIE).div_ceil(t.ticks as u64)
    };
    let all = tracks.iter().enumerate().map(|(i, t)| long(i, t)).max().unwrap_or(0);
    let mut b = B::default();
    b.boxed(b"moov", |b| {
        b.full(b"mvhd", 1, 0, |b| {
            b.u64(made).u64(made).u32(MOVIE as u32).u64(all).u32(0x10000).u16(0x100).zeros(10);
            for m in MATRIX {
                b.u32(m);
            }
            b.zeros(24).u32(mark_id + marks.is_some() as u32);
        });
        for (i, t) in tracks.iter().enumerate() {
            let l = long(i, t);
            b.boxed(b"trak", |b| {
                b.full(b"tkhd", 1, 3, |b| {
                    b.u64(made).u64(made).u32(t.id).u32(0).u64(l).zeros(8).u16(0).u16(0);
                    b.u16(if t.kind == Kind::Sound { 0x100 } else { 0 }).u16(0);
                    for m in MATRIX {
                        b.u32(m);
                    }
                    b.u32((t.width as u32) << 16).u32((t.height as u32) << 16);
                });
                b.boxed(b"edts", |b| {
                    b.full(b"elst", 1, 0, |b| {
                        b.u32(1).u64(l).u64(t.lead as u64).u16(1).u16(0);
                    });
                });
                if marks.is_some() {
                    b.boxed(b"tref", |b| {
                        b.boxed(b"chap", |b| {
                            b.u32(mark_id);
                        });
                    });
                }
                b.boxed(b"mdia", |b| {
                    b.full(b"mdhd", 1, 0, |b| {
                        // Language: not said.
                        b.u64(made).u64(made).u32(t.ticks).u64(if whole { t.length } else { 0 }).u16(0x55C4).u16(0);
                    });
                    b.full(b"hdlr", 0, 0, |b| {
                        let (k, n): (&[u8; 4], &[u8]) = if t.kind == Kind::Picture { (b"vide", b"Picture\0") } else { (b"soun", b"Sound\0") };
                        b.u32(0).bytes(k).zeros(12).bytes(n);
                    });
                    b.boxed(b"minf", |b| {
                        match t.kind {
                            Kind::Picture => b.full(b"vmhd", 0, 1, |b| {
                                b.zeros(8);
                            }),
                            Kind::Sound => b.full(b"smhd", 0, 0, |b| {
                                b.zeros(4);
                            }),
                        };
                        b.boxed(b"dinf", |b| {
                            b.full(b"dref", 0, 0, |b| {
                                b.u32(1).full(b"url ", 0, 1, |_| {});
                            });
                        });
                        b.boxed(b"stbl", |b| samples(b, t, whole));
                    });
                });
            });
        }
        if let Some(m) = marks {
            m.track(b, mark_id, made);
            m.list(b);
        }
        if !whole {
            b.boxed(b"mvex", |b| {
                for t in tracks {
                    b.full(b"trex", 0, 0, |b| {
                        b.u32(t.id).u32(1).u32(0).u32(0).u32(0);
                    });
                }
            });
        }
    });
    b.0
}

fn samples(b: &mut B, t: &Track, whole: bool) {
    b.full(b"stsd", 0, 0, |b| {
        b.u32(1).bytes(&t.entry);
    });
    if !whole {
        b.full(b"stts", 0, 0, |b| {
            b.u32(0);
        });
        b.full(b"stsc", 0, 0, |b| {
            b.u32(0);
        });
        b.full(b"stsz", 0, 0, |b| {
            b.u32(0).u32(0);
        });
        b.full(b"stco", 0, 0, |b| {
            b.u32(0);
        });
        return;
    }
    b.full(b"stts", 0, 0, |b| {
        b.u32(t.lasts.len() as u32);
        for (n, l) in &t.lasts {
            b.u32(*n).u32(*l);
        }
    });
    if t.kind == Kind::Picture {
        b.full(b"stss", 0, 0, |b| {
            b.u32(t.keys.len() as u32);
            for k in &t.keys {
                b.u32(*k);
            }
        });
    }
    b.full(b"stsc", 0, 0, |b| {
        let mut groups: Vec<(u32, u32)> = vec![];
        for (i, (_, n)) in t.runs.iter().enumerate() {
            if groups.last().is_none_or(|g| g.1 != *n) {
                groups.push((i as u32 + 1, *n));
            }
        }
        b.u32(groups.len() as u32);
        for (first, n) in groups {
            b.u32(first).u32(n).u32(1);
        }
    });
    b.full(b"stsz", 0, 0, |b| {
        b.u32(0).u32(t.sizes.len() as u32);
        for s in &t.sizes {
            b.u32(*s);
        }
    });
    b.full(b"co64", 0, 0, |b| {
        b.u32(t.runs.len() as u32);
        for (at, _) in &t.runs {
            b.u64(*at);
        }
    });
}

// ---- writing ------------------------------------------------------------------------------------------------

/// What waits in memory to be written as the next piece.
#[derive(Default)]
struct Waiting {
    data: Vec<u8>,
    /// Size, how long it lasts, and whether it stands on its own.
    each: Vec<(u32, u32, bool)>,
}

pub struct Movie<W> {
    out: W,
    /// Everything before this place is whole.
    good: u64,
    tracks: Vec<Track>,
    waiting: [Waiting; 2],
    /// The newest picture. How long it lasts is only known when the next one comes.
    held: Option<(u64, bool, Vec<u8>)>,
    made: u64,
    pieces: u32,
    failed: bool,
    /// Moments the person marked, in ticks, and how many of them are in the file already.
    marks: Vec<(u64, String)>,
    noted: usize,
}

/// `made`: seconds since 1904, as MP4 counts them.
pub fn made(unix_seconds: i64) -> u64 {
    (unix_seconds + 2_082_844_800).max(0) as u64
}

impl<W: Write + Seek> Movie<W> {
    pub fn new(mut out: W, p: &Picture, s: Option<&Sound>, made: u64) -> io::Result<Movie<W>> {
        let mut tracks = vec![Track::new(Kind::Picture, 1, TICKS, p.width, p.height, picture_entry(p), 0)];
        if let Some(s) = s {
            tracks.push(Track::new(Kind::Sound, 2, s.rate, 0, 0, sound_entry(s), s.lead));
        }
        let mut b = B::default();
        b.boxed(b"ftyp", |b| {
            b.bytes(b"mp42").u32(1).bytes(b"mp42isomiso5").bytes(if p.codec == Codec::H264 { b"avc1" } else { b"hvc1" });
        });
        debug_assert_eq!(b.0.len() as u64, COVER_AT);
        b.u32(16).bytes(b"free").u64(0);
        b.bytes(&index(&tracks, false, made, None, None));
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&b.0)?;
        out.flush()?;
        Ok(Movie { out, good: b.0.len() as u64, tracks, waiting: Default::default(), held: None, made, pieces: 0, failed: false, marks: vec![], noted: 0 })
    }

    /// Bytes that are safely in the file, plus those about to be.
    pub fn size(&self) -> u64 {
        self.good + self.waiting.iter().map(|w| w.data.len() as u64).sum::<u64>()
    }

    /// One coded picture. `at` is in ticks and must grow from one to the next; the first counts as 0.
    pub fn picture(&mut self, at: u64, key: bool, data: Vec<u8>) -> io::Result<()> {
        let at = if self.tracks[0].sizes.is_empty() && self.waiting[0].each.is_empty() && self.held.is_none() { 0 } else { at };
        if let Some((was, k, d)) = self.held.take() {
            if at <= was {
                // Never two at one moment: keep the older one, since later pictures may build on it.
                self.held = Some((was, k, d));
                return Ok(());
            }
            self.wait_picture(at - was, k, d);
        }
        self.held = Some((at, key, data));
        let long: u64 = self.waiting[0].each.iter().map(|e| e.1 as u64).sum();
        if long >= PIECE_TICKS || self.waiting.iter().map(|w| w.data.len()).sum::<usize>() >= PIECE_BYTES {
            self.piece()?;
        }
        Ok(())
    }

    fn wait_picture(&mut self, lasts: u64, key: bool, data: Vec<u8>) {
        let w = &mut self.waiting[0];
        w.each.push((data.len() as u32, lasts.min(u32::MAX as u64) as u32, key));
        w.data.extend_from_slice(&data);
    }

    /// One packet of coded sound. Each holds the same number of samples.
    pub fn sound(&mut self, data: &[u8]) {
        if self.tracks.len() > 1 {
            let w = &mut self.waiting[1];
            w.each.push((data.len() as u32, AAC_FRAME, true));
            w.data.extend_from_slice(data);
        }
    }

    /// Marks a moment, in ticks. It becomes a chapter of the finished recording.
    pub fn mark(&mut self, at: u64, name: &str) {
        self.marks.push((at, name.chars().take(60).collect()));
    }

    /// Writes what waits. After a failure nothing more is written, and what was good stays good.
    pub fn piece(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("an earlier write failed"));
        }
        if self.waiting.iter().all(|w| w.each.is_empty()) {
            return Ok(());
        }
        let mut b = B::default();
        self.pieces += 1;
        let mut offsets_at = vec![];
        b.boxed(b"moof", |b| {
            b.full(b"mfhd", 0, 0, |b| {
                b.u32(self.pieces);
            });
            for (t, w) in self.tracks.iter().zip(&self.waiting).filter(|(_, w)| !w.each.is_empty()) {
                b.boxed(b"traf", |b| {
                    b.full(b"tfhd", 0, 0x02_0000, |b| {
                        b.u32(t.id);
                    });
                    b.full(b"tfdt", 1, 0, |b| {
                        b.u64(t.length);
                    });
                    // Where the data starts, then for each: how long, how big, whether it stands on its own.
                    b.full(b"trun", 0, 0x701, |b| {
                        b.u32(w.each.len() as u32);
                        offsets_at.push(b.0.len());
                        b.u32(0);
                        for (size, lasts, key) in &w.each {
                            b.u32(*lasts).u32(*size).u32(if *key { 0x0200_0000 } else { 0x0101_0000 });
                        }
                    });
                });
            }
        });
        let head = b.0.len();
        let data: usize = self.waiting.iter().map(|w| w.data.len()).sum();
        b.u32(data as u32 + 8).bytes(b"mdat");
        let mut from = head + 8;
        let mut runs = vec![];
        let mut o = offsets_at.into_iter();
        for (i, w) in self.waiting.iter().enumerate().filter(|(_, w)| !w.each.is_empty()) {
            let at = o.next().unwrap();
            b.0[at..at + 4].copy_from_slice(&(from as u32).to_be_bytes());
            runs.push((i, self.good + from as u64, w.each.len() as u32));
            from += w.data.len();
        }
        // Players pass over these. They are there for `mend`.
        let mut notes = B::default();
        for (at, name) in &self.marks[self.noted..] {
            notes.boxed(b"free", |b| {
                b.bytes(MARK).u64(*at).bytes(name.as_bytes());
            });
        }
        let wrote = (|| {
            self.out.seek(SeekFrom::Start(self.good))?;
            self.out.write_all(&b.0)?;
            for w in &self.waiting {
                self.out.write_all(&w.data)?;
            }
            self.out.write_all(&notes.0)?;
            self.out.flush()
        })();
        if let Err(e) = wrote {
            self.failed = true;
            return Err(e);
        }
        self.good += (b.0.len() + data + notes.0.len()) as u64;
        self.noted = self.marks.len();
        for (i, at, n) in runs {
            self.tracks[i].runs.push((at, n));
        }
        for (t, w) in self.tracks.iter_mut().zip(&mut self.waiting) {
            for (size, lasts, key) in w.each.drain(..) {
                t.add(size, lasts, key);
            }
            w.data.clear();
            // A burst should not keep its memory for hours.
            w.data.shrink_to(1 << 20);
        }
        Ok(())
    }

    pub fn into_inner(self) -> W {
        self.out
    }
    pub fn file(&mut self) -> &mut W {
        &mut self.out
    }
}

/// A file whose end can be cut off.
pub trait Cut {
    fn cut(&mut self, at: u64) -> io::Result<()>;
    /// Makes sure what was written is on the disk itself.
    fn settle(&mut self) -> io::Result<()>;
}
impl Cut for std::fs::File {
    fn cut(&mut self, at: u64) -> io::Result<()> {
        self.set_len(at)
    }
    fn settle(&mut self) -> io::Result<()> {
        self.sync_all()
    }
}
impl Cut for io::Cursor<Vec<u8>> {
    fn cut(&mut self, at: u64) -> io::Result<()> {
        self.get_mut().truncate(at as usize);
        Ok(())
    }
    fn settle(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<W: Write + Seek + Cut> Movie<W> {
    /// Ends the recording at `end` ticks. `heard`: how many samples of real sound there were.
    pub fn finish(mut self, end: u64, heard: Option<u64>) -> io::Result<(W, f64)> {
        if let Some((was, k, d)) = self.held.take() {
            self.wait_picture(end.saturating_sub(was).max(1), k, d);
        }
        // A write that fails here still leaves everything before it, which the index below then covers.
        let last = self.piece();
        let plays = heard.map(|h| [u64::MAX, h]);
        let long = close(&mut self.out, &self.tracks, self.good, self.made, plays.as_ref().map(|p| &p[..self.tracks.len()]), &self.marks)?;
        match last {
            Err(e) if !self.failed => Err(e),
            _ => Ok((self.out, long)),
        }
    }
}

/// Adds the index at the end and turns the pieces into the data of an ordinary file.
fn close<W: Write + Seek + Cut>(out: &mut W, tracks: &[Track], mut good: u64, made: u64, plays: Option<&[u64]>, marks: &[(u64, String)]) -> io::Result<f64> {
    if tracks[0].sizes.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no picture in it"));
    }
    out.cut(good)?;
    let marks = Chapters::new(marks, tracks[0].length).map(|mut m| {
        m.at = good;
        m
    });
    let texts = marks.as_ref().map(|m| m.texts()).unwrap_or_default();
    out.seek(SeekFrom::Start(good))?;
    out.write_all(&texts)?;
    good += texts.len() as u64;
    let used: Vec<usize> = (0..tracks.len()).filter(|i| !tracks[*i].sizes.is_empty()).collect();
    // A track nothing ever came for is left out: some players stumble over an empty one.
    let i = if used.len() == tracks.len() { index(tracks, true, made, plays, marks.as_ref()) } else { index(&tracks[..1], true, made, plays.map(|p| &p[..1]), marks.as_ref()) };
    out.write_all(&i)?;
    out.flush()?;
    out.settle()?;
    // Until this last small write, the file is still the kind that plays piece by piece.
    let mut b = B::default();
    b.u32(1).bytes(b"mdat").u64(good - COVER_AT);
    out.seek(SeekFrom::Start(COVER_AT))?;
    out.write_all(&b.0)?;
    out.flush()?;
    out.settle()?;
    Ok(tracks[0].length as f64 / TICKS as f64)
}

// ---- mending ------------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum Mended {
    /// It was whole already.
    Fine,
    /// Seconds of recording that were saved, and bytes of a half-written end that were cut off.
    Saved { seconds: f64, lost: u64 },
}

struct Eye<'a>(&'a [u8]);
impl<'a> Eye<'a> {
    fn n(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u32(&mut self) -> Option<u32> {
        self.n(4).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
    }
    fn u64(&mut self) -> Option<u64> {
        self.n(8).map(|b| u64::from_be_bytes(b.try_into().unwrap()))
    }
    fn next(&mut self) -> Option<([u8; 4], &'a [u8])> {
        let size = self.u32()? as usize;
        let kind = self.n(4)?.try_into().ok()?;
        Some((kind, self.n(size.checked_sub(8)?)?))
    }
}
/// The first box along this path of names.
fn find<'a>(mut b: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    for want in path {
        let mut e = Eye(b);
        b = loop {
            let (k, inside) = e.next()?;
            if &k == *want {
                break inside;
            }
        };
    }
    Some(b)
}

fn read_track(trak: &[u8]) -> Option<Track> {
    let kind = match find(trak, &[b"mdia", b"hdlr"])?.get(8..12)? {
        b"vide" => Kind::Picture,
        b"soun" => Kind::Sound,
        _ => return None,
    };
    let head = find(trak, &[b"tkhd"])?;
    let id = u32::from_be_bytes(head.get(20..24)?.try_into().ok()?);
    let n = head.len();
    let side = |at: usize| Some(u16::from_be_bytes(head.get(at..at + 2)?.try_into().ok()?));
    let ticks = u32::from_be_bytes(find(trak, &[b"mdia", b"mdhd"])?.get(20..24)?.try_into().ok()?);
    let lead = find(trak, &[b"edts", b"elst"])?.get(16..24).map(|b| u64::from_be_bytes(b.try_into().unwrap()))? as u32;
    let entry = find(trak, &[b"mdia", b"minf", b"stbl", b"stsd"])?.get(8..)?.to_vec();
    (ticks > 0).then(|| Track::new(kind, id, ticks, side(n - 8).unwrap_or(0), side(n - 4).unwrap_or(0), entry, lead))
}

/// Reads one piece's list into the tracks. `None` when it makes no sense.
fn read_piece(moof: &[u8], at: u64, data_end: u64, tracks: &mut [Track]) -> Option<()> {
    let mut e = Eye(moof);
    let mut found = vec![];
    while !e.0.is_empty() {
        let (k, b) = e.next()?;
        if &k != b"traf" {
            continue;
        }
        let id = u32::from_be_bytes(find(b, &[b"tfhd"])?.get(4..8)?.try_into().ok()?);
        let mut r = Eye(find(b, &[b"trun"])?);
        if r.u32()? != 0x701 {
            return None;
        }
        let n = r.u32()?;
        let from = at + r.u32()? as u64;
        let mut each = Vec::with_capacity(n.min(100_000) as usize);
        let mut end = from;
        for _ in 0..n {
            let (lasts, size, flags) = (r.u32()?, r.u32()?, r.u32()?);
            end += size as u64;
            each.push((size, lasts, flags & 0x0001_0000 == 0));
        }
        if end > data_end {
            return None;
        }
        found.push((tracks.iter().position(|t| t.id == id)?, from, each));
    }
    for (i, from, each) in found {
        tracks[i].runs.push((from, each.len() as u32));
        for (size, lasts, key) in each {
            tracks[i].add(size, lasts, key);
        }
    }
    Some(())
}

/// Makes an ordinary file of a recording that was cut off, by whatever.
pub fn mend<F: Read + Write + Seek + Cut>(f: &mut F) -> io::Result<Mended> {
    let bad = |w: &str| io::Error::new(io::ErrorKind::InvalidData, w.to_string());
    let len = f.seek(SeekFrom::End(0))?;
    let head = |f: &mut F, at: u64| -> io::Result<Option<(u64, [u8; 4])>> {
        if at + 8 > len {
            return Ok(None);
        }
        let mut h = [0u8; 8];
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut h)?;
        let size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        Ok((size >= 8 && at + size <= len).then(|| (size, h[4..].try_into().unwrap())))
    };
    let mut cover = [0u8; 8];
    if len < COVER_AT + 16 {
        return Err(bad("too short to hold anything"));
    }
    f.seek(SeekFrom::Start(COVER_AT))?;
    f.read_exact(&mut cover)?;
    if &cover == b"\0\0\0\x01mdat" {
        return Ok(Mended::Fine);
    }
    if &cover != b"\0\0\0\x10free" {
        return Err(bad("not one of Myna's"));
    }
    let mut at = COVER_AT + 16;
    let Some((size, kind)) = head(f, at)? else { return Err(bad("nothing recorded yet")) };
    if &kind != b"moov" || size > 1 << 20 {
        return Err(bad("no track list"));
    }
    let mut m = vec![0; size as usize];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut m)?;
    let made = find(&m, &[b"moov", b"mvhd"]).and_then(|b| b.get(4..12)).map_or(0, |b| u64::from_be_bytes(b.try_into().unwrap()));
    let mut tracks = vec![];
    let mut e = Eye(&m[8..]);
    while let Some((k, b)) = e.next() {
        if &k == b"trak" {
            tracks.push(read_track(b).ok_or_else(|| bad("a track makes no sense"))?);
        }
    }
    if tracks.first().is_none_or(|t| t.kind != Kind::Picture) {
        return Err(bad("no picture track"));
    }
    at += size;
    let mut good = at;
    let mut marks = vec![];
    while let Some((size, kind)) = head(f, at)? {
        if &kind == b"free" && (24..1024).contains(&size) {
            let mut m = vec![0; size as usize - 8];
            f.seek(SeekFrom::Start(at + 8))?;
            f.read_exact(&mut m)?;
            let Some(m) = m.strip_prefix(MARK) else { break };
            marks.push((u64::from_be_bytes(m[..8].try_into().unwrap()), String::from_utf8_lossy(&m[8..]).to_string()));
            at += size;
            good = at;
            continue;
        }
        if &kind != b"moof" || size > 64 << 20 {
            break;
        }
        let Some((data, b"mdat")) = head(f, at + size)?.as_ref().map(|(s, k)| (*s, k)) else { break };
        let mut m = vec![0; size as usize - 8];
        f.seek(SeekFrom::Start(at + 8))?;
        f.read_exact(&mut m)?;
        if read_piece(&m, at, at + size + data, &mut tracks).is_none() {
            break;
        }
        at += size + data;
        good = at;
    }
    let seconds = close(f, &tracks, good, made, None, &marks)?;
    Ok(Mended::Saved { seconds, lost: len - good })
}

// ---- finished files -----------------------------------------------------------------------------------------

/// Where the index of a finished recording begins, and how long it is.
fn index_of<F: Read + Seek>(f: &mut F) -> io::Result<(u64, u64)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not one of Myna's finished recordings");
    let len = f.seek(SeekFrom::End(0))?;
    let mut h = [0u8; 16];
    if len < COVER_AT + 32 {
        return Err(bad());
    }
    f.seek(SeekFrom::Start(COVER_AT))?;
    f.read_exact(&mut h)?;
    if &h[..8] != b"\0\0\0\x01mdat" {
        return Err(bad());
    }
    let at = COVER_AT.checked_add(u64::from_be_bytes(h[8..].try_into().unwrap())).filter(|a| a + 8 <= len).ok_or_else(bad)?;
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut h[..8])?;
    let size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
    if &h[4..8] != b"moov" || size < 8 || at + size > len {
        return Err(bad());
    }
    Ok((at + 8, size - 8))
}

/// How many seconds a finished recording plays. Reads only a few bytes, whatever its size.
pub fn seconds<F: Read + Seek>(f: &mut F) -> io::Result<f64> {
    index_of(f)?;
    let mut h = [0u8; 44];
    f.read_exact(&mut h)?;
    let mut e = Eye(&h[28..]);
    let (scale, long) = (e.u32().unwrap_or(0), e.u64().unwrap_or(0));
    if &h[4..8] != b"mvhd" || h[8] != 1 || scale == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(long as f64 / scale as f64)
}

/// The whole index of a finished recording: where it begins, and what is in it.
fn read_index<F: Read + Seek>(f: &mut F) -> io::Result<(u64, Vec<u8>)> {
    let (at, size) = index_of(f)?;
    if size > 1 << 30 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "an index of that size"));
    }
    let mut m = vec![0; size as usize];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut m)?;
    Ok((at - 8, m))
}
fn made_in(m: &[u8]) -> u64 {
    find(m, &[b"mvhd"]).and_then(|b| b.get(4..12)).map_or(0, |b| u64::from_be_bytes(b.try_into().unwrap()))
}

/// When a finished recording began, in seconds since 1970, and how many seconds it plays.
pub fn when<F: Read + Seek>(f: &mut F) -> io::Result<(i64, f64)> {
    let long = seconds(f)?;
    let (at, _) = index_of(f)?;
    let mut h = [0u8; 20];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut h)?;
    Ok((u64::from_be_bytes(h[12..].try_into().unwrap()) as i64 - 2_082_844_800, long))
}

/// When any MP4, M4A, MOV or 3GP says it was made, in seconds since 1970. Phones write the start or the end of a
/// recording there.
pub fn stamp<F: Read + Seek>(f: &mut F) -> Option<i64> {
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let mut at = 0u64;
    for _ in 0..64 {
        let mut h = [0u8; 16];
        if at + 16 > len {
            return None;
        }
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut h).ok()?;
        let (size, head) = match u32::from_be_bytes(h[..4].try_into().ok()?) as u64 {
            1 => (u64::from_be_bytes(h[8..].try_into().ok()?), 16),
            0 => (len - at, 8),
            n => (n, 8),
        };
        if size < head || at == 0 && &h[4..8] != b"ftyp" && &h[4..8] != b"moov" && &h[4..8] != b"wide" {
            return None;
        }
        if &h[4..8] == b"moov" {
            // The first box in it, and the times are the first thing there.
            let mut b = [0u8; 20];
            f.seek(SeekFrom::Start(at + head)).ok()?;
            f.read_exact(&mut b).ok()?;
            let t = if b[8] == 1 { u64::from_be_bytes(b[12..].try_into().ok()?) as i64 } else { u32::from_be_bytes(b[12..16].try_into().ok()?) as i64 };
            // Many recorders leave it at nothing, or at the first day there is.
            return Some(t - 2_082_844_800).filter(|t| &b[4..8] == b"mvhd" && *t > 1_400_000_000);
        }
        at = at.checked_add(size)?;
    }
    None
}

/// A copy of a finished recording that gets other sound. Its pictures and marks stay as they are, byte for byte:
/// the new sound is added at the end, and only the index is written anew.
pub struct Resound<F> {
    f: F,
    tracks: [Track; 2],
    made: u64,
    marks: Vec<(u64, String)>,
    /// The end of what is whole.
    good: u64,
    waiting: Waiting,
}

impl<F: Read + Write + Seek + Cut> Resound<F> {
    pub fn new(mut f: F, s: &Sound) -> io::Result<Resound<F>> {
        let bad = |w: &str| io::Error::new(io::ErrorKind::InvalidData, w.to_string());
        let (good, m) = read_index(&mut f)?;
        let traks: Vec<&[u8]> = {
            let mut e = Eye(&m);
            std::iter::from_fn(|| e.next()).filter(|(k, _)| k == b"trak").map(|x| x.1).collect()
        };
        let (mut picture, trak) = traks.iter().find_map(|b| read_track(b).filter(|t| t.kind == Kind::Picture).map(|t| (t, *b))).ok_or_else(|| bad("there is no picture in it"))?;
        fill_track(&mut picture, trak).ok_or_else(|| bad("its list of pictures makes no sense"))?;
        picture.keys = find(trak, &[b"mdia", b"minf", b"stbl", b"stss"]).and_then(|b| b.get(4..)).map(|b| {
            let mut e = Eye(b);
            let n = e.u32().unwrap_or(0);
            (0..n).map_while(|_| e.u32()).collect()
        }).ok_or_else(|| bad("no list of whole pictures"))?;
        picture.id = 1;
        let marks = traks.iter().find_map(|b| read_marks(&mut f, b)).unwrap_or_default();
        let sound = Track::new(Kind::Sound, 2, s.rate, 0, 0, sound_entry(s), s.lead);
        Ok(Resound { f, tracks: [picture, sound], made: made_in(&m), marks, good, waiting: Waiting::default() })
    }

    /// One packet of coded sound.
    pub fn sound(&mut self, data: &[u8]) -> io::Result<()> {
        self.waiting.each.push((data.len() as u32, AAC_FRAME, true));
        self.waiting.data.extend_from_slice(data);
        if self.waiting.data.len() >= 1 << 20 { self.write() } else { Ok(()) }
    }
    fn write(&mut self) -> io::Result<()> {
        let w = &mut self.waiting;
        if w.each.is_empty() {
            return Ok(());
        }
        self.f.seek(SeekFrom::Start(self.good))?;
        self.f.write_all(&w.data)?;
        self.tracks[1].runs.push((self.good, w.each.len() as u32));
        self.good += w.data.len() as u64;
        for (size, lasts, key) in w.each.drain(..) {
            self.tracks[1].add(size, lasts, key);
        }
        w.data.clear();
        Ok(())
    }
    /// How many samples of sound the pictures last.
    pub fn samples(&self) -> u64 {
        (self.tracks[0].length as u128 * self.tracks[1].ticks as u128 / TICKS as u128) as u64
    }
    /// `heard`: how many samples of real sound there were.
    pub fn finish(mut self, heard: u64) -> io::Result<f64> {
        self.write()?;
        close(&mut self.f, &self.tracks, self.good, self.made, Some(&[u64::MAX, heard]), &self.marks)
    }
}

/// The marked moments in a finished recording, as they were given.
fn read_marks<F: Read + Seek>(f: &mut F, trak: &[u8]) -> Option<Vec<(u64, String)>> {
    if find(trak, &[b"mdia", b"hdlr"])?.get(8..12)? != b"text" {
        return None;
    }
    let list = |k: &[u8; 4]| find(trak, &[b"mdia", b"minf", b"stbl", k]).and_then(|b| b.get(4..)).map(Eye);
    let (mut lasts, mut sizes, mut at) = (list(b"stts")?, list(b"stsz")?, list(b"co64")?);
    let mut starts = vec![0u64];
    for _ in 0..lasts.u32()?.min(10_000) {
        for _ in 0..lasts.u32()?.min(10_000) {
            starts.push(starts.last()? + Eye(lasts.0).u32()? as u64);
        }
        lasts.u32()?;
    }
    sizes.u32()?;
    let sizes: Vec<u32> = (0..sizes.u32()?.min(10_000)).map_while(|_| sizes.u32()).collect();
    at.u32()?;
    f.seek(SeekFrom::Start(at.u64()?)).ok()?;
    let mut all = vec![];
    for (ms, size) in starts.into_iter().zip(sizes) {
        let mut b = vec![0u8; size.min(4096) as usize];
        f.read_exact(&mut b).ok()?;
        let n = u16::from_be_bytes(b.get(..2)?.try_into().ok()?) as usize;
        let name = String::from_utf8_lossy(b.get(2..2 + n)?).to_string();
        // The one that players want at the very beginning is put in anew.
        if ms > 0 || name != "Beginning" {
            all.push((ms * TICKS as u64 / 1000, name));
        }
    }
    Some(all)
}

/// Copies the sound out of a finished recording into an M4A of its own, as it is, so nothing is lost and it
/// takes a moment. Gives back how many seconds it plays.
pub fn sound_only<F: Read + Seek, W: Write>(f: &mut F, out: &mut W) -> io::Result<f64> {
    let bad = |w: &str| io::Error::new(io::ErrorKind::InvalidData, w.to_string());
    let (_, m) = read_index(f)?;
    let made = made_in(&m);
    let mut e = Eye(&m);
    let found = std::iter::from_fn(|| e.next()).filter(|(k, _)| k == b"trak").find_map(|(_, b)| read_track(b).filter(|t| t.kind == Kind::Sound).map(|t| (t, b)));
    let (mut t, trak) = found.ok_or_else(|| bad("there is no sound in it"))?;
    let from = fill_track(&mut t, trak).ok_or_else(|| bad("its list of sound makes no sense"))?;
    // What it plays, in thousandths, back in samples.
    let ms = find(trak, &[b"edts", b"elst"]).and_then(|b| b.get(8..16)).map_or(0, |b| u64::from_be_bytes(b.try_into().unwrap()));
    let plays = [ms * t.ticks as u64 / 1000];
    t.id = 1;
    let mut b = B::default();
    b.boxed(b"ftyp", |b| {
        b.bytes(b"M4A ").u32(0).bytes(b"M4A mp42isomiso5");
    });
    // The index comes first here. Its size does not hang on the places in it, so it is worked out twice.
    let start = b.0.len() as u64 + index(std::slice::from_ref(&t), true, made, Some(&plays), None).len() as u64 + 16;
    let mut to = start;
    for (run, (_, bytes)) in t.runs.iter_mut().zip(&from) {
        run.0 = to;
        to += bytes;
    }
    b.bytes(&index(std::slice::from_ref(&t), true, made, Some(&plays), None));
    b.u32(1).bytes(b"mdat").u64(to - start + 16);
    out.write_all(&b.0)?;
    let mut buf = vec![];
    for (at, bytes) in from {
        buf.resize(bytes as usize, 0);
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut buf)?;
        out.write_all(&buf)?;
    }
    out.flush()?;
    Ok(ms as f64 / 1000.0)
}

/// Reads a finished track's lists. Gives back where each run lies in the file and how many bytes it has.
fn fill_track(t: &mut Track, trak: &[u8]) -> Option<Vec<(u64, u64)>> {
    let list = |k: &[u8; 4]| find(trak, &[b"mdia", b"minf", b"stbl", k]).and_then(|b| b.get(4..)).map(Eye);
    let mut e = list(b"stts")?;
    for _ in 0..e.u32()? {
        let (n, l) = (e.u32()?, e.u32()?);
        t.lasts.push((n, l));
        t.length += n as u64 * l as u64;
    }
    let mut e = list(b"stsz")?;
    let (same, n) = (e.u32()?, e.u32()?);
    if same != 0 || n as usize > e.0.len() / 4 {
        return None;
    }
    t.sizes = (0..n).map_while(|_| e.u32()).collect();
    let mut e = list(b"stsc")?;
    let groups: Vec<(u32, u32)> = (0..e.u32()?).map_while(|_| Some((e.u32()?, e.u32()?, e.u32()?))).map(|g| (g.0, g.1)).collect();
    let mut e = list(b"co64")?;
    let mut sizes = t.sizes.iter();
    let mut from = vec![];
    let (mut g, mut n) = (groups.iter().peekable(), 0);
    for i in 0..e.u32()? {
        while let Some((_, each)) = g.next_if(|g| g.0 <= i + 1) {
            n = *each;
        }
        let at = e.u64()?;
        let bytes: u64 = sizes.by_ref().take(n as usize).map(|s| *s as u64).sum();
        // A run is a couple of seconds of sound. Anything far bigger is not one of ours.
        if bytes > 64 << 20 {
            return None;
        }
        t.runs.push((at, n));
        from.push((at, bytes));
    }
    (sizes.next().is_none()).then_some(from)
}

/// Reads eight bytes as a number. Only for tests that look inside.
pub fn cover_of(file: &[u8]) -> (&[u8], u64) {
    let at = COVER_AT as usize;
    (&file[at + 4..at + 8], Eye(&file[at + 8..at + 16]).u64().unwrap_or(0))
}

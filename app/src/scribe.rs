//! Writes the recording to disk, on a thread of its own, so that a slow drive holds up nothing.
use crate::encode::Coded;
use crate::util::{log, now};
use myna_core::names::When;
use myna_core::pen::{plain_file, Pen, Told, World, Written};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

pub enum Msg {
    Picture(Coded),
    Sound(Vec<u8>),
    /// A moment to find again, and what to call it.
    Mark(u64, String),
    /// Everything onto the disk now: the Mac is about to sleep.
    Settle,
    End { at: u64, heard: u64 },
}

pub struct Scribe {
    pub tx: Sender<Msg>,
    pub told: Arc<Told>,
    thread: Option<JoinHandle<Written>>,
}

/// Where recordings go unless the person chose another folder.
pub fn usual_folder() -> PathBuf {
    crate::util::home().join("Movies/Myna")
}

/// Gives a finished file its name, or leaves it the one it has.
pub fn christen(p: &Path) -> PathBuf {
    myna_core::pen::christen(p).unwrap_or_else(|_| p.to_path_buf())
}

impl Scribe {
    pub fn new(folder: PathBuf, title: &str, app: &str, when: When, lead: u32, bits: u32, part: u32) -> std::io::Result<Scribe> {
        std::fs::create_dir_all(&folder)?;
        // Finds out now, not at the first picture, whether files can be made there.
        let probe = folder.join(format!(".myna-{}", std::process::id()));
        std::fs::File::create(&probe)?;
        let _ = std::fs::remove_file(&probe);
        let world = World { open: Box::new(plain_file), note: crate::recorder::note_file, log, now: || now() / 1000, other: usual_folder() };
        let mut p = Pen::new(world, folder, title, app, when, lead, bits, part);
        let told = p.told.clone();
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new().name("scribe".into()).spawn(move || {
            while let Ok(m) = rx.recv() {
                match m {
                    Msg::Picture(Coded::Picture { at, key, data, spec }) => p.picture(at, key, data, spec),
                    Msg::Picture(Coded::Failed(c)) => {
                        log(&format!("the encoder left out a picture: {c}"));
                        p.told.key_wanted.store(true, SeqCst);
                    }
                    Msg::Sound(s) => p.sound(s),
                    Msg::Mark(at, name) => p.mark(at, &name),
                    Msg::Settle => p.settle(),
                    Msg::End { at, heard } => {
                        p.end(at, Some(heard));
                        break;
                    }
                }
            }
            p.done()
        })?;
        Ok(Scribe { tx, told, thread: Some(thread) })
    }

    pub fn wait(mut self) -> Written {
        drop(self.tx);
        self.thread.take().and_then(|t| t.join().ok()).unwrap_or_default()
    }
}

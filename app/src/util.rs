//! Small shared pieces: the log, hopping between threads, folders.
use dispatch2::{DispatchQueue, DispatchTime};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into())
}
pub fn data_dir() -> PathBuf {
    home().join("Library/Application Support/Myna")
}
pub fn log_file() -> PathBuf {
    home().join("Library/Logs/Myna.log")
}

static LOG: Mutex<()> = Mutex::new(());

/// Notes what the app did, never what was recorded.
pub fn log(line: &str) {
    let _g = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let p = log_file();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::rename(&p, p.with_extension("old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let t = now();
        let _ = writeln!(f, "{}.{:03} {line}", t / 1000, t % 1000);
    }
}

/// The log file, open for adding to it.
pub fn log_handle() -> Option<std::fs::File> {
    std::fs::OpenOptions::new().create(true).append(true).open(log_file()).ok()
}

pub fn log_tail(n: usize) -> Vec<String> {
    let s = std::fs::read_to_string(log_file()).unwrap_or_default();
    let v: Vec<String> = s.lines().map(String::from).collect();
    v[v.len().saturating_sub(n)..].to_vec()
}

pub fn catch_panics_to_log() {
    std::panic::set_hook(Box::new(|i| {
        // The place only. A message could hold a window's title.
        let at = i.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        log(&format!("stopped short at {at}"));
    }));
}

/// Keeps a slip in one action from taking the whole app down.
pub fn guard<R>(what: &str, f: impl FnOnce() -> R) -> Option<R> {
    // An Objective-C error inside is caught too, by the inner call.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| objc2::exception::catch(std::panic::AssertUnwindSafe(f))));
    match r {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            let name = e.map(|e| format!("{e:?}")).unwrap_or_default();
            log(&format!("macOS refused something in {what}: {}", name.chars().take(400).collect::<String>()));
            None
        }
        Err(_) => {
            log(&format!("gave up on: {what}"));
            None
        }
    }
}

/// Carries a macOS object to another thread. Used only for objects handed over whole, never shared.
pub struct Carry<T>(pub T);
unsafe impl<T> Send for Carry<T> {}
impl<T> Carry<T> {
    pub fn take(self) -> T {
        self.0
    }
}

pub fn on_main(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        guard("main", f);
    });
}

pub fn on_main_after(ms: i64, f: impl FnOnce() + Send + 'static) {
    let when = DispatchTime::try_from(Duration::from_millis(ms.max(0) as u64)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        guard("main later", f);
    });
}

/// Slow work, off the main thread, a few at a time.
pub fn in_background(what: &'static str, f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(what.into())
        .spawn(move || {
            objc2::rc::autoreleasepool(|_| {
                guard(what, f);
            });
        })
        .map(|_| ())
        .unwrap_or_else(|_| log("no thread for background work"));
}

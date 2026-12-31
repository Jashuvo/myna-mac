//! Myna: records one app, its picture and its sound, from the Mac's menu bar.
#![allow(clippy::too_many_arguments)]

#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod av;
#[cfg(target_os = "macos")]
mod capture;
#[cfg(target_os = "macos")]
mod encode;
#[cfg(target_os = "macos")]
mod hide_hands;
#[cfg(target_os = "macos")]
mod check;
#[cfg(target_os = "macos")]
mod form;
#[cfg(target_os = "macos")]
mod guardian;
#[cfg(target_os = "macos")]
mod join;
#[cfg(target_os = "macos")]
mod kit;
#[cfg(target_os = "macos")]
mod login;
#[cfg(target_os = "macos")]
mod mic;
#[cfg(target_os = "macos")]
mod panel;
#[cfg(target_os = "macos")]
mod prefs;
#[cfg(target_os = "macos")]
mod setup;
#[cfg(target_os = "macos")]
mod stage;
#[cfg(target_os = "macos")]
mod recorder;
#[cfg(target_os = "macos")]
mod scribe;
#[cfg(target_os = "macos")]
mod sys;
#[cfg(target_os = "macos")]
mod tap;
#[cfg(target_os = "macos")]
mod util;
#[cfg(target_os = "macos")]
mod voice;
#[cfg(target_os = "macos")]
mod wave;
#[cfg(target_os = "macos")]
mod windows;

#[cfg(target_os = "macos")]
fn main() {
    util::catch_panics_to_log();
    let first = std::env::args().nth(1).unwrap_or_default();
    match first.as_str() {
        // The small copies: one that puts a window back after Myna is gone, and the check's test window.
        "--window-home" => {
            recorder::window_home();
            let left = util::data_dir().join("window-away").exists();
            std::process::exit(if left { 3 } else { 0 });
        }
        "--stage" => stage::run(),
        _ => {
            guardian::begin();
            app::run();
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Myna runs on macOS.");
}

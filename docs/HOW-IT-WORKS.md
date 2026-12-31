# How Myna is made

- `core/` holds everything that can be tested without a Mac: the film writer, the clock, which window to follow, sizes, names, settings.
- `app/` is the Mac side: AppKit, ScreenCaptureKit, VideoToolbox, AudioToolbox, Core Audio and Accessibility, through the [objc2](https://github.com/madsmtm/objc2) crates.
- `mic/` is the silent microphone, a small sound driver in C with a test that runs anywhere.

## The core

- `mp4.rs` writes the film in pieces of two seconds with an ordinary index at the end, so an unfinished one can be mended. `pen.rs` puts it on the disk and gives it its name.
- `clock.rs` keeps picture and sound together. `rate.rs` and `ring.rs` bring sound to the usual rate.
- `pick.rs` and `meet.rs` decide which window is the meeting. `hide.rs` moves a window out of sight and, whatever happens, back again.
- `join.rs` works out when a phone recording began and lines it up. `hear.rs` makes the softer copy of the sound that you hear.

## The Mac side

- `recorder.rs` conducts a recording. `capture.rs` takes the picture, `tap.rs` the sound, `encode.rs` packs both.
- `panel.rs` is what opens from the menu bar, `prefs.rs`, `setup.rs` and `check.rs` the settings, permissions and self-check.
- `guardian.rs` puts the window back and opens Myna again after a crash.

## How it records

- **Picture:** ScreenCaptureKit, for one window. A covered window is recorded whole. A minimized one stops drawing, so Myna moves windows to a corner of the screen instead.
- **Sound:** a Core Audio process tap for the app and its helpers. Browsers play from a helper that ScreenCaptureKit doesn't count as theirs. ScreenCaptureKit is the fallback.
- **Muting for you:** the tap is opened so that macOS keeps the app quiet. At a level in between, Myna plays the same sound itself, about 85 milliseconds later.

Myna uses one thing that Apple does not publish: two calls of the TCC framework, to ask whether it may hear other apps (`tap.rs`). They are looked up while it runs, and Myna goes on without them. An app with such calls can't go to the App Store.

## Learned on a real Mac (macOS 27.0.1)

- `contentTintColor` on a menu bar button comes out black, so the colours are in the pictures.
- macOS writes in black on a red button whatever tint it is given, so those words come as a picture.
- An app may show a tiny untitled window for a moment. Untitled windows beside titled ones are never followed.
- macOS may ask about once a month whether Myna may go on recording the screen.

## For testing

Open Myna from Applications while it already runs, and its panel comes as an ordinary window that stays. The log (`~/Library/Logs/Myna.log`) has a line for each minute of recording, with new pictures, memory and processor use.

## Icons

The drawings are in `art/`. To make the picture files again:

```sh
cargo build --release --manifest-path tools/iconr/Cargo.toml
mkdir -p build/icon
tools/iconr/target/release/iconr art/icon.svg build/icon 16 32 64 128 256 512 1024
python3 tools/icns.py packaging/AppIcon.icns build/icon
```

`menu.svg` (saved as `packaging/MenuIcon.png`), `SignOn.svg`, `SignWarn.svg` and `SignMark.svg` are made the same way, at size 36.

After changing a library, run `python3 tools/notices.py` to write the list of licences again.

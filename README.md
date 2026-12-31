![Myna: record one app, and nothing else on your screen](docs/pictures/banner.png)

# Myna

[![Tests](https://github.com/Jashuvo/myna-mac/actions/workflows/ci.yml/badge.svg)](https://github.com/Jashuvo/myna-mac/actions)
![macOS: 14 or later](https://img.shields.io/badge/macOS-14_or_later-black)
![Rust: Apple controls](https://img.shields.io/badge/Rust-Apple_controls-b7410e)
![Chips: Apple only](https://img.shields.io/badge/Chips-Apple_only-555)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)

[Screenshots](#screenshots) · [What it does](#what-it-does) · [Ask first](#ask-before-you-record) · [Status](#status) · [Build it](#build-it)

Records **one app** on your Mac, its picture and its sound, from the menu bar. The app can be behind other windows or out of sight, and you go on with your work. Recordings are ordinary MP4 films, and they stay on your Mac.

| Who it is for | What you get |
|---|---|
| You want to keep a webinar or a lesson | A film of that window only, without your other windows or notifications |
| You need quiet while it records | The app muted for you, with its sound still going into the film |
| You look for one moment later | Marks you set while recording, as chapters |

## How it works

```mermaid
flowchart LR
  A[Pick one app] --> B[Its window]
  A --> C[Its sound]
  B --> D[Encoder on your Mac]
  C --> D
  M[Marks you set] --> D
  D --> E["MP4 film in your Movies folder"]
```

## Screenshots

![Myna's panel four times: picking an app, recording, muted for the person, and in dark colours](docs/pictures/1-panel.png)

This is Myna's own panel on a Mac. The call, its people and the recording in it are made up: nothing was recorded for these pictures.

## What it does

- **One app only:** nothing else on your screen gets into the film.
- **Out of sight:** the window can be tucked away and is still recorded.
- **Meetings:** offers to record when one starts in Zoom, Teams, Webex, FaceTime or Google Meet, and stops when it is over.
- **Quiet for you:** mute the app you record for yourself only. The recording keeps its full sound.
- **A second sound:** add the sound of another app, or of a phone recording afterwards, lined up by itself.
- **Marks:** note a moment while you record, and find it later as a chapter.
- **Safe:** if something stops in the middle, the film up to there is kept and mended.
- **No microphone:** your own voice is never recorded.

| Shortcut | What it does |
|---|---|
| ⌃⌥⌘R | record, stop |
| ⌃⌥⌘P | pause |
| ⌃⌥⌘H | hide or show the window |
| ⌃⌥⌘M | mark this moment |
| ⌃⌥⌘S | mute the app for yourself |

## Ask before you record

Myna doesn't tell the others in a call that you are recording. In many places the law says that you need their consent, sometimes everybody's, and an employer can have rules of its own. Asking first is up to you.

## Status

Please read this before you rely on it.

- **1.5.0, the version here,** passes its 59 tests and builds with Apple's tools on macOS 27, and has made real recordings on one Mac with an Apple chip and macOS 27, the longest almost two hours. Its log shows that sound arrived in them, that muting for yourself was used, and that a second sound was added once. The silent microphone has not been checked.
- **1.0.0 to 1.1.1** ran on one Mac with an Apple chip and macOS 27. Picture and saving worked. The sound of a browser was missing, which 1.2.0 set out to fix.
- Recording a real Zoom meeting from start to end has not been checked.
- Only Apple chips so far.

Try it with something unimportant first.

## Build it

You need a Mac with an Apple chip and macOS 14 or later, Apple's Command Line Tools (`xcode-select --install`) and [Rust](https://rustup.rs). For the current look of macOS, use the tools for macOS 26 or later.

```sh
scripts/build-app.sh
```

Then drag `build/Myna.app` into **Applications** and open it. It shows which permissions it needs and why. macOS forgets them after every new build unless you sign with a certificate of your own: see [docs/SIGNING.md](docs/SIGNING.md).

To run the tests, on any system with ffmpeg: `cargo test -p myna-core`

## Take it off again

If you put in the silent microphone, press **Remove** beside it in **Set Up and Check** first. Then quit Myna, move the app to the Trash, and delete `~/Library/Application Support/Myna` and `~/Library/Logs/Myna.log`. Your recordings stay in **Movies > Myna**.

## More

- [docs/HOW-IT-WORKS.md](docs/HOW-IT-WORKS.md): how the code is laid out, and what was learned on the way
- [CONTRIBUTING.md](CONTRIBUTING.md), [CHANGELOG.md](CHANGELOG.md), [SECURITY.md](SECURITY.md)
- Licence: [MIT](LICENSE). The libraries it uses: [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)

Written with Claude, Anthropic's AI assistant.

Myna is not made or endorsed by Apple, Zoom, WhatsApp or any other app it can record.

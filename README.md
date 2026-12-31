# Myna

<img src="docs/icon.png" width="96" alt="Myna's icon">

Records **one app** on your Mac, its picture and its sound, from the menu bar. The app can be behind other windows or out of sight, and you go on with your work.

Written in Rust on Apple's own frameworks. Recordings are ordinary MP4 films, and they stay on your Mac.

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

- **1.5.0, the version here,** passes its 59 tests and builds with Apple's tools on macOS 27, but nobody has opened it on a real Mac yet. Not tried, therefore: muting for yourself, adding a second sound and the silent microphone.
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

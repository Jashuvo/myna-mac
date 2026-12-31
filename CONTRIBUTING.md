# Helping with Myna

Bug reports and small fixes are welcome. For something larger, please open an issue first, so nobody builds what then doesn't fit.

## Reporting a bug

Say which macOS version and which kind of Mac, what you did, and what happened. **Set Up and Check > Run Check > Copy Report** gives a report without recordings or window titles. Read it before you post it.

## Changing the code

- Rules and decisions belong in `core/`, where they can be tested on any computer. `app/` only carries them out on a Mac.
- Run `cargo test -p myna-core` before you send a change. It needs `ffmpeg` and `ffprobe`, which look at the films the tests write.
- Say in the pull request whether you ran the app on a real Mac, and on which macOS.
- Keep words on the screen short and plain.
- Never add a key, a certificate, a recording or anything from your own Mac.

By sending a change you agree that it is published under this project's licence (see `LICENSE`).

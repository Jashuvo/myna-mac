# Security

If you find a way Myna could harm somebody, please don't open a public issue. Use **Security > Report a vulnerability** on this project's GitHub page, which only the maintainer can read.

Good to know:

- Recordings stay on your Mac, in **Movies > Myna** or a folder you choose. They are ordinary films and are **not** encrypted. Myna goes online for nothing.
- Myna never uses a real microphone.
- To put the silent microphone in or take it out, macOS asks for an administrator's password. Myna never sees it. The driver goes to `/Library/Audio/Plug-Ins/HAL/MynaMic.driver`.
- The log (`~/Library/Logs/Myna.log`) holds times, sizes and names of apps, but nothing that was recorded.

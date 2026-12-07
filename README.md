# Melora

Melora is a small native Windows music player that places a compact playback bar over the taskbar. It searches and streams tracks through YouTube Music without requiring a Google account. Playback is standalone; Melora does not inspect or control audio from other apps.

## Features

- Compact artwork and previous, play/pause, and next controls on the taskbar.
- A flyout with larger artwork, track progress and seeking, transport controls, and song search.
- Debounced live search results with artwork, a compact volume slider with a live speaker/mute icon, and polished shuffle and repeat controls.
- Artwork-derived accent colors, subtle player/search animations, and a Melora logo placeholder when idle.
- A lightweight settings dashboard with a GitHub release update check.
- AAC audio decoding and Windows shared-mode audio output.
- WinHTTP networking, Windows taskbar geometry, DPI-aware placement, and light/dark system colors.
- A rounded settings dashboard for startup behavior, media keys, and progress updates.
- Smooth progress refreshes, rounded transport buttons, and hover/pressed feedback.

Melora currently targets the primary Windows taskbar. It detects its edge and dimensions and supports left, right, top, and bottom placement. Windows taskbar internals and third-party replacements are not a stable public API, so compatibility with modified taskbars can vary.

## Download

Install Melora with the latest [Melora Setup release](https://github.com/Sharon-ctl/Melora-Desk/releases/latest). The per-machine installer adds a Start menu shortcut, offers a desktop shortcut, and enables launch at sign-in by default. It bundles the Microsoft Visual C++ x86 and x64 redistributables so a separate runtime download is not needed. Setup requests administrator access to install those shared runtimes.

The release also includes a portable `Melora.exe`. Every push to `main` and every pull request runs the **Build Melora** workflow; its `Melora-Windows-x64` artifact includes both the installer and portable executable. Pushing a version tag such as `v0.2.0` creates a versioned GitHub Release.

## Run

After setup, Melora starts with Windows by default. Click the taskbar bar or artwork to open the player. Enter a song or artist in **Search songs**, press Enter, then choose a result. Right-click the bar and choose **Settings** to change startup, media-key, and smooth-progress behavior. The same menu includes **Start with Windows** and **Quit Melora**.

Melora uses YouTube Music's unauthenticated web interface. YouTube can change that interface or restrict requests, so search or playback may stop working until Melora is updated. Availability also depends on the track and region.

## Build from source

Requirements:

- Rust stable (the project MSRV is 1.80).
- Windows 10 or 11 with the Windows SDK and MSVC build tools for a local Windows build.

Build on Windows:

```powershell
cargo build --release --locked
```

The executable is written to `target\release\Melora.exe`. The installer is built by GitHub Actions with Inno Setup. The `cargo test --release --lib --tests --locked` command runs the portable unit and mock-transport tests. The live YouTube Music canary is intentionally separate and is run by `.github/workflows/canary.yml`.

## License

MIT. See [LICENSE](LICENSE).

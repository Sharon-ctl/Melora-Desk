# Melora

Melora is a small native Windows music player that places a compact playback bar over the taskbar. It searches and streams tracks through YouTube Music without requiring a Google account. Playback is standalone; Melora does not inspect or control audio from other apps.

## Features

- Compact artwork and previous, play/pause, and next controls on the taskbar.
- A flyout with larger artwork, track progress and seeking, transport controls, and song search.
- AAC audio decoding and Windows shared-mode audio output.
- WinHTTP networking, Windows taskbar geometry, DPI-aware placement, and light/dark system colors.
- Optional media-key controls and a Start with Windows option in the bar's context menu.

Melora currently targets the primary Windows taskbar. It detects its edge and dimensions and supports left, right, top, and bottom placement. Windows taskbar internals and third-party replacements are not a stable public API, so compatibility with modified taskbars can vary.

## Download

Every push to `main` and every pull request runs the **Build Melora** workflow. Open the run in the repository's Actions tab and download the `Melora-Windows-x64` artifact. It contains the standalone `Melora.exe`; no installer or runtime is required.

Pushing a version tag such as `v0.1.0` also creates a GitHub Release with the executable attached.

## Run

Download and run `Melora.exe`. Click the taskbar bar or artwork to open the player. Enter a song or artist in **Search songs**, press Enter, then choose a result. Right-click the bar for startup and quit options.

Melora uses YouTube Music's unauthenticated web interface. YouTube can change that interface or restrict requests, so search or playback may stop working until Melora is updated. Availability also depends on the track and region.

## Build from source

Requirements:

- Rust stable (the project MSRV is 1.80).
- Windows 10 or 11 with the Windows SDK and MSVC build tools for a local Windows build.

Build on Windows:

```powershell
cargo build --release --locked
```

The executable is written to `target\release\Melora.exe`. The `cargo test --release --lib --tests --locked` command runs the portable unit and mock-transport tests. The live YouTube Music canary is intentionally separate and is run by `.github/workflows/canary.yml`.

## License

MIT. See [LICENSE](LICENSE).

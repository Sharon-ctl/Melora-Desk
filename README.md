# Melora

Melora is a lightweight Windows music player that lives on the taskbar. It searches and streams music through YouTube Music without requiring an account. It plays its own audio and does not capture audio from other apps.

## Features

- Compact taskbar player with artwork, previous, play/pause, and next controls.
- Expandable player with full song search, artwork, progress and seeking.
- Queue panel with track artwork and clear controls to view, play, reorder or remove upcoming tracks, and add search results to the queue.
- Shuffle, repeat, and volume controls.
- Artwork-based accent colors, smooth transitions, and a Melora logo when no song is playing.
- The idle interface uses Melora's bright pink icon accent; the settings dashboard and expanded player are 80% opaque.
- Rounded, bordered taskbar container with eased hover and press animations; transport buttons grey out until a song is loaded.
- Google Material icons for every control, and the same Melora logo in the app as on the installed icon.
- Smooth 60 fps progress bar and instant-feeling seeking.
- A song left paused for five minutes is released and Melora returns to its start screen.
- Settings dashboard for launch at sign-in, media keys, smooth progress, and in-app updates.
- Adapts to the primary taskbar's edge and size, including left, right, top, and bottom placement.
- Follows the taskbar's window order, stays visible when Start opens, and yields to full-screen apps; switches to the new default audio output during playback.

## Install and use

Download [the latest Melora Setup](https://github.com/Sharon-ctl/Melora-Desk/releases/latest) or the [latest portable app](https://github.com/Sharon-ctl/Melora-Desk/releases/latest/download/Melora.exe). Setup requires administrator approval and includes the Microsoft Visual C++ runtimes for both x86 and x64. Launch at sign-in is selected by default and can be changed in the settings dashboard.

Click the taskbar player to open the full player. Type a song or artist to search; matching tracks and artwork appear as you type. Select a result to start playback, or right-click a result to play it next or add it to the queue. Click **Queue** to view and manage upcoming tracks. Right-click the taskbar player and choose **Settings** to manage preferences, or use **Quit Melora** to exit.

## How it works

Melora is written in Rust and uses native Windows APIs for its interface, networking, and shared-mode audio output. It requests AAC audio streams, decodes them locally, and plays them through Windows. Search is debounced and runs separately from playback; result artwork loads in the background.

YouTube Music's unauthenticated interface can change or restrict requests. Some tracks, regions, or networks may not be available for anonymous playback. Compatibility with third-party taskbar modifications can vary because Windows does not provide a stable public interface for embedding apps in modified taskbars.

## License

MIT. See [LICENSE](LICENSE). Icons are Google Material Icons (Apache-2.0), see `assets/icons/LICENSE.txt`.

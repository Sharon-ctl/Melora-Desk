//! Windows-only shell: taskbar placement, windows, audio device, network.

mod app;
mod bar;
mod flyout;
mod http;
mod surface;
mod taskbar;
mod theme;
mod util;
mod wasapi;

pub fn run() {
    app::run();
}

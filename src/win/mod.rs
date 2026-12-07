//! Windows-only shell: taskbar placement, windows, audio device, network.

mod app;
mod bar;
mod dashboard;
mod flyout;
mod http;
mod surface;
mod taskbar;
mod theme;
mod util;
mod wasapi;
mod settings;

pub fn run() {
    app::run();
}

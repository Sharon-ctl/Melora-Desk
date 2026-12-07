#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    melora_desk::win::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Melora is a Windows taskbar app. Build it on Windows (see README).");
}

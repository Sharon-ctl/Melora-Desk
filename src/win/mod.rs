mod http;
mod util;
mod wasapi;

pub fn run() {
    let _ = http::WinHttp::new();
    let _ = wasapi::spawn;
}

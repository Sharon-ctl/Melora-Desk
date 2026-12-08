use std::sync::OnceLock;

pub mod decode;
pub mod engine;
pub mod prefetch;
pub mod ranged;

static THREAD_INIT: OnceLock<fn()> = OnceLock::new();

/// Register a function run at the start of every audio-related worker thread
/// (decoder, download). The Windows shell uses it to raise thread priority.
pub fn set_thread_init(f: fn()) {
    let _ = THREAD_INIT.set(f);
}

pub(crate) fn thread_init() {
    if let Some(f) = THREAD_INIT.get() {
        f();
    }
}

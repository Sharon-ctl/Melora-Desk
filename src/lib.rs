//! Melora - a tiny, native taskbar music player.
//!
//! Everything except `win` is platform independent and unit-tested on any OS.

pub mod anim;
pub mod art;
pub mod audio;
pub mod canvas;
pub mod icons;
pub mod layout;
#[cfg(feature = "canary")]
pub mod net_ureq;
pub mod player;
pub mod svgpath;
pub mod timeutil;
pub mod url;
pub mod ytm;

#[cfg(windows)]
pub mod win;

//! Innertube client profiles.
//!
//! This file is the one place that needs maintenance when YouTube changes
//! its rules. Values mirror yt-dlp's `INNERTUBE_CLIENTS` table
//! (yt_dlp/extractor/youtube/_base.py). When a client stops working, bump
//! the version / user agent here and nothing else has to change.

use serde_json::{json, Value};

use crate::timeutil;

#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub name: &'static str,
    pub version: &'static str,
    /// Numeric id sent as `X-YouTube-Client-Name`.
    pub id: u32,
    pub user_agent: &'static str,
    /// Host the `/player` request goes to.
    pub host: &'static str,
}

/// Preferred stream client: returns plain, cipher-free URLs anonymously and
/// needs no PO token (yt-dlp's JS-less default).
pub const VISIONOS: Profile = Profile {
    name: "VISIONOS",
    version: "1.02",
    id: 101,
    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
    host: "www.youtube.com",
};

/// Fallback. Older versions still work for some videos; newer ones get 403.
pub const ANDROID_VR: Profile = Profile {
    name: "ANDROID_VR",
    version: "1.60.19",
    id: 28,
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
    host: "www.youtube.com",
};

/// Order in which stream clients are tried.
pub const STREAM_PROFILES: [Profile; 2] = [VISIONOS, ANDROID_VR];

/// YouTube Music web client, used for search and the "up next" queue.
pub const WEB_REMIX_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0";
pub const WEB_REMIX_ID: u32 = 67;
pub const MUSIC_HOST: &str = "music.youtube.com";

pub fn web_remix_version() -> String {
    // The web client accepts any recent "1.YYYYMMDD.01.00" (ytmusicapi does
    // the same), so this never needs a manual bump.
    let (y, m, d) = timeutil::today_ymd();
    format!("1.{y:04}{m:02}{d:02}.01.00")
}

pub fn web_remix_context(visitor: Option<&str>) -> Value {
    let mut client = json!({
        "clientName": "WEB_REMIX",
        "clientVersion": web_remix_version(),
        "hl": "en",
        "gl": "US",
    });
    if let Some(v) = visitor {
        client["visitorData"] = json!(v);
    }
    json!({ "client": client, "user": {} })
}

pub fn stream_context(p: &Profile, visitor: Option<&str>) -> Value {
    let mut client = match p.name {
        "VISIONOS" => json!({
            "clientName": "VISIONOS",
            "clientVersion": p.version,
            "deviceMake": "Apple",
            "deviceModel": "RealityDevice17,1",
            "userAgent": p.user_agent,
            "osName": "visionOS",
            "osVersion": "26.5.23O471",
        }),
        _ => json!({
            "clientName": p.name,
            "clientVersion": p.version,
            "deviceMake": "Oculus",
            "deviceModel": "Quest 3",
            "androidSdkVersion": 32,
            "userAgent": p.user_agent,
            "osName": "Android",
            "osVersion": "12L",
        }),
    };
    client["hl"] = json!("en");
    client["gl"] = json!("US");
    if let Some(v) = visitor {
        client["visitorData"] = json!(v);
    }
    json!({ "client": client, "user": {} })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_shape() {
        let v = web_remix_version();
        assert!(v.starts_with("1."));
        assert!(v.ends_with(".01.00"));
        assert_eq!(v.len(), "1.20260101.01.00".len());
    }

    #[test]
    fn contexts_carry_visitor() {
        let c = stream_context(&VISIONOS, Some("abc"));
        assert_eq!(c["client"]["visitorData"], "abc");
        assert_eq!(c["client"]["clientName"], "VISIONOS");
        let c = stream_context(&ANDROID_VR, None);
        assert_eq!(c["client"]["androidSdkVersion"], 32);
        assert!(c["client"].get("visitorData").is_none());
    }
}

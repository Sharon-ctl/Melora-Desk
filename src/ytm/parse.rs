//! Pulls what we need out of Innertube JSON.
//!
//! Innertube responses are deeply nested and change shape often, so instead
//! of mirroring the schema we look for the handful of "renderer" objects we
//! care about wherever they appear, and read fields with JSON pointers.

use serde_json::Value;

use super::types::{Stream, Track, YtmError};
use crate::timeutil::parse_clock;

/// Collect every value stored under `key`, at any depth.
fn find_all<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == key {
                    out.push(val);
                } else {
                    find_all(val, key, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                find_all(item, key, out);
            }
        }
        _ => {}
    }
}

fn s(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|t| !t.is_empty())
}

/// Text of every run in a `{"runs":[{"text":..}]}` object.
fn run_texts(v: Option<&Value>) -> Vec<String> {
    v.and_then(|r| r.get("runs"))
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn last_thumbnail(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr)
        .and_then(Value::as_array)
        .and_then(|a| a.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub fn visitor_data(v: &Value) -> Option<String> {
    s(v, "/responseContext/visitorData")
}

/// Extract completion strings from the nested Innertube suggestions response.
pub fn parse_suggestions(v: &Value) -> Vec<String> {
    let mut renderers = Vec::new();
    find_all(v, "searchSuggestionRenderer", &mut renderers);
    let mut out: Vec<String> = Vec::new();
    for r in renderers {
        let text = r
            .pointer("/suggestion/runs")
            .and_then(Value::as_array)
            .map(|runs| {
                runs.iter()
                    .filter_map(|x| x.get("text").and_then(Value::as_str))
                    .collect::<String>()
            })
            .filter(|s| !s.trim().is_empty())
            .or_else(|| s(r, "/suggestion/simpleText"));
        if let Some(text) = text {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&text)) {
                out.push(text);
            }
        }
    }
    out.truncate(8);
    out
}

/// Asks for a square JPEG of the given size from Google's image hosts.
pub fn art_url_sized(url: &str, px: u32) -> String {
    let host_ok = url.contains("googleusercontent.com") || url.contains("ggpht.com");
    if host_ok {
        if let Some(eq) = url.rfind('=') {
            if url[eq..].contains('-') || url[eq..].starts_with("=w") || url[eq..].starts_with("=s")
            {
                return format!("{}=w{px}-h{px}-l90-rj", &url[..eq]);
            }
        }
        return format!("{url}=w{px}-h{px}-l90-rj");
    }
    url.to_owned()
}

/// Fallback artwork that exists for every video.
pub fn video_thumb_url(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

fn is_separator(t: &str) -> bool {
    let t = t.trim();
    t.is_empty() || t == "•" || t == "·" || t == "&" || t == ","
}

pub fn parse_search(v: &Value) -> Vec<Track> {
    let mut items = Vec::new();
    find_all(v, "musicResponsiveListItemRenderer", &mut items);

    let mut out: Vec<Track> = Vec::new();
    for item in items {
        let id = s(item, "/playlistItemData/videoId").or_else(|| {
            s(
                item,
                "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
            )
        });
        let Some(id) = id else { continue };

        let cols = item.get("flexColumns").and_then(Value::as_array);
        let col = |i: usize| {
            cols.and_then(|c| c.get(i))
                .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                .and_then(|c| c.get("text"))
        };
        let title = run_texts(col(0)).into_iter().next();
        let Some(title) = title else { continue };

        // Second column looks like: [Song •] Artist • Album • 3:45
        let mut parts: Vec<String> = run_texts(col(1))
            .into_iter()
            .filter(|t| !is_separator(t))
            .collect();
        if parts.len() > 1 && matches!(parts[0].as_str(), "Song" | "Video") {
            parts.remove(0);
        }
        let mut duration = None;
        if let Some(last) = parts.last() {
            if let Some(d) = parse_clock(last) {
                duration = Some(d);
                parts.pop();
            }
        }
        let artist = parts.into_iter().next().unwrap_or_default();

        let art_url = last_thumbnail(
            item,
            "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        )
        .or_else(|| last_thumbnail(item, "/thumbnail/thumbnails"))
        .or_else(|| {
            let mut thumbs = Vec::new();
            find_all(item, "thumbnails", &mut thumbs);
            thumbs
                .into_iter()
                .filter_map(|a| a.as_array())
                .filter_map(|a| a.last())
                .filter_map(|t| t.get("url").and_then(Value::as_str))
                .last()
                .map(str::to_owned)
        });

        if out.iter().any(|t| t.id == id) {
            continue;
        }
        out.push(Track {
            id,
            title,
            artist,
            duration,
            art_url,
        });
    }
    out
}

pub fn parse_next(v: &Value) -> Vec<Track> {
    let mut items = Vec::new();
    find_all(v, "playlistPanelVideoRenderer", &mut items);

    let mut out: Vec<Track> = Vec::new();
    for item in items {
        let Some(id) = s(item, "/videoId") else {
            continue;
        };
        let Some(title) = run_texts(item.get("title")).into_iter().next() else {
            continue;
        };
        let byline = run_texts(item.get("shortBylineText"));
        let byline = if byline.is_empty() {
            run_texts(item.get("longBylineText"))
        } else {
            byline
        };
        let artist = byline
            .into_iter()
            .find(|t| !is_separator(t))
            .unwrap_or_default();
        let duration = run_texts(item.get("lengthText"))
            .first()
            .and_then(|t| parse_clock(t));
        let art_url = last_thumbnail(item, "/thumbnail/thumbnails");
        if out.iter().any(|t| t.id == id) {
            continue;
        }
        out.push(Track {
            id,
            title,
            artist,
            duration,
            art_url,
        });
    }
    out
}

/// Choose the audio-only MP4/AAC stream that has a plain URL.
pub fn parse_player(
    v: &Value,
    client: &'static str,
    user_agent: &'static str,
) -> Result<Stream, YtmError> {
    let status = s(v, "/playabilityStatus/status").unwrap_or_default();
    if status != "OK" {
        let reason = s(v, "/playabilityStatus/reason")
            .or_else(|| {
                s(
                    v,
                    "/playabilityStatus/errorScreen/playerErrorMessageRenderer/reason/simpleText",
                )
            })
            .unwrap_or(status);
        return Err(YtmError::Unplayable(reason));
    }

    let formats = v
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .ok_or(YtmError::NoStream)?;

    let mut best: Option<(u32, u64, &Value)> = None; // (score, bitrate, format)
    for f in formats {
        let mime = f.get("mimeType").and_then(Value::as_str).unwrap_or("");
        if !mime.starts_with("audio/mp4") {
            continue;
        }
        if f.get("url").and_then(Value::as_str).is_none() {
            continue; // ciphered; we deliberately don't run YouTube's JS
        }
        let itag = f.get("itag").and_then(Value::as_u64).unwrap_or(0) as u32;
        // Prefer the classic 128 kbps AAC (itag 140), then anything else.
        let score = match itag {
            140 => 3,
            141 => 1,
            _ => 2,
        };
        let bitrate = f.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
        if best.map_or(true, |(s0, b0, _)| (score, bitrate) > (s0, b0)) {
            best = Some((score, bitrate, f));
        }
    }

    let (_, _, f) = best.ok_or(YtmError::NoStream)?;
    let url = f["url"].as_str().unwrap().to_owned();
    let content_length = f
        .get("contentLength")
        .and_then(|c| {
            c.as_str()
                .and_then(|s| s.parse().ok())
                .or_else(|| c.as_u64())
        })
        .unwrap_or(0);
    let duration = s(v, "/videoDetails/lengthSeconds").and_then(|d| d.parse::<f64>().ok());
    Ok(Stream {
        url,
        content_length,
        client,
        user_agent,
        itag: f.get("itag").and_then(Value::as_u64).unwrap_or(0) as u32,
        duration,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn search_fixture() -> Value {
        json!({
          "responseContext": {"visitorData": "VISITOR123"},
          "contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
            "sectionListRenderer": {"contents": [{"musicShelfRenderer": {"contents": [
              {"musicResponsiveListItemRenderer": {
                 "playlistItemData": {"videoId": "AAAAAAAAAAA"},
                 "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                    {"url": "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj"},
                    {"url": "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj"}]}}},
                 "flexColumns": [
                   {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Blinding Lights"}]}}},
                   {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                      {"text": "The Weeknd"}, {"text": " • "}, {"text": "After Hours"}, {"text": " • "}, {"text": "3:20"}]}}}
                 ]}},
              {"musicResponsiveListItemRenderer": {
                 "overlay": {"musicItemThumbnailOverlayRenderer": {"content": {"musicPlayButtonRenderer": {
                    "playNavigationEndpoint": {"watchEndpoint": {"videoId": "BBBBBBBBBBB"}}}}}},
                 "flexColumns": [
                   {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Some Video"}]}}},
                   {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                      {"text": "Video"}, {"text": " • "}, {"text": "A Channel"}, {"text": " • "}, {"text": "1:02:03"}]}}}
                 ]}},
              {"musicResponsiveListItemRenderer": {"flexColumns": []}}
            ]}}]}}}}]}}
        })
    }

    #[test]
    fn search_extracts_tracks() {
        let v = search_fixture();
        assert_eq!(visitor_data(&v).as_deref(), Some("VISITOR123"));
        let t = parse_search(&v);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].id, "AAAAAAAAAAA");
        assert_eq!(t[0].title, "Blinding Lights");
        assert_eq!(t[0].artist, "The Weeknd");
        assert_eq!(t[0].duration, Some(200));
        assert!(t[0].art_url.as_deref().unwrap().contains("w120"));
        assert_eq!(t[1].id, "BBBBBBBBBBB");
        assert_eq!(t[1].artist, "A Channel");
        assert_eq!(t[1].duration, Some(3723));
    }

    #[test]
    fn next_extracts_queue_even_when_wrapped() {
        let v = json!({"contents": {"x": [
          {"playlistPanelVideoRenderer": {
             "videoId": "CCCCCCCCCCC",
             "title": {"runs": [{"text": "Song C"}]},
             "shortBylineText": {"runs": [{"text": "Artist C"}]},
             "lengthText": {"runs": [{"text": "4:01"}]},
             "thumbnail": {"thumbnails": [{"url": "https://i.ytimg.com/vi/CCCCCCCCCCC/sddefault.jpg"}]}}},
          {"playlistPanelVideoWrapperRenderer": {"primaryRenderer": {"playlistPanelVideoRenderer": {
             "videoId": "DDDDDDDDDDD",
             "title": {"runs": [{"text": "Song D"}]},
             "longBylineText": {"runs": [{"text": "Artist D"}, {"text": " • "}, {"text": "Album"}]}}}}},
          {"playlistPanelVideoRenderer": {"videoId": "CCCCCCCCCCC", "title": {"runs": [{"text": "dup"}]}}}
        ]}});
        let t = parse_next(&v);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].duration, Some(241));
        assert_eq!(t[1].artist, "Artist D");
    }

    #[test]
    fn player_prefers_itag_140() {
        let v = json!({
          "playabilityStatus": {"status": "OK"},
          "videoDetails": {"lengthSeconds": "200"},
          "streamingData": {"adaptiveFormats": [
            {"itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 130000, "url": "https://x/251"},
            {"itag": 139, "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "bitrate": 48000, "url": "https://x/139", "contentLength": "1000"},
            {"itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "url": "https://x/140", "contentLength": "3200000"},
            {"itag": 18, "mimeType": "video/mp4", "url": "https://x/18"}
          ]}
        });
        let s = parse_player(&v, "VISIONOS", "ua").unwrap();
        assert_eq!(s.itag, 140);
        assert_eq!(s.content_length, 3_200_000);
        assert_eq!(s.duration, Some(200.0));
    }

    #[test]
    fn player_reports_unplayable_and_ciphered() {
        let v = json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm your age"}});
        match parse_player(&v, "X", "ua") {
            Err(YtmError::Unplayable(r)) => assert!(r.contains("age")),
            other => panic!("{other:?}"),
        }
        let v = json!({"playabilityStatus": {"status": "OK"}, "streamingData": {"adaptiveFormats": [
            {"itag": 140, "mimeType": "audio/mp4", "signatureCipher": "s=abc"}]}});
        assert!(matches!(
            parse_player(&v, "X", "ua"),
            Err(YtmError::NoStream)
        ));
    }

    #[test]
    fn art_sizing() {
        assert_eq!(
            art_url_sized("https://lh3.googleusercontent.com/abc=w60-h60-l90-rj", 256),
            "https://lh3.googleusercontent.com/abc=w256-h256-l90-rj"
        );
        assert_eq!(
            art_url_sized("https://i.ytimg.com/vi/x/hqdefault.jpg", 256),
            "https://i.ytimg.com/vi/x/hqdefault.jpg"
        );
    }
}

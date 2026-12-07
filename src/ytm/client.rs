//! The YouTube Music client: search, "up next" queue and stream lookup,
//! all anonymous.

use std::sync::Mutex;

use serde_json::{json, Value};

use super::clients::{self, Profile, MUSIC_HOST, STREAM_PROFILES, WEB_REMIX_ID, WEB_REMIX_UA};
use super::parse;
use super::types::{Response, Stream, Track, Transport, YtmError};

/// Search filter for "Songs" (same value ytmusicapi uses).
const SONGS_FILTER: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";

pub struct YtmClient<T: Transport> {
    t: T,
    visitor: Mutex<Option<String>>,
}

impl<T: Transport> YtmClient<T> {
    pub fn new(t: T) -> Self {
        Self {
            t,
            visitor: Mutex::new(None),
        }
    }

    pub fn transport(&self) -> &T {
        &self.t
    }

    /// How many stream client profiles can be tried per video.
    pub fn profile_count(&self) -> usize {
        STREAM_PROFILES.len()
    }

    fn visitor(&self) -> Option<String> {
        self.visitor.lock().ok().and_then(|g| g.clone())
    }

    fn remember_visitor(&self, v: &Value) {
        if let Some(id) = parse::visitor_data(v) {
            if let Ok(mut g) = self.visitor.lock() {
                *g = Some(id);
            }
        }
    }

    fn post(
        &self,
        host: &str,
        path: &str,
        headers: Vec<(&str, String)>,
        body: &Value,
    ) -> Result<Value, YtmError> {
        let url = format!("https://{host}/youtubei/v1/{path}?prettyPrint=false");
        let bytes = serde_json::to_vec(body).map_err(|e| YtmError::Parse(e.to_string()))?;
        let r: Response = self.t.post_json(&url, &headers, &bytes)?;
        if !(200..300).contains(&r.status) {
            return Err(YtmError::Http(r.status));
        }
        serde_json::from_slice(&r.body).map_err(|e| YtmError::Parse(e.to_string()))
    }

    fn music_headers(&self) -> Vec<(&'static str, String)> {
        let mut h = vec![
            ("Content-Type", "application/json".to_owned()),
            ("User-Agent", WEB_REMIX_UA.to_owned()),
            ("Origin", format!("https://{MUSIC_HOST}")),
            ("X-YouTube-Client-Name", WEB_REMIX_ID.to_string()),
            ("X-YouTube-Client-Version", clients::web_remix_version()),
        ];
        if let Some(v) = self.visitor() {
            h.push(("X-Goog-Visitor-Id", v));
        }
        h
    }

    pub fn search(&self, query: &str) -> Result<Vec<Track>, YtmError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        for filter in [Some(SONGS_FILTER), None] {
            let mut body = json!({
                "context": clients::web_remix_context(self.visitor().as_deref()),
                "query": query,
            });
            if let Some(f) = filter {
                body["params"] = json!(f);
            }
            let v = self.post(MUSIC_HOST, "search", self.music_headers(), &body)?;
            self.remember_visitor(&v);
            let tracks = parse::parse_search(&v);
            if !tracks.is_empty() {
                return Ok(tracks);
            }
        }
        Ok(Vec::new())
    }

    /// Lightweight anonymous search-as-you-type suggestions.
    pub fn suggestions(&self, query: &str) -> Result<Vec<String>, YtmError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({
            "context": clients::web_remix_context(self.visitor().as_deref()),
            "input": query,
        });
        let v = self.post(
            MUSIC_HOST,
            "music/get_search_suggestions",
            self.music_headers(),
            &body,
        )?;
        self.remember_visitor(&v);
        Ok(parse::parse_suggestions(&v))
    }

    /// Radio-style queue that follows `video_id` (what YouTube Music
    /// autoplays next).
    pub fn up_next(&self, video_id: &str) -> Result<Vec<Track>, YtmError> {
        let body = json!({
            "context": clients::web_remix_context(self.visitor().as_deref()),
            "videoId": video_id,
            "playlistId": format!("RDAMVM{video_id}"),
            "isAudioOnly": true,
        });
        let v = self.post(MUSIC_HOST, "next", self.music_headers(), &body)?;
        self.remember_visitor(&v);
        Ok(parse::parse_next(&v))
    }

    /// Make sure we hold a visitor id (the stream clients want one).
    fn ensure_visitor(&self) -> Result<(), YtmError> {
        if self.visitor().is_some() {
            return Ok(());
        }
        let body = json!({
            "context": clients::web_remix_context(None),
            "input": "a",
        });
        let v = self.post(
            MUSIC_HOST,
            "music/get_search_suggestions",
            self.music_headers(),
            &body,
        )?;
        self.remember_visitor(&v);
        Ok(())
    }

    /// Look up a playable stream using the `attempt`-th client profile.
    pub fn stream(&self, video_id: &str, attempt: usize) -> Result<Stream, YtmError> {
        let p: &Profile = STREAM_PROFILES.get(attempt).ok_or(YtmError::NoStream)?;
        self.ensure_visitor()?;
        let visitor = self.visitor();

        let body = json!({
            "context": clients::stream_context(p, visitor.as_deref()),
            "videoId": video_id,
            "playbackContext": {"contentPlaybackContext": {"html5Preference": "HTML5_PREF_WANTS"}},
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        let mut headers = vec![
            ("Content-Type", "application/json".to_owned()),
            ("User-Agent", p.user_agent.to_owned()),
            ("Origin", format!("https://{}", p.host)),
            ("X-YouTube-Client-Name", p.id.to_string()),
            ("X-YouTube-Client-Version", p.version.to_owned()),
        ];
        if let Some(v) = visitor {
            headers.push(("X-Goog-Visitor-Id", v));
        }
        let v = self.post(p.host, "player", headers, &body)?;
        parse::parse_player(&v, p.name, p.user_agent)
    }

    /// Plain GET used for artwork.
    pub fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, YtmError> {
        let r = self
            .t
            .get(url, &[("User-Agent", WEB_REMIX_UA.to_owned())], None)?;
        if !(200..300).contains(&r.status) {
            return Err(YtmError::Http(r.status));
        }
        Ok(r.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Records requests and replays canned answers.
    struct Mock {
        log: Mutex<Vec<String>>,
        answers: Mutex<Vec<(u16, String)>>,
    }

    impl Mock {
        fn new(answers: Vec<(u16, &str)>) -> Self {
            Self {
                log: Mutex::new(vec![]),
                answers: Mutex::new(
                    answers
                        .into_iter()
                        .map(|(c, b)| (c, b.to_owned()))
                        .rev()
                        .collect(),
                ),
            }
        }
    }

    impl Transport for Mock {
        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, String)],
            body: &[u8],
        ) -> Result<Response, YtmError> {
            let hdr = headers
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(";");
            self.log.lock().unwrap().push(format!(
                "POST {url} [{hdr}] {}",
                String::from_utf8_lossy(body)
            ));
            let (status, body) = self
                .answers
                .lock()
                .unwrap()
                .pop()
                .expect("unexpected request");
            Ok(Response {
                status,
                body: body.into_bytes(),
                total_len: None,
            })
        }
        fn get(
            &self,
            _: &str,
            _: &[(&str, String)],
            _: Option<(u64, u64)>,
        ) -> Result<Response, YtmError> {
            unreachable!()
        }
    }

    const EMPTY: &str = r#"{"responseContext":{"visitorData":"VIS"}}"#;
    const ONE_RESULT: &str = r#"{"responseContext":{"visitorData":"VIS"},"x":{"musicResponsiveListItemRenderer":{
        "playlistItemData":{"videoId":"AAAAAAAAAAA"},
        "flexColumns":[
          {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"T"}]}}},
          {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"A"}]}}}]}}}"#;

    #[test]
    fn search_retries_without_filter_when_empty() {
        let c = YtmClient::new(Mock::new(vec![(200, EMPTY), (200, ONE_RESULT)]));
        let r = c.search("hello").unwrap();
        assert_eq!(r.len(), 1);
        let log = c.transport().log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[0].contains(SONGS_FILTER));
        assert!(!log[1].contains("\"params\""));
        assert!(log[1].contains("X-Goog-Visitor-Id=VIS"));
        assert!(log[0].contains("music.youtube.com/youtubei/v1/search"));
    }

    #[test]
    fn blank_query_does_nothing() {
        let c = YtmClient::new(Mock::new(vec![]));
        assert!(c.search("   ").unwrap().is_empty());
    }

    #[test]
    fn stream_uses_visitor_and_profile() {
        let player = r#"{"playabilityStatus":{"status":"OK"},"streamingData":{"adaptiveFormats":[
            {"itag":140,"mimeType":"audio/mp4; codecs=\"mp4a.40.2\"","bitrate":130000,"url":"https://gv/x","contentLength":"100"}]}}"#;
        let c = YtmClient::new(Mock::new(vec![(200, EMPTY), (200, player)]));
        let s = c.stream("AAAAAAAAAAA", 0).unwrap();
        assert_eq!(s.client, "VISIONOS");
        assert_eq!(s.content_length, 100);
        let log = c.transport().log.lock().unwrap();
        assert!(log[0].contains("get_search_suggestions"));
        assert!(log[1].contains("www.youtube.com/youtubei/v1/player"));
        assert!(log[1].contains("X-YouTube-Client-Name=101"));
        assert!(log[1].contains("\"visitorData\":\"VIS\""));
        assert!(matches!(c.stream("x", 5), Err(YtmError::NoStream)));
    }

    #[test]
    fn http_errors_surface() {
        let c = YtmClient::new(Mock::new(vec![(429, "")]));
        assert!(matches!(c.search("x"), Err(YtmError::Http(429))));
    }
}

//! Plain data types shared by the YouTube Music client.

use std::fmt;

/// One playable song as shown in search results and the queue.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// Length in seconds, when the API told us.
    pub duration: Option<u32>,
    /// Artwork URL as returned by the API (any size).
    pub art_url: Option<String>,
}

/// A direct audio stream URL plus what we need to read it politely.
#[derive(Clone, Debug)]
pub struct Stream {
    pub url: String,
    pub content_length: u64,
    /// Which client profile produced the URL (`VISIONOS`, `ANDROID_VR`, ...).
    pub client: &'static str,
    /// googlevideo expects the same UA that asked for the URL.
    pub user_agent: &'static str,
    pub itag: u32,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum YtmError {
    /// Could not reach the server (DNS, TLS, timeout...).
    Network(String),
    /// The server answered with a non-success status.
    Http(u16),
    /// The answer was not what we expected.
    Parse(String),
    /// YouTube refused to play this video (region, age, removed...).
    Unplayable(String),
    /// No usable audio format in the answer.
    NoStream,
}

impl fmt::Display for YtmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            YtmError::Network(e) => write!(f, "network error: {e}"),
            YtmError::Http(c) => write!(f, "server answered HTTP {c}"),
            YtmError::Parse(e) => write!(f, "unexpected response: {e}"),
            YtmError::Unplayable(r) => write!(f, "can't play this: {r}"),
            YtmError::NoStream => write!(f, "no audio stream available"),
        }
    }
}

impl std::error::Error for YtmError {}

/// A finished HTTP response.
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// Total resource size taken from `Content-Range: bytes a-b/TOTAL`.
    pub total_len: Option<u64>,
}

/// Everything the client needs from the network. The Windows build uses
/// WinHTTP (system TLS, no extra runtime); tests use a mock.
pub trait Transport: Send + Sync {
    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: &[u8],
    ) -> Result<Response, YtmError>;

    /// `range` is an inclusive byte range.
    fn get(
        &self,
        url: &str,
        headers: &[(&str, String)],
        range: Option<(u64, u64)>,
    ) -> Result<Response, YtmError>;
}

impl<T: Transport + ?Sized> Transport for std::sync::Arc<T> {
    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: &[u8],
    ) -> Result<Response, YtmError> {
        (**self).post_json(url, headers, body)
    }

    fn get(
        &self,
        url: &str,
        headers: &[(&str, String)],
        range: Option<(u64, u64)>,
    ) -> Result<Response, YtmError> {
        (**self).get(url, headers, range)
    }
}

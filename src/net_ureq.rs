//! Plain-HTTP transport for the nightly canary and local experiments on
//! non-Windows machines (`--features canary`). The shipped exe uses WinHTTP.

use std::io::Read;
use std::time::Duration;

use crate::ytm::{Response, Transport, YtmError};

pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(20))
                .build(),
        }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

fn finish(r: Result<ureq::Response, ureq::Error>) -> Result<Response, YtmError> {
    let resp = match r {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(YtmError::Network(e.to_string())),
    };
    let status = resp.status();
    let total_len = resp
        .header("Content-Range")
        .and_then(|v| v.rsplit('/').next())
        .and_then(|t| t.parse().ok());
    let mut body = Vec::new();
    resp.into_reader()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut body)
        .map_err(|e| YtmError::Network(e.to_string()))?;
    Ok(Response { status, body, total_len })
}

impl Transport for UreqTransport {
    fn post_json(&self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<Response, YtmError> {
        let mut req = self.agent.post(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        finish(req.send_bytes(body))
    }

    fn get(&self, url: &str, headers: &[(&str, String)], range: Option<(u64, u64)>) -> Result<Response, YtmError> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        if let Some((a, b)) = range {
            req = req.set("Range", &format!("bytes={a}-{b}"));
        }
        finish(req.call())
    }
}

//! WinHTTP transport: system proxy, TLS and decompression handled by Windows,
//! so the exe carries no TLS stack of its own.

use std::ffi::c_void;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

use super::util::{pcwstr, wide};
use crate::url::split_url;
use crate::ytm::{Response, Transport, YtmError};

struct Handle(*mut c_void);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

pub struct WinHttp {
    session: Handle,
    /// One connection handle per host, reused for every request so streaming
    /// range requests ride a single kept-alive TLS connection instead of
    /// paying a new handshake each time (painful on slow links).
    conns: Mutex<HashMap<String, Arc<Handle>>>,
}

impl WinHttp {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let agent = wide("Melora/1.0");
            let mut s = WinHttpOpen(
                pcwstr(&agent),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if s.is_null() {
                // Older systems without automatic proxy support.
                s = WinHttpOpen(
                    pcwstr(&agent),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                );
            }
            if s.is_null() {
                return Err("WinHttpOpen failed".into());
            }
            let _ = WinHttpSetTimeouts(s, 10_000, 10_000, 20_000, 30_000);
            let mut decomp: u32 = 3;
            let _ = WinHttpSetOption(
                Some(s),
                WINHTTP_OPTION_DECOMPRESSION,
                Some(std::slice::from_raw_parts(
                    &mut decomp as *mut u32 as *const u8,
                    4,
                )),
            );
            Ok(Self {
                session: Handle(s),
                conns: Mutex::new(HashMap::new()),
            })
        }
    }

    fn conn_for(&self, key: &str, host: &str, port: u16, fresh: bool) -> Result<Arc<Handle>, YtmError> {
        let mut map = self.conns.lock().unwrap();
        if fresh {
            map.remove(key);
        } else if let Some(c) = map.get(key) {
            return Ok(c.clone());
        }
        unsafe {
            let whost = wide(host);
            let h = WinHttpConnect(self.session.0, pcwstr(&whost), port, 0);
            if h.is_null() {
                return Err(YtmError::Network("connect failed".into()));
            }
            if map.len() >= 6 {
                map.clear(); // stream hosts change per song; keep this small
            }
            let c = Arc::new(Handle(h));
            map.insert(key.to_owned(), c.clone());
            Ok(c)
        }
    }

    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: &[u8],
        range: Option<(u64, u64)>,
    ) -> Result<Response, YtmError> {
        let (secure, host, port, path) =
            split_url(url).ok_or_else(|| YtmError::Network("bad url".into()))?;
        let key = format!("{host}:{port}");
        let mut last = YtmError::Network("request failed".into());
        for attempt in 0..2 {
            let conn = self.conn_for(&key, &host, port, attempt > 0)?;
            match self.send(&conn, secure, &path, method, headers, body, range) {
                Ok(r) => return Ok(r),
                // A kept-alive connection can go stale; retry once on a fresh one.
                Err(YtmError::Network(m)) => last = YtmError::Network(m),
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    #[allow(clippy::too_many_arguments)]
    fn send(
        &self,
        conn: &Handle,
        secure: bool,
        path: &str,
        method: &str,
        headers: &[(&str, String)],
        body: &[u8],
        range: Option<(u64, u64)>,
    ) -> Result<Response, YtmError> {
        let net = |m: &str| YtmError::Network(m.to_owned());
        unsafe {
            let wmethod = wide(method);
            let wpath = wide(path);
            let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = Handle(WinHttpOpenRequest(
                conn.0,
                pcwstr(&wmethod),
                pcwstr(&wpath),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ));
            if req.0.is_null() {
                return Err(net("open request failed"));
            }

            let mut hdr = String::new();
            for (k, v) in headers {
                hdr.push_str(k);
                hdr.push_str(": ");
                hdr.push_str(v);
                hdr.push_str("\r\n");
            }
            if let Some((a, b)) = range {
                hdr.push_str(&format!("Range: bytes={a}-{b}\r\n"));
            }
            let hdr_w: Vec<u16> = hdr.encode_utf16().collect();

            let body_ptr = if body.is_empty() { None } else { Some(body.as_ptr() as *const c_void) };
            WinHttpSendRequest(
                req.0,
                Some(&hdr_w),
                body_ptr,
                body.len() as u32,
                body.len() as u32,
                0,
            )
            .map_err(|e| YtmError::Network(format!("send: {e}")))?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())
                .map_err(|e| YtmError::Network(format!("receive: {e}")))?;

            // Status code.
            let mut status: u32 = 0;
            let mut len = 4u32;
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut len,
                std::ptr::null_mut(),
            )
            .map_err(|e| YtmError::Network(format!("status: {e}")))?;

            // Content-Range total, if any.
            let mut total_len = None;
            let mut buf = [0u16; 128];
            let mut blen = (buf.len() * 2) as u32;
            if WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_CONTENT_RANGE,
                PCWSTR::null(),
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut blen,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let s = String::from_utf16_lossy(&buf[..(blen as usize / 2).min(buf.len())]);
                total_len = s.rsplit('/').next().and_then(|t| t.trim().parse().ok());
            }

            // Body.
            let mut out = Vec::new();
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let mut got = 0u32;
                WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut c_void, chunk.len() as u32, &mut got)
                    .map_err(|e| YtmError::Network(format!("read: {e}")))?;
                if got == 0 {
                    break;
                }
                out.extend_from_slice(&chunk[..got as usize]);
                if out.len() > 64 * 1024 * 1024 {
                    return Err(net("response too large"));
                }
            }
            Ok(Response {
                status: status as u16,
                body: out,
                total_len,
            })
        }
    }
}

impl Transport for WinHttp {
    fn post_json(&self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<Response, YtmError> {
        self.request("POST", url, headers, body, None)
    }

    fn get(&self, url: &str, headers: &[(&str, String)], range: Option<(u64, u64)>) -> Result<Response, YtmError> {
        self.request("GET", url, headers, &[], range)
    }
}

//! A seekable byte source backed by HTTP range requests.
//!
//! googlevideo URLs reject open-ended requests (or throttle them to a
//! trickle), so everything is read in bounded chunks. Seeking is free: it
//! just moves the cursor and the next read fetches the right chunk.

use std::io::{self, Read, Seek, SeekFrom};

use symphonia::core::io::MediaSource;

use crate::ytm::YtmError;

pub const CHUNK: u64 = 256 * 1024;

pub trait RangeFetch: Send + Sync {
    /// Fetch the inclusive byte range `start..=end`. May return fewer bytes
    /// near the end of the resource.
    fn fetch(&self, start: u64, end: u64) -> Result<Vec<u8>, YtmError>;
}

pub struct RangedSource<F: RangeFetch> {
    f: F,
    len: u64,
    pos: u64,
    buf: Vec<u8>,
    buf_start: u64,
}

impl<F: RangeFetch> RangedSource<F> {
    pub fn new(f: F, len: u64) -> Self {
        Self {
            f,
            len,
            pos: 0,
            buf: Vec::new(),
            buf_start: 0,
        }
    }
}

fn io_err(e: YtmError) -> io::Error {
    io::Error::new(io::ErrorKind::Other, e.to_string())
}

impl<F: RangeFetch> Read for RangedSource<F> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let buffered =
            self.pos >= self.buf_start && self.pos < self.buf_start + self.buf.len() as u64;
        if !buffered {
            let end = (self.pos + CHUNK).min(self.len) - 1;
            let data = self.f.fetch(self.pos, end).map_err(io_err)?;
            if data.is_empty() {
                return Ok(0);
            }
            self.buf = data;
            self.buf_start = self.pos;
        }
        let off = (self.pos - self.buf_start) as usize;
        let n = out.len().min(self.buf.len() - off);
        out[..n].copy_from_slice(&self.buf[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl<F: RangeFetch> Seek for RangedSource<F> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = target as u64;
        Ok(self.pos)
    }
}

impl<F: RangeFetch + 'static> MediaSource for RangedSource<F> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Serves a byte vector and counts requests.
    #[derive(Clone)]
    pub struct MemFetch {
        pub data: Arc<Vec<u8>>,
        pub calls: Arc<AtomicUsize>,
    }

    impl MemFetch {
        pub fn new(data: Vec<u8>) -> Self {
            Self {
                data: Arc::new(data),
                calls: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl RangeFetch for MemFetch {
        fn fetch(&self, start: u64, end: u64) -> Result<Vec<u8>, YtmError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let s = start as usize;
            let e = (end as usize + 1).min(self.data.len());
            Ok(self.data[s..e].to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::MemFetch;
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn reads_whole_resource_in_chunks() {
        let data: Vec<u8> = (0..(CHUNK * 2 + 123)).map(|i| (i % 251) as u8).collect();
        let f = MemFetch::new(data.clone());
        let calls = f.calls.clone();
        let mut src = RangedSource::new(f, data.len() as u64);
        let mut got = Vec::new();
        src.read_to_end(&mut got).unwrap();
        assert_eq!(got, data);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn seek_then_read_fetches_only_what_is_needed() {
        let data: Vec<u8> = (0..(CHUNK * 4)).map(|i| (i % 253) as u8).collect();
        let f = MemFetch::new(data.clone());
        let calls = f.calls.clone();
        let mut src = RangedSource::new(f, data.len() as u64);
        src.seek(SeekFrom::Start(CHUNK * 3 + 5)).unwrap();
        let mut b = [0u8; 4];
        src.read_exact(&mut b).unwrap();
        assert_eq!(&b, &data[(CHUNK * 3 + 5) as usize..(CHUNK * 3 + 9) as usize]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Reading near the previous position stays inside the cached chunk.
        src.seek(SeekFrom::Current(-4)).unwrap();
        src.read_exact(&mut b).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(src.seek(SeekFrom::Current(-(CHUNK as i64) * 10)).is_err());
        assert_eq!(src.seek(SeekFrom::End(0)).unwrap(), data.len() as u64);
        assert_eq!(src.read(&mut b).unwrap(), 0);
    }
}

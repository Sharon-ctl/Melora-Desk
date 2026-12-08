//! A seekable byte source that downloads ahead on its own thread.
//!
//! The decoder never waits on the network unless the download has genuinely
//! fallen behind: a background thread keeps ~80 s of compressed audio (about
//! 1.3 MB) buffered ahead of the read position, in small chunks so the first
//! sound starts quickly. Seeking just moves the read position; the worker
//! re-targets by itself. Memory is bounded by the window.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use symphonia::core::io::MediaSource;

use super::ranged::RangeFetch;

/// Small chunks: the first request is quick and a slow link still makes steady progress.
pub const CHUNK: u64 = 64 * 1024;
/// Chunks kept ahead of the reader (~80 s of 128 kbit/s audio).
pub const AHEAD: u64 = 20;
/// Chunks kept behind the reader (cheap backward seeks and re-reads).
const BEHIND: u64 = 1;
/// The reader gives up on a chunk after this long.
const READ_TIMEOUT: Duration = Duration::from_secs(45);
/// Worker-level attempts per chunk (the fetcher also retries internally).
const ATTEMPTS: u32 = 3;

struct State {
    chunks: HashMap<u64, Arc<Vec<u8>>>,
    cur: u64,
    failed: Option<(u64, String)>,
    closed: bool,
}

struct Shared {
    m: Mutex<State>,
    cv: Condvar,
}

pub struct PrefetchSource {
    s: Arc<Shared>,
    len: u64,
    pos: u64,
}

fn chunk_range(idx: u64, len: u64) -> (u64, u64) {
    let start = idx * CHUNK;
    let end = (start + CHUNK).min(len) - 1;
    (start, end)
}

impl PrefetchSource {
    pub fn new<F: RangeFetch + 'static>(f: F, len: u64) -> Self {
        let s = Arc::new(Shared {
            m: Mutex::new(State {
                chunks: HashMap::new(),
                cur: 0,
                failed: None,
                closed: false,
            }),
            cv: Condvar::new(),
        });
        let worker = s.clone();
        let spawned = thread::Builder::new()
            .name("melora-prefetch".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                super::thread_init();
                run(worker, f, len)
            });
        if spawned.is_err() {
            s.m.lock().unwrap().closed = true;
        }
        Self { s, len, pos: 0 }
    }

    /// Number of chunks currently held in memory (tests / diagnostics).
    pub fn cached_chunks(&self) -> usize {
        self.s.m.lock().unwrap().chunks.len()
    }

    fn chunk(&self, idx: u64) -> io::Result<Arc<Vec<u8>>> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut g = self.s.m.lock().unwrap();
        if g.cur != idx {
            g.cur = idx;
            self.s.cv.notify_all();
        }
        loop {
            if let Some(c) = g.chunks.get(&idx) {
                return Ok(c.clone());
            }
            if let Some((fi, msg)) = g.failed.clone() {
                if fi == idx {
                    // Report once; the next read of this chunk retries.
                    g.failed = None;
                    self.s.cv.notify_all();
                    return Err(io::Error::new(io::ErrorKind::Other, msg));
                }
            }
            if g.closed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "download stopped"));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "download timed out"));
            }
            let (ng, _) = self.s.cv.wait_timeout(g, deadline - now).unwrap();
            g = ng;
        }
    }
}

fn run<F: RangeFetch>(s: Arc<Shared>, f: F, len: u64) {
    let total = (len + CHUNK - 1) / CHUNK;
    let mut tries: (u64, u32) = (u64::MAX, 0);
    loop {
        // Pick the nearest missing chunk in the window.
        let idx = {
            let mut g = s.m.lock().unwrap();
            loop {
                if g.closed {
                    return;
                }
                let cur = g.cur;
                let lo = cur.saturating_sub(BEHIND);
                let hi = (cur + AHEAD).min(total);
                g.chunks.retain(|&i, _| i >= lo && i < hi.max(cur + 1));
                let failed = g.failed.as_ref().map(|(i, _)| *i);
                let next = (g.cur..hi).find(|i| !g.chunks.contains_key(i) && Some(*i) != failed);
                if let Some(i) = next {
                    break i;
                }
                g = s.cv.wait(g).unwrap();
            }
        };

        let (start, end) = chunk_range(idx, len);
        let want = (end - start + 1) as usize;
        let res = match f.fetch(start, end) {
            Ok(d) if d.len() == want => Ok(d),
            Ok(d) => Err(format!("short read ({} of {} bytes)", d.len(), want)),
            Err(e) => Err(e.to_string()),
        };

        let mut g = s.m.lock().unwrap();
        if g.closed {
            return;
        }
        match res {
            Ok(d) => {
                g.chunks.insert(idx, Arc::new(d));
                tries = (u64::MAX, 0);
                s.cv.notify_all();
            }
            Err(msg) => {
                tries = if tries.0 == idx { (idx, tries.1 + 1) } else { (idx, 1) };
                if tries.1 >= ATTEMPTS {
                    g.failed = Some((idx, msg));
                    tries = (u64::MAX, 0);
                    s.cv.notify_all();
                } else {
                    // Back off, but wake early if we are closed or the reader moves.
                    let wait = Duration::from_millis(400 * tries.1 as u64);
                    let cur = g.cur;
                    let (ng, _) = s
                        .cv
                        .wait_timeout_while(g, wait, |st| !st.closed && st.cur == cur)
                        .unwrap();
                    drop(ng);
                }
            }
        }
    }
}

impl Drop for PrefetchSource {
    fn drop(&mut self) {
        let mut g = self.s.m.lock().unwrap();
        g.closed = true;
        g.chunks.clear();
        drop(g);
        self.s.cv.notify_all();
    }
}

impl Read for PrefetchSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let idx = self.pos / CHUNK;
        let chunk = self.chunk(idx)?;
        let off = (self.pos - idx * CHUNK) as usize;
        let n = out.len().min(chunk.len() - off);
        out[..n].copy_from_slice(&chunk[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for PrefetchSource {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
        };
        if target < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = target as u64;
        // Re-aim the worker right away instead of at the next read.
        let idx = self.pos / CHUNK;
        let mut g = self.s.m.lock().unwrap();
        if g.cur != idx && self.pos < self.len {
            g.cur = idx;
            self.s.cv.notify_all();
        }
        Ok(self.pos)
    }
}

impl MediaSource for PrefetchSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ranged::testing::MemFetch;
    use crate::ytm::YtmError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn read_all(src: &mut PrefetchSource) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 10_000];
        loop {
            let n = src.read(&mut buf).unwrap();
            if n == 0 {
                return out;
            }
            out.extend_from_slice(&buf[..n]);
        }
    }

    #[test]
    fn reads_everything_in_order() {
        let d = data(CHUNK as usize * 5 + 321);
        let mut s = PrefetchSource::new(MemFetch::new(d.clone()), d.len() as u64);
        assert_eq!(read_all(&mut s), d);
    }

    #[test]
    fn downloads_ahead_of_the_reader_but_stays_bounded() {
        let d = data(CHUNK as usize * 60);
        let f = MemFetch::new(d.clone());
        let calls = f.calls.clone();
        let mut s = PrefetchSource::new(f, d.len() as u64);
        let mut b = [0u8; 16];
        s.read_exact(&mut b).unwrap();
        thread::sleep(Duration::from_millis(300));
        let n = calls.load(Ordering::SeqCst) as u64;
        assert!(n >= AHEAD, "only {n} chunks fetched ahead");
        assert!(n <= AHEAD + 2, "fetched {n}, window is {AHEAD}");
        assert!(s.cached_chunks() as u64 <= AHEAD + 1);
    }

    #[test]
    fn memory_stays_bounded_over_a_long_read() {
        let d = data(CHUNK as usize * 80);
        let mut s = PrefetchSource::new(MemFetch::new(d.clone()), d.len() as u64);
        let mut buf = vec![0u8; 32 * 1024];
        let mut peak = 0;
        while s.read(&mut buf).unwrap() > 0 {
            peak = peak.max(s.cached_chunks());
        }
        assert!(peak as u64 <= AHEAD + BEHIND + 2, "peak {peak}");
    }

    struct Slow(MemFetch, u64);
    impl RangeFetch for Slow {
        fn fetch(&self, a: u64, b: u64) -> Result<Vec<u8>, YtmError> {
            thread::sleep(Duration::from_millis(self.1));
            self.0.fetch(a, b)
        }
    }

    #[test]
    fn a_slow_network_does_not_stall_a_buffered_reader() {
        let d = data(CHUNK as usize * 12);
        let mut s = PrefetchSource::new(Slow(MemFetch::new(d.clone()), 40), d.len() as u64);
        let mut b = [0u8; 8];
        s.read_exact(&mut b).unwrap(); // pays one 40 ms fetch
        thread::sleep(Duration::from_millis(40 * 12 + 100)); // let it run ahead
        let t = Instant::now();
        let all = read_all(&mut s);
        assert!(t.elapsed() < Duration::from_millis(150), "reader waited {:?}", t.elapsed());
        assert_eq!(all.len(), d.len() - 8);
    }

    #[test]
    fn seeking_far_ahead_and_back_reads_correct_bytes() {
        let d = data(CHUNK as usize * 40 + 17);
        let mut s = PrefetchSource::new(MemFetch::new(d.clone()), d.len() as u64);
        for &p in &[CHUNK * 30 + 5, 100, CHUNK * 39, CHUNK * 3 + 1, d.len() as u64 - 4] {
            s.seek(SeekFrom::Start(p)).unwrap();
            let mut b = [0u8; 4];
            s.read_exact(&mut b).unwrap();
            assert_eq!(&b, &d[p as usize..p as usize + 4], "at {p}");
        }
        assert_eq!(s.seek(SeekFrom::End(0)).unwrap(), d.len() as u64);
        assert_eq!(s.read(&mut [0u8; 4]).unwrap(), 0);
        assert!(s.seek(SeekFrom::Current(-(d.len() as i64) - 10)).is_err());
    }

    struct Flaky {
        inner: MemFetch,
        fail_first: AtomicUsize,
    }
    impl RangeFetch for Flaky {
        fn fetch(&self, a: u64, b: u64) -> Result<Vec<u8>, YtmError> {
            if self.fail_first.load(Ordering::SeqCst) > 0 {
                self.fail_first.fetch_sub(1, Ordering::SeqCst);
                return Err(YtmError::Network("boom".into()));
            }
            self.inner.fetch(a, b)
        }
    }

    #[test]
    fn transient_errors_are_retried_transparently() {
        let d = data(CHUNK as usize * 2);
        let f = Flaky { inner: MemFetch::new(d.clone()), fail_first: AtomicUsize::new(2) };
        let mut s = PrefetchSource::new(f, d.len() as u64);
        assert_eq!(read_all(&mut s), d);
    }

    #[test]
    fn a_dead_link_surfaces_an_error_then_recovers() {
        let d = data(CHUNK as usize * 2);
        let f = Flaky { inner: MemFetch::new(d.clone()), fail_first: AtomicUsize::new(3) };
        let mut s = PrefetchSource::new(f, d.len() as u64);
        let mut b = [0u8; 4];
        assert!(s.read(&mut b).is_err(), "3 failures exhaust the worker's attempts");
        // Reading again retries and now succeeds.
        s.read_exact(&mut b).unwrap();
        assert_eq!(&b, &d[..4]);
    }

    struct Tracked(MemFetch, #[allow(dead_code)] Arc<()>);
    impl RangeFetch for Tracked {
        fn fetch(&self, a: u64, b: u64) -> Result<Vec<u8>, YtmError> {
            self.0.fetch(a, b)
        }
    }

    #[test]
    fn dropping_the_source_stops_the_worker() {
        let marker = Arc::new(());
        let d = data(CHUNK as usize * 4);
        let s = PrefetchSource::new(Tracked(MemFetch::new(d.clone()), marker.clone()), d.len() as u64);
        thread::sleep(Duration::from_millis(100));
        drop(s);
        for _ in 0..50 {
            if Arc::strong_count(&marker) == 1 {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("worker thread still alive");
    }
}

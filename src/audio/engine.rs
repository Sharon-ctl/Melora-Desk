//! Playback engine: a decoder thread feeds a small sample ring; the audio
//! device thread (WASAPI on Windows) drains it through [`Shared::pop`].
//!
//! The ring holds ~4 s of decoded audio (about 1.4 MB). The network side has
//! its own, much longer, download-ahead buffer (see `prefetch`), so this only
//! has to cover scheduling hiccups on a busy machine.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use symphonia::core::io::MediaSource;

use super::decode::TrackDecoder;

#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// The current track played to its end.
    Ended,
    /// Reading or decoding failed mid-track.
    Failed(String),
    /// Playback ran out of audio (true) or recovered (false): the network is behind.
    Buffering(bool),
}

#[derive(Debug, Clone, Copy)]
pub struct LoadInfo {
    pub sample_rate: u32,
    pub duration: Option<f64>,
}

struct Inner {
    samples: VecDeque<f32>,
    cap: usize,
    eof: bool,
    ended_sent: bool,
    rate: u32,
    generation: u32,
    playing: bool,
    quit: bool,
    starved_since: Option<Instant>,
    starved: bool,
}

pub struct Shared {
    on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    m: Mutex<Inner>,
    cv: Condvar,
    frames: AtomicU64,
    base_ms: AtomicU64,
    volume_bits: AtomicU64,
}

pub struct Popped {
    /// Stereo frames written to `out` (the rest was left untouched).
    pub frames: usize,
    /// True exactly once, when the track has fully played out.
    pub ended: bool,
}

impl Shared {
    fn new(on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            on_event,
            m: Mutex::new(Inner {
                samples: VecDeque::new(),
                cap: 0,
                eof: false,
                ended_sent: true,
                rate: 44_100,
                generation: 0,
                playing: false,
                quit: false,
                starved_since: None,
                starved: false,
            }),
            cv: Condvar::new(),
            frames: AtomicU64::new(0),
            base_ms: AtomicU64::new(0),
            volume_bits: AtomicU64::new(1.0f64.to_bits()),
        })
    }

    /// Called by the audio thread. `out` is interleaved stereo.
    pub fn pop(&self, out: &mut [f32]) -> Popped {
        let mut g = self.m.lock().unwrap();
        let want = out.len() & !1;
        let n = want.min(g.samples.len()) & !1;
        for (i, s) in g.samples.drain(..n).enumerate() {
            out[i] = s;
        }
        let ended = g.samples.is_empty() && g.eof && !g.ended_sent && g.playing;
        if ended {
            g.ended_sent = true;
        }
        // Underrun tracking: only a stall that lasts (not a seek's brief refill) counts.
        let mut buffering = None;
        if g.playing && !g.eof && n < want {
            let since = *g.starved_since.get_or_insert_with(Instant::now);
            if !g.starved && since.elapsed() > Duration::from_millis(350) {
                g.starved = true;
                buffering = Some(true);
            }
        } else if n == want || g.eof || !g.playing {
            g.starved_since = None;
            if g.starved {
                g.starved = false;
                buffering = Some(false);
            }
        }
        drop(g);
        if let Some(b) = buffering {
            (self.on_event)(EngineEvent::Buffering(b));
        }
        self.frames.fetch_add((n / 2) as u64, Ordering::Relaxed);
        self.cv.notify_all();
        if ended {
            (self.on_event)(EngineEvent::Ended);
        }
        Popped {
            frames: n / 2,
            ended,
        }
    }

    /// Blocks the audio thread until playback should run (or quit).
    /// Returns `(rate, generation)` or `None` when shutting down.
    pub fn wait_playing(&self) -> Option<(u32, u32)> {
        let mut g = self.m.lock().unwrap();
        loop {
            if g.quit {
                return None;
            }
            if g.playing && g.rate > 0 {
                return Some((g.rate, g.generation));
            }
            g = self.cv.wait(g).unwrap();
        }
    }

    pub fn is_playing(&self) -> bool {
        self.m.lock().unwrap().playing
    }

    pub fn sample_rate(&self) -> u32 {
        self.m.lock().unwrap().rate
    }

    pub fn generation(&self) -> u32 {
        self.m.lock().unwrap().generation
    }

    pub fn set_volume(&self, value: f32) {
        self.volume_bits
            .store((value.clamp(0.0, 1.0) as f64).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f64::from_bits(self.volume_bits.load(Ordering::Relaxed)) as f32
    }

    pub fn position(&self) -> f64 {
        let rate = self.m.lock().unwrap().rate.max(1) as f64;
        self.base_ms.load(Ordering::Relaxed) as f64 / 1000.0
            + self.frames.load(Ordering::Relaxed) as f64 / rate
    }
}

enum Cmd {
    Load(Box<dyn MediaSource>, Sender<Result<LoadInfo, String>>),
    Seek(f64),
    Stop,
    Quit,
}

pub struct Engine {
    pub shared: Arc<Shared>,
    tx: Sender<Cmd>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn new(on_event: Box<dyn Fn(EngineEvent) + Send + Sync>) -> Self {
        let on_event: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::from(on_event);
        let shared = Shared::new(on_event.clone());
        let (tx, rx) = mpsc::channel();
        let s2 = shared.clone();
        let ev2 = on_event.clone();
        let handle = thread::Builder::new()
            .name("melora-decode".into())
            .stack_size(1024 * 1024)
            .spawn(move || decoder_thread(s2, rx, ev2))
            .expect("spawn decoder thread");
        Self {
            shared,
            tx,
            handle: Some(handle),
        }
    }

    /// Open a new track. Blocks until the stream has been probed, so the
    /// caller learns about a bad URL right away. Playback state is unchanged
    /// (call [`Engine::set_playing`]).
    pub fn load(&self, src: Box<dyn MediaSource>) -> Result<LoadInfo, String> {
        let (rtx, rrx) = mpsc::channel();
        self.tx
            .send(Cmd::Load(src, rtx))
            .map_err(|_| "engine stopped")?;
        self.shared.cv.notify_all();
        rrx.recv().map_err(|_| "engine stopped".to_string())?
    }

    pub fn set_playing(&self, playing: bool) {
        self.shared.m.lock().unwrap().playing = playing;
        self.shared.cv.notify_all();
    }

    pub fn seek(&self, secs: f64) {
        let _ = self.tx.send(Cmd::Seek(secs));
        self.shared.cv.notify_all();
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
        self.set_playing(false);
    }

    pub fn position(&self) -> f64 {
        self.shared.position()
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        {
            let mut g = self.shared.m.lock().unwrap();
            g.quit = true;
            g.playing = false;
        }
        self.shared.cv.notify_all();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn decoder_thread(
    shared: Arc<Shared>,
    rx: Receiver<Cmd>,
    on_event: Arc<dyn Fn(EngineEvent) + Send + Sync>,
) {
    super::thread_init();
    let mut dec: Option<TrackDecoder> = None;
    let mut pcm: Vec<f32> = Vec::with_capacity(16 * 1024);

    let reset_ring = |sh: &Shared, rate: u32, base_secs: f64, eof: bool| {
        let mut g = sh.m.lock().unwrap();
        g.samples.clear();
        g.samples.shrink_to(0);
        g.cap = (rate as usize) * 2 * 4; // 4 s of stereo
        let want = g.cap + 16 * 1024;
        g.samples.reserve(want);
        g.eof = eof;
        g.ended_sent = eof;
        g.rate = rate;
        g.generation = g.generation.wrapping_add(1);
        sh.frames.store(0, Ordering::Relaxed);
        sh.base_ms
            .store((base_secs * 1000.0) as u64, Ordering::Relaxed);
        sh.cv.notify_all();
    };

    loop {
        // 1) commands
        let cmd = if dec.is_none() {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        };
        if let Some(cmd) = cmd {
            match cmd {
                Cmd::Quit => return,
                Cmd::Stop => {
                    dec = None;
                    reset_ring(&shared, shared.sample_rate(), 0.0, true);
                    shared.m.lock().unwrap().ended_sent = true;
                }
                Cmd::Load(src, reply) => match TrackDecoder::open(src) {
                    Ok(d) => {
                        let info = LoadInfo {
                            sample_rate: d.sample_rate,
                            duration: d.duration,
                        };
                        reset_ring(&shared, d.sample_rate, 0.0, false);
                        dec = Some(d);
                        let _ = reply.send(Ok(info));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                },
                Cmd::Seek(secs) => {
                    if let Some(d) = dec.as_mut() {
                        match d.seek(secs) {
                            Ok(()) => reset_ring(&shared, d.sample_rate, secs, false),
                            Err(e) => on_event(EngineEvent::Failed(e)),
                        }
                    }
                }
            }
            continue;
        }

        // 2) decode when there is room
        let Some(d) = dec.as_mut() else { continue };
        {
            let g = shared.m.lock().unwrap();
            if g.quit {
                return;
            }
            if g.eof || g.samples.len() >= g.cap {
                // Nothing to do until the device drains the ring or a
                // command arrives (both notify the condvar).
                let _ = shared.cv.wait_timeout(g, Duration::from_millis(500));
                continue;
            }
        }
        pcm.clear();
        match d.decode_next(&mut pcm) {
            Ok(true) => {
                let mut g = shared.m.lock().unwrap();
                g.samples.extend(pcm.iter().copied());
            }
            Ok(false) => {
                shared.m.lock().unwrap().eof = true;
                shared.cv.notify_all();
            }
            Err(e) => {
                dec = None;
                shared.m.lock().unwrap().eof = true;
                on_event(EngineEvent::Failed(e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ranged::testing::MemFetch;
    use crate::audio::ranged::RangedSource;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_lasting_underrun_reports_buffering_and_recovery() {
        let events = Arc::new(Mutex::new(Vec::<bool>::new()));
        let ev = events.clone();
        let shared = Shared::new(Arc::new(move |e| {
            if let EngineEvent::Buffering(b) = e {
                ev.lock().unwrap().push(b);
            }
        }));
        {
            let mut g = shared.m.lock().unwrap();
            g.playing = true;
            g.eof = false;
            g.ended_sent = false;
        }
        let mut out = [0.0f32; 64];
        // A brief gap (a seek refilling the ring) must not flash "buffering".
        shared.pop(&mut out);
        assert!(events.lock().unwrap().is_empty());
        std::thread::sleep(Duration::from_millis(420));
        shared.pop(&mut out);
        shared.pop(&mut out);
        assert_eq!(*events.lock().unwrap(), vec![true], "reported once");
        // Audio arrives again.
        shared.m.lock().unwrap().samples.extend(std::iter::repeat(0.1f32).take(256));
        shared.pop(&mut out);
        assert_eq!(*events.lock().unwrap(), vec![true, false]);
    }

    fn fixture() -> Box<dyn MediaSource> {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/tone.m4a"
        ))
        .unwrap();
        let n = data.len() as u64;
        Box::new(RangedSource::new(MemFetch::new(data), n))
    }

    /// Drain like a sound card would, as fast as possible.
    fn drain_until_end(e: &Engine, limit: Duration) -> (usize, bool) {
        let start = Instant::now();
        let mut buf = vec![0f32; 2048];
        let mut frames = 0;
        while start.elapsed() < limit {
            let p = e.shared.pop(&mut buf);
            frames += p.frames;
            if p.ended {
                return (frames, true);
            }
            if p.frames == 0 {
                thread::sleep(Duration::from_millis(2));
            }
        }
        (frames, false)
    }

    #[test]
    fn plays_to_the_end_and_reports_it_once() {
        let ended = Arc::new(AtomicUsize::new(0));
        let e = Engine::new(Box::new(|_| {}));
        let info = e.load(fixture()).unwrap();
        assert_eq!(info.sample_rate, 44100);
        e.set_playing(true);
        let (frames, ended_flag) = drain_until_end(&e, Duration::from_secs(10));
        assert!(ended_flag, "never ended");
        let secs = frames as f64 / 44100.0;
        assert!((2.8..3.3).contains(&secs), "{secs}");
        // No second notification.
        let mut buf = vec![0f32; 64];
        assert!(!e.shared.pop(&mut buf).ended);
        let _ = ended;
        assert!(e.position() > 2.5);
    }

    #[test]
    fn seek_changes_position_and_remaining_audio() {
        let e = Engine::new(Box::new(|_| {}));
        e.load(fixture()).unwrap();
        e.set_playing(true);
        e.seek(2.0);
        // Give the decoder thread a moment to process the command.
        thread::sleep(Duration::from_millis(100));
        let (frames, ended) = drain_until_end(&e, Duration::from_secs(10));
        assert!(ended);
        let secs = frames as f64 / 44100.0;
        assert!((0.5..1.6).contains(&secs), "{secs}");
        assert!(e.position() > 2.5, "position {}", e.position());
    }

    #[test]
    fn bad_stream_reports_error_on_load() {
        let e = Engine::new(Box::new(|_| {}));
        let junk = vec![7u8; 5000];
        let n = junk.len() as u64;
        let r = e.load(Box::new(RangedSource::new(MemFetch::new(junk), n)));
        assert!(r.is_err());
    }
}

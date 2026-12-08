//! The player: owns the queue, talks to YouTube Music, drives the engine.
//!
//! One worker thread processes commands in order, so the UI thread never
//! blocks on the network. The UI reads a [`View`] snapshot and is told to
//! repaint through the `notify` callback.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::art;
use crate::audio::engine::{Engine, EngineEvent};
use crate::audio::prefetch::PrefetchSource;
use crate::audio::ranged::RangeFetch;
use crate::canvas::{Color, Image};
use crate::ytm::parse::{art_url_sized, video_thumb_url};
use crate::ytm::{Stream, Track, Transport, YtmClient, YtmError};

/// Largest artwork edge we keep in memory (the flyout shows it at ~270 dp).
pub const ART_PX: usize = 384;
const MAX_RESULTS: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Loading,
    Playing,
    Paused,
    Error(String),
}

/// What the UI needs to draw.
#[derive(Clone, Default)]
pub struct View {
    pub status: Option<Status>,
    pub track: Option<Track>,
    /// Seconds; 0 when unknown.
    pub duration: f64,
    pub results: Vec<Track>,
    pub result_art: Vec<Option<Arc<Image>>>,
    /// Playback order, including the current item at `queue_index`.
    pub queue: Vec<Track>,
    pub queue_index: usize,
    pub queue_art: HashMap<String, Option<Arc<Image>>>,
    pub repeat: bool,
    pub shuffle: bool,
    pub searching: bool,
    pub search_error: Option<String>,
    pub search_query: String,
    pub art: Option<Arc<Image>>,
    pub art_accent: Option<Color>,
    /// Playing, but the network is behind and the audio ran dry.
    pub buffering: bool,
}

impl View {
    pub fn status(&self) -> Status {
        self.status.clone().unwrap_or(Status::Idle)
    }
}

pub enum Cmd {
    Search(String),
    PlayTrack(Track),
    PlayResult(usize),
    QueueAdd(Track),
    QueuePlayNext(Track),
    QueueRemove(usize),
    QueueMove { from: usize, to: usize },
    QueuePlay(usize),
    ClearResults,
    Toggle,
    Next,
    Prev,
    Seek(f64),
    SetRepeat(bool),
    SetShuffle(bool),
    /// Engine reports an underrun (true) or recovery (false).
    Buffering(bool),
    /// Pause timeout: if still paused, drop the song and return to the start screen.
    ResetIfPaused,
    Ended,
    Failed(String),
    Quit,
}

pub struct Player {
    tx: Sender<Cmd>,
    pub view: Arc<Mutex<View>>,
    pub engine: Arc<Engine>,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
    search: Arc<SearchService>,
    notify: Notify,
}

type Notify = Arc<dyn Fn() + Send + Sync>;

impl Player {
    pub fn spawn(net: Arc<dyn Transport>, notify: Notify) -> Player {
        let (tx, rx) = mpsc::channel();
        let view = Arc::new(Mutex::new(View::default()));

        let ev_tx = tx.clone();
        let engine = Arc::new(Engine::new(Box::new(move |ev| {
            let _ = ev_tx.send(match ev {
                EngineEvent::Ended => Cmd::Ended,
                EngineEvent::Failed(e) => Cmd::Failed(e),
                EngineEvent::Buffering(b) => Cmd::Buffering(b),
            });
        })));

        let client = Arc::new(YtmClient::new(net));
        let search = SearchService::spawn(client.clone(), view.clone(), notify.clone());
        let (queue_art_tx, queue_art_rx) = mpsc::channel();
        let queue_art_client = client.clone();
        let queue_art_view = view.clone();
        let queue_art_notify = notify.clone();
        let _ = thread::Builder::new()
            .name("melora-queue-art".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                queue_art_worker(queue_art_rx, queue_art_client, queue_art_view, queue_art_notify)
            });
        let mut worker = Worker {
            client,
            engine: engine.clone(),
            view: view.clone(),
            notify: notify.clone(),
            queue: Vec::new(),
            queue_art_tx,
            idx: 0,
            retried: false,
            art_gen: Arc::new(Mutex::new(0)),
            repeat: false,
            shuffle: false,
        };
        let handle = thread::Builder::new()
            .name("melora-player".into())
            .stack_size(512 * 1024)
            .spawn(move || worker.run(rx))
            .expect("spawn player thread");

        Player {
            tx,
            view,
            engine,
            handle: Mutex::new(Some(handle)),
            search,
            notify,
        }
    }

    pub fn send(&self, c: Cmd) {
        match &c {
            Cmd::Search(query) => {
                if !self.search.request(query.clone(), &self.view, &self.notify) {
                    if let Ok(mut view) = self.view.lock() {
                        view.search_query = query.trim().to_owned();
                        view.searching = false;
                        view.search_error = Some("Search could not be started".into());
                    }
                    (self.notify)();
                }
                return;
            }
            Cmd::ClearResults => {
                self.search.cancel();
                if let Ok(mut view) = self.view.lock() {
                    view.results.clear();
                    view.result_art.clear();
                    view.search_error = None;
                    view.searching = false;
                }
                (self.notify)();
                return;
            }
            Cmd::PlayResult(_) => self.search.cancel(),
            _ => {}
        }
        let _ = self.tx.send(c);
    }

    pub fn snapshot(&self) -> View {
        self.view.lock().unwrap().clone()
    }

    pub fn position(&self) -> f64 {
        self.engine.position()
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(Cmd::Quit);
        self.search.shutdown();
        if let Some(h) = self.handle.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

struct Worker {
    client: Arc<YtmClient<Arc<dyn Transport>>>,
    engine: Arc<Engine>,
    view: Arc<Mutex<View>>,
    notify: Notify,
    queue: Vec<Track>,
    queue_art_tx: Sender<Vec<Track>>,
    idx: usize,
    /// Whether the current track already got its one mid-stream retry.
    retried: bool,
    art_gen: Arc<Mutex<u64>>,
    repeat: bool,
    shuffle: bool,
}

struct SearchState {
    generation: u64,
    pending: Option<String>,
    art_pending: Option<(u64, Vec<Track>)>,
    closed: bool,
}

struct SearchService {
    state: Mutex<SearchState>,
    wake: Condvar,
    available: AtomicBool,
}

impl SearchService {
    fn spawn(
        client: Arc<YtmClient<Arc<dyn Transport>>>,
        view: Arc<Mutex<View>>,
        notify: Notify,
    ) -> Arc<Self> {
        let service = Arc::new(Self {
            state: Mutex::new(SearchState {
                generation: 0,
                pending: None,
                art_pending: None,
                closed: false,
            }),
            wake: Condvar::new(),
            available: AtomicBool::new(false),
        });
        let worker_service = service.clone();
        let search_client = client.clone();
        let search_view = view.clone();
        let search_notify = notify.clone();
        let spawned = thread::Builder::new()
            .name("melora-search".into())
            .stack_size(256 * 1024)
            .spawn(move || loop {
                let (generation, query) = {
                    let mut state = worker_service.state.lock().unwrap();
                    while state.pending.is_none() && !state.closed {
                        state = worker_service.wake.wait(state).unwrap();
                    }
                    if state.closed {
                        return;
                    }
                    (state.generation, state.pending.take().unwrap())
                };
                let response = search_client.search(&query);
                let (mut results, error) = match response {
                    Ok(values) => (values, None),
                    Err(error) => (Vec::new(), Some(error.to_string())),
                };
                results.truncate(MAX_RESULTS);
                let mut state = worker_service.state.lock().unwrap();
                if state.generation != generation || state.closed {
                    continue;
                }
                if let Ok(mut v) = search_view.lock() {
                    v.search_query = query.clone();
                    v.searching = false;
                    v.search_error =
                        error.or_else(|| results.is_empty().then(|| "No results".to_owned()));
                    v.result_art = vec![None; results.len()];
                    v.results = results.clone();
                }
                state.art_pending = Some((generation, results));
                drop(state);
                search_notify();
                worker_service.wake.notify_all();
            });
        let search_ok = spawned.is_ok();

        let art_service = service.clone();
        let art_client = client;
        let art_view = view;
        let art_notify = notify;
        let art_spawned = thread::Builder::new()
            .name("melora-search-art".into())
            .stack_size(256 * 1024)
            .spawn(move || loop {
                let (generation, tracks) = {
                    let mut state = art_service.state.lock().unwrap();
                    while state.art_pending.is_none() && !state.closed {
                        state = art_service.wake.wait(state).unwrap();
                    }
                    if state.closed {
                        return;
                    }
                    state.art_pending.take().unwrap()
                };
                for (index, track) in tracks.iter().enumerate() {
                    let mut urls = Vec::new();
                    if let Some(url) = &track.art_url {
                        urls.push(art_url_sized(url, 96));
                    }
                    urls.push(video_thumb_url(&track.id));
                    let mut image = None;
                    for url in urls {
                        let Ok(bytes) = art_client.fetch_bytes(&url) else {
                            continue;
                        };
                        if let Ok(decoded) = art::decode_square(&bytes, 72, 1.0) {
                            image = Some(Arc::new(decoded));
                            break;
                        }
                    }
                    let state = art_service.state.lock().unwrap();
                    if state.generation != generation || state.closed {
                        break;
                    }
                    if let Ok(mut v) = art_view.lock() {
                        if let Some(slot) = v.result_art.get_mut(index) {
                            *slot = image;
                        }
                    }
                    drop(state);
                    art_notify();
                }
            });
        service
            .available
            .store(search_ok && art_spawned.is_ok(), Ordering::Release);
        service
    }

    fn request(&self, query: String, view: &Arc<Mutex<View>>, notify: &Notify) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.closed || !self.available.load(Ordering::Acquire) {
            return false;
        }
        state.generation = state.generation.wrapping_add(1);
        let query = query.trim().to_owned();
        if query.is_empty() {
            state.pending = None;
            state.art_pending = None;
            if let Ok(mut v) = view.lock() {
                v.search_query.clear();
                v.searching = false;
                v.search_error = None;
                v.results.clear();
                v.result_art.clear();
            }
            drop(state);
            self.wake.notify_all();
            notify();
            return true;
        }
        state.pending = Some(query.clone());
        if let Ok(mut v) = view.lock() {
            v.search_query = query;
            v.searching = true;
            v.search_error = None;
            v.results.clear();
            v.result_art.clear();
        }
        drop(state);
        self.wake.notify_all();
        notify();
        true
    }

    fn cancel(&self) {
        let mut state = self.state.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        state.art_pending = None;
        self.wake.notify_all();
    }

    fn shutdown(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.pending = None;
        state.art_pending = None;
        self.wake.notify_all();
    }
}

fn queue_art_worker(
    rx: Receiver<Vec<Track>>,
    client: Arc<YtmClient<Arc<dyn Transport>>>,
    view: Arc<Mutex<View>>,
    notify: Notify,
) {
    let mut tracks = Vec::new();
    let mut images: HashMap<String, Option<Arc<Image>>> = HashMap::new();
    loop {
        if tracks.is_empty() {
            match rx.recv() {
                Ok(next) => {
                    tracks = next;
                    if tracks.is_empty() {
                        images.clear();
                        if let Ok(mut current) = view.lock() {
                            current.queue_art.clear();
                        }
                        notify();
                    }
                }
                Err(_) => return,
            }
        }
        while let Ok(next) = rx.try_recv() {
            tracks = next;
        }
        let ids: std::collections::HashSet<&str> =
            tracks.iter().map(|track| track.id.as_str()).collect();
        images.retain(|id, _| ids.contains(id.as_str()));

        if let Some(track) = tracks
            .iter()
            .find(|track| !images.contains_key(&track.id))
            .cloned()
        {
            let image = fetch_queue_art(&client, &track);
            images.insert(track.id, image);
            while let Ok(next) = rx.try_recv() {
                tracks = next;
            }
            let ids: std::collections::HashSet<&str> =
                tracks.iter().map(|track| track.id.as_str()).collect();
            images.retain(|id, _| ids.contains(id.as_str()));
            if let Ok(mut current) = view.lock() {
                current.queue_art.clone_from(&images);
            }
            notify();
        } else {
            if let Ok(mut current) = view.lock() {
                current.queue_art.clone_from(&images);
            }
            notify();
            match rx.recv() {
                Ok(next) => {
                    tracks = next;
                    if tracks.is_empty() {
                        images.clear();
                        if let Ok(mut current) = view.lock() {
                            current.queue_art.clear();
                        }
                        notify();
                    }
                }
                Err(_) => return,
            }
        }
    }
}

fn fetch_queue_art(
    client: &YtmClient<Arc<dyn Transport>>,
    track: &Track,
) -> Option<Arc<Image>> {
    let mut urls = Vec::new();
    if let Some(url) = &track.art_url {
        urls.push(art_url_sized(url, 96));
    }
    urls.push(video_thumb_url(&track.id));
    for url in urls {
        let Ok(bytes) = client.fetch_bytes(&url) else {
            continue;
        };
        if let Ok(image) = art::decode_square(&bytes, 72, 1.0) {
            return Some(Arc::new(image));
        }
    }
    None
}

impl Worker {
    fn update(&self, f: impl FnOnce(&mut View)) {
        f(&mut self.view.lock().unwrap());
        (self.notify)();
    }

    fn status(&self) -> Status {
        self.view.lock().unwrap().status()
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Quit => break,
                // Search and clear are handled directly by Player::send so
                // autocomplete never waits behind playback network work.
                Cmd::Search(_) | Cmd::ClearResults => {}
                Cmd::PlayTrack(t) => self.start_queue(t),
                Cmd::QueueAdd(t) => self.enqueue(t, false),
                Cmd::QueuePlayNext(t) => self.enqueue(t, true),
                Cmd::QueueRemove(index) => self.remove_from_queue(index),
                Cmd::QueueMove { from, to } => self.move_queue_item(from, to),
                Cmd::QueuePlay(index) => {
                    if index < self.queue.len() {
                        self.idx = index;
                        self.play_current(None);
                    }
                }
                Cmd::PlayResult(i) => {
                    let t = self.view.lock().unwrap().results.get(i).cloned();
                    if let Some(t) = t {
                        self.update(|v| {
                            v.results.clear();
                            v.result_art.clear();
                            v.searching = false;
                        });
                        self.start_queue(t);
                    }
                }
                Cmd::Toggle => self.toggle(),
                Cmd::Next => self.next(),
                Cmd::Prev => self.prev(),
                Cmd::Seek(s) => {
                    if matches!(self.status(), Status::Playing | Status::Paused) {
                        self.engine.seek(s);
                        (self.notify)();
                    }
                }
                Cmd::SetRepeat(value) => {
                    self.repeat = value;
                    self.update(|v| v.repeat = value);
                }
                Cmd::SetShuffle(value) => {
                    self.shuffle = value;
                    self.update(|v| v.shuffle = value);
                }
                Cmd::ResetIfPaused => {
                    if self.status() == Status::Paused {
                        self.reset();
                    }
                }
                Cmd::Ended => {
                    if self.status() == Status::Playing {
                        if self.repeat {
                            self.engine.seek(0.0);
                        } else {
                            self.next();
                        }
                    }
                }
                Cmd::Failed(e) => self.stream_failed(e),
                Cmd::Buffering(b) => self.update(|v| v.buffering = b),
            }
        }
        self.engine.stop();
    }

    /// Back to the first-launch state: nothing loaded, logo shown.
    fn reset(&mut self) {
        self.engine.stop();
        self.queue.clear();
        self.idx = 0;
        self.retried = false;
        *self.art_gen.lock().unwrap() += 1; // discard any artwork still in flight
        self.update(|v| {
            v.status = Some(Status::Idle);
            v.track = None;
            v.duration = 0.0;
            v.art = None;
            v.art_accent = None;
            v.buffering = false;
            v.queue.clear();
            v.queue_index = 0;
        });
        let _ = self.queue_art_tx.send(Vec::new());
    }

    fn start_queue(&mut self, t: Track) {
        self.queue = vec![t];
        self.idx = 0;
        self.play_current(None);
    }

    fn enqueue(&mut self, track: Track, play_next: bool) {
        if self.queue.is_empty() {
            self.start_queue(track);
            return;
        }
        if play_next {
            self.queue.insert((self.idx + 1).min(self.queue.len()), track);
        } else {
            self.queue.push(track);
        }
        self.publish_queue();
    }

    fn remove_from_queue(&mut self, index: usize) {
        if index <= self.idx || index >= self.queue.len() {
            return;
        }
        self.queue.remove(index);
        self.publish_queue();
    }

    fn move_queue_item(&mut self, from: usize, to: usize) {
        if from <= self.idx
            || to <= self.idx
            || from >= self.queue.len()
            || to >= self.queue.len()
            || from == to
        {
            return;
        }
        let track = self.queue.remove(from);
        self.queue.insert(to, track);
        self.publish_queue();
    }

    fn publish_queue(&self) {
        self.update(|v| {
            v.queue.clone_from(&self.queue);
            v.queue_index = self.idx;
        });
        let _ = self.queue_art_tx.send(self.queue.clone());
    }

    fn toggle(&mut self) {
        match self.status() {
            Status::Playing => {
                self.engine.set_playing(false);
                self.update(|v| v.status = Some(Status::Paused));
            }
            Status::Paused => {
                self.engine.set_playing(true);
                self.update(|v| v.status = Some(Status::Playing));
            }
            Status::Idle | Status::Error(_) => {
                if !self.queue.is_empty() {
                    self.play_current(None);
                }
            }
            Status::Loading => {}
        }
    }

    fn next(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.idx + 1 >= self.queue.len() {
            self.extend_queue();
        }
        if self.idx + 1 < self.queue.len() {
            if self.shuffle {
                let remaining = self.queue.len() - self.idx - 1;
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos() as usize;
                self.idx += 1 + seed % remaining;
            } else {
                self.idx += 1;
            }
            self.play_current(None);
        } else {
            self.engine.stop();
            self.update(|v| v.status = Some(Status::Idle));
        }
    }

    fn prev(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.engine.position() > 3.0 || self.idx == 0 {
            if matches!(self.status(), Status::Playing | Status::Paused) {
                self.engine.seek(0.0);
                (self.notify)();
                return;
            }
        } else {
            self.idx -= 1;
        }
        self.play_current(None);
    }

    /// Append YouTube Music's "up next" radio after the current track.
    fn extend_queue(&mut self) {
        let Some(cur) = self.queue.get(self.idx).cloned() else {
            return;
        };
        let old_len = self.queue.len();
        if let Ok(more) = self.client.up_next(&cur.id) {
            for t in more {
                if !self.queue.iter().any(|q| q.id == t.id) {
                    self.queue.push(t);
                }
            }
        }
        if self.queue.len() != old_len {
            self.publish_queue();
        }
    }

    fn stream_failed(&mut self, msg: String) {
        if !matches!(self.status(), Status::Playing | Status::Paused) {
            return;
        }
        // Stream URLs expire; re-resolve once and resume where we were.
        if !self.retried {
            self.retried = true;
            let at = self.engine.position();
            self.play_current(Some(at));
        } else {
            self.engine.stop();
            self.update(|v| v.status = Some(Status::Error(msg)));
        }
    }

    fn play_current(&mut self, resume_at: Option<f64>) {
        let Some(track) = self.queue.get(self.idx).cloned() else {
            return;
        };
        if resume_at.is_none() {
            self.retried = false;
        }
        self.engine.set_playing(false);
        self.update(|v| {
            v.status = Some(Status::Loading);
            v.duration = track.duration.unwrap_or(0) as f64;
            v.track = Some(track.clone());
            if resume_at.is_none() {
                v.art = None;
                v.art_accent = None;
            }
            v.queue.clone_from(&self.queue);
            v.queue_index = self.idx;
        });
        let _ = self.queue_art_tx.send(self.queue.clone());
        if resume_at.is_none() {
            self.fetch_art(&track);
        }

        let mut last_err = YtmError::NoStream;
        let mut verification_err = None;
        for attempt in 0..self.client.profile_count() {
            match self.open_stream(&track, attempt) {
                Ok(duration) => {
                    if let Some(at) = resume_at {
                        self.engine.seek(at);
                    }
                    self.engine.set_playing(true);
                    self.update(|v| {
                        v.status = Some(Status::Playing);
                        if let Some(d) = duration {
                            v.duration = d;
                        }
                    });
                    // Prepare what comes after, off the critical path.
                    if self.idx + 1 >= self.queue.len() {
                        self.extend_queue();
                    }
                    return;
                }
                Err(e) => {
                    if let YtmError::Unplayable(reason) = &e {
                        let reason = reason.to_ascii_lowercase();
                        if reason.contains("sign in") || reason.contains("not a bot") {
                            verification_err = Some(e.clone());
                        }
                    }
                    last_err = e;
                }
            }
        }
        self.engine.stop();
        let error = verification_err.unwrap_or(last_err);
        self.update(|v| v.status = Some(Status::Error(error.to_string())));
    }

    fn open_stream(&self, track: &Track, attempt: usize) -> Result<Option<f64>, YtmError> {
        let s: Stream = self.client.stream(&track.id, attempt)?;
        let fetch = StreamFetch {
            net: self.client.transport().clone(),
            url: s.url.clone(),
            ua: s.user_agent,
        };
        let len = if s.content_length > 0 {
            s.content_length
        } else {
            fetch.probe_len()?
        };
        let src = PrefetchSource::new(fetch, len);
        let info = self.engine.load(Box::new(src)).map_err(YtmError::Network)?;
        Ok(info.duration.or(s.duration))
    }

    fn fetch_art(&self, track: &Track) {
        let gen = {
            let mut g = self.art_gen.lock().unwrap();
            *g += 1;
            *g
        };
        let client = self.client.clone();
        let view = self.view.clone();
        let notify = self.notify.clone();
        let gen_cell = self.art_gen.clone();
        let t = track.clone();
        let _ = thread::Builder::new()
            .name("melora-art".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let mut candidates: Vec<(String, f32)> = Vec::new();
                if let Some(u) = &t.art_url {
                    candidates.push((art_url_sized(u, ART_PX as u32), 1.0));
                }
                candidates.push((video_thumb_url(&t.id), 0.75));
                for (url, crop) in candidates {
                    if *gen_cell.lock().unwrap() != gen {
                        return; // a newer track took over
                    }
                    let Ok(bytes) = client.fetch_bytes(&url) else {
                        continue;
                    };
                    let Ok(img) = art::decode_square(&bytes, ART_PX, crop) else {
                        continue;
                    };
                    if *gen_cell.lock().unwrap() != gen {
                        return;
                    }
                    let accent = art::accent(&img);
                    let mut v = view.lock().unwrap();
                    v.art = Some(Arc::new(img));
                    v.art_accent = Some(accent);
                    drop(v);
                    notify();
                    return;
                }
            });
    }
}

/// Reads a googlevideo URL in bounded ranges.
#[derive(Clone)]
struct StreamFetch {
    net: Arc<dyn Transport>,
    url: String,
    ua: &'static str,
}

impl StreamFetch {
    fn headers(&self) -> Vec<(&'static str, String)> {
        vec![("User-Agent", self.ua.to_owned())]
    }

    fn probe_len(&self) -> Result<u64, YtmError> {
        let r = self.net.get(&self.url, &self.headers(), Some((0, 1)))?;
        if !(200..300).contains(&r.status) {
            return Err(YtmError::Http(r.status));
        }
        r.total_len
            .ok_or_else(|| YtmError::Parse("no stream length".into()))
    }
}

impl RangeFetch for StreamFetch {
    fn fetch(&self, start: u64, end: u64) -> Result<Vec<u8>, YtmError> {
        let mut last = YtmError::NoStream;
        for _ in 0..3 {
            match self.net.get(&self.url, &self.headers(), Some((start, end))) {
                Ok(r) if (200..300).contains(&r.status) => {
                    let want = (end - start + 1) as usize;
                    let mut body = r.body;
                    if r.status == 200 && start > 0 {
                        return Err(YtmError::Parse("server ignored the byte range".into()));
                    }
                    body.truncate(want);
                    return Ok(body);
                }
                // Expired/blocked URL: retrying the same URL won't help.
                Ok(r) if r.status == 403 || r.status == 404 || r.status == 410 => {
                    return Err(YtmError::Http(r.status))
                }
                Ok(r) => last = YtmError::Http(r.status),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ytm::Response;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// A fake YouTube: JSON endpoints, an audio file and artwork.
    struct FakeNet {
        audio: Vec<u8>,
        jpeg: Vec<u8>,
        /// First player attempt (VISIONOS) is refused when set.
        block_first_client: AtomicBool,
        player_calls: AtomicUsize,
    }

    fn ok(body: Vec<u8>) -> Result<Response, YtmError> {
        Ok(Response {
            status: 200,
            body,
            total_len: None,
        })
    }

    fn track_json(id: &str, title: &str) -> String {
        format!(
            r#"{{"musicResponsiveListItemRenderer":{{"playlistItemData":{{"videoId":"{id}"}},
            "flexColumns":[{{"musicResponsiveListItemFlexColumnRenderer":{{"text":{{"runs":[{{"text":"{title}"}}]}}}}}},
            {{"musicResponsiveListItemFlexColumnRenderer":{{"text":{{"runs":[{{"text":"Artist"}},{{"text":" • "}},{{"text":"0:03"}}]}}}}}}],
            "thumbnail":{{"musicThumbnailRenderer":{{"thumbnail":{{"thumbnails":[{{"url":"https://lh3.googleusercontent.com/a=w60-h60"}}]}}}}}}}}}}"#
        )
    }

    impl Transport for FakeNet {
        fn post_json(
            &self,
            url: &str,
            _h: &[(&str, String)],
            body: &[u8],
        ) -> Result<Response, YtmError> {
            let body = String::from_utf8_lossy(body);
            if url.contains("/search") {
                let q = format!(
                    r#"{{"responseContext":{{"visitorData":"V"}},"c":[{},{}]}}"#,
                    track_json("AAAAAAAAAAA", "One"),
                    track_json("BBBBBBBBBBB", "Two")
                );
                ok(q.into_bytes())
            } else if url.contains("/next") {
                let item = |id: &str, t: &str| {
                    format!(
                        r#"{{"playlistPanelVideoRenderer":{{"videoId":"{id}","title":{{"runs":[{{"text":"{t}"}}]}},"shortBylineText":{{"runs":[{{"text":"Artist"}}]}}}}}}"#
                    )
                };
                let q = format!(
                    r#"{{"responseContext":{{"visitorData":"V"}},"c":[{},{}]}}"#,
                    item("AAAAAAAAAAA", "One"),
                    item("CCCCCCCCCCC", "Three")
                );
                ok(q.into_bytes())
            } else if url.contains("get_search_suggestions") {
                ok(br#"{"responseContext":{"visitorData":"V"}}"#.to_vec())
            } else if url.contains("/player") {
                self.player_calls.fetch_add(1, Ordering::SeqCst);
                let vision = body.contains("VISIONOS");
                if vision && self.block_first_client.load(Ordering::SeqCst) {
                    return ok(
                        br#"{"playabilityStatus":{"status":"LOGIN_REQUIRED","reason":"nope"}}"#
                            .to_vec(),
                    );
                }
                let p = format!(
                    r#"{{"playabilityStatus":{{"status":"OK"}},"videoDetails":{{"lengthSeconds":"3"}},"streamingData":{{"adaptiveFormats":[
                    {{"itag":140,"mimeType":"audio/mp4; codecs=\"mp4a.40.2\"","bitrate":130000,"url":"mock://audio","contentLength":"{}"}}]}}}}"#,
                    self.audio.len()
                );
                ok(p.into_bytes())
            } else {
                Err(YtmError::Network(format!("unexpected POST {url}")))
            }
        }

        fn get(
            &self,
            url: &str,
            _h: &[(&str, String)],
            range: Option<(u64, u64)>,
        ) -> Result<Response, YtmError> {
            if url == "mock://audio" {
                let (s, e) = range.unwrap();
                let e = (e as usize + 1).min(self.audio.len());
                return Ok(Response {
                    status: 206,
                    body: self.audio[s as usize..e].to_vec(),
                    total_len: Some(self.audio.len() as u64),
                });
            }
            if url.contains("googleusercontent") || url.contains("ytimg") {
                return ok(self.jpeg.clone());
            }
            Err(YtmError::Network(format!("unexpected GET {url}")))
        }
    }

    fn fake(block_first: bool) -> Arc<FakeNet> {
        let dir = env!("CARGO_MANIFEST_DIR");
        Arc::new(FakeNet {
            audio: std::fs::read(format!("{dir}/tests/fixtures/tone.m4a")).unwrap(),
            jpeg: std::fs::read(format!("{dir}/tests/fixtures/art.jpg")).unwrap(),
            block_first_client: AtomicBool::new(block_first),
            player_calls: AtomicUsize::new(0),
        })
    }

    fn wait_for(p: &Player, what: &str, f: impl Fn(&View) -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            if f(&p.snapshot()) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "timed out waiting for {what}: status {:?}",
            p.snapshot().status()
        );
    }

    /// Plays whatever is in the ring until the track ends, like a sound card.
    fn drain(p: &Player) {
        let mut buf = vec![0f32; 4096];
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            let r = p.engine.shared.pop(&mut buf);
            if r.ended {
                return;
            }
            if r.frames == 0 {
                thread::sleep(Duration::from_millis(2));
            }
        }
        panic!("track never ended");
    }

    #[test]
    fn search_play_art_and_autoplay_next() {
        let net = fake(false);
        let notifies = Arc::new(AtomicUsize::new(0));
        let n2 = notifies.clone();
        let p = Player::spawn(
            net,
            Arc::new(move || {
                n2.fetch_add(1, Ordering::SeqCst);
            }),
        );

        p.send(Cmd::Search("one".into()));
        wait_for(&p, "results", |v| v.results.len() == 2);
        assert_eq!(p.snapshot().results[0].title, "One");

        p.send(Cmd::PlayResult(0));
        wait_for(&p, "playing", |v| v.status() == Status::Playing);
        let v = p.snapshot();
        assert_eq!(v.track.as_ref().unwrap().id, "AAAAAAAAAAA");
        assert!(v.results.is_empty(), "results close once a song is picked");
        wait_for(&p, "artwork", |v| v.art.is_some());
        assert_eq!(p.snapshot().art.unwrap().w, ART_PX);

        // Track ends -> the radio queue's next song starts by itself.
        drain(&p);
        wait_for(&p, "next track", |v| {
            v.track.as_ref().map(|t| t.id.as_str()) == Some("CCCCCCCCCCC")
                && v.status() == Status::Playing
        });
        wait_for(&p, "queue artwork", |v| {
            matches!(v.queue_art.get("CCCCCCCCCCC"), Some(Some(_)))
        });
        assert!(notifies.load(Ordering::SeqCst) > 4);

        let queued = |id: &str, title: &str| Track {
            id: id.into(),
            title: title.into(),
            artist: "Artist".into(),
            ..Track::default()
        };
        p.send(Cmd::QueuePlayNext(queued("DDDDDDDDDDD", "Four")));
        p.send(Cmd::QueueAdd(queued("EEEEEEEEEEE", "Five")));
        wait_for(&p, "manual queue additions", |v| v.queue.len() == 4);
        assert_eq!(p.snapshot().queue_index, 1);
        p.send(Cmd::QueueMove { from: 3, to: 2 });
        wait_for(&p, "queue reorder", |v| {
            v.queue.get(2).map(|t| t.id.as_str()) == Some("EEEEEEEEEEE")
        });
        p.send(Cmd::QueueRemove(2));
        wait_for(&p, "queue removal", |v| {
            v.queue.len() == 3 && v.queue.get(2).map(|t| t.id.as_str()) == Some("DDDDDDDDDDD")
        });

        // Pause / resume.
        p.send(Cmd::Toggle);
        wait_for(&p, "paused", |v| v.status() == Status::Paused);
        assert!(!p.engine.shared.is_playing());
        p.send(Cmd::Toggle);
        wait_for(&p, "resumed", |v| v.status() == Status::Playing);

        // Previous at the start of a track goes back to the earlier song.
        p.send(Cmd::Prev);
        wait_for(&p, "previous", |v| {
            v.track.as_ref().map(|t| t.id.as_str()) == Some("AAAAAAAAAAA")
                && v.status() == Status::Playing
        });

        // A pause that outlasts the timeout wipes the song and restores the start screen.
        p.send(Cmd::ResetIfPaused);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(p.snapshot().status(), Status::Playing, "only a paused player resets");
        p.send(Cmd::Toggle);
        wait_for(&p, "paused again", |v| v.status() == Status::Paused);
        p.send(Cmd::ResetIfPaused);
        wait_for(&p, "reset", |v| v.status() == Status::Idle && v.track.is_none());
        let v = p.snapshot();
        assert!(v.art.is_none() && v.duration == 0.0);
        assert!(v.queue.is_empty());
        assert!(!p.engine.shared.is_playing());
        p.shutdown();
    }

    #[test]
    fn falls_back_to_second_client_when_first_is_refused() {
        let net = fake(true);
        let p = Player::spawn(net.clone(), Arc::new(|| {}));
        p.send(Cmd::PlayTrack(Track {
            id: "AAAAAAAAAAA".into(),
            title: "One".into(),
            ..Default::default()
        }));
        wait_for(&p, "playing", |v| v.status() == Status::Playing);
        assert!(net.player_calls.load(Ordering::SeqCst) >= 2);
        p.shutdown();
    }

    #[test]
    fn unplayable_everywhere_ends_in_error_state() {
        struct Dead;
        impl Transport for Dead {
            fn post_json(
                &self,
                _: &str,
                _: &[(&str, String)],
                _: &[u8],
            ) -> Result<Response, YtmError> {
                Ok(Response { status: 200, body: br#"{"playabilityStatus":{"status":"UNPLAYABLE","reason":"Video unavailable"}}"#.to_vec(), total_len: None })
            }
            fn get(
                &self,
                _: &str,
                _: &[(&str, String)],
                _: Option<(u64, u64)>,
            ) -> Result<Response, YtmError> {
                Err(YtmError::Network("offline".into()))
            }
        }
        let p = Player::spawn(Arc::new(Dead), Arc::new(|| {}));
        p.send(Cmd::PlayTrack(Track {
            id: "x".into(),
            ..Default::default()
        }));
        wait_for(&p, "error", |v| matches!(v.status(), Status::Error(_)));
        if let Status::Error(m) = p.snapshot().status() {
            assert!(m.contains("unavailable"), "{m}");
        }
        p.shutdown();
    }
}

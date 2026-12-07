//! Live canary: talks to the real YouTube Music. Ignored by default; the
//! nightly GitHub Action runs it with `--features canary -- --ignored`.
#![cfg(feature = "canary")]

use melora_desk::net_ureq::UreqTransport;
use melora_desk::ytm::YtmClient;

#[test]
#[ignore = "needs internet"]
fn search_and_resolve_a_stream() {
    let c = YtmClient::new(UreqTransport::new());
    let tracks = c.search("daft punk get lucky").expect("search");
    assert!(!tracks.is_empty(), "search returned nothing");
    let first = &tracks[0];
    println!("first result: {} - {} ({})", first.artist, first.title, first.id);

    let mut last = None;
    for attempt in 0..c.profile_count() {
        match c.stream(&first.id, attempt) {
            Ok(s) => {
                println!("stream via {} itag {} len {}", s.client, s.itag, s.content_length);
                // Prove the URL actually serves bytes in the way the app asks.
                let r = melora_desk::ytm::Transport::get(
                    c.transport(),
                    &s.url,
                    &[("User-Agent", s.user_agent.to_owned())],
                    Some((0, 65_535)),
                )
                .expect("range request");
                assert!(r.status == 206 || r.status == 200, "status {}", r.status);
                assert!(r.body.len() > 1000, "tiny body");
                return;
            }
            Err(e) => {
                println!("attempt {attempt} failed: {e}");
                last = Some(e);
            }
        }
    }
    panic!("no client profile produced a working stream: {last:?}");
}

#[test]
#[ignore = "needs internet"]
fn up_next_returns_a_queue() {
    let c = YtmClient::new(UreqTransport::new());
    let q = c.up_next("dQw4w9WgXcQ").expect("next");
    assert!(q.len() >= 2, "queue too short: {}", q.len());
}

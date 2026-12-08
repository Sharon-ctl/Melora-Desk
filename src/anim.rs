//! Small, platform-independent animation helpers for the UI.

/// Ease `cur` toward `target` with time constant `tau` seconds (frame-rate
/// independent). Returns true while it is still moving.
pub fn approach(cur: &mut f32, target: f32, dt: f32, tau: f32) -> bool {
    let d = target - *cur;
    if d.abs() < 0.004 {
        *cur = target;
        return false;
    }
    let k = 1.0 - (-dt.max(0.0) / tau.max(0.001)).exp();
    *cur += d * k;
    true
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Ease-out cubic.
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Turns the audio clock (which advances in buffer-sized steps) into a
/// continuous playhead for the progress bar, and holds a pending seek target
/// on screen until the decoder catches up so the bar never snaps back.
#[derive(Default)]
pub struct PosSmoother {
    anchor: Option<(f64, f64)>, // (position, time)
    seek: Option<(f64, f64)>,   // (target, time)
}

impl PosSmoother {
    pub fn seek(&mut self, target: f64, now: f64) {
        self.seek = Some((target, now));
        self.anchor = None;
    }

    pub fn reset(&mut self) {
        self.anchor = None;
        self.seek = None;
    }

    pub fn seeking(&self) -> bool {
        self.seek.is_some()
    }

    pub fn display(&mut self, engine: f64, playing: bool, now: f64) -> f64 {
        if let Some((target, at)) = self.seek {
            let waited = now - at;
            if ((engine - target).abs() < 0.8 && waited > 0.03) || waited > 1.5 {
                self.seek = None;
                self.anchor = Some((engine, now));
            } else {
                return target;
            }
        }
        if !playing {
            self.anchor = None;
            return engine;
        }
        match self.anchor {
            None => {
                self.anchor = Some((engine, now));
                engine
            }
            Some((p, at)) => {
                let predicted = p + (now - at);
                let err = engine - predicted;
                if err.abs() > 0.35 {
                    self.anchor = Some((engine, now));
                    engine
                } else {
                    let v = predicted + err * 0.08;
                    self.anchor = Some((v, now));
                    v
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approach_converges_and_stops() {
        let mut v = 0.0;
        let mut frames = 0;
        while approach(&mut v, 1.0, 0.016, 0.06) {
            frames += 1;
            assert!(frames < 200);
        }
        assert_eq!(v, 1.0);
        assert!(frames > 5 && frames < 60, "{frames}");
    }

    #[test]
    fn playhead_is_continuous_despite_chunky_clock() {
        let mut s = PosSmoother::default();
        let mut last = s.display(10.0, true, 0.0);
        // Engine clock only moves every 100 ms, UI asks every 16 ms.
        for i in 1..200 {
            let now = i as f64 * 0.016;
            let engine = 10.0 + (now * 10.0).floor() / 10.0;
            let p = s.display(engine, true, now);
            assert!(p >= last - 1e-9, "went backwards at {i}: {p} < {last}");
            assert!(p - last < 0.03, "jumped {} at {i}", p - last);
            assert!((p - engine).abs() < 0.2);
            last = p;
        }
    }

    #[test]
    fn seek_target_is_held_until_decoder_arrives() {
        let mut s = PosSmoother::default();
        s.display(5.0, true, 0.0);
        s.seek(120.0, 1.0);
        assert_eq!(s.display(5.2, true, 1.05), 120.0);
        assert_eq!(s.display(5.3, true, 1.2), 120.0);
        assert!(s.seeking());
        let p = s.display(120.1, true, 1.3);
        assert!((p - 120.1).abs() < 0.01 && !s.seeking());
    }

    #[test]
    fn stuck_seek_gives_up() {
        let mut s = PosSmoother::default();
        s.seek(90.0, 0.0);
        assert_eq!(s.display(3.0, true, 1.0), 90.0);
        assert_eq!(s.display(3.0, true, 1.6), 3.0);
    }

    #[test]
    fn resyncs_after_a_jump_and_follows_pause() {
        let mut s = PosSmoother::default();
        s.display(1.0, true, 0.0);
        assert_eq!(s.display(60.0, true, 0.016), 60.0);
        assert_eq!(s.display(60.0, false, 0.5), 60.0);
    }
}

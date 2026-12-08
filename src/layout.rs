//! Pure geometry: where things go for any taskbar edge, thickness and DPI.
//!
//! Nothing here touches Windows, so the "adapts to any layout" logic is
//! unit-tested on every platform.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Top,
    Right,
    Bottom,
}

impl Edge {
    pub fn vertical(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Self {
        Self::new(l, t, r - l, b - t)
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn inflate(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x - dx, self.y - dy, self.w + 2 * dx, self.h + 2 * dy)
    }

    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// Scale a 96-dpi measurement.
pub fn scale(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi as i64 + 48) / 96) as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Art,
    Prev,
    Play,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarLayout {
    pub w: i32,
    pub h: i32,
    pub art: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
}

impl BarLayout {
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        // Buttons first, so a tight layout still favours them over the art.
        if self.prev.contains(x, y) {
            Some(Hit::Prev)
        } else if self.play.contains(x, y) {
            Some(Hit::Play)
        } else if self.next.contains(x, y) {
            Some(Hit::Next)
        } else if self.art.contains(x, y) {
            Some(Hit::Art)
        } else {
            None
        }
    }
}

/// Layout of the compact bar for a taskbar of the given thickness (pixels,
/// already DPI-scaled) lying along `edge`.
///
/// Horizontal taskbars get a row: artwork, previous, play/pause, next.
/// Vertical taskbars get a column in the same order, sized to fit the
/// thickness, so it works for the narrowest custom taskbar too.
pub fn bar_layout(edge: Edge, thickness: i32) -> BarLayout {
    let t = thickness.max(16);
    let pad = (t * 14 / 100).clamp(2, 10);
    let inner = (t - 2 * pad).max(12);
    let gap = (inner / 10).max(1);

    if !edge.vertical() {
        let art = Rect::new(pad, pad, inner, inner);
        let btn = inner * 9 / 10;
        let by = pad + (inner - btn) / 2;
        let x0 = art.right() + gap * 2;
        let prev = Rect::new(x0, by, btn, btn);
        let play = Rect::new(prev.right() + gap, by, btn, btn);
        let next = Rect::new(play.right() + gap, by, btn, btn);
        BarLayout {
            w: next.right() + pad,
            h: t,
            art,
            prev,
            play,
            next,
        }
    } else {
        let art = Rect::new(pad, pad, inner, inner);
        let btn = inner;
        let prev = Rect::new(pad, art.bottom() + gap * 2, btn, btn);
        let play = Rect::new(pad, prev.bottom() + gap, btn, btn);
        let next = Rect::new(pad, play.bottom() + gap, btn, btn);
        BarLayout {
            w: t,
            h: next.bottom() + pad,
            art,
            prev,
            play,
            next,
        }
    }
}

/// Where the bar goes, in the same coordinate space as `taskbar`/`tray`.
/// It sits flush against the notification area (or the taskbar's far end if
/// there is none).
pub fn place_bar(
    edge: Edge,
    taskbar: Rect,
    tray: Option<Rect>,
    l: &BarLayout,
    margin: i32,
) -> Rect {
    if !edge.vertical() {
        let right = tray.map_or(taskbar.right(), |t| t.x) - margin;
        let x = (right - l.w).max(taskbar.x);
        Rect::new(x, taskbar.y, l.w.min(taskbar.w), taskbar.h)
    } else {
        let bottom = tray.map_or(taskbar.bottom(), |t| t.y) - margin;
        let y = (bottom - l.h).max(taskbar.y);
        Rect::new(taskbar.x, y, taskbar.w, l.h.min(taskbar.h))
    }
}

/// Where the flyout opens: on the screen side of the taskbar, centred on the
/// bar, clamped into the monitor's work area.
pub fn place_flyout(
    edge: Edge,
    taskbar: Rect,
    bar: Rect,
    work: Rect,
    size: (i32, i32),
    gap: i32,
) -> (i32, i32) {
    let (w, h) = size;
    let (cx, cy) = bar.center();
    let (x, y) = match edge {
        Edge::Bottom => (cx - w / 2, taskbar.y - h - gap),
        Edge::Top => (cx - w / 2, taskbar.bottom() + gap),
        Edge::Left => (taskbar.right() + gap, cy - h / 2),
        Edge::Right => (taskbar.x - w - gap, cy - h / 2),
    };
    let x = x.clamp(work.x + gap, (work.right() - w - gap).max(work.x));
    let y = y.clamp(work.y + gap, (work.bottom() - h - gap).max(work.y));
    (x, y)
}

// ---------------------------------------------------------------- flyout

pub const FLYOUT_W: i32 = 300;
pub const FLYOUT_H: i32 = 508;
pub const FLYOUT_UPDATE_H: i32 = 554;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlyoutLayout {
    pub w: i32,
    pub h: i32,
    pub art: Rect,
    pub title: Rect,
    pub artist: Rect,
    pub progress: Rect,
    pub time_l: Rect,
    pub time_r: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    pub shuffle: Rect,
    pub search: Rect,
    pub queue_button: Rect,
    pub update: Rect,
    pub update_button: Rect,
    pub volume: Rect,
    pub repeat: Rect,
    pub row_h: i32,
}

/// `dpi` scales all the 96-dpi design numbers.
pub fn flyout_layout(dpi: u32, update_available: bool) -> FlyoutLayout {
    let s = |v| scale(v, dpi);
    let w = s(FLYOUT_W);
    let pad = s(16);
    let art_sz = w - 2 * pad;
    let art = Rect::new(pad, pad, art_sz, art_sz);
    let title = Rect::new(pad, art.bottom() + s(10), art_sz, s(24));
    let artist = Rect::new(pad, title.bottom(), art_sz, s(20));
    let progress = Rect::new(pad, artist.bottom() + s(14), art_sz, s(4));
    let time_l = Rect::new(pad, progress.bottom() + s(6), s(60), s(16));
    let time_r = Rect::new(w - pad - s(60), progress.bottom() + s(6), s(60), s(16));
    let btn = s(34);
    let by = time_l.bottom() + s(4);
    let gap = s(8);
    let total = btn * 5 + gap * 4;
    let first = (w - total) / 2;
    let shuffle = Rect::new(first, by, btn, btn);
    let prev = Rect::new(shuffle.right() + gap, by, btn, btn);
    let play = Rect::new(prev.right() + gap, by, btn, btn);
    let next = Rect::new(play.right() + gap, by, btn, btn);
    let controls_y = play.bottom() + s(8);
    let repeat = Rect::new(next.right() + gap, by, btn, btn);
    let volume = Rect::new(pad + s(25), controls_y + s(4), s(80), s(16));
    let search = Rect::new(pad, controls_y + s(38), art_sz, s(32));
    let queue_button = Rect::new(search.right() - s(72), search.y + s(4), s(66), s(24));
    let update = Rect::new(pad, search.bottom() + s(8), art_sz, s(42));
    let update_button = Rect::new(w - pad - s(74), update.y + s(7), s(66), s(28));
    let h = if update_available {
        update.bottom() + s(10)
    } else {
        search.bottom() + s(14)
    };
    FlyoutLayout {
        w,
        h,
        art,
        title,
        artist,
        progress,
        time_l,
        time_r,
        prev,
        play,
        next,
        shuffle,
        search,
        queue_button,
        update,
        update_button,
        volume,
        repeat,
        row_h: s(48),
    }
}

impl FlyoutLayout {
    /// Search-result row `i` (they replace the artwork while visible).
    pub fn result_row(&self, i: usize) -> Rect {
        Rect::new(
            self.art.x,
            self.art.y + self.row_h * i as i32,
            self.art.w,
            self.row_h,
        )
    }

    pub fn max_rows(&self) -> usize {
        // Search results replace the artwork panel, so every complete row must
        // fit within that panel. The title area below the artwork is not part
        // of the result container.
        (self.art.h / self.row_h).max(1) as usize
    }

    pub fn queue_row(&self, visible_index: usize) -> Rect {
        Rect::new(
            self.art.x + self.row_h / 6,
            self.art.y + self.row_h + self.row_h * visible_index as i32,
            self.art.w - self.row_h / 3,
            self.row_h,
        )
    }

    pub fn queue_action(&self, visible_index: usize, action: usize) -> Rect {
        let row = self.queue_row(visible_index);
        let side = row.h * 11 / 20;
        let gap = row.h / 24;
        let x = row.right() - 3 * side - 2 * gap + action as i32 * (side + gap);
        Rect::new(x, row.y + (row.h - side) / 2, side, side)
    }

    pub fn max_queue_rows(&self) -> usize {
        ((self.art.h - self.row_h) / self.row_h).max(1) as usize
    }

    /// Fraction 0..=1 along the progress bar for a mouse x.
    pub fn progress_fraction(&self, x: i32) -> f64 {
        ((x - self.progress.x) as f64 / self.progress.w.max(1) as f64).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling() {
        assert_eq!(scale(100, 96), 100);
        assert_eq!(scale(100, 144), 150);
        assert_eq!(scale(10, 120), 13);
    }

    #[test]
    fn horizontal_bar_fits_thickness() {
        for t in [24, 32, 40, 48, 60, 72] {
            let l = bar_layout(Edge::Bottom, t);
            assert_eq!(l.h, t);
            for r in [l.art, l.prev, l.play, l.next] {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= l.w && r.bottom() <= l.h,
                    "t={t} {r:?}"
                );
            }
            // Buttons never overlap.
            assert!(l.prev.right() <= l.play.x && l.play.right() <= l.next.x);
            assert!(l.art.right() <= l.prev.x);
        }
    }

    #[test]
    fn vertical_bar_fits_thickness() {
        for t in [32, 48, 62, 100] {
            let l = bar_layout(Edge::Left, t);
            assert_eq!(l.w, t);
            for r in [l.art, l.prev, l.play, l.next] {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= l.w && r.bottom() <= l.h,
                    "t={t} {r:?}"
                );
            }
            assert!(
                l.art.bottom() <= l.prev.y
                    && l.prev.bottom() <= l.play.y
                    && l.play.bottom() <= l.next.y
            );
        }
    }

    #[test]
    fn hit_testing() {
        let l = bar_layout(Edge::Bottom, 48);
        let (x, y) = l.play.center();
        assert_eq!(l.hit(x, y), Some(Hit::Play));
        let (x, y) = l.art.center();
        assert_eq!(l.hit(x, y), Some(Hit::Art));
        assert_eq!(l.hit(l.w + 5, 5), None);
    }

    #[test]
    fn bar_sits_next_to_tray_on_every_edge() {
        // Bottom taskbar 1920 wide, 48 tall, tray at x=1700..1920
        let tb = Rect::new(0, 1032, 1920, 48);
        let tray = Rect::new(1700, 1032, 220, 48);
        let l = bar_layout(Edge::Bottom, 48);
        let b = place_bar(Edge::Bottom, tb, Some(tray), &l, 4);
        assert_eq!(b.right(), 1696);
        assert_eq!((b.y, b.h), (1032, 48));

        // Top taskbar behaves the same.
        let tb = Rect::new(0, 0, 1920, 40);
        let l = bar_layout(Edge::Top, 40);
        let b = place_bar(Edge::Top, tb, None, &l, 4);
        assert_eq!(b.right(), 1916);

        // Left taskbar: bar stacks above the tray at the bottom.
        let tb = Rect::new(0, 0, 62, 1080);
        let tray = Rect::new(0, 940, 62, 140);
        let l = bar_layout(Edge::Left, 62);
        let b = place_bar(Edge::Left, tb, Some(tray), &l, 4);
        assert_eq!(b.bottom(), 936);
        assert_eq!((b.x, b.w), (0, 62));

        // Right taskbar.
        let tb = Rect::new(1858, 0, 62, 1080);
        let b = place_bar(Edge::Right, tb, None, &bar_layout(Edge::Right, 62), 0);
        assert_eq!(b.x, 1858);
    }

    #[test]
    fn bar_never_leaves_a_tiny_taskbar() {
        let tb = Rect::new(0, 0, 100, 48);
        let l = bar_layout(Edge::Bottom, 48);
        let b = place_bar(Edge::Bottom, tb, Some(Rect::new(80, 0, 20, 48)), &l, 4);
        assert!(b.x >= 0 && b.w <= 100);
    }

    #[test]
    fn flyout_opens_on_the_screen_side_and_stays_on_screen() {
        let work = Rect::new(0, 0, 1920, 1032);
        let size = (300, 484);
        // Bottom: above the taskbar.
        let tb = Rect::new(0, 1032, 1920, 48);
        let bar = Rect::new(1500, 1032, 150, 48);
        let (x, y) = place_flyout(Edge::Bottom, tb, bar, work, size, 8);
        assert_eq!(y, 1032 - 484 - 8);
        assert!(x >= 0 && x + 300 <= 1920);
        // Bar at the far right: clamped.
        let bar = Rect::new(1850, 1032, 70, 48);
        let (x, _) = place_flyout(Edge::Bottom, tb, bar, work, size, 8);
        assert_eq!(x, 1920 - 300 - 8);
        // Top: below the taskbar.
        let tb = Rect::new(0, 0, 1920, 40);
        let (_, y) = place_flyout(
            Edge::Top,
            tb,
            Rect::new(1500, 0, 150, 40),
            Rect::new(0, 40, 1920, 1040),
            size,
            8,
        );
        assert_eq!(y, 48);
        // Left: right of the taskbar; Right: left of it.
        let tb = Rect::new(0, 0, 62, 1080);
        let (x, y) = place_flyout(
            Edge::Left,
            tb,
            Rect::new(0, 800, 62, 160),
            Rect::new(62, 0, 1858, 1080),
            size,
            8,
        );
        assert_eq!(x, 70);
        assert!(y + 484 <= 1080);
        let tb = Rect::new(1858, 0, 62, 1080);
        let (x, _) = place_flyout(
            Edge::Right,
            tb,
            Rect::new(1858, 800, 62, 160),
            Rect::new(0, 0, 1858, 1080),
            size,
            8,
        );
        assert_eq!(x, 1858 - 300 - 8);
    }

    #[test]
    fn flyout_layout_is_consistent_at_all_dpis() {
        for dpi in [96, 120, 144, 192] {
            let l = flyout_layout(dpi, false);
            assert_eq!(l.w, scale(300, dpi));
            assert!(l.search.bottom() < l.h);
            assert!(l.art.bottom() < l.title.y);
            assert!(l.progress.bottom() <= l.time_l.y);
            assert!(l.play.bottom() < l.search.y);
            assert!(l.max_rows() >= 4);
            for i in 0..l.max_rows() {
                let row = l.result_row(i);
                assert!(l.art.contains(row.x, row.y));
                assert!(l.art.contains(row.right() - 1, row.bottom() - 1));
            }
            assert!(l.search.contains(l.queue_button.x, l.queue_button.y));
            assert!(l
                .search
                .contains(l.queue_button.right() - 1, l.queue_button.bottom() - 1));
            for i in 0..l.max_queue_rows() {
                let row = l.queue_row(i);
                assert!(l.art.contains(row.x, row.y));
                assert!(l.art.contains(row.right() - 1, row.bottom() - 1));
                for action in 0..3 {
                    assert!(row.contains(l.queue_action(i, action).x, l.queue_action(i, action).y));
                }
            }
            assert_eq!(l.progress_fraction(l.progress.x - 10), 0.0);
            assert_eq!(l.progress_fraction(l.progress.right() + 10), 1.0);
        }
        let l = flyout_layout(96, false);
        assert!(
            (l.h - FLYOUT_H).abs() <= 4,
            "design height drifted: {}",
            l.h
        );
        assert_eq!(flyout_layout(96, true).h, FLYOUT_UPDATE_H);
    }
}

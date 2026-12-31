//! Bounded event-driven motion. Nothing runs unless the main GUI receives a
//! target change; the native caller drives a short paint burst, never an idle loop.
use std::time::{Duration, Instant};
pub const BURST_MS: u64 = 150;
const TRACK_CAP: usize = 4;

#[derive(Clone, Copy)]
struct Track<K> {
    key: K,
    from: u8,
    to: u8,
    start: Instant,
}
impl<K> Track<K> {
    fn value(&self, now: Instant) -> u8 {
        let elapsed = now
            .saturating_duration_since(self.start)
            .as_millis()
            .min(u128::from(BURST_MS)) as i64;
        // Cubic easing with fixed-point scale 1024; bounded and deterministic.
        let p = elapsed * 1024 / BURST_MS as i64;
        let ease = p * p * (3072 - 2 * p) / (1024 * 1024);
        (i64::from(self.from) + (i64::from(self.to) - i64::from(self.from)) * ease / 1024)
            .clamp(0, 255) as u8
    }
    fn running(&self, now: Instant) -> bool {
        self.from != self.to
            && now.saturating_duration_since(self.start) < Duration::from_millis(BURST_MS)
    }
}
/// One finite auto-hide motion, using the same easing as interactive tiles.
pub struct SlideMotion(Track<()>);
impl SlideMotion {
    pub fn new(hiding: bool, now: Instant) -> Self {
        let (from, to) = if hiding { (0, 255) } else { (255, 0) };
        Self(Track {
            key: (),
            from,
            to,
            start: now,
        })
    }
    pub fn hiding(&self) -> bool {
        self.0.to == 255
    }
    pub fn amount(&self, now: Instant) -> u8 {
        self.0.value(now)
    }
    pub fn running(&self, now: Instant) -> bool {
        self.0.running(now)
    }
}

pub struct Transition<K> {
    tracks: Vec<Track<K>>,
    target: Option<K>,
}
impl<K> Default for Transition<K> {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            target: None,
        }
    }
}
impl<K: Copy + Eq> Transition<K> {
    pub fn value(&self, key: K, now: Instant) -> u8 {
        self.tracks
            .iter()
            .find(|t| t.key == key)
            .map_or(0, |t| t.value(now))
    }
    pub fn running(&self, now: Instant) -> bool {
        self.tracks.iter().any(|t| t.running(now))
    }
    pub fn snap(&mut self, target: Option<K>, now: Instant) {
        self.target = target;
        self.tracks.clear();
        if let Some(key) = target {
            self.tracks.push(Track {
                key,
                from: 255,
                to: 255,
                start: now,
            });
        }
    }
    pub fn retarget(&mut self, target: Option<K>, now: Instant, animate: bool) {
        if !animate {
            self.snap(target, now);
            return;
        }
        if self.target == target {
            return;
        }
        self.target = target;
        for t in &mut self.tracks {
            t.from = t.value(now);
            t.to = if Some(t.key) == target { 255 } else { 0 };
            t.start = now;
        }
        self.tracks.retain(|t| t.from > 0 || t.to > 0);
        if let Some(key) = target {
            if !self.tracks.iter().any(|t| t.key == key) {
                if self.tracks.len() >= TRACK_CAP {
                    if let Some((i, _)) = self.tracks.iter().enumerate().min_by_key(|(_, t)| t.from)
                    {
                        self.tracks.remove(i);
                    }
                }
                self.tracks.push(Track {
                    key,
                    from: 0,
                    to: 255,
                    start: now,
                });
            }
        }
    }
    pub fn settle(&mut self, now: Instant) {
        self.tracks.retain(|t| t.running(now) || t.to > 0);
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Visual {
    pub hover: u8,
    pub press: u8,
    pub active: u8,
}
impl Visual {
    pub fn displacement(self, dpi: u32) -> i32 {
        let scale = |dip: i32| dip * dpi.clamp(48, 768) as i32 / 96;
        let up = (scale(2) * i32::from(self.hover) + 127) / 255;
        let down = (scale(1) * i32::from(self.press) + 127) / 255;
        down - up
    }
    pub fn pill_alpha(self) -> u8 {
        let level = |v: u8, max: u16| ((u16::from(v) * max + 127) / 255) as u8;
        level(self.hover, 20)
            .max(level(self.active, 31))
            .max(level(self.press, 40))
    }
}
pub struct Motion<K> {
    pub hover: Transition<K>,
    pub press: Transition<K>,
    pub active: Transition<K>,
}
impl<K> Default for Motion<K> {
    fn default() -> Self {
        Self {
            hover: Transition::default(),
            press: Transition::default(),
            active: Transition::default(),
        }
    }
}
impl<K: Copy + Eq> Motion<K> {
    pub fn retarget(
        &mut self,
        hover: Option<K>,
        press: Option<K>,
        active: Option<K>,
        now: Instant,
        animate: bool,
    ) {
        self.hover.retarget(hover, now, animate);
        self.press.retarget(press, now, animate);
        self.active.retarget(active, now, animate);
    }
    pub fn visual(&self, key: K, now: Instant) -> Visual {
        Visual {
            hover: self.hover.value(key, now),
            press: self.press.value(key, now),
            active: self.active.value(key, now),
        }
    }
    pub fn running(&self, now: Instant) -> bool {
        self.hover.running(now) || self.press.running(now) || self.active.running(now)
    }
    pub fn settle(&mut self, now: Instant) {
        self.hover.settle(now);
        self.press.settle(now);
        self.active.settle(now);
    }
}
pub fn blend_color(from: u32, to: u32, amount: u8) -> u32 {
    let mix = |shift: u32| {
        let a = (from >> shift) & 255;
        let b = (to >> shift) & 255;
        (a * u32::from(255 - amount) + b * u32::from(amount) + 127) / 255
    };
    mix(0) | (mix(8) << 8) | (mix(16) << 16)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slide_finite_and_directional() {
        let start = Instant::now();
        let middle = start + Duration::from_millis(75);
        let end = start + Duration::from_millis(BURST_MS);
        for hiding in [false, true] {
            let slide = SlideMotion::new(hiding, start);
            assert_eq!(slide.hiding(), hiding);
            assert!(slide.running(start));
            assert_eq!(slide.amount(start), if hiding { 0 } else { 255 });
            assert!((100..=155).contains(&slide.amount(middle)));
            assert_eq!(slide.amount(end), if hiding { 255 } else { 0 });
            assert!(!slide.running(end));
        }
    }
    #[test]
    fn finite_motion_burst_and_reduced_motion() {
        let start = Instant::now();
        let mid = start + Duration::from_millis(75);
        let end = start + Duration::from_millis(150);
        let mut m = Motion::<u32>::default();
        m.retarget(Some(1), None, Some(3), start, true);
        assert!(m.running(start));
        assert_eq!(m.visual(1, start).hover, 0);
        assert!((100..155).contains(&m.visual(1, mid).hover));
        assert_eq!(m.visual(1, end).hover, 255);
        assert!(!m.running(end));
        m.settle(end);
        assert_eq!(m.visual(1, end).hover, 255);
        assert_eq!(m.visual(3, end).active, 255);
        m.retarget(Some(2), Some(2), None, end, false);
        assert!(!m.running(end));
        assert_eq!(
            m.visual(2, end),
            Visual {
                hover: 255,
                press: 255,
                active: 0
            }
        );
        assert_eq!(m.visual(3, end).active, 0);
    }
    #[test]
    fn rapid_retarget_continuous_and_bounded() {
        let start = Instant::now();
        let mut t = Transition::<u32>::default();
        t.retarget(Some(1), start, true);
        let mid = start + Duration::from_millis(50);
        let before = t.value(1, mid);
        t.retarget(Some(2), mid, true);
        assert_eq!(t.value(1, mid), before);
        for i in 3..30 {
            t.retarget(Some(i), mid + Duration::from_millis(i as u64), true);
            assert!(t.tracks.len() <= TRACK_CAP);
        }
        let done = start + Duration::from_secs(1);
        t.settle(done);
        assert_eq!(t.value(29, done), 255);
        assert!(!t.running(done));
        assert_eq!(t.tracks.len(), 1);
    }
    #[test]
    fn visual_offsets_and_colors_are_bounded() {
        assert_eq!(
            Visual {
                hover: 255,
                ..Visual::default()
            }
            .displacement(192),
            -4
        );
        assert_eq!(
            Visual {
                press: 255,
                ..Visual::default()
            }
            .displacement(192),
            2
        );
        assert_eq!(
            Visual {
                active: 255,
                ..Visual::default()
            }
            .pill_alpha(),
            31
        );
        assert_eq!(
            Visual {
                hover: 255,
                ..Visual::default()
            }
            .pill_alpha(),
            20
        );
        assert_eq!(blend_color(0, 0xffcd60, 0), 0);
        assert_eq!(blend_color(0, 0xffcd60, 255), 0xffcd60);
    }
}

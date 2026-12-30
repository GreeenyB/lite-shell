//! A compact desktop bar. Pure placement and command routing are tested on every host.
use shell_core::{Action, Context, Error, Event, Module, State, View};

pub struct BarModule;
impl Module for BarModule {
    fn init(&mut self, _: &mut Context) -> Result<(), Error> {
        Ok(())
    }
    fn on_event(&mut self, e: &Event, ctx: &mut Context) -> Result<(), Error> {
        if let Event::Click(i) = e {
            let a = match *i {
                0 if ctx.state.files_enabled => Some(Action::OpenFiles),
                1 => Some(Action::Quit),
                i if i >= 2 => ctx
                    .state
                    .windows
                    .get(i - 2)
                    .map(|w| Action::ToggleWindow(w.id)),
                _ => None,
            };
            if let Some(a) = a {
                ctx.bus.push(a)?;
            }
        }
        Ok(())
    }
    fn render(&self, s: &State) -> View {
        View {
            labels: s.windows.iter().map(|w| w.title.clone()).collect(),
        }
    }
    fn shutdown(&mut self, _: &mut Context) {}
}

#[cfg(any(windows, test))]
mod layout {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Item {
        Files,
        Window(usize),
        Next,
        Clock,
        Close,
    }
    pub type Slots = Vec<(i32, i32, Item)>;
    pub fn place(width: i32, dpi: u32, files: bool, count: usize, page: usize) -> (Slots, usize) {
        let scale = |n: i32| (i64::from(n) * i64::from(dpi.clamp(48, 768)) / 96) as i32;
        let width = width.max(0);
        let mut s = Vec::new();
        let mut l = 0;
        let mut r = width;
        let c = scale(38).min(r);
        if c > 0 {
            r -= c;
            s.push((r, width, Item::Close));
        }
        let c = scale(65).min(r);
        if c > 0 {
            s.push((r - c, r, Item::Clock));
            r -= c;
        }
        if files {
            let w = scale(64).min(r);
            if w > 0 {
                s.push((0, w, Item::Files));
                l += w;
            }
        }
        let free = r - l;
        let n = (free / scale(88).max(1)) as usize;
        let overflow = count > n;
        let next = if overflow { scale(36).min(free) } else { 0 };
        let per = if count == 0 || free <= next {
            0
        } else {
            (((free - next) / scale(88).max(1)) as usize)
                .max(1)
                .min(count)
        };
        let pages = if per == 0 { 1 } else { count.div_ceil(per) };
        let start = page.min(pages - 1).saturating_mul(per);
        let k = per.min(count - start);
        let end = r - next;
        for j in 0..k {
            let left = l + ((i64::from(end - l) * j as i64) / k as i64) as i32;
            let right = l + ((i64::from(end - l) * (j + 1) as i64) / k as i64) as i32;
            if right > left {
                s.push((left, right, Item::Window(start + j)));
            }
        }
        if next > 0 && pages > 1 {
            s.push((end, r, Item::Next));
        }
        (s, pages)
    }
}
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::run;

#[cfg(test)]
mod tests {
    use super::*;
    use layout::*;
    #[test]
    fn optional_files_never_dispatch_when_disabled() {
        let mut c = Context::default();
        let mut m = BarModule;
        c.state.files_enabled = false;
        m.on_event(&Event::Click(0), &mut c).unwrap();
        assert!(c.bus.pop().is_none());
        c.state.files_enabled = true;
        m.on_event(&Event::Click(0), &mut c).unwrap();
        assert!(matches!(c.bus.pop(), Some(Action::OpenFiles)));
        m.on_event(&Event::Click(999), &mut c).unwrap();
        assert!(c.bus.pop().is_none());
    }
    #[test]
    fn visible_window_and_exit_commands_preserve_identity() {
        let mut ctx = Context::default();
        ctx.state.windows.push(shell_core::WindowInfo {
            id: 775,
            title: "Test".into(),
        });
        let mut m = BarModule;
        m.on_event(&Event::Click(2), &mut ctx).unwrap();
        assert_eq!(ctx.bus.pop(), Some(Action::ToggleWindow(775)));
        m.on_event(&Event::Click(1), &mut ctx).unwrap();
        assert_eq!(ctx.bus.pop(), Some(Action::Quit));
    }
    #[test]
    fn tiles_stay_in_bounds_do_not_overlap() {
        for w in [0, 1, 24, 82, 180, 480, 2560] {
            for dpi in [48, 96, 144, 192, 768] {
                let (mut s, _) = place(w, dpi, true, 70, 999);
                s.sort_by_key(|x| x.0);
                assert!(s.iter().all(|(a, b, _)| *a >= 0 && b > a && *b <= w));
                assert!(s.windows(2).all(|p| p[0].1 <= p[1].0));
            }
        }
    }
    #[test]
    fn paging_shows_every_window() {
        let mut seen = vec![];
        let (_, n) = place(700, 96, false, 29, 0);
        for p in 0..n {
            for (_, _, i) in place(700, 96, false, 29, p).0 {
                if let Item::Window(i) = i {
                    seen.push(i)
                }
            }
        }
        assert_eq!(seen, (0..29).collect::<Vec<_>>());
    }
}

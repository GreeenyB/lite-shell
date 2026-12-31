//! Bounded local launcher and monitor placement; no automation or indexing.
use shell_core::{Accent, Theme};

pub(crate) const ITEM_CAP: usize = 128;
pub(crate) const LABEL_CAP: usize = 160;
pub(crate) const FILTER_CAP: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlyoutAction {
    Focus { id: isize, pid: u32 },
    Pin { index: usize },
    Files,
}
#[derive(Clone, Debug)]
pub(crate) struct LauncherItem {
    pub label: String,
    pub action: FlyoutAction,
}
/// Labels, not executable paths or command lines, are used for rendering and filtering.
pub(crate) fn clean_label(s: &str, limit: usize) -> String {
    s.chars()
        .take(limit)
        .map(|c| {
            if c.is_control() || matches!(c, '\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
pub(crate) fn bounded_items(items: Vec<LauncherItem>) -> Vec<LauncherItem> {
    items
        .into_iter()
        .take(ITEM_CAP)
        .filter_map(|mut item| {
            item.label = clean_label(&item.label, LABEL_CAP);
            (!item.label.trim().is_empty()).then_some(item)
        })
        .collect()
}
pub(crate) fn filtered(items: &[LauncherItem], query: &str) -> Vec<usize> {
    let q = clean_label(query, FILTER_CAP).to_lowercase();
    items
        .iter()
        .take(ITEM_CAP)
        .enumerate()
        .filter_map(|(i, item)| item.label.to_lowercase().contains(&q).then_some(i))
        .collect()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BoxRect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}
impl BoxRect {
    pub fn width(self) -> i32 {
        self.r.saturating_sub(self.l).max(0)
    }
    pub fn height(self) -> i32 {
        self.b.saturating_sub(self.t).max(0)
    }
}
/// Prefer space above the anchor, then below. Otherwise clamp the whole
/// panel to the monitor work area. Never use primary-monitor assumptions.
pub(crate) fn popup_rect(
    work: BoxRect,
    anchor: BoxRect,
    width: i32,
    height: i32,
    gap: i32,
) -> Option<BoxRect> {
    if work.width() < 2 || work.height() < 2 || width <= 0 || height <= 0 {
        return None;
    }
    let g = gap.clamp(0, work.width().min(work.height()) / 4);
    let (l, t, r, b) = (
        i64::from(work.l) + i64::from(g),
        i64::from(work.t) + i64::from(g),
        i64::from(work.r) - i64::from(g),
        i64::from(work.b) - i64::from(g),
    );
    let w = i64::from(width).min(r - l);
    let h = i64::from(height).min(b - t);
    if w <= 0 || h <= 0 {
        return None;
    }
    let x = (i64::from(anchor.r) - w).clamp(l, r - w);
    let above = i64::from(anchor.t) - i64::from(g) - h;
    let below = i64::from(anchor.b) + i64::from(g);
    let y = if above >= t && above + h <= b {
        above
    } else if below >= t && below + h <= b {
        below
    } else {
        above.clamp(t, b - h)
    };
    Some(BoxRect {
        l: x as i32,
        t: y as i32,
        r: (x + w) as i32,
        b: (y + h) as i32,
    })
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Palette {
    pub bg: u32,
    pub field: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub selected: u32,
    pub selected_text: u32,
    pub border: u32,
}
/// All colors here are RGB; native GDI conversion changes to COLORREF.
pub(crate) fn palette(t: Theme, accent: Accent) -> Palette {
    let mut p = match t {
        Theme::Dark => Palette {
            bg: 0x202126,
            field: 0x2b2d34,
            text: 0xf4f6f9,
            muted: 0xb9c1ce,
            accent: 0x93cffc,
            selected: 0x365d8a,
            selected_text: 0xffffff,
            border: 0x525862,
        },
        Theme::Light => Palette {
            bg: 0xf2f5f8,
            field: 0xffffff,
            text: 0x202832,
            muted: 0x515c6a,
            accent: 0x154f81,
            selected: 0xc9e1f8,
            selected_text: 0x172c44,
            border: 0xaab5c4,
        },
        Theme::Contrast => Palette {
            bg: 0x000000,
            field: 0x151515,
            text: 0xffffff,
            muted: 0xe5e5e5,
            accent: 0xffffff,
            selected: 0xffffff,
            selected_text: 0x000000,
            border: 0xffffff,
        },
    };
    // Tints remain high-contrast on the corresponding neutral surface.
    let colors = match (t, accent) {
        (Theme::Contrast, _) => None,
        (Theme::Dark, Accent::Blue) => Some((0x93cffc, 0x365d8a)),
        (Theme::Dark, Accent::Purple) => Some((0xd6b5ff, 0x5c427d)),
        (Theme::Dark, Accent::Emerald) => Some((0x91e5c4, 0x295f50)),
        (Theme::Dark, Accent::Rose) => Some((0xffb5cc, 0x773e55)),
        (Theme::Dark, Accent::Amber) => Some((0xffd38a, 0x705126)),
        (Theme::Dark, Accent::Slate) => Some((0xc8d7eb, 0x4b5667)),
        (Theme::Light, Accent::Blue) => Some((0x154f81, 0xc9e1f8)),
        (Theme::Light, Accent::Purple) => Some((0x64358b, 0xe8d7f6)),
        (Theme::Light, Accent::Emerald) => Some((0x145c43, 0xcde9dc)),
        (Theme::Light, Accent::Rose) => Some((0x922e58, 0xf7d5e2)),
        (Theme::Light, Accent::Amber) => Some((0x795019, 0xf4e1bd)),
        (Theme::Light, Accent::Slate) => Some((0x43566b, 0xdce4ec)),
    };
    if let Some((a, selected)) = colors {
        p.accent = a;
        p.selected = selected;
    }
    p
}
pub(crate) fn colorref(rgb: u32) -> u32 {
    (rgb & 0xff00) | ((rgb & 0xff) << 16) | ((rgb >> 16) & 0xff)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_keeps_identity_and_bounds_rows() {
        let mut items = vec![
            LauncherItem {
                label: "Tài liệu\u{202e}".into(),
                action: FlyoutAction::Focus { id: 32, pid: 99 },
            },
            LauncherItem {
                label: "Command".into(),
                action: FlyoutAction::Pin { index: 2 },
            },
            LauncherItem {
                label: "Files".into(),
                action: FlyoutAction::Files,
            },
        ];
        items.extend((0..1000).map(|i| LauncherItem {
            label: format!("window {i}"),
            action: FlyoutAction::Focus { id: i, pid: 7 },
        }));
        let items = bounded_items(items);
        assert_eq!(items.len(), ITEM_CAP);
        assert_eq!(filtered(&items, "TÀI"), vec![0]);
        assert_eq!(items[0].action, FlyoutAction::Focus { id: 32, pid: 99 });
        assert!(!items[0].label.contains('\u{202e}'));
        assert_eq!(filtered(&items, "missing"), Vec::<usize>::new());
    }
    #[test]
    fn panel_remains_on_anchored_monitor() {
        for dpi in [96, 120, 144, 192] {
            let work = BoxRect {
                l: -1400,
                t: -100,
                r: 0,
                b: 800,
            };
            for anchor in [
                BoxRect {
                    l: -100,
                    t: 770,
                    r: -10,
                    b: 799,
                },
                BoxRect {
                    l: -1380,
                    t: -80,
                    r: -1350,
                    b: -30,
                },
                BoxRect {
                    l: -20,
                    t: 20,
                    r: 20,
                    b: 60,
                },
            ] {
                let p = popup_rect(work, anchor, 360 * dpi / 96, 430 * dpi / 96, 8).unwrap();
                assert!(p.l >= work.l && p.r <= work.r && p.t >= work.t && p.b <= work.b);
            }
        }
        let w = BoxRect {
            l: 0,
            t: 0,
            r: 360,
            b: 220,
        };
        let p = popup_rect(w, w, 600, 500, 8).unwrap();
        assert_eq!(p.width(), 344);
        assert_eq!(p.height(), 204);
    }
    #[test]
    fn all_accent_palettes_keep_text_contrast() {
        fn luminance(rgb: u32) -> f64 {
            let c = |b: u32| {
                let a = f64::from(b) / 255.0;
                if a <= 0.04045 {
                    a / 12.92
                } else {
                    ((a + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * c((rgb >> 16) & 255) + 0.7152 * c((rgb >> 8) & 255) + 0.0722 * c(rgb & 255)
        }
        fn contrast(a: u32, b: u32) -> f64 {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        for t in [Theme::Dark, Theme::Light, Theme::Contrast] {
            for a in [
                Accent::Blue,
                Accent::Purple,
                Accent::Emerald,
                Accent::Rose,
                Accent::Amber,
                Accent::Slate,
            ] {
                let p = palette(t, a);
                for (fg, bg) in [
                    (p.text, p.bg),
                    (p.text, p.field),
                    (p.muted, p.field),
                    (p.accent, p.field),
                    (p.selected_text, p.selected),
                ] {
                    assert!(contrast(fg, bg) >= 4.5, "{t:?}/{a:?}: {fg:x}/{bg:x}");
                }
            }
        }
    }
    #[test]
    fn palette_is_neutral_and_colorref_is_explicit() {
        let p = palette(Theme::Dark, Accent::Blue);
        assert_eq!(p.bg, 0x202126);
        assert_ne!(p.field, p.selected);
        assert_eq!(colorref(p.bg), 0x262120);
        assert_eq!(colorref(0x123456), 0x563412);
        assert_eq!(palette(Theme::Contrast, Accent::Blue).selected_text, 0);
        assert_ne!(palette(Theme::Light, Accent::Blue).text, p.text);
        for p in [
            palette(Theme::Dark, Accent::Blue),
            palette(Theme::Light, Accent::Blue),
            palette(Theme::Contrast, Accent::Blue),
        ] {
            assert_ne!(p.muted, p.bg);
            assert_ne!(p.accent, p.bg);
            assert_ne!(p.border, p.bg);
        }
    }
}

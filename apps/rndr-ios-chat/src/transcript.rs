//! Transcript geometry in logical points, independent of scroll position.
use std::ops::Range;

const GAP: f32 = 10.;
const EARLIER: f32 = 54.;

#[derive(Default)]
pub struct RowIndex(Vec<(f32, f32)>);
impl RowIndex {
    pub fn truncate(&mut self, len: usize) {
        self.0.truncate(len);
    }

    pub fn push(&mut self, height: f32) {
        self.0.push((self.end(), height));
    }

    fn end(&self) -> f32 {
        self.0.last().map_or(0., |&(top, h)| top + h + GAP)
    }

    pub fn window(&self, earlier: bool, top: f32, bottom: f32, scroll: f32) -> Window {
        let earlier_h = if earlier { EARLIER } else { 0. };
        let total = earlier_h + self.end();
        let max_scroll = (total - (bottom - top).max(0.)).max(0.);
        let scroll = scroll.clamp(0., max_scroll);
        // Zero is bottom-follow on overflow, but short content is top-aligned.
        let origin = if max_scroll > 0. {
            bottom - total + scroll
        } else {
            top
        };
        let rows_y = origin + earlier_h;
        let (start, end) = if bottom > top {
            (
                self.0.partition_point(|&(y, h)| rows_y + y + h <= top),
                self.0.partition_point(|&(y, _)| rows_y + y < bottom),
            )
        } else {
            (0, 0)
        };
        Window {
            max_scroll,
            scroll,
            rows_y,
            visible: start..end,
            earlier_y: (earlier && origin >= top - 0.1 && origin + 44. <= bottom).then_some(origin),
        }
    }

    pub fn row(&self, index: usize, window: &Window) -> (f32, f32) {
        let (y, height) = self.0[index];
        (window.rows_y + y, height)
    }
}

pub struct Window {
    pub max_scroll: f32,
    pub scroll: f32,
    rows_y: f32,
    pub visible: Range<usize>,
    pub earlier_y: Option<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_height_window_matches_linear_scan() {
        let mut index = RowIndex::default();
        let heights: Vec<_> = (0..2048).map(|i| 46. + (i % 13) as f32 * 17.).collect();
        for &h in &heights {
            index.push(h);
        }
        let (top, bottom) = (152., 752.);
        let total = EARLIER + heights.iter().map(|h| h + GAP).sum::<f32>();
        let max = total - (bottom - top);
        let mut max_visible = 0;
        let mut max_new = 0;
        let mut previous: Option<Range<usize>> = None;
        for scroll in (-1..=240).map(|i| i as f32 * 13.).chain([max, max + 50.]) {
            let window = index.window(true, top, bottom, scroll);
            assert_eq!(window.max_scroll, max);
            assert_eq!(window.scroll, scroll.clamp(0., max));
            let mut y = bottom - total + window.scroll + EARLIER;
            let mut expected = Vec::new();
            for (i, &h) in heights.iter().enumerate() {
                if y + h > top && y < bottom {
                    expected.push(i);
                    assert_eq!(index.row(i, &window), (y, h));
                }
                y += h + GAP;
            }
            assert_eq!(window.visible.clone().collect::<Vec<_>>(), expected);
            assert_eq!(window.earlier_y, (scroll >= max).then_some(top));
            if scroll <= 240. * 13. {
                max_visible = max_visible.max(expected.len());
                if let Some(old) = previous.replace(window.visible.clone()) {
                    max_new = max_new.max(expected.iter().filter(|i| !old.contains(i)).count());
                }
            }
        }
        assert!(max_visible <= 12);
        assert!(max_new <= 1);
        println!(
            "2048 mixed-height rows, 13pt steps: baseline 2048 measures/scene update, {max_visible} peak visible rows recreated; indexed scroll 0 measures, {max_visible} peak visible rows, {max_new} peak entering row"
        );
    }

    #[test]
    fn prepend_keeps_bottom_relative_anchor_and_short_content_is_top_aligned() {
        let mut before = RowIndex::default();
        for h in [76., 92., 114.] {
            before.push(h);
        }
        let window = before.window(true, 100., 300., 70.);
        let mut after = RowIndex::default();
        for h in [80., 143., 76., 92., 114.] {
            after.push(h);
        }
        let prepended = after.window(false, 100., 300., window.scroll);
        for i in window.visible.clone() {
            assert!(prepended.visible.contains(&(i + 2)));
            assert_eq!(before.row(i, &window), after.row(i + 2, &prepended));
        }
        let short = before.window(false, 100., 1000., 50.);
        assert_eq!(short.scroll, 0.);
        assert_eq!(before.row(0, &short).0, 100.);
        let collapsed = before.window(false, 100., 100., 0.);
        assert!(collapsed.visible.is_empty());
    }

    #[test]
    fn replacing_streaming_tail_preserves_bottom_follow_and_scroll_distance() {
        let mut index = RowIndex::default();
        for _ in 0..100 {
            index.push(65.);
        }
        index.push(60.);
        let before = index.window(false, 100., 500., 0.);
        let up = index.window(false, 100., 500., 150.);
        index.truncate(100);
        index.push(160.);
        let after = index.window(false, 100., 500., 0.);
        assert_eq!(after.max_scroll, before.max_scroll + 100.);
        let (y, h) = index.row(100, &after);
        assert_eq!(y + h, 500. - GAP);
        assert_eq!(index.window(false, 100., 500., up.scroll).scroll, 150.);
    }
}

//! 縦のスクロールバー。つまみの位置と長さは行の番号から求める（D4。全行の高さは測らない）。
//! 折り返しで 1 行の高さが行ごとに違うので、つまみの長さは見えている行の数に合わせて少し変わる。
//! 見た目は docs/DESIGN.md（トラックは描かず、つまみだけを描く）。

use crate::layout::Layout;
use crate::paint::Rect;
use crate::theme;

// スクロールバー固有の寸法（論理ピクセル）。
const THUMB_WIDTH: f32 = 6.0;
const THUMB_MIN_LENGTH: f32 = 24.0;

/// スクロールの位置を、行の番号で表したもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    /// 先頭に見えている行。
    pub first: usize,
    /// 見えている行の数（一部だけ見えている行を含む）。
    pub visible: usize,
    /// 全体の行の数。
    pub total: usize,
    /// 本文が全部見えている（スクロールできない）。
    pub fits: bool,
}

pub struct Scrollbar {
    pub thumb: Rect,
    track: Rect,
    lines: Lines,
}

impl Scrollbar {
    /// 編集領域の右の余白。つまみを置き、マウスを受ける列。
    pub fn column(layout: &Layout) -> Rect {
        let editor = layout.editor();
        let x = editor.x + editor.w;
        Rect::new(x, editor.y, layout.width - x, editor.h)
    }

    /// 本文が全部見えているときは `None`（スクロールバーを出さない）。
    pub fn new(layout: &Layout, lines: Lines) -> Option<Self> {
        if lines.fits || lines.total == 0 {
            return None;
        }
        let column = Self::column(layout);
        let width = layout.px(THUMB_WIDTH);
        let x = column.x + (column.w - width) / 2;
        let track = Rect::new(
            x,
            column.y,
            width,
            (column.h - layout.px(theme::SPACE_1)).max(1),
        );
        let visible = lines.visible.min(lines.total);
        let length = (track.h as u64 * visible as u64 / lines.total as u64) as i32;
        let length = length.clamp(layout.px(THUMB_MIN_LENGTH).min(track.h), track.h);
        let range = Self::range(lines);
        let free = track.h - length;
        let top =
            track.y + (free as u64 * lines.first.min(range) as u64 / range.max(1) as u64) as i32;
        Some(Self {
            thumb: Rect::new(x, top, width, length),
            track,
            lines,
        })
    }

    /// つまみの上端を `top` に置いたときに、先頭に見える行。
    pub fn line_at(&self, top: i32) -> usize {
        let free = (self.track.h - self.thumb.h).max(1);
        let offset = (top - self.track.y).clamp(0, free) as u64;
        let range = Self::range(self.lines) as u64;
        ((range * offset + free as u64 / 2) / free as u64) as usize
    }

    /// 先頭に見える行の取りうる幅（最後の画面の先頭の行まで）。
    fn range(lines: Lines) -> usize {
        lines.total.saturating_sub(lines.visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            scale: 1.0,
            width: 800,
            height: 600,
            find_rows: 0,
        }
    }

    fn lines(first: usize, visible: usize, total: usize) -> Lines {
        Lines {
            first,
            visible,
            total,
            fits: false,
        }
    }

    #[test]
    fn hidden_when_everything_fits() {
        let fits = Lines {
            fits: true,
            ..lines(0, 3, 3)
        };
        assert!(Scrollbar::new(&layout(), fits).is_none());
    }

    #[test]
    fn thumb_follows_the_first_line() {
        let layout = layout();
        let top = Scrollbar::new(&layout, lines(0, 20, 1000)).unwrap();
        let bottom = Scrollbar::new(&layout, lines(980, 20, 1000)).unwrap();
        assert_eq!(top.thumb.y, top.track.y);
        assert_eq!(
            bottom.thumb.y + bottom.thumb.h,
            bottom.track.y + bottom.track.h
        );
        // 長い本文でも、つまみは最小の長さより短くならない。
        let huge = Scrollbar::new(&layout, lines(0, 20, 1_000_000)).unwrap();
        assert_eq!(huge.thumb.h, layout.px(THUMB_MIN_LENGTH));
    }

    #[test]
    fn dragging_the_thumb_maps_back_to_lines() {
        let layout = layout();
        let bar = Scrollbar::new(&layout, lines(0, 20, 1000)).unwrap();
        assert_eq!(bar.line_at(bar.track.y - 50), 0);
        assert_eq!(bar.line_at(bar.track.y + bar.track.h), 980);
        for first in [0, 1, 250, 490, 979, 980] {
            let moved = Scrollbar::new(&layout, lines(first, 20, 1000)).unwrap();
            let back = bar.line_at(moved.thumb.y) as i64;
            // つまみの 1 画素は 2 行ほどに当たる。
            assert!((back - first as i64).abs() <= 2, "{first} → {back}");
        }
    }
}

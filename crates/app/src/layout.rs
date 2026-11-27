//! ウィンドウ内の配置。単位は物理ピクセル。寸法の定数は論理ピクセルで書き、`px` で倍率を掛ける。

use cosmic_text::Metrics;

use crate::paint::Rect;
use crate::theme;

/// 本文の拡大率（百分率）の段階。拡大・縮小でこの順に動く。
pub const ZOOM_STEPS: [u16; 13] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];
pub const ZOOM_DEFAULT: u16 = 100;

/// `zoom` から `steps` 段（負なら縮小）動かした拡大率。端で止まる。
pub fn step_zoom(zoom: u16, steps: i32) -> u16 {
    let at = ZOOM_STEPS
        .iter()
        .position(|&step| step >= zoom)
        .unwrap_or(ZOOM_STEPS.len() - 1) as i32;
    let to = (at + steps).clamp(0, ZOOM_STEPS.len() as i32 - 1);
    ZOOM_STEPS[to as usize]
}

/// マウスが乗っている場所。変わったときだけ描き直す。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    None,
    Tab(usize),
    Close(usize),
    NewTab,
    /// スクロールバーのつまみ。
    Thumb,
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub scale: f32,
    pub width: i32,
    pub height: i32,
}

impl Layout {
    pub fn px(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    pub fn bar_height(&self) -> i32 {
        self.px(theme::TAB_BAR_HEIGHT)
    }

    pub fn border(&self) -> i32 {
        self.px(theme::BORDER_WIDTH).max(1)
    }

    /// 本文を描く領域。
    pub fn editor(&self) -> Rect {
        let side = self.px(theme::SPACE_3);
        let top = self.bar_height() + self.px(theme::SPACE_2);
        Rect::new(
            side,
            top,
            (self.width - side * 2).max(1),
            (self.height - top).max(1),
        )
    }

    /// 本文の文字の大きさ。`zoom` は拡大率（百分率。`ZOOM_STEPS`）。
    pub fn text_metrics(&self, zoom: u16) -> Metrics {
        let factor = self.scale * zoom as f32 / 100.0;
        Metrics::new(theme::BODY_SIZE * factor, theme::BODY_LINE_HEIGHT * factor)
    }

    pub fn label_metrics(&self) -> Metrics {
        Metrics::new(
            theme::LABEL_SIZE * self.scale,
            theme::LABEL_LINE_HEIGHT * self.scale,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_moves_through_the_steps_and_stops_at_the_ends() {
        assert_eq!(step_zoom(ZOOM_DEFAULT, 1), 110);
        assert_eq!(step_zoom(ZOOM_DEFAULT, -1), 90);
        assert_eq!(step_zoom(50, -1), 50);
        assert_eq!(step_zoom(300, 1), 300);
        // 段階にない値からは、次の段階を基準に動く。
        assert_eq!(step_zoom(105, 0), 110);
    }
}

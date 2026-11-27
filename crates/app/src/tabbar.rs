//! タブバー: タブの並び、マウスの当たり判定、描画。

use std::path::PathBuf;

use cosmic_text::{Attrs, Buffer};

use crate::doc::Doc;
use crate::layout::{Hover, Layout};
use crate::paint::Rect;
use crate::render::{Pen, ellipsized_label, label, label_width};
use crate::theme::{self, Theme};

// タブの幅など、タブバー固有の寸法（論理ピクセル）。色と共通の寸法は theme.rs にある。
const TAB_MAX_WIDTH: f32 = 180.0;
/// これより狭くなる数のタブは、タブバーを横にスクロールして見せる。
const TAB_MIN_WIDTH: f32 = 120.0;
const TAB_CLOSE_WIDTH: f32 = 28.0;
const NEW_TAB_WIDTH: f32 = 36.0;
/// ホイール 1 目盛りでタブバーを動かす量。
const WHEEL_STEP: f32 = 48.0;

pub struct Tab {
    pub title: String,
    pub dirty: bool,
    /// まだ読んでいないファイル。初めてアクティブになったときに読む（起動時に全タブを読まない）。
    pub pending_path: Option<PathBuf>,
    pub doc: Option<Doc>,
    /// タブ名の整形結果と、そのときの幅（収まらない名前は途中を「…」にする）。
    /// タブ名、倍率、幅が変わったら作り直す。
    pub label: Option<(i32, Buffer)>,
}

impl Tab {
    pub fn new(title: String, pending_path: Option<PathBuf>) -> Self {
        Self {
            title,
            dirty: false,
            pending_path,
            doc: None,
            label: None,
        }
    }
}

/// 「×」と「+」の整形結果。倍率が変わったら作り直す。
#[derive(Default)]
pub struct Marks {
    close: Option<Buffer>,
    plus: Option<Buffer>,
}

impl Marks {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// タブの並びの中の位置（物理ピクセル）。
///
/// タブが収まるときは、左から並べて、最後のタブの右に「+」を置く。
/// 収まらないときは、タブを最小の幅にして「+」を右端に固定し、残りの幅（`viewport`）の中でタブを横にスクロールする。
pub struct Strip {
    layout: Layout,
    count: usize,
    /// 横のスクロール量。`new` で取りうる範囲に収める。
    scroll: i32,
}

impl Strip {
    pub fn new(layout: Layout, count: usize, scroll: i32) -> Self {
        let mut strip = Self {
            layout,
            count,
            scroll: 0,
        };
        strip.scroll = scroll.clamp(0, strip.max_scroll());
        strip
    }

    /// 座標がタブバーのどこに当たるか。
    pub fn hover(&self, x: f32, y: f32) -> Hover {
        if self.new_tab().contains(x, y) {
            return Hover::NewTab;
        }
        if !self.viewport().contains(x, y) {
            return Hover::None;
        }
        for index in 0..self.count {
            if self.close(index).contains(x, y) {
                return Hover::Close(index);
            }
            if self.tab(index).contains(x, y) {
                return Hover::Tab(index);
            }
        }
        Hover::None
    }

    /// タブを並べられる幅（「+」の分を除く）。
    fn available(&self) -> i32 {
        self.layout.width - self.layout.px(NEW_TAB_WIDTH)
    }

    fn tab_width(&self) -> i32 {
        let layout = &self.layout;
        (self.available() / self.count.max(1) as i32)
            .clamp(layout.px(TAB_MIN_WIDTH), layout.px(TAB_MAX_WIDTH))
    }

    fn overflows(&self) -> bool {
        self.tab_width() * self.count as i32 > self.available()
    }

    /// タブを描く範囲。収まらないときは、右端の「+」の手前まで。
    pub fn viewport(&self) -> Rect {
        let width = if self.overflows() {
            self.available()
        } else {
            self.layout.width
        };
        Rect::new(0, 0, width, self.layout.bar_height())
    }

    fn max_scroll(&self) -> i32 {
        (self.tab_width() * self.count as i32 - self.viewport().w).max(0)
    }

    pub fn tab(&self, index: usize) -> Rect {
        let width = self.tab_width();
        Rect::new(
            index as i32 * width - self.scroll,
            0,
            width,
            self.layout.bar_height(),
        )
    }

    pub fn close(&self, index: usize) -> Rect {
        let tab = self.tab(index);
        let width = self.layout.px(TAB_CLOSE_WIDTH);
        Rect::new(tab.x + tab.w - width, tab.y, width, tab.h)
    }

    pub fn new_tab(&self) -> Rect {
        let x = if self.overflows() {
            self.available()
        } else {
            self.count as i32 * self.tab_width()
        };
        Rect::new(
            x,
            0,
            self.layout.px(NEW_TAB_WIDTH),
            self.layout.bar_height(),
        )
    }

    /// `index` のタブがすべて見えるスクロール量。
    pub fn scroll_to_show(&self, index: usize) -> i32 {
        let width = self.tab_width();
        let left = index as i32 * width;
        let right = left + width;
        let view = self.viewport().w;
        let scroll = if left < self.scroll {
            left
        } else if right > self.scroll + view {
            right - view
        } else {
            self.scroll
        };
        scroll.clamp(0, self.max_scroll())
    }

    /// ホイールを回したときのスクロール量。`lines` は目盛りの数（下・右へ回すと正）。
    pub fn scroll_by_lines(&self, lines: f32) -> i32 {
        let step = self.layout.px(WHEEL_STEP) as f32;
        (self.scroll + (lines * step).round() as i32).clamp(0, self.max_scroll())
    }

    /// トラックパッドなどで、画素単位で動かしたときのスクロール量。
    pub fn scroll_by_pixels(&self, pixels: f32) -> i32 {
        (self.scroll + pixels.round() as i32).clamp(0, self.max_scroll())
    }
}

/// タブバーの中身。
pub struct Bar<'a> {
    pub layout: Layout,
    /// 横のスクロール量（`Strip`）。
    pub scroll: i32,
    pub theme: &'a Theme,
    pub attrs: &'a Attrs<'static>,
    pub active: usize,
    pub hover: Hover,
}

impl Bar<'_> {
    pub fn draw(&self, pen: &mut Pen, tabs: &mut [Tab], marks: &mut Marks) {
        let (layout, theme, hover) = (&self.layout, self.theme, self.hover);
        let bar = layout.bar_height();
        let border = layout.border();
        pen.canvas
            .fill(Rect::new(0, 0, layout.width, bar), theme.bg);
        // 面は影ではなく線で区切る。
        pen.canvas.fill(
            Rect::new(0, bar - border, layout.width, border),
            theme.border,
        );

        let strip = Strip::new(*layout, tabs.len(), self.scroll);
        let viewport = strip.viewport();
        let metrics = layout.label_metrics();
        let label_top = (bar - layout.px(theme::LABEL_LINE_HEIGHT)) / 2;
        let close = marks
            .close
            .get_or_insert_with(|| label(pen.fonts, "×", self.attrs, metrics));
        let close_inset = (layout.px(TAB_CLOSE_WIDTH) - label_width(close).ceil() as i32) / 2;
        for (index, tab) in tabs.iter_mut().enumerate() {
            let rect = strip.tab(index);
            let close_rect = strip.close(index);
            let is_active = index == self.active;
            let is_hovered = hover == Hover::Tab(index) || hover == Hover::Close(index);

            if rect.x + rect.w <= viewport.x || rect.x >= viewport.x + viewport.w {
                continue;
            }

            if is_hovered && !is_active {
                let area = Rect::new(rect.x, rect.y, rect.w, rect.h - border);
                pen.canvas
                    .fill(area.intersect(&viewport), theme.surface_hover);
            }
            if is_active {
                // 選択中のタブは、藍の文字と 2px の下線で示す。
                let underline = layout.px(theme::TAB_UNDERLINE).max(1);
                let line = Rect::new(rect.x, bar - underline, rect.w, underline);
                pen.canvas
                    .fill(line.intersect(&viewport), theme.primary_text);
            }

            let text_x = rect.x + layout.px(theme::SPACE_3);
            let text_end = close_rect.x - layout.px(theme::SPACE_1);
            let text_width = (text_end - text_x).max(1);
            if tab
                .label
                .as_ref()
                .is_none_or(|(width, _)| *width != text_width)
            {
                let mark = if tab.dirty { "• " } else { "" };
                let text = format!("{mark}{}", tab.title);
                let buffer = ellipsized_label(pen.fonts, &text, self.attrs, metrics, text_width);
                tab.label = Some((text_width, buffer));
            }
            let Some((_, title)) = tab.label.as_mut() else {
                continue;
            };
            let color = if is_active {
                theme.primary_text
            } else if is_hovered {
                theme.text
            } else {
                theme.text_muted
            };
            let clip = Rect::new(text_x, rect.y, text_width, rect.h).intersect(&viewport);
            pen.label(title, text_x, label_top, clip, color);

            // 「×」は、選択中か、マウスが乗っているタブにだけ出す。
            if is_active || is_hovered {
                let color = if hover == Hover::Close(index) {
                    theme.text
                } else {
                    theme.text_muted
                };
                let x = close_rect.x + close_inset;
                pen.label(close, x, label_top, close_rect.intersect(&viewport), color);
            }
        }

        let plus = marks
            .plus
            .get_or_insert_with(|| label(pen.fonts, "+", self.attrs, metrics));
        let plus_rect = strip.new_tab();
        let plus_color = if hover == Hover::NewTab {
            let area = Rect::new(plus_rect.x, plus_rect.y, plus_rect.w, plus_rect.h - border);
            pen.canvas.fill(area, theme.surface_hover);
            theme.text
        } else {
            theme.text_muted
        };
        let plus_x = plus_rect.x + (plus_rect.w - label_width(plus).ceil() as i32) / 2;
        pen.label(plus, plus_x, label_top, plus_rect, plus_color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(width: i32) -> Layout {
        Layout {
            scale: 1.0,
            width,
            height: 600,
        }
    }

    #[test]
    fn tabs_fit_without_scrolling() {
        let strip = Strip::new(layout(900), 3, 500);
        assert_eq!(strip.tab(0).x, 0, "収まるときはスクロールしない");
        assert_eq!(strip.tab(1).w, TAB_MAX_WIDTH as i32);
        assert_eq!(strip.new_tab().x, 3 * TAB_MAX_WIDTH as i32);
    }

    #[test]
    fn overflowing_tabs_scroll_and_keep_the_plus_button() {
        let (width, count) = (900, 20);
        let strip = Strip::new(layout(width), count, 0);
        let plus = strip.new_tab();
        assert_eq!(plus.x + plus.w, width, "「+」は右端に固定");
        assert_eq!(strip.tab(0).w, TAB_MIN_WIDTH as i32);
        assert_eq!(strip.viewport().w, plus.x);

        // 最後のタブを見せると、その右端が「+」の手前に来る。
        let scroll = strip.scroll_to_show(count - 1);
        let shown = Strip::new(layout(width), count, scroll);
        let last = shown.tab(count - 1);
        assert_eq!(last.x + last.w, plus.x);
        // スクロールは取りうる範囲に収まる。
        assert_eq!(
            Strip::new(layout(width), count, i32::MAX).tab(count - 1),
            last
        );
        assert_eq!(shown.scroll_by_lines(-1000.0), 0);

        // 「+」の下に隠れたタブには当たらない。
        assert!(matches!(
            strip.hover(plus.x as f32 + 1.0, 5.0),
            Hover::NewTab
        ));
        assert!(matches!(strip.hover(1.0, 5.0), Hover::Tab(0)));
    }
}

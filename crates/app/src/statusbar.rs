//! ステータスバー（docs/SPEC.md F7）。ウィンドウの下端に、カーソルの行と列、保存するときの文字コードと改行コードを出す。
//! 見た目は docs/DESIGN.md「これから作る部品の指針」（地は `bg`、上端に `border` の線、文字は `caption` の `text-muted`）。

use cosmic_text::{Attrs, Buffer};

use crate::layout::Layout;
use crate::paint::Rect;
use crate::render::{Pen, label, label_width};
use crate::theme::{self, Theme};

/// 右から並べる項目の間（論理ピクセル）。
const ITEM_GAP: f32 = 24.0;

/// 項目の整形結果。文字列が変わったときだけ再作成する（カーソルを動かすたびに変わるのは行と列だけ）。
#[derive(Default)]
pub struct StatusBar {
    items: [Option<(String, Buffer)>; 3],
}

impl StatusBar {
    /// 倍率が変わった。整形した文字を再作成する。
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// `items` は左から、行と列、文字コード、改行コード。空の項目は出さない（本文を読めなかったタブ）。
    pub fn draw(
        &mut self,
        pen: &mut Pen,
        layout: &Layout,
        theme: &Theme,
        attrs: &Attrs<'static>,
        items: [String; 3],
    ) {
        let rect = layout.status_bar();
        let border = layout.border();
        pen.canvas.fill(rect, theme.bg);
        // 面は影ではなく線で区切る。
        pen.canvas
            .fill(Rect::new(rect.x, rect.y, rect.w, border), theme.border);
        let metrics = layout.caption_metrics();
        let y = rect.y + (rect.h - layout.px(theme::CAPTION_LINE_HEIGHT)) / 2;
        let mut right = rect.x + rect.w - layout.px(theme::SPACE_3);
        for (slot, text) in self.items.iter_mut().zip(items).rev() {
            if text.is_empty() {
                continue;
            }
            if slot.as_ref().is_none_or(|(shown, _)| *shown != text) {
                let buffer = label(pen.fonts, &text, attrs, metrics);
                *slot = Some((text, buffer));
            }
            let Some((_, buffer)) = slot.as_mut() else {
                continue;
            };
            let x = right - label_width(buffer).ceil() as i32;
            pen.label(buffer, x, y, rect, theme.text_muted);
            right = x - layout.px(ITEM_GAP);
        }
    }
}

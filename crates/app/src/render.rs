//! 画面の組み立て。毎回ウィンドウ全体を再描画する。

use std::num::NonZeroU32;

use cosmic_text::{
    Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, FontSystem, Metrics, Shaping,
    SwashCache, Wrap,
};
use winit::dpi::{PhysicalPosition, PhysicalSize};

use crate::App;
use crate::doc::DocColors;
use crate::findbar::{Focus, Geometry};
use crate::layout::Hover;
use crate::paint::{Canvas, Rect};
use crate::tabbar::Bar;
use crate::theme;

/// グリフの画像のキャッシュに置く数と大きさの上限。どちらかを超えたら空にする（docs/ARCHITECTURE.md「メモリ設計のルール」7、D17）。
/// 実測（docs/M0-RESULTS.md）で 1 字あたり約 1KB（14px、倍率 2）。拡大率 300% では約 6KB になり、数だけで抑えると
/// 25MB 近くまで増えたので、大きさでも抑える（docs/M1-RESULTS.md）。
/// どちらも、画面いっぱいに見える字の種類より十分多くし、空にした直後に毎回再描画することにならないようにする。
const GLYPH_CACHE_LIMIT: usize = 4096;
const GLYPH_CACHE_LIMIT_BYTES: usize = 4 * 1024 * 1024;

impl App {
    pub(crate) fn redraw(&mut self) {
        let Some(layout) = self.layout() else { return };
        let scrollbar = self.scrollbar(&layout);
        let thumb_active = self.hover == Hover::Thumb || self.thumb_grab.is_some();
        let (Some(width), Some(height)) = (
            NonZeroU32::new(layout.width as u32),
            NonZeroU32::new(layout.height as u32),
        ) else {
            return;
        };
        let status_items = self.status_items();
        let Self {
            window,
            surface,
            fonts,
            swash,
            theme,
            attrs,
            hover,
            tabs,
            active,
            preedit,
            marks,
            tab_scroll,
            zoom,
            find,
            status,
            ..
        } = self;
        let (theme, active) = (*theme, *active);
        let Some(surface) = surface else { return };
        if surface.resize(width, height).is_err() {
            return;
        }
        let Ok(mut frame) = surface.buffer_mut() else {
            return;
        };

        {
            let mut canvas = Canvas::new(&mut frame, width.get(), height.get());
            let mut pen = Pen {
                fonts,
                swash,
                canvas: &mut canvas,
            };
            let bar = layout.bar_height();
            pen.canvas.fill(
                Rect::new(0, bar, layout.width, layout.height - bar),
                theme.surface,
            );
            let tab_bar = Bar {
                layout,
                scroll: *tab_scroll,
                theme,
                attrs,
                active,
                hover: *hover,
            };
            tab_bar.draw(&mut pen, tabs, marks);
            find.draw(&mut pen, &layout, theme, attrs, *hover);

            let focus = find.focus;
            let area = layout.editor();
            // キーボードの入力先のカーソル（IME の候補ウィンドウと、変換中の文字列を出す位置）。
            let mut caret = None;
            if let Some(doc) = tabs.get_mut(active).and_then(|tab| tab.doc.as_mut()) {
                let colors = DocColors {
                    text: theme.text,
                    // 入力先が検索バーのときは、本文のカーソルを描かない（選んだ一致は選択範囲で見える）。
                    caret: if focus == Focus::Editor {
                        theme.primary
                    } else {
                        theme::HIDDEN
                    },
                    selection: theme.selection,
                    selected_text: theme.text,
                };
                doc.draw(pen.fonts, pen.swash, pen.canvas, area, &colors);
                if focus == Focus::Editor
                    && let Some((x, y)) = doc.caret()
                {
                    let line = doc.line_height().round() as i32;
                    caret = Some((
                        area.x + x,
                        area.y + y,
                        line,
                        layout.text_metrics(*zoom),
                        area,
                    ));
                }
            }
            if let Some(field) = Geometry::new(&layout).and_then(|geometry| geometry.field(focus)) {
                let field_area = Geometry::text_area(&layout, field);
                if let Some((x, y)) = find.field_mut(focus).and_then(|doc| doc.caret()) {
                    let line = field_area.h;
                    caret = Some((
                        field_area.x + x,
                        field_area.y + y,
                        line,
                        layout.label_metrics(),
                        field_area,
                    ));
                }
            }

            if let Some((x, y, line, metrics, clip)) = caret {
                if let Some(window) = window {
                    // IME の候補ウィンドウをカーソルの位置に出させる。
                    window.set_ime_cursor_area(
                        PhysicalPosition::new(x, y),
                        PhysicalSize::new(1, line.max(1) as u32),
                    );
                }
                if !preedit.is_empty() {
                    // 変換中の文字列。下線を付けて、入力先の上に重ねる。
                    let border = layout.border();
                    let mut composing = label(pen.fonts, preedit, attrs, metrics);
                    let width = label_width(&composing).ceil() as i32;
                    pen.canvas.set_clip(Some(clip));
                    pen.canvas.fill(Rect::new(x, y, width, line), theme.surface);
                    pen.canvas.set_clip(None);
                    pen.label(&mut composing, x, y, clip, theme.text);
                    pen.canvas.set_clip(Some(clip));
                    pen.canvas
                        .fill(Rect::new(x, y + line - border, width, border), theme.text);
                    pen.canvas.set_clip(None);
                }
            }

            if let Some(bar) = scrollbar {
                // トラックは描かず、つまみだけを描く。マウスが乗っているか、つかんでいる間は濃くする。
                let color = if thumb_active {
                    theme.text_muted
                } else {
                    theme.border_strong
                };
                pen.canvas.fill(bar.thumb, color);
            }
            status.draw(&mut pen, &layout, theme, attrs, status_items);
        }

        let _ = frame.present();
        trim_glyph_cache(swash);
    }
}

impl App {
    /// ステータスバーの項目（行と列、文字コード、改行コード）。本文を読めていないタブでは行と列を出さない。
    fn status_items(&self) -> [String; 3] {
        let Some(tab) = self.tabs.get(self.active) else {
            return Default::default();
        };
        let position = tab.doc.as_ref().map_or(String::new(), |doc| {
            let (line, column) = doc.line_column();
            format!("行 {line}、列 {column}")
        });
        [
            position,
            crate::menu::encoding_name(tab.encoding).to_owned(),
            crate::menu::eol_name(tab.eol).to_owned(),
        ]
    }
}

/// グリフのキャッシュが上限を超えたら空にする。次の描画で、見えている字だけを再作成する。
fn trim_glyph_cache(swash: &mut SwashCache) {
    let bytes: usize = swash
        .image_cache
        .values()
        .flatten()
        .map(|image| image.data.len())
        .sum();
    if swash.image_cache.len() > GLYPH_CACHE_LIMIT || bytes > GLYPH_CACHE_LIMIT_BYTES {
        swash.image_cache.clear();
    }
    if swash.outline_command_cache.len() > GLYPH_CACHE_LIMIT {
        swash.outline_command_cache.clear();
    }
}

/// 1 行の短い文字列（タブ名など）を整形する。
pub fn label(fonts: &mut FontSystem, text: &str, attrs: &Attrs, metrics: Metrics) -> Buffer {
    let mut buffer = Buffer::new(fonts, metrics);
    buffer.set_size(None, Some(metrics.line_height));
    buffer.set_wrap(Wrap::None);
    buffer.set_text(text, attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

/// `width` に収まらなければ途中を「…」にした 1 行（タブ名）。
/// ファイル名は末尾（番号や拡張子）で見分けることが多いので、末尾ではなく途中を省く。
pub fn ellipsized_label(
    fonts: &mut FontSystem,
    text: &str,
    attrs: &Attrs,
    metrics: Metrics,
    width: i32,
) -> Buffer {
    let mut buffer = Buffer::new(fonts, metrics);
    buffer.set_size(Some(width as f32), Some(metrics.line_height));
    buffer.set_wrap(Wrap::None);
    buffer.set_ellipsize(Ellipsize::Middle(EllipsizeHeightLimit::Lines(1)));
    buffer.set_text(text, attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

pub fn label_width(buffer: &Buffer) -> f32 {
    buffer
        .layout_runs()
        .map(|run| run.line_w)
        .fold(0.0, f32::max)
}

/// 描画に要るものの束。
pub struct Pen<'a, 'b> {
    pub fonts: &'a mut FontSystem,
    pub swash: &'a mut SwashCache,
    pub canvas: &'a mut Canvas<'b>,
}

impl Pen<'_, '_> {
    /// 整形済みの 1 行を `(x, y)` に描く。`clip` からはみ出す分は描かない。
    pub fn label(&mut self, buffer: &mut Buffer, x: i32, y: i32, clip: Rect, color: Color) {
        self.canvas.set_clip(Some(clip));
        let canvas = &mut *self.canvas;
        buffer.draw(self.fonts, self.swash, color, |dx, dy, w, h, color| {
            canvas.fill(Rect::new(x + dx, y + dy, w as i32, h as i32), color);
        });
        self.canvas.set_clip(None);
    }
}

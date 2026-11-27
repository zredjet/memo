//! 1 つのタブの編集領域。cosmic-text の `Editor` を包む。
//!
//! 省メモリの要点はここにある。整形（シェーピングとレイアウト）は見えている行だけに行い、
//! 見えなくなった行の結果は捨てる。本文全体を整形しない。
//! 読み込みでも本文全体を 1 つの文字列にしない。ファイルから 1 行ずつ `BufferLine` を作る。

use std::io::{self, BufRead, Seek};

use cosmic_text::{
    Action, Attrs, AttrsList, Buffer, BufferLine, Color, Cursor, Edit, Editor, FontSystem,
    LineEnding, Metrics, Motion, Selection, Shaping, SwashCache, Wrap,
};
use memo_core::textfile::{self, LineEnd, ReadSummary};

use crate::paint::{Canvas, Rect};

/// 本文の行。`Buffer::set_text` を使わずに作る（`read_lines`）。
pub type Lines = Vec<BufferLine>;

/// 空の本文（改行なしの空の行が 1 つ）。
pub fn empty_lines(attrs: &Attrs) -> Lines {
    vec![BufferLine::new(
        "",
        LineEnding::None,
        AttrsList::new(attrs),
        Shaping::Advanced,
    )]
}

/// UTF-8 のテキストを読み、行の配列にする。
///
/// 先に行数を数えて配列をちょうどの大きさで確保し、それから 1 行ずつ読む。`set_text` に全文を渡すと、
/// 全文の文字列と、伸ばすたびに作り直される行の配列が、解放後もメモリに残る（docs/M0-RESULTS.md）。
pub fn read_lines<R: BufRead + Seek>(
    mut reader: R,
    attrs: &Attrs,
) -> io::Result<(Lines, ReadSummary)> {
    let count = textfile::count_lines(&mut reader)?;
    reader.rewind()?;
    let attrs = AttrsList::new(attrs);
    let mut lines = Vec::with_capacity(count);
    let summary = textfile::read_utf8_lines(reader, |text, end| {
        let ending = match end {
            LineEnd::Lf => LineEnding::Lf,
            LineEnd::CrLf => LineEnding::CrLf,
            LineEnd::Cr => LineEnding::Cr,
            LineEnd::LfCr => LineEnding::LfCr,
            LineEnd::None => LineEnding::None,
        };
        lines.push(BufferLine::new(
            text,
            ending,
            attrs.clone(),
            Shaping::Advanced,
        ));
    })?;
    Ok((lines, summary))
}

pub struct Doc {
    editor: Editor<'static>,
}

impl Doc {
    pub fn new(fonts: &mut FontSystem, lines: Lines, metrics: Metrics, area: Rect) -> Self {
        let mut buffer = Buffer::new_empty(metrics);
        // 順序が重要。高さを決めてから行を渡す。高さが未設定だと全行が整形され、メモリが本文の数百倍になる。
        buffer.set_size(Some(area.w as f32), Some(area.h as f32));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.lines = lines;
        buffer.set_redraw(true);
        let mut doc = Self {
            editor: Editor::new(buffer),
        };
        doc.shape(fonts);
        doc
    }

    /// ウィンドウサイズや倍率が変わったとき、およびタブをアクティブにしたときに呼ぶ。
    pub fn set_view(&mut self, fonts: &mut FontSystem, metrics: Metrics, area: Rect) {
        self.editor.with_buffer_mut(|buffer| {
            buffer.set_metrics_and_size(metrics, Some(area.w as f32), Some(area.h as f32));
        });
        self.shape(fonts);
    }

    pub fn action(&mut self, fonts: &mut FontSystem, action: Action) {
        self.editor.action(fonts, action);
        self.shape(fonts);
    }

    pub fn insert_str(&mut self, fonts: &mut FontSystem, text: &str) {
        self.editor.insert_string(text, None);
        self.shape(fonts);
    }

    /// カーソルを動かす。`extend` が真なら選択範囲を伸ばす（Shift を押しながらの移動）。
    pub fn move_caret(&mut self, fonts: &mut FontSystem, motion: Motion, extend: bool) {
        if !extend {
            self.editor.set_selection(Selection::None);
        } else if matches!(self.editor.selection(), Selection::None) {
            self.editor
                .set_selection(Selection::Normal(self.editor.cursor()));
        }
        self.action(fonts, Action::Motion(motion));
    }

    pub fn select_all(&mut self, fonts: &mut FontSystem) {
        self.editor
            .set_selection(Selection::Normal(Cursor::new(0, 0)));
        self.action(fonts, Action::Motion(Motion::BufferEnd));
    }

    /// カーソルの位置（編集領域の左上からのピクセル）。見えていなければ `None`。
    pub fn caret(&self) -> Option<(i32, i32)> {
        self.editor.cursor_position()
    }

    pub fn line_height(&self) -> f32 {
        self.editor
            .with_buffer(|buffer| buffer.metrics().line_height)
    }

    /// 本文のバイト数（改行は 1 バイトとして数える）。計測モードだけが使う。
    #[cfg(feature = "bench")]
    pub fn text_len(&self) -> usize {
        self.editor.with_buffer(|buffer| {
            buffer
                .lines
                .iter()
                .map(|line| line.text().len() + 1)
                .sum::<usize>()
                .saturating_sub(1)
        })
    }

    /// 非アクティブになったタブの整形結果を捨てる。本文は残る。
    pub fn drop_layout(&mut self) {
        self.editor.with_buffer_mut(|buffer| {
            for line in &mut buffer.lines {
                line.reset_shaping();
            }
        });
    }

    pub fn draw(
        &mut self,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        canvas: &mut Canvas,
        area: Rect,
        colors: &DocColors,
    ) {
        canvas.set_clip(Some(area));
        self.editor.draw(
            fonts,
            swash,
            colors.text,
            colors.caret,
            colors.selection,
            colors.selected_text,
            |x, y, w, h, color| {
                canvas.fill(Rect::new(area.x + x, area.y + y, w as i32, h as i32), color);
            },
        );
        canvas.set_clip(None);
    }

    /// 見えている行だけ整形し、見えなくなった行の結果を捨てる（第 2 引数の `true`）。
    fn shape(&mut self, fonts: &mut FontSystem) {
        self.editor.shape_as_needed(fonts, true);
    }
}

pub struct DocColors {
    pub text: Color,
    pub caret: Color,
    pub selection: Color,
    pub selected_text: Color,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `read_lines` で作った行が、cosmic-text の `Buffer::set_text` で作った行と同じになること。
    #[test]
    fn read_lines_matches_set_text() {
        let attrs = Attrs::new();
        let inputs = [
            "",
            "abc",
            "abc\n",
            "LF\nCRLF\r\nCR\rLFCR\n\rNONE",
            "日本語\r\n\r\n漢字\n\n",
            "a\n\r\nb\r",
            "\u{feff}BOM 付き\n二行目",
        ];
        for input in inputs {
            let (lines, summary) = read_lines(std::io::Cursor::new(input), &attrs).unwrap();
            let mut buffer = Buffer::new_empty(Metrics::new(14.0, 20.0));
            buffer.set_text(input, &attrs, Shaping::Advanced, None);
            let ours: Vec<_> = lines.iter().map(|l| (l.text(), l.ending())).collect();
            let theirs: Vec<_> = buffer
                .lines
                .iter()
                .map(|l| (l.text(), l.ending()))
                .collect();
            assert_eq!(ours, theirs, "{input:?}");
            assert_eq!(summary.lines, lines.len());
            assert_eq!(
                lines.capacity(),
                lines.len(),
                "行の配列が余分に確保されている"
            );
        }
    }
}

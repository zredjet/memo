//! 1 つのタブの編集領域。cosmic-text の `Editor` をラップする。
//!
//! 省メモリの要点はここにある。整形（シェーピングとレイアウト）は見えている行だけに行い、
//! 見えなくなった行の結果は捨てる。本文全体を整形しない。
//! 読み込みでも本文全体を 1 つの文字列にしない。ファイルから 1 行ずつ `BufferLine` を作る。

use std::io::{self, Read, Seek, Write};
use std::path::Path;

use cosmic_text::{
    Action, Affinity, Attrs, AttrsList, Buffer, BufferLine, Change, Color, Cursor, Edit, Editor,
    FontSystem, LineEnding, Metrics, Motion, Scroll, Selection, Shaping, SwashCache, Wrap,
};
use memo_core::charset::{self, SaveError};
use memo_core::history::{self, History, Kind, Pos};
use memo_core::search::{self, Query};
use memo_core::select;
use memo_core::session::{Encoding, Eol, FileStamp};
use memo_core::textfile::{self, LineEnd, ReadSummary};

use crate::paint::{Canvas, Rect};
use crate::scrollbar;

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

/// `encoding` のテキストを読み、行の配列にする（変換は `memo_core::charset`。全文を 1 つの文字列にしない）。
///
/// 先に行数を数えて配列をちょうどの大きさで確保し、それから 1 行ずつ読む。`set_text` に全文を渡すと、
/// 全文の文字列と、伸ばすたびに再作成される行の配列が、解放後もメモリに残る（docs/M0-RESULTS.md）。
pub fn read_lines<R: Read + Seek>(
    mut reader: R,
    attrs: &Attrs,
    encoding: Encoding,
) -> io::Result<(Lines, ReadSummary)> {
    reader.rewind()?;
    let count = charset::count_lines(&mut reader, encoding)?;
    reader.rewind()?;
    let attrs = AttrsList::new(attrs);
    let mut lines = Vec::with_capacity(count);
    let summary = charset::read_lines(reader, encoding, |text, end| {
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

/// 検索でどこから探すか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toward {
    /// 選択範囲（無ければカーソル）の先頭から後ろへ。そこで始まる一致を含む（検索の文字列を打っている間）。
    Here,
    /// 選択範囲の末尾から後ろへ（次へ）。
    Next,
    /// 選択範囲の先頭より前へ（前へ）。
    Prev,
}

/// カーソルとスクロールの位置。セッションに書き、次の起動で戻す（`memo_core::session::TabRecord`）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    /// 先頭に見えている行の番号と、その行の中でのずれ（物理ピクセル）。
    pub scroll_line: usize,
    pub scroll_offset: f32,
    /// カーソルのある行の番号と、行の中での UTF-8 のバイト位置。
    pub cursor_line: usize,
    pub cursor_index: usize,
}

pub struct Doc {
    editor: Editor<'static>,
    /// 元に戻す／やり直すの履歴。タブごとに持つ（D5）。
    history: History,
    /// ダブルクリックで選んだ語の範囲。続けてドラッグしても、この語は選んだままにする。
    word_anchor: Option<(Cursor, Cursor)>,
    /// 本文のバージョン。本文が変わるたびに 1 つ進む（取り消し・やり直しも）。自動保存の起点に使う。
    revision: u64,
}

impl Doc {
    /// `wrap` が偽なら折り返さない（`set_view`）。
    pub fn new(
        fonts: &mut FontSystem,
        lines: Lines,
        metrics: Metrics,
        area: Rect,
        wrap: bool,
    ) -> Self {
        let mut buffer = Buffer::new_empty(metrics);
        // 順序が重要。高さを決めてから行を渡す。高さが未設定だと全行が整形され、メモリが本文の数百倍になる。
        buffer.set_size(Some(area.w as f32), Some(area.h as f32));
        buffer.set_wrap(wrap_mode(wrap));
        buffer.lines = lines;
        buffer.set_redraw(true);
        let mut doc = Self {
            editor: Editor::new(buffer),
            history: History::new(),
            word_anchor: None,
            revision: 0,
        };
        doc.shape(fonts);
        doc
    }

    /// ウィンドウサイズや倍率が変わったとき、およびタブをアクティブにしたときに呼ぶ。
    /// `wrap` が偽なら折り返さず、横にスクロールする。
    pub fn set_view(&mut self, fonts: &mut FontSystem, metrics: Metrics, area: Rect, wrap: bool) {
        self.editor.with_buffer_mut(|buffer| {
            buffer.set_metrics_and_size(metrics, Some(area.w as f32), Some(area.h as f32));
            buffer.set_wrap(wrap_mode(wrap));
            if wrap {
                let mut scroll = buffer.scroll();
                scroll.horizontal = 0.0;
                buffer.set_scroll(scroll);
            }
        });
        self.shape(fonts);
    }

    /// 横のスクロール量（折り返さないとき）。cosmic-text 0.19 はカーソルに合わせてこの値を変えるが、
    /// 描画とクリックの位置には使わないので、ここで足し引きする。
    fn horizontal(&self) -> i32 {
        self.editor
            .with_buffer(|buffer| buffer.scroll().horizontal.round() as i32)
    }

    /// 横にスクロールする（折り返さないとき）。見えている行の幅より先へは動かさない。
    pub fn scroll_horizontally(&mut self, fonts: &mut FontSystem, pixels: f32) {
        self.editor.with_buffer_mut(|buffer| {
            if buffer.wrap() != Wrap::None {
                return;
            }
            let width = buffer.size().0.unwrap_or(0.0);
            let widest = buffer
                .layout_runs()
                .map(|run| run.line_w)
                .fold(0.0, f32::max);
            let mut scroll = buffer.scroll();
            scroll.horizontal = (scroll.horizontal + pixels).clamp(0.0, (widest - width).max(0.0));
            buffer.set_scroll(scroll);
        });
        self.shape(fonts);
    }

    /// 本文を変えない操作（クリック、ドラッグ、スクロール、カーソル移動）。
    /// スクロール以外は、次の入力を直前の入力とまとめないようにする。
    pub fn navigate(&mut self, fonts: &mut FontSystem, action: Action) {
        if !matches!(action, Action::Scroll { .. }) {
            self.history.break_group();
        }
        self.editor.action(fonts, action);
        self.shape(fonts);
    }

    /// 編集領域の中のクリック（`x`、`y` は編集領域の左上から）。`count` は連続したクリックの回数で、
    /// 1 回目はカーソルを置き、2 回目は語を、3 回目は行を選ぶ。`extend` が真なら選択範囲を伸ばす（Shift + クリック）。
    pub fn click(&mut self, fonts: &mut FontSystem, x: i32, y: i32, count: u8, extend: bool) {
        let x = x + self.horizontal();
        self.history.break_group();
        self.word_anchor = None;
        if extend {
            // 選択範囲が無ければ、今のカーソルの位置から選ぶ。
            self.editor.action(fonts, Action::Drag { x, y });
        } else {
            match count {
                2 => {
                    self.editor.action(fonts, Action::Click { x, y });
                    self.select_word();
                }
                3 => self.editor.action(fonts, Action::TripleClick { x, y }),
                _ => self.editor.action(fonts, Action::Click { x, y }),
            }
        }
        self.shape(fonts);
    }

    /// カーソルの位置の語を選ぶ。語の区切りは `memo_core::select::word_at`（日本語は文字の種類で区切る）。
    fn select_word(&mut self) {
        let cursor = self.editor.cursor();
        // 文字の右半分をクリックすると、カーソルはその文字の後ろに来る（`Affinity::Before`）。選ぶのはその文字の語。
        let probe = if cursor.affinity == Affinity::Before {
            cursor.index.saturating_sub(1)
        } else {
            cursor.index
        };
        let range = self
            .editor
            .with_buffer(|buffer| select::word_at(buffer.lines[cursor.line].text(), probe));
        if range.is_empty() {
            return;
        }
        let (start, end) = (
            Cursor::new(cursor.line, range.start),
            Cursor::new(cursor.line, range.end),
        );
        self.editor.set_selection(Selection::Normal(start));
        self.editor.set_cursor(end);
        self.word_anchor = Some((start, end));
    }

    /// ボタンを押したままマウスを動かした（`x`、`y` は編集領域の左上から）。選択範囲を伸ばす。
    pub fn drag(&mut self, fonts: &mut FontSystem, x: i32, y: i32) {
        let x = x + self.horizontal();
        let Some((start, end)) = self.word_anchor else {
            self.navigate(fonts, Action::Drag { x, y });
            return;
        };
        // ダブルクリックの直後。選んだ語を残したまま、語の外へ伸ばす。
        let hit = self.editor.with_buffer_mut(|buffer| {
            buffer.shape_until_scroll(fonts, false);
            buffer.hit(x as f32, y as f32)
        });
        if let Some(hit) = hit {
            let key = |cursor: Cursor| (cursor.line, cursor.index);
            let (anchor, caret) = if key(hit) < key(start) {
                (end, hit)
            } else if key(hit) > key(end) {
                (start, hit)
            } else {
                (start, end)
            };
            self.editor.set_selection(Selection::Normal(anchor));
            self.editor.set_cursor(caret);
        }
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
        self.navigate(fonts, Action::Motion(motion));
    }

    pub fn select_all(&mut self, fonts: &mut FontSystem) {
        self.editor
            .set_selection(Selection::Normal(Cursor::new(0, 0)));
        self.navigate(fonts, Action::Motion(Motion::BufferEnd));
    }

    /// 文字を打つ（キー、IME の確定）。続けて打った文字は 1 回で取り消せる。
    pub fn type_text(&mut self, fonts: &mut FontSystem, text: &str, now_ms: u64) {
        self.record(fonts, Kind::Typing, now_ms, |editor, _| {
            editor.insert_string(text, None);
        });
    }

    /// 本文を変えるキー（Enter、BackSpace、Delete、Tab）。
    pub fn edit_key(&mut self, fonts: &mut FontSystem, action: Action, now_ms: u64) {
        let kind = match action {
            Action::Backspace | Action::Delete => Kind::Deleting,
            Action::Insert(_) => Kind::Typing,
            _ => Kind::Other,
        };
        self.record(fonts, kind, now_ms, |editor, fonts| {
            editor.action(fonts, action)
        });
    }

    pub fn paste(&mut self, fonts: &mut FontSystem, text: &str, now_ms: u64) {
        self.record(fonts, Kind::Other, now_ms, |editor, _| {
            editor.insert_string(text, None);
        });
    }

    /// 選択範囲の文字列。何も選んでいなければ `None`。
    pub fn copy(&self) -> Option<String> {
        self.has_selection()
            .then(|| self.editor.copy_selection())
            .flatten()
    }

    /// 選択範囲を消す（切り取りの後半。文字列は先に `copy` で受け取る）。
    pub fn delete_selection(&mut self, fonts: &mut FontSystem, now_ms: u64) {
        if self.has_selection() {
            self.record(fonts, Kind::Other, now_ms, |editor, _| {
                editor.delete_selection();
            });
        }
    }

    pub fn undo(&mut self, fonts: &mut FontSystem) -> bool {
        let editor = &mut self.editor;
        let done = self.history.undo(|change| apply(editor, change));
        if done {
            self.revision += 1;
        }
        self.shape(fonts);
        done
    }

    pub fn redo(&mut self, fonts: &mut FontSystem) -> bool {
        let editor = &mut self.editor;
        let done = self.history.redo(|change| apply(editor, change));
        if done {
            self.revision += 1;
        }
        self.shape(fonts);
        done
    }

    /// 開いた直後（M3 からは保存した状態）と同じ本文か。
    pub fn is_clean(&self) -> bool {
        self.history.is_clean()
    }

    /// 今の本文を、保存した状態とする（保存の後）。
    pub fn mark_clean(&mut self) {
        self.history.mark_clean();
    }

    /// 開いた直後の状態を「元のファイルとは違う」ものにする。バックアップから戻した本文に使う
    /// （取り消しを重ねても、元のファイルと同じ状態にはたどり着かない）。
    pub fn forget_clean(&mut self) {
        self.history.forget_clean();
    }

    /// 本文のバージョン（`Doc::revision` のフィールドの説明）。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 本文が空か（改行も無い）。
    pub fn is_empty(&self) -> bool {
        self.editor
            .with_buffer(|buffer| buffer.lines.len() == 1 && buffer.lines[0].text().is_empty())
    }

    /// 本文のバイト数（改行を含む）。非アクティブなタブの本文をどこまでメモリに残すかに使う。
    /// 行を数えるだけで、整形はしない。
    pub fn text_bytes(&self) -> usize {
        self.editor.with_buffer(|buffer| {
            buffer
                .lines
                .iter()
                .map(|line| line.text().len() + line.ending().as_str().len())
                .sum()
        })
    }

    /// 本文を、行ごとの改行のまま UTF-8 で書き出す（バックアップ）。全文を 1 つの文字列にしない。
    pub fn write_lines(&self, writer: impl Write) -> io::Result<u64> {
        self.editor.with_buffer(|buffer| {
            textfile::write_utf8_lines(
                writer,
                buffer.lines.iter().map(|line| {
                    let end = match line.ending() {
                        LineEnding::Lf => LineEnd::Lf,
                        LineEnding::CrLf => LineEnd::CrLf,
                        LineEnding::Cr => LineEnd::Cr,
                        LineEnding::LfCr => LineEnd::LfCr,
                        LineEnding::None => LineEnd::None,
                    };
                    (line.text(), end)
                }),
            )
        })
    }

    /// `encoding` で表せない最初の文字（行の番号と文字）。
    pub fn unencodable(&self, encoding: Encoding) -> Option<(usize, char)> {
        self.editor.with_buffer(|buffer| {
            charset::find_unencodable(buffer.lines.iter().map(|line| line.text()), encoding)
        })
    }

    /// ユーザーのファイルに保存する（その場で上書き。`memo_core::charset::save`、D34）。改行はすべて `eol` にする。
    pub fn save(&self, path: &Path, encoding: Encoding, eol: Eol) -> Result<FileStamp, SaveError> {
        self.editor.with_buffer(|buffer| {
            charset::save(
                path,
                || {
                    buffer.lines.iter().map(|line| {
                        let end = if line.ending() == LineEnding::None {
                            LineEnd::None
                        } else {
                            LineEnd::Lf
                        };
                        (line.text(), end)
                    })
                },
                encoding,
                eol,
            )
        })
    }

    pub fn position(&self) -> Position {
        let cursor = self.editor.cursor();
        let scroll = self.editor.with_buffer(|buffer| buffer.scroll());
        Position {
            scroll_line: scroll.line,
            scroll_offset: scroll.vertical,
            cursor_line: cursor.line,
            cursor_index: cursor.index,
        }
    }

    /// カーソルとスクロールの位置を戻す（起動時の復元）。本文の外を指していれば、内側へ寄せる。
    pub fn set_position(&mut self, fonts: &mut FontSystem, position: Position) {
        let cursor = self.editor.with_buffer(|buffer| {
            let line = position.cursor_line.min(buffer.lines.len() - 1);
            let text = buffer.lines[line].text();
            let mut index = position.cursor_index.min(text.len());
            while !text.is_char_boundary(index) {
                index -= 1;
            }
            Cursor::new(line, index)
        });
        self.editor.set_selection(Selection::None);
        self.editor.set_cursor(cursor);
        // カーソルを置くと、カーソルが見える位置までスクロールする。その後で、保存したスクロール位置に戻す。
        self.shape(fonts);
        self.editor.with_buffer_mut(|buffer| {
            let line = position.scroll_line.min(buffer.lines.len() - 1);
            buffer.set_scroll(Scroll::new(line, position.scroll_offset.max(0.0), 0.0));
        });
        self.shape(fonts);
    }

    /// 検索する（`memo_core::search`）。見つけた箇所を選び、見えるところまでスクロールする。
    /// 見つけたら `Some`（本文の端から反対の端へ回って見つけたら `Some(true)`）、無ければ `None`。
    /// `Toward::Here` で見つからなければ、選択を外してカーソルを探し始めた位置に置く（打ち直したときの起点を保つ）。
    pub fn find(&mut self, fonts: &mut FontSystem, query: &Query, toward: Toward) -> Option<bool> {
        let (start, end) = self.selection_or_cursor();
        let pos = |cursor: Cursor| search::Pos::new(cursor.line, cursor.index);
        let found = self.editor.with_buffer(|buffer| {
            let lines = &buffer.lines;
            let line = |index: usize| lines[index].text();
            match toward {
                Toward::Here => search::find_next(lines.len(), line, query, pos(start)),
                Toward::Next => search::find_next(lines.len(), line, query, pos(end)),
                Toward::Prev => search::find_prev(lines.len(), line, query, pos(start)),
            }
        });
        let Some(found) = found else {
            if toward == Toward::Here && start != end {
                self.history.break_group();
                self.editor.set_selection(Selection::None);
                self.editor.set_cursor(start);
                self.shape(fonts);
            }
            return None;
        };
        self.history.break_group();
        self.word_anchor = None;
        self.editor.set_selection(Selection::Normal(Cursor::new(
            found.line,
            found.range.start,
        )));
        self.editor
            .set_cursor(Cursor::new(found.line, found.range.end));
        self.shape(fonts);
        Some(found.wrapped)
    }

    /// 選択範囲（無ければカーソルの位置を 2 つ）。前から順。
    fn selection_or_cursor(&self) -> (Cursor, Cursor) {
        let cursor = self.editor.cursor();
        self.editor.selection_bounds().unwrap_or((cursor, cursor))
    }

    /// 選択範囲が `query` の一致そのものなら、`with` に置き換える（「置換」）。置き換えたら真。
    pub fn replace_selection(
        &mut self,
        fonts: &mut FontSystem,
        query: &Query,
        with: &str,
        now_ms: u64,
    ) -> bool {
        if !self.copy().is_some_and(|selected| query.matches(&selected)) {
            return false;
        }
        self.record(fonts, Kind::Other, now_ms, |editor, _| {
            // 選択範囲を消してから入れる（`with` が空なら消すだけ）。
            editor.insert_string(with, None);
        });
        true
    }

    /// 本文の中の一致をすべて `with` に置き換える（「すべて置換」）。1 回の取り消しで戻せる。置き換えた数を返す。
    ///
    /// 行ごとに、置き換えた後の行を 1 回で作って差し替える。`Editor` で 1 か所ずつ置き換えると、一致のたびに
    /// 行を分けて再接続することになる。履歴には、行の中で変わった部分（最初の一致の先頭から最後の一致の末尾まで）
    /// の前後の文字列だけを残す（行全体はコピーしない）。
    pub fn replace_all(
        &mut self,
        fonts: &mut FontSystem,
        query: &Query,
        with: &str,
        now_ms: u64,
    ) -> usize {
        let mut edits = Vec::new();
        let mut total = 0;
        let (mut out, mut ranges) = (String::new(), Vec::new());
        self.editor.with_buffer_mut(|buffer| {
            for (index, line) in buffer.lines.iter_mut().enumerate() {
                let count = query.replace_in(line.text(), with, &mut out, &mut ranges);
                if count == 0 {
                    continue;
                }
                total += count;
                let (first, last) = (ranges[0].start, ranges[count - 1].end);
                let new_last = out.len() - (line.text().len() - last);
                edits.push(history::Edit {
                    start: Pos::new(index, first),
                    end: Pos::new(index, last),
                    text: line.text()[first..last].to_owned(),
                    insert: false,
                });
                edits.push(history::Edit {
                    start: Pos::new(index, first),
                    end: Pos::new(index, new_last),
                    text: out[first..new_last].to_owned(),
                    insert: true,
                });
                let (ending, attrs) = (line.ending(), line.attrs_list().clone());
                line.set_text(&out, ending, attrs);
            }
        });
        if total == 0 {
            return 0;
        }
        self.revision += 1;
        self.history.break_group();
        self.history
            .record(history::Change { edits }, Kind::Other, now_ms);
        self.word_anchor = None;
        self.editor.set_selection(Selection::None);
        // カーソルの行が短くなったかもしれない。行の中に、文字の境目へ寄せる。
        let cursor = self.editor.cursor();
        let clamped = self.editor.with_buffer(|buffer| {
            let text = buffer.lines[cursor.line].text();
            let mut index = cursor.index.min(text.len());
            while !text.is_char_boundary(index) {
                index -= 1;
            }
            Cursor::new(cursor.line, index)
        });
        self.editor.set_cursor(clamped);
        self.shape(fonts);
        total
    }

    /// カーソルの行と列（どちらも 1 から）。列は行の先頭からの文字の数（Unicode のスカラー値）。ステータスバーに出す。
    pub fn line_column(&self) -> (usize, usize) {
        let cursor = self.editor.cursor();
        self.editor.with_buffer(|buffer| {
            let text = buffer.lines[cursor.line].text();
            let column = text
                .get(..cursor.index)
                .map_or(0, |head| head.chars().count());
            (cursor.line + 1, column + 1)
        })
    }

    /// 1 行目の文字列（検索バーの入力欄。入力欄には改行を入れない）。
    pub fn first_line(&self) -> String {
        self.editor
            .with_buffer(|buffer| buffer.lines[0].text().to_owned())
    }

    pub fn has_selection(&self) -> bool {
        self.editor
            .selection_bounds()
            .is_some_and(|(start, end)| start != end)
    }

    /// 本文を変える操作を行い、変更を履歴に記録する。
    fn record(
        &mut self,
        fonts: &mut FontSystem,
        kind: Kind,
        now_ms: u64,
        operation: impl FnOnce(&mut Editor<'static>, &mut FontSystem),
    ) {
        // 選択範囲を置き換える入力は、直前の入力とまとめない。
        if self.has_selection() {
            self.history.break_group();
        }
        self.editor.start_change();
        operation(&mut self.editor, fonts);
        if let Some(change) = self.editor.finish_change()
            && !change.items.is_empty()
        {
            self.revision += 1;
            self.history.record(to_history(change), kind, now_ms);
        }
        self.shape(fonts);
    }

    /// スクロールの位置を行の番号で表したもの（スクロールバー用）。見えている行だけを見る。
    pub fn scroll_lines(&self) -> scrollbar::Lines {
        self.editor.with_buffer(|buffer| {
            let scroll = buffer.scroll();
            let height = buffer.size().1.unwrap_or(f32::INFINITY);
            let (mut first, mut last, mut bottom) = (None, scroll.line, 0.0);
            for run in buffer.layout_runs() {
                first.get_or_insert(run.line_i);
                last = run.line_i;
                bottom = run.line_top + run.line_height;
            }
            let first = first.unwrap_or(scroll.line);
            let total = buffer.lines.len();
            scrollbar::Lines {
                first,
                visible: last + 1 - first.min(last),
                total,
                fits: first == 0 && scroll.vertical <= 0.0 && last + 1 >= total && bottom <= height,
            }
        })
    }

    /// `line` 行目が先頭に見えるようにスクロールする（スクロールバーのつまみを動かしたとき）。
    pub fn scroll_to_line(&mut self, fonts: &mut FontSystem, line: usize) {
        self.editor.with_buffer_mut(|buffer| {
            let mut scroll = buffer.scroll();
            scroll.line = line.min(buffer.lines.len().saturating_sub(1));
            scroll.vertical = 0.0;
            buffer.set_scroll(scroll);
        });
        self.shape(fonts);
    }

    /// カーソルの位置（編集領域の左上からのピクセル）。見えていなければ `None`。
    pub fn caret(&self) -> Option<(i32, i32)> {
        let (x, y) = self.editor.cursor_position()?;
        Some((x - self.horizontal(), y))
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

    /// 履歴が持つ大きさ（バイト）。計測モードだけが使う。
    #[cfg(feature = "bench")]
    pub fn history_bytes(&self) -> usize {
        self.history.bytes()
    }

    /// 非アクティブになったタブの整形結果を捨てる。本文は残る。
    /// `reset_shaping` は結果を持ち続けるので、解放する `Buffer::release_shaping`（vendor/cosmic-text/PATCHED.md）を使う。
    /// 行ごとの `BufferLine::release_shaping` では、次にアクティブにしたときに見えている行が再作成されない。
    pub fn drop_layout(&mut self) {
        self.editor
            .with_buffer_mut(|buffer| buffer.release_shaping());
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
        let left = area.x - self.horizontal();
        self.editor.draw(
            fonts,
            swash,
            colors.text,
            colors.caret,
            colors.selection,
            colors.selected_text,
            |x, y, w, h, color| {
                canvas.fill(Rect::new(left + x, area.y + y, w as i32, h as i32), color);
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

fn wrap_mode(wrap: bool) -> Wrap {
    if wrap { Wrap::WordOrGlyph } else { Wrap::None }
}

/// cosmic-text の変更記録を、履歴の形にする（文字列はコピーせずに移す）。
fn to_history(change: Change) -> history::Change {
    let pos = |cursor: Cursor| Pos::new(cursor.line, cursor.index);
    history::Change {
        edits: change
            .items
            .into_iter()
            .map(|item| history::Edit {
                start: pos(item.start),
                end: pos(item.end),
                text: item.text,
                insert: item.insert,
            })
            .collect(),
    }
}

/// 履歴の変更を本文に適用する。`Editor::apply_change` と同じ手順を、文字列をコピーせずに行う。
fn apply(editor: &mut Editor<'static>, change: &history::Change) {
    editor.set_selection(Selection::None);
    for edit in &change.edits {
        let start = Cursor::new(edit.start.line, edit.start.index);
        if edit.insert {
            let end = editor.insert_at(start, &edit.text, None);
            editor.set_cursor(end);
        } else {
            editor.set_cursor(start);
            editor.delete_range(start, Cursor::new(edit.end.line, edit.end.index));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OS のフォントを読み込む（空のフォント一覧では cosmic-text の整形が止まる）。
    fn fonts() -> FontSystem {
        FontSystem::new()
    }

    fn doc(fonts: &mut FontSystem, text: &str) -> Doc {
        let (lines, _) =
            read_lines(std::io::Cursor::new(text), &Attrs::new(), Encoding::Utf8).unwrap();
        Doc::new(
            fonts,
            lines,
            Metrics::new(14.0, 20.0),
            Rect::new(0, 0, 400, 300),
            true,
        )
    }

    /// 本文を、改行コードを含めて 1 つの文字列に戻す。
    fn text(doc: &Doc) -> String {
        doc.editor.with_buffer(|buffer| {
            buffer
                .lines
                .iter()
                .map(|line| format!("{}{}", line.text(), line.ending().as_str()))
                .collect()
        })
    }

    #[test]
    fn typing_is_undone_at_once_and_redone() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "");
        for (i, c) in ["あ", "い", "う"].iter().enumerate() {
            doc.type_text(&mut fonts, c, i as u64);
        }
        assert!(!doc.is_clean());
        assert!(doc.undo(&mut fonts));
        assert_eq!(text(&doc), "");
        assert!(doc.is_clean());
        assert!(!doc.undo(&mut fonts));
        assert!(doc.redo(&mut fonts));
        assert_eq!(text(&doc), "あいう");
    }

    #[test]
    fn moving_the_caret_splits_the_undo() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "");
        doc.type_text(&mut fonts, "ab", 0);
        doc.move_caret(&mut fonts, Motion::Left, false);
        doc.type_text(&mut fonts, "x", 1);
        assert_eq!(text(&doc), "axb");
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), "ab");
    }

    #[test]
    fn cut_and_undo_restore_every_line_ending() {
        let mut fonts = fonts();
        let original = "一行目\r\n二行目\n三行目\r四行目";
        let mut doc = doc(&mut fonts, original);
        doc.select_all(&mut fonts);
        let copied = doc.copy().unwrap();
        // クリップボードへは LF でつないで渡す（cosmic-text の `copy_selection`）。
        assert_eq!(copied, "一行目\n二行目\n三行目\n四行目");
        doc.delete_selection(&mut fonts, 0);
        assert_eq!(text(&doc), "");
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), original);
        assert!(doc.is_clean());
        doc.redo(&mut fonts);
        assert_eq!(text(&doc), "");
    }

    #[test]
    fn backspaces_and_paste_are_undone_in_steps() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "abc\ndef");
        doc.move_caret(&mut fonts, Motion::End, false);
        for i in 0..3 {
            doc.edit_key(&mut fonts, Action::Backspace, i);
        }
        assert_eq!(text(&doc), "\ndef");
        doc.paste(&mut fonts, "1\n2\n", 10);
        assert_eq!(text(&doc), "1\n2\n\ndef");
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), "\ndef");
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), "abc\ndef");
    }

    #[test]
    fn double_click_selects_a_japanese_word() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "東京都の天気");
        // 「京」の上。1 行目の、本文の先頭から少し右。
        let (x, y) = (20, 10);
        doc.click(&mut fonts, x, y, 1, false);
        doc.click(&mut fonts, x, y, 2, false);
        assert_eq!(doc.copy().as_deref(), Some("東京都"));
        // 押したまま少し動いても、語は選んだまま。右へ伸ばすと、語の先頭から伸びる。
        doc.drag(&mut fonts, x + 1, y);
        assert_eq!(doc.copy().as_deref(), Some("東京都"));
        doc.drag(&mut fonts, 1000, y);
        assert_eq!(doc.copy().as_deref(), Some("東京都の天気"));
        doc.click(&mut fonts, x, y, 3, false);
        assert_eq!(doc.copy().as_deref(), Some("東京都の天気"));
        // Shift + クリックで、カーソルの位置から伸ばす。
        doc.click(&mut fonts, 0, y, 1, false);
        doc.click(&mut fonts, 1000, y, 1, true);
        assert_eq!(doc.copy().as_deref(), Some("東京都の天気"));
    }

    /// このスレッドが確保しているメモリを数える（テストのときだけ）。他のテストのスレッドが確保した量は数えない。
    mod counting {
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::cell::Cell;

        pub struct Counting;

        thread_local! {
            static LIVE: Cell<isize> = const { Cell::new(0) };
        }

        fn add(bytes: isize) {
            let _ = LIVE.try_with(|live| live.set(live.get() + bytes));
        }

        /// このスレッドが確保して、まだ解放していないバイト数。
        pub fn live() -> isize {
            LIVE.with(Cell::get)
        }

        // SAFETY: 確保と解放は System に任せ、数を足し引きするだけ。
        unsafe impl GlobalAlloc for Counting {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                add(layout.size() as isize);
                unsafe { System.alloc(layout) }
            }
            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                add(-(layout.size() as isize));
                unsafe { System.dealloc(ptr, layout) }
            }
            unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
                add(new_size as isize - layout.size() as isize);
                unsafe { System.realloc(ptr, layout, new_size) }
            }
        }
    }

    #[global_allocator]
    static ALLOCATOR: counting::Counting = counting::Counting;

    /// 最後までスクロールしても、見えなくなった行の整形結果が残らないこと（D4、vendor/cosmic-text/PATCHED.md）。
    /// 元の 0.19.0 では、一度表示した行の結果がすべて残る（この本文で数十 MB）。
    #[test]
    fn scrolling_through_does_not_keep_shaped_lines() {
        let mut fonts = fonts();
        let text: String = (0..3_000)
            .map(|i| format!("{i:05} 見えている行だけを整形する。The quick brown fox jumps over 42 lazy dogs.\n"))
            .collect();
        let mut doc = doc(&mut fonts, &text);
        let before = counting::live();
        let total = doc.scroll_lines().total;
        let mut line = 0;
        while line < total {
            doc.scroll_to_line(&mut fonts, line);
            line += 10;
        }
        let grown = counting::live() - before;
        assert!(grown < 1024 * 1024, "{grown} バイト残った");

        // 非アクティブにしたタブも、整形結果を解放する。
        doc.drop_layout();
        assert!(counting::live() - before < 512 * 1024);
    }

    /// 手を入れた cosmic-text（vendor/cosmic-text/PATCHED.md）の確認。
    /// 元の 0.19.0 では、この大きさの全削除と取り消しに、リリースビルドでも数秒かかる。
    #[test]
    fn deleting_and_restoring_many_lines_is_fast() {
        let mut fonts = fonts();
        let original: String = (0..50_000).map(|i| format!("{i}行目の文字列\n")).collect();
        let mut doc = doc(&mut fonts, &original);
        let started = std::time::Instant::now();
        doc.select_all(&mut fonts);
        doc.edit_key(&mut fonts, Action::Backspace, 0);
        assert_eq!(text(&doc), "");
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), original);
        let elapsed = started.elapsed();
        assert!(elapsed.as_secs() < 3, "{elapsed:?} かかった");
    }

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
            let (lines, summary) =
                read_lines(std::io::Cursor::new(input), &attrs, Encoding::Utf8).unwrap();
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

    fn query(pattern: &str, case_sensitive: bool) -> Query {
        Query::new(pattern, case_sensitive).unwrap()
    }

    #[test]
    fn find_selects_matches_forward_backward_and_while_typing() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "abc ABC\nxyz abc");
        let abc = query("abc", false);
        assert_eq!(doc.find(&mut fonts, &abc, Toward::Here), Some(false));
        assert_eq!(doc.copy().as_deref(), Some("abc"));
        assert_eq!(doc.find(&mut fonts, &abc, Toward::Next), Some(false));
        assert_eq!(doc.copy().as_deref(), Some("ABC"));
        assert_eq!(doc.find(&mut fonts, &abc, Toward::Next), Some(false));
        assert_eq!(doc.line_column(), (2, 8));
        // 末尾から先頭へ回る。
        assert_eq!(doc.find(&mut fonts, &abc, Toward::Next), Some(true));
        assert_eq!(doc.line_column(), (1, 4));
        assert_eq!(doc.find(&mut fonts, &abc, Toward::Prev), Some(true));
        assert_eq!(doc.line_column(), (2, 8));
        // 打っている間（Here）は、今の一致の先頭から再検索する。無ければ選択を外し、カーソルは探し始めた位置。
        assert_eq!(
            doc.find(&mut fonts, &query("abcd", false), Toward::Here),
            None
        );
        assert!(!doc.has_selection());
        assert_eq!(doc.line_column(), (2, 5));
        assert_eq!(
            doc.find(&mut fonts, &query("ABC", true), Toward::Here),
            Some(true)
        );
        assert_eq!(doc.line_column(), (1, 8));
    }

    #[test]
    fn replace_selection_only_replaces_a_match() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "cat Cat dog");
        let cat = query("cat", false);
        // 選択が一致でなければ、置き換えない。
        assert!(!doc.replace_selection(&mut fonts, &cat, "犬", 0));
        doc.find(&mut fonts, &cat, Toward::Here);
        assert!(doc.replace_selection(&mut fonts, &cat, "犬", 0));
        doc.find(&mut fonts, &cat, Toward::Next);
        assert!(doc.replace_selection(&mut fonts, &cat, "", 1));
        assert_eq!(text(&doc), "犬  dog");
        doc.undo(&mut fonts);
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), "cat Cat dog");
        assert!(doc.is_clean());
    }

    #[test]
    fn replace_all_is_undone_at_once_and_keeps_line_endings() {
        let mut fonts = fonts();
        let original = "Cat cat\r\n犬\ncat の CAT\rcat";
        let mut doc = doc(&mut fonts, original);
        // カーソルを 3 行目の末尾（11 バイト目）に置く。置き換えた後も同じバイト位置（文字の境目）に残る。
        doc.find(&mut fonts, &query("CAT", true), Toward::Here);
        let cat = query("cat", false);
        assert_eq!(doc.replace_all(&mut fonts, &cat, "ねこ", 0), 5);
        assert_eq!(text(&doc), "ねこ ねこ\r\n犬\nねこ の ねこ\rねこ");
        assert!(!doc.has_selection());
        assert_eq!(doc.line_column(), (3, 6));
        assert!(doc.undo(&mut fonts));
        assert_eq!(text(&doc), original);
        assert!(doc.is_clean());
        assert!(doc.redo(&mut fonts));
        assert_eq!(text(&doc), "ねこ ねこ\r\n犬\nねこ の ねこ\rねこ");
        // 消すだけ（置き換える文字列が空）も戻せる。
        assert_eq!(doc.replace_all(&mut fonts, &query("ねこ", true), "", 1), 5);
        assert_eq!(text(&doc), " \r\n犬\n の \r");
        doc.undo(&mut fonts);
        assert_eq!(text(&doc), "ねこ ねこ\r\n犬\nねこ の ねこ\rねこ");
        assert_eq!(doc.replace_all(&mut fonts, &query("いぬ", true), "", 2), 0);
    }

    #[test]
    fn replace_all_keeps_the_caret_inside_the_line_on_a_char_boundary() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, "abcdef");
        doc.move_caret(&mut fonts, Motion::End, false);
        for _ in 0..2 {
            doc.move_caret(&mut fonts, Motion::Left, false);
        }
        // カーソルは 4 バイト目。置き換えた後の 4 バイト目は「い」の途中なので、その前へ寄せる。
        assert_eq!(
            doc.replace_all(&mut fonts, &query("ab", true), "あい", 0),
            1
        );
        assert_eq!(doc.line_column(), (1, 2));
        // 行より後ろを指すようになったら、行の末尾へ。
        doc.move_caret(&mut fonts, Motion::End, false);
        assert_eq!(
            doc.replace_all(&mut fonts, &query("あいcdef", true), "x", 1),
            1
        );
        assert_eq!(doc.line_column(), (1, 2));
        assert_eq!(text(&doc), "x");
    }

    /// 遠くの一致へ移っても、間の行の整形結果を残さず、すぐに済むこと（cosmic-text はカーソルの行から 1 画面分だけ戻って
    /// スクロールの位置を決める。`Buffer::shape_until_cursor`）。
    #[test]
    fn finding_a_far_match_does_not_lay_out_the_lines_between() {
        let mut fonts = fonts();
        let mut text: String = (0..20_000)
            .map(|i| format!("{i:05} 見えている行だけを整形する。The quick brown fox.\n"))
            .collect();
        text.push_str("最後の行");
        let mut doc = doc(&mut fonts, &text);
        let before = counting::live();
        let started = std::time::Instant::now();
        assert_eq!(
            doc.find(&mut fonts, &query("最後の行", true), Toward::Next),
            Some(false)
        );
        let elapsed = started.elapsed();
        assert_eq!(doc.line_column(), (20_001, 5));
        let lines = doc.scroll_lines();
        assert!(
            lines.first <= 20_000 && 20_000 < lines.first + lines.visible,
            "{lines:?}"
        );
        let grown = counting::live() - before;
        assert!(grown < 1024 * 1024, "{grown} バイト残った");
        // 間の 2 万行を整形すると、デバッグビルドで数秒かかる。
        assert!(elapsed.as_millis() < 1000, "{elapsed:?} かかった");
        // 先頭へ戻る（前へ、で回る）ときも同じ。
        assert_eq!(
            doc.find(&mut fonts, &query("00000", true), Toward::Next),
            Some(true)
        );
        assert_eq!(doc.scroll_lines().first, 0);
    }

    fn numbered(lines: usize) -> String {
        (1..=lines).map(|i| format!("行 {i}\n")).collect()
    }

    #[test]
    fn coming_back_to_a_scrolled_tab_lays_out_the_visible_lines() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, &numbered(60));
        doc.set_position(
            &mut fonts,
            Position {
                scroll_line: 7,
                scroll_offset: 14.0,
                cursor_line: 59,
                cursor_index: 0,
            },
        );
        let before = doc.scroll_lines();
        assert_eq!(before.first, 7);
        assert!(before.visible > 10, "{before:?}");
        // 別のタブへ移って戻る（`App::activate`）。
        doc.drop_layout();
        doc.set_view(
            &mut fonts,
            Metrics::new(14.0, 20.0),
            Rect::new(0, 0, 400, 300),
            true,
        );
        assert_eq!(doc.scroll_lines(), before);
    }

    #[test]
    fn coming_back_to_an_unscrolled_tab_lays_out_the_visible_lines() {
        let mut fonts = fonts();
        let mut doc = doc(&mut fonts, &numbered(60));
        let before = doc.scroll_lines();
        doc.drop_layout();
        doc.set_view(
            &mut fonts,
            Metrics::new(14.0, 20.0),
            Rect::new(0, 0, 400, 300),
            true,
        );
        assert_eq!(doc.scroll_lines(), before);
    }
}

//! 1 枚のタブの状態。本文（`Doc`）、表示名、自動保存の状態、セッションに書く情報。

use std::path::PathBuf;

use cosmic_text::Buffer;
use memo_core::autosave::{Autosave, State};
use memo_core::session::{Encoding, Eol, FileStamp, Source, TabRecord};

use crate::doc::{Doc, Position};

pub struct Tab {
    /// バックアップのファイル名に使う。タブを閉じるまで変わらない。
    pub id: String,
    /// タブに出す名前。ファイルならファイル名、無題なら「無題 N」。
    pub title: String,
    /// 元のファイル。無題なら `None`。
    pub path: Option<PathBuf>,
    /// 未保存の変更がある（タブ名の前のマーク）。
    pub dirty: bool,
    /// 本文。まだ読んでいないか、メモリの上限で解放したら `None`（docs/ARCHITECTURE.md「メモリ設計のルール」3・4）。
    pub doc: Option<Doc>,
    /// `doc` が無いとき、本文をどこから読むか。
    pub source: Source,
    /// `doc` が無いときのカーソルとスクロールの位置。本文を読んだら戻す。スクロールのずれは論理ピクセル。
    pub position: Position,
    pub autosave: Autosave,
    /// 最後にアクティブにした順番（大きいほど最近）。解放する本文を選ぶのに使う。
    pub used: u64,
    /// 保存するときの文字コードと改行（メニューで変えられる。D35）。
    pub encoding: Encoding,
    pub eol: Eol,
    /// ファイルにある本文の文字コードと改行（読んだとき、保存したとき）。今のものと違えば未保存。
    pub saved_encoding: Encoding,
    pub saved_eol: Eol,
    /// 本文を読むときの文字コード。`None` なら判定する（`memo_core::charset::detect`）。
    /// 一度読んだら、そのときの文字コードを入れる（解放した本文を再読み込みするときに、再判定しない）。
    pub load_encoding: Option<Encoding>,
    /// 読んだとき（または外部での変更を確認したとき）の、元のファイルの更新時刻と大きさ（docs/SPEC.md F9）。
    pub file_stamp: Option<FileStamp>,
    /// 読めないバイトを U+FFFD に置き換えて開いた。保存する前に確認する。
    pub lossy: bool,
    /// 元のファイルが見つからないことを通知した。もう一度通知しない。
    pub missing: bool,
    /// ほかのアプリでの変更について聞き、このタブの本文を残すと答えた、そのときのファイルの状態。同じ変更についてもう聞かない。
    pub external_seen: Option<FileStamp>,
    /// バックアップを読めなかったことを通知した。読めるまで本文を開かない（空で開くと、空のバックアップで上書きしてしまう）。
    pub load_failed: bool,
    /// タブ名の整形結果と、そのときの幅（収まらない名前は途中を「…」にする）。
    /// タブ名、倍率、幅が変わったら再作成する。
    pub label: Option<(i32, Buffer)>,
}

impl Tab {
    /// 新しく開くタブ。`path` があれば、初めてアクティブになったときにそのファイルを読む。
    pub fn new(id: String, title: String, path: Option<PathBuf>) -> Self {
        let source = path.clone().map_or(Source::Empty, Source::File);
        Self {
            id,
            title,
            path,
            dirty: false,
            doc: None,
            source,
            position: Position::default(),
            autosave: Autosave::new(State::Clean),
            used: 0,
            encoding: Encoding::default(),
            eol: Eol::native(),
            saved_encoding: Encoding::default(),
            saved_eol: Eol::native(),
            load_encoding: None,
            file_stamp: None,
            lossy: false,
            missing: false,
            external_seen: None,
            load_failed: false,
            label: None,
        }
    }

    /// セッションから戻したタブ。`title` はアプリが決めた表示名。
    pub fn restored(record: TabRecord, source: Source, title: String) -> Self {
        let state = if source == Source::Backup {
            State::Backed
        } else {
            State::Clean
        };
        Self {
            dirty: record.dirty,
            source,
            position: Position {
                scroll_line: record.scroll_line,
                scroll_offset: record.scroll_offset,
                cursor_line: record.cursor_line,
                cursor_index: record.cursor_index,
            },
            autosave: Autosave::new(state),
            encoding: record.encoding,
            eol: record.eol,
            saved_encoding: record.encoding,
            saved_eol: record.eol,
            // 前回読んだときの文字コードで読む（文字コードを指定して再度開いたものを、判定で戻さない）。
            load_encoding: Some(record.encoding),
            file_stamp: record.file_stamp,
            lossy: record.lossy,
            ..Self::new(record.id, title, record.path)
        }
    }

    /// 何も書いていない無題のタブか（本文が空で、一度も編集しておらず、バックアップも無い）。
    /// タブがこれ 1 枚だけのときにファイルを開いたら、そのファイルのタブに置き換える（`App::open_paths`、D40）。
    pub fn is_blank(&self) -> bool {
        self.path.is_none()
            && !self.dirty
            && self.source == Source::Empty
            && self.autosave.state() == State::Clean
            && self
                .doc
                .as_ref()
                .is_none_or(|doc| doc.revision() == 0 && doc.is_empty())
    }

    /// 本文の状態から、未保存かどうかを決める。無題のタブは、空でなければ未保存。
    /// ファイルのタブは、保存した状態（取り消しでたどり着ける）と違うか、文字コードか改行を変えたら未保存。
    pub fn is_dirty(&self, doc: &Doc) -> bool {
        if self.path.is_none() {
            !doc.is_empty()
        } else {
            !doc.is_clean() || self.encoding != self.saved_encoding || self.eol != self.saved_eol
        }
    }

    /// session.json に書く 1 行。`scale` は物理ピクセルを論理ピクセルに変換するための倍率。
    pub fn record(&self, scale: f32) -> TabRecord {
        let position = match &self.doc {
            Some(doc) => {
                let mut position = doc.position();
                position.scroll_offset /= scale;
                position
            }
            None => self.position,
        };
        TabRecord {
            id: self.id.clone(),
            path: self.path.clone(),
            title: if self.path.is_none() {
                self.title.clone()
            } else {
                String::new()
            },
            dirty: self.dirty,
            encoding: self.encoding,
            eol: self.eol,
            scroll_line: position.scroll_line,
            scroll_offset: position.scroll_offset,
            cursor_line: position.cursor_line,
            cursor_index: position.cursor_index,
            file_stamp: self.file_stamp,
            lossy: self.lossy,
        }
    }
}

#[cfg(test)]
mod tests {
    use cosmic_text::{Action, Attrs, FontSystem, Metrics};

    use super::*;
    use crate::doc;
    use crate::paint::Rect;

    fn untitled() -> Tab {
        Tab::new("t".into(), "無題 1".into(), None)
    }

    fn empty_doc(fonts: &mut FontSystem) -> Doc {
        Doc::new(
            fonts,
            doc::empty_lines(&Attrs::new()),
            Metrics::new(14.0, 20.0),
            Rect::new(0, 0, 400, 300),
            true,
        )
    }

    #[test]
    fn only_an_untouched_untitled_tab_is_blank() {
        assert!(untitled().is_blank(), "まだ本文を作っていない無題のタブ");
        let file = Tab::new(
            "f".into(),
            "a.txt".into(),
            Some(PathBuf::from("/tmp/a.txt")),
        );
        assert!(!file.is_blank(), "ファイルのタブ");
        let restored = Tab {
            source: Source::Backup,
            ..untitled()
        };
        assert!(!restored.is_blank(), "バックアップから戻すタブ");

        let mut fonts = FontSystem::new();
        let mut tab = untitled();
        tab.doc = Some(empty_doc(&mut fonts));
        assert!(tab.is_blank(), "空の本文を作っただけ");
        let doc = tab.doc.as_mut().unwrap();
        doc.type_text(&mut fonts, "x", 0);
        assert!(!tab.is_blank(), "文字がある");
        let doc = tab.doc.as_mut().unwrap();
        doc.edit_key(&mut fonts, Action::Backspace, 1);
        assert!(doc.is_empty());
        assert!(
            !tab.is_blank(),
            "書いて消した（空でも、手を付けたタブは残す）"
        );
    }
}

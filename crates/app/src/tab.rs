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
    /// 未保存の変更がある（タブ名の前の印）。
    pub dirty: bool,
    /// 本文。まだ読んでいないか、メモリの上限で手放したら `None`（docs/ARCHITECTURE.md「メモリ設計のルール」3・4）。
    pub doc: Option<Doc>,
    /// `doc` が無いとき、本文をどこから読むか。
    pub source: Source,
    /// `doc` が無いときのカーソルとスクロールの位置。本文を読んだら戻す。スクロールのずれは論理ピクセル。
    pub position: Position,
    pub autosave: Autosave,
    /// 最後にアクティブにした順番（大きいほど最近）。手放す本文を選ぶのに使う。
    pub used: u64,
    /// 文字コード、改行、元のファイルの状態。M3 で使う。今はセッションから読んだものをそのまま書き戻す。
    pub encoding: Encoding,
    pub eol: Eol,
    pub file_stamp: Option<FileStamp>,
    /// バックアップを読めなかったことを知らせた。読めるまで本文を開かない（空で開くと、空のバックアップで上書きしてしまう）。
    pub load_failed: bool,
    /// タブ名の整形結果と、そのときの幅（収まらない名前は途中を「…」にする）。
    /// タブ名、倍率、幅が変わったら作り直す。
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
            eol: Eol::default(),
            file_stamp: None,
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
            file_stamp: record.file_stamp,
            ..Self::new(record.id, title, record.path)
        }
    }

    /// 本文の状態から、未保存かどうかを決める。無題のタブは、空でなければ未保存。
    /// ファイルのタブは、開いた直後の状態（取り消しでたどり着ける）と違えば未保存。
    pub fn is_dirty(&self, doc: &Doc) -> bool {
        if self.path.is_none() {
            !doc.is_empty()
        } else {
            !doc.is_clean()
        }
    }

    /// session.json に書く 1 行。`scale` は物理ピクセルを論理ピクセルに直すための倍率。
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
        }
    }
}

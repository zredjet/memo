//! 元に戻す／やり直すの履歴（docs/DECISIONS.md D5、D22）。
//!
//! 編集の内容は画面側（cosmic-text の変更記録）から、行の番号と行内のバイト位置で受け取る。
//! ここで決めるのは、どの編集を 1 回の取り消しにまとめるか、保存した状態に戻ったか、履歴がどれだけメモリを使ってよいか。
//! 時刻は引数で受ける（時計に依存しない）。

use std::collections::VecDeque;
use std::mem::size_of;

/// 続けて打っていても、これより間が空いたら別の取り消しにする（ミリ秒）。
pub const PAUSE_MS: u64 = 1000;

/// 1 つのタブの履歴が持つ文字列の上限（バイト）。超えたら古いものから捨てる。最後の 1 回分は上限を超えても残す。
pub const LIMIT_BYTES: usize = 8 * 1024 * 1024;

/// 本文の中の位置。行の番号と、行内のバイト位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pos {
    pub line: usize,
    pub index: usize,
}

impl Pos {
    pub fn new(line: usize, index: usize) -> Self {
        Self { line, index }
    }
}

/// 1 つの挿入か削除。`start`..`end` は、挿入なら挿入した後の本文での、削除なら削除する前の本文での位置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
    pub insert: bool,
}

/// 1 回の取り消しで戻す編集の並び。前から順に適用したもの。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub edits: Vec<Edit>,
}

impl Change {
    /// 取り消すための並びにする（逆順にし、挿入と削除を入れ替える）。もう一度呼ぶと元に戻る。
    pub fn reverse(&mut self) {
        self.edits.reverse();
        for edit in &mut self.edits {
            edit.insert = !edit.insert;
        }
    }

    /// 履歴の上限に数える大きさ。文字列と、編集 1 つごとの管理情報。
    fn bytes(&self) -> usize {
        let edits: usize = self
            .edits
            .iter()
            .map(|edit| edit.text.len() + size_of::<Edit>())
            .sum();
        edits + size_of::<Change>()
    }

    /// 続けて行った編集を後ろに追加する。直前の編集と隣り合っていれば 1 つにする。
    fn append(&mut self, next: Change) {
        for edit in next.edits {
            match self.edits.last_mut() {
                // 続けて打った: 前に挿入した文字の直後に挿入した。
                Some(last) if last.insert && edit.insert && last.end == edit.start => {
                    last.text.push_str(&edit.text);
                    last.end = edit.end;
                }
                // BackSpace で続けて消した: 前に消した位置の直前を消した。
                Some(last) if !last.insert && !edit.insert && edit.end == last.start => {
                    let mut text = edit.text;
                    text.push_str(&last.text);
                    last.text = text;
                    last.start = edit.start;
                }
                // Delete キーで前へ消した編集などは、位置を再計算せずにそのまま並べる。
                _ => self.edits.push(edit),
            }
        }
    }
}

/// 編集の種類。同じ種類が続いたら 1 回の取り消しにまとめる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 文字の入力（キー、IME の確定）。
    Typing,
    /// BackSpace / Delete で 1 文字ずつ消す。
    Deleting,
    /// それ以外（改行、貼り付け、切り取りなど）。まとめない。
    Other,
}

#[derive(Debug)]
pub struct History {
    undo: VecDeque<Change>,
    redo: Vec<Change>,
    /// 最後の記録に続けてまとめてよい編集の種類と、最後に追加した時刻。
    open: Option<(Kind, u64)>,
    /// 両方の並びが持つ大きさの合計（`Change::bytes`）。
    bytes: usize,
    /// 保存した状態（または開いた直後の状態）の取り消しの段数。もうたどれなければ `None`。
    clean: Option<usize>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            open: None,
            bytes: 0,
            clean: Some(0),
        }
    }
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// 編集を記録する。やり直しの履歴は捨てる。
    pub fn record(&mut self, change: Change, kind: Kind, now_ms: u64) {
        if change.edits.is_empty() {
            return;
        }
        if !self.redo.is_empty() {
            self.bytes -= self.redo.iter().map(Change::bytes).sum::<usize>();
            self.redo.clear();
            if self.clean.is_some_and(|clean| clean > self.undo.len()) {
                self.clean = None;
            }
        }

        let depth = self.undo.len();
        let continues = matches!(self.open, Some((open, at))
            if open == kind && now_ms.saturating_sub(at) <= PAUSE_MS);
        // 保存した状態をまたいでまとめると、その状態へ戻れなくなる。
        let merge = continues && kind != Kind::Other && self.clean != Some(depth);
        match self.undo.back_mut() {
            Some(last) if merge => {
                self.bytes -= last.bytes();
                last.append(change);
                self.bytes += last.bytes();
            }
            _ => {
                self.bytes += change.bytes();
                self.undo.push_back(change);
            }
        }
        self.open = (kind != Kind::Other).then_some((kind, now_ms));
        self.trim();
    }

    /// 次の編集を、直前の編集とまとめないようにする。カーソルを動かしたときなどに呼ぶ。
    pub fn break_group(&mut self) {
        self.open = None;
    }

    /// 最後の編集を取り消す。`apply` には取り消すための並び（`Change::reverse` 済み）を渡す。
    pub fn undo(&mut self, apply: impl FnOnce(&Change)) -> bool {
        let Some(mut change) = self.undo.pop_back() else {
            return false;
        };
        change.reverse();
        apply(&change);
        change.reverse();
        self.redo.push(change);
        self.open = None;
        true
    }

    /// 取り消した編集をやり直す。`apply` には元の並びを渡す。
    pub fn redo(&mut self, apply: impl FnOnce(&Change)) -> bool {
        let Some(change) = self.redo.pop() else {
            return false;
        };
        apply(&change);
        self.undo.push_back(change);
        self.open = None;
        true
    }

    /// 今の状態を保存した状態とする。
    pub fn mark_clean(&mut self) {
        self.clean = Some(self.undo.len());
        self.open = None;
    }

    /// 保存した状態へは、もうたどり着けないことにする（バックアップから戻した本文）。
    pub fn forget_clean(&mut self) {
        self.clean = None;
    }

    /// 保存した状態（または開いた直後の状態）と同じか。
    pub fn is_clean(&self) -> bool {
        self.clean == Some(self.undo.len())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 履歴が持つ大きさ（文字列と管理情報）。
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// 上限を超えた履歴を古いものから捨てる。最後の 1 回分は残す。
    fn trim(&mut self) {
        while self.bytes > LIMIT_BYTES && self.undo.len() > 1 {
            if let Some(oldest) = self.undo.pop_front() {
                self.bytes -= oldest.bytes();
                self.clean = self.clean.and_then(|clean| clean.checked_sub(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(line: usize, index: usize, text: &str) -> Change {
        Change {
            edits: vec![Edit {
                start: Pos::new(line, index),
                end: Pos::new(line, index + text.len()),
                text: text.to_string(),
                insert: true,
            }],
        }
    }

    fn delete(line: usize, start: usize, end: usize, text: &str) -> Change {
        Change {
            edits: vec![Edit {
                start: Pos::new(line, start),
                end: Pos::new(line, end),
                text: text.to_string(),
                insert: false,
            }],
        }
    }

    /// 取り消しで渡された並びを返す。
    fn undo(history: &mut History) -> Option<Change> {
        let mut seen = None;
        history.undo(|change| seen = Some(change.clone()));
        seen
    }

    fn redo(history: &mut History) -> Option<Change> {
        let mut seen = None;
        history.redo(|change| seen = Some(change.clone()));
        seen
    }

    #[test]
    fn typing_merges_into_one_edit() {
        let mut history = History::new();
        for (i, c) in ["a", "b", "c"].iter().enumerate() {
            history.record(insert(0, i, c), Kind::Typing, i as u64 * 100);
        }
        let undone = undo(&mut history).unwrap();
        assert_eq!(undone, delete(0, 0, 3, "abc"));
        assert!(!history.can_undo());
    }

    #[test]
    fn a_pause_starts_a_new_group() {
        let mut history = History::new();
        history.record(insert(0, 0, "a"), Kind::Typing, 0);
        history.record(insert(0, 1, "b"), Kind::Typing, PAUSE_MS);
        history.record(insert(0, 2, "c"), Kind::Typing, PAUSE_MS * 2 + 1);
        assert_eq!(undo(&mut history).unwrap(), delete(0, 2, 3, "c"));
        assert_eq!(undo(&mut history).unwrap(), delete(0, 0, 2, "ab"));
    }

    #[test]
    fn breaking_and_changing_kind_start_new_groups() {
        let mut history = History::new();
        history.record(insert(0, 0, "a"), Kind::Typing, 0);
        history.break_group();
        history.record(insert(0, 5, "b"), Kind::Typing, 1);
        history.record(delete(0, 5, 6, "b"), Kind::Deleting, 2);
        history.record(insert(0, 5, "\n"), Kind::Other, 3);
        history.record(insert(1, 0, "x"), Kind::Other, 4);
        let mut count = 0;
        while undo(&mut history).is_some() {
            count += 1;
        }
        assert_eq!(count, 5);
    }

    #[test]
    fn backspaces_merge_into_one_edit() {
        let mut history = History::new();
        history.record(delete(0, 2, 3, "c"), Kind::Deleting, 0);
        history.record(delete(0, 1, 2, "b"), Kind::Deleting, 1);
        history.record(delete(0, 0, 1, "a"), Kind::Deleting, 2);
        // 取り消すと、消した 3 文字を 1 回で挿入する。
        assert_eq!(undo(&mut history).unwrap(), insert(0, 0, "abc"));
        // やり直すと、1 回で消す。
        assert_eq!(redo(&mut history).unwrap(), delete(0, 0, 3, "abc"));
    }

    #[test]
    fn forward_deletes_are_grouped_but_kept_apart() {
        let mut history = History::new();
        history.record(delete(0, 0, 1, "a"), Kind::Deleting, 0);
        history.record(delete(0, 0, 1, "b"), Kind::Deleting, 1);
        let undone = undo(&mut history).unwrap();
        // 後から消した文字を先に戻す。
        let mut expected = Change {
            edits: [delete(0, 0, 1, "a"), delete(0, 0, 1, "b")]
                .into_iter()
                .flat_map(|change| change.edits)
                .collect(),
        };
        expected.reverse();
        assert_eq!(undone, expected);
        assert!(!history.can_undo());
    }

    #[test]
    fn recording_drops_the_redo_history() {
        let mut history = History::new();
        history.record(insert(0, 0, "a"), Kind::Other, 0);
        history.record(insert(0, 1, "b"), Kind::Other, 1);
        undo(&mut history);
        assert!(history.can_redo());
        history.record(insert(0, 1, "c"), Kind::Other, 2);
        assert!(!history.can_redo());
        assert_eq!(undo(&mut history).unwrap(), delete(0, 1, 2, "c"));
        assert_eq!(undo(&mut history).unwrap(), delete(0, 0, 1, "a"));
    }

    #[test]
    fn undo_and_redo_never_merge_with_the_next_edit() {
        let mut history = History::new();
        history.record(insert(0, 0, "a"), Kind::Typing, 0);
        history.record(insert(0, 1, "b"), Kind::Typing, 1);
        undo(&mut history);
        redo(&mut history);
        history.record(insert(0, 2, "c"), Kind::Typing, 2);
        assert_eq!(undo(&mut history).unwrap(), delete(0, 2, 3, "c"));
    }

    #[test]
    fn tracks_the_clean_state() {
        let mut history = History::new();
        assert!(history.is_clean());
        history.record(insert(0, 0, "a"), Kind::Typing, 0);
        assert!(!history.is_clean());
        undo(&mut history);
        assert!(history.is_clean());
        redo(&mut history);
        assert!(!history.is_clean());

        // 保存した後の入力は、保存前の入力とまとめない。
        history.mark_clean();
        history.record(insert(0, 1, "b"), Kind::Typing, 1);
        undo(&mut history);
        assert!(history.is_clean());
        assert_eq!(undo(&mut history).unwrap(), delete(0, 0, 1, "a"));
        assert!(!history.is_clean());

        // 保存した状態がやり直しの側にあるときに新しく編集すると、もう戻れない。
        history.record(insert(0, 0, "x"), Kind::Other, 2);
        undo(&mut history);
        assert!(!history.is_clean());
    }

    #[test]
    fn keeps_memory_under_the_limit_but_keeps_the_last_change() {
        let mut history = History::new();
        let big = "x".repeat(LIMIT_BYTES / 2);
        history.record(insert(0, 0, &big), Kind::Other, 0);
        history.record(insert(0, 0, &big), Kind::Other, 1);
        history.record(insert(0, 0, &big), Kind::Other, 2);
        assert!(history.bytes() <= LIMIT_BYTES);
        assert!(undo(&mut history).is_some());
        assert!(!history.can_undo(), "古いものが捨てられていない");

        // 1 回で上限を超える編集も取り消せる。
        let mut history = History::new();
        history.record(insert(0, 0, "a"), Kind::Other, 0);
        let huge = "y".repeat(LIMIT_BYTES + 1);
        history.record(insert(0, 0, &huge), Kind::Other, 1);
        assert_eq!(undo(&mut history).unwrap().edits[0].text.len(), huge.len());
        // 開いた直後の状態は捨てたので、もう「保存した状態」には戻れない。
        assert!(!history.is_clean());
    }

    #[test]
    fn bytes_follow_records_and_redo_drops() {
        let mut history = History::new();
        history.record(insert(0, 0, "abc"), Kind::Typing, 0);
        let one = history.bytes();
        history.record(insert(0, 3, "def"), Kind::Typing, 1);
        assert_eq!(history.bytes(), one + 3, "まとめた編集は文字列だけ増える");
        undo(&mut history);
        assert_eq!(history.bytes(), one + 3, "取り消しても大きさは変わらない");
        history.record(insert(0, 0, "z"), Kind::Other, 2);
        assert_eq!(history.bytes(), insert(0, 0, "z").bytes());
    }
}

//! 自動保存の状態機械（docs/ARCHITECTURE.md「自動保存の状態」）。タブごとに 1 つ持つ。
//!
//! 時計を持たない。今の時刻（ミリ秒）を引数で受け取り、次に書くべき時刻（`deadline`）を返すだけ。
//! 書き込みそのものはアプリが行い、始めたら `begin_write`、終わったら `write_done` で通知する。

/// 最後の編集から、バックアップへ書くまでの間。
pub const IDLE_MS: u64 = 1000;
/// 編集が続いていても、未保存の状態がこれより長くなったら書く。
pub const MAX_PENDING_MS: u64 = 10_000;
/// 書き込みに失敗したとき、次に試すまでの間。
pub const RETRY_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 本文は元のファイル（無題なら空）と同じ。バックアップは要らない。
    Clean,
    /// 編集されたが、まだバックアップに書き終えていない。
    Pending,
    /// バックアップが最新。元のファイルとは異なる。
    Backed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    /// まだどの書き込みにも含めていない編集のうち、最初の時刻と最後の時刻。
    first: u64,
    last: u64,
}

impl Span {
    fn merge(self, other: Span) -> Span {
        Span {
            first: self.first.min(other.first),
            last: self.last.max(other.last),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Writing {
    /// 書いている本文のバージョン。
    revision: u64,
    /// この書き込みに含めた編集。失敗したら戻す。
    span: Option<Span>,
}

#[derive(Clone, Debug)]
pub struct Autosave {
    state: State,
    /// 本文のバージョン。編集のたびに 1 つ進む。書き込みがどのバージョンを書いたかを見分けるために使う。
    revision: u64,
    unsaved: Option<Span>,
    writing: Option<Writing>,
    /// 失敗した後、次に試してよい時刻。
    retry_at: Option<u64>,
}

impl Autosave {
    /// 開いた直後のタブ。バックアップから戻したタブは `State::Backed` で作る。
    pub fn new(state: State) -> Self {
        Self {
            state,
            revision: 0,
            unsaved: None,
            writing: None,
            retry_at: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// 本文が変わった。
    pub fn edited(&mut self, now_ms: u64) {
        self.revision += 1;
        self.state = State::Pending;
        let span = Span {
            first: now_ms,
            last: now_ms,
        };
        self.unsaved = Some(self.unsaved.map_or(span, |unsaved| unsaved.merge(span)));
    }

    /// 本文が元に戻った（取り消しで開いた直後の状態に戻った、無題のタブが空になった）。バックアップは要らなくなる。
    /// 前が `Clean` でなければ真を返す。アプリは session.json を書いてから、バックアップを消す。
    pub fn cleaned(&mut self) -> bool {
        let was = self.state;
        self.revision += 1;
        self.state = State::Clean;
        self.unsaved = None;
        self.retry_at = None;
        was != State::Clean
    }

    /// 次にバックアップへ書くべき時刻。書くものが無いか、書いている最中なら `None`。
    pub fn deadline(&self) -> Option<u64> {
        if self.state != State::Pending || self.writing.is_some() {
            return None;
        }
        let span = self.unsaved?;
        let due = (span.last + IDLE_MS).min(span.first + MAX_PENDING_MS);
        Some(due.max(self.retry_at.unwrap_or(0)))
    }

    pub fn is_due(&self, now_ms: u64) -> bool {
        self.deadline().is_some_and(|deadline| deadline <= now_ms)
    }

    /// まだバックアップに入っていない編集がある（書いている最中のものを除く）。
    /// タブを切り替える前などに、これが真なら待たずに書く。
    pub fn needs_write(&self) -> bool {
        self.state == State::Pending && self.writing.is_none() && self.unsaved.is_some()
    }

    /// 書いている最中の書き込みがある。
    pub fn is_writing(&self) -> bool {
        self.writing.is_some()
    }

    /// 書き込みを始める。書くべき本文のバージョンを返す（`write_done` に渡す）。書くものが無いか、書いている最中なら `None`。
    pub fn begin_write(&mut self) -> Option<u64> {
        if !self.needs_write() {
            return None;
        }
        self.writing = Some(Writing {
            revision: self.revision,
            span: self.unsaved.take(),
        });
        Some(self.revision)
    }

    /// 書き込みが終わった。`ok` が偽なら、`RETRY_MS` の後にもう一度書く。
    pub fn write_done(&mut self, revision: u64, ok: bool, now_ms: u64) {
        let Some(writing) = self.writing.filter(|writing| writing.revision == revision) else {
            return;
        };
        self.writing = None;
        if self.state != State::Pending {
            // 書いている間に元へ戻った（`cleaned`）。
            return;
        }
        if ok {
            self.retry_at = None;
            if revision == self.revision {
                self.state = State::Backed;
            }
        } else {
            self.retry_at = Some(now_ms + RETRY_MS);
            self.unsaved = match (self.unsaved, writing.span) {
                (Some(a), Some(b)) => Some(a.merge(b)),
                (a, b) => a.or(b),
            };
        }
    }

    /// 前の書き込みが失敗したまま、まだ書けていない。
    pub fn has_failed(&self) -> bool {
        self.retry_at.is_some()
    }

    /// 本文をメモリから解放してよいか（ディスクから再読み込みできるか）。
    pub fn can_release(&self) -> bool {
        match self.state {
            State::Clean => true,
            State::Backed => self.writing.is_none(),
            State::Pending => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_second_after_the_last_edit() {
        let mut autosave = Autosave::new(State::Clean);
        assert_eq!(autosave.deadline(), None);
        autosave.edited(100);
        autosave.edited(600);
        assert_eq!(autosave.deadline(), Some(1600));
        assert!(!autosave.is_due(1599));
        assert!(autosave.is_due(1600));
        let revision = autosave.begin_write().unwrap();
        assert_eq!(autosave.deadline(), None, "書いている間は次を決めない");
        assert!(!autosave.can_release());
        autosave.write_done(revision, true, 1610);
        assert_eq!(autosave.state(), State::Backed);
        assert!(autosave.can_release());
        assert_eq!(autosave.deadline(), None);
    }

    #[test]
    fn keeps_typing_still_writes_after_ten_seconds() {
        let mut autosave = Autosave::new(State::Clean);
        let mut now = 0;
        let mut writes = Vec::new();
        while now < 25_000 {
            autosave.edited(now);
            now += 300;
            if autosave.is_due(now) {
                let revision = autosave.begin_write().unwrap();
                autosave.write_done(revision, true, now);
                writes.push(now);
            }
        }
        // 0.3 秒ごとに打ち続けても、10 秒ごとに書く（最初の編集の 10 秒後に当たる最初の 0.3 秒刻み）。
        assert_eq!(writes, [10_200, 20_400]);
        assert_eq!(autosave.state(), State::Pending);
    }

    #[test]
    fn edits_during_a_write_stay_pending() {
        let mut autosave = Autosave::new(State::Clean);
        autosave.edited(0);
        let revision = autosave.begin_write().unwrap();
        autosave.edited(500);
        assert!(!autosave.needs_write(), "書いている最中は、終わるのを待つ");
        assert_eq!(autosave.begin_write(), None, "1 つずつ書く");
        autosave.write_done(revision, true, 600);
        assert_eq!(autosave.state(), State::Pending);
        assert!(autosave.needs_write());
        assert_eq!(autosave.deadline(), Some(1500));
        let revision = autosave.begin_write().unwrap();
        autosave.write_done(revision, true, 1510);
        assert_eq!(autosave.state(), State::Backed);
    }

    #[test]
    fn a_failed_write_is_retried_later_and_nothing_is_released() {
        let mut autosave = Autosave::new(State::Clean);
        autosave.edited(0);
        let revision = autosave.begin_write().unwrap();
        autosave.write_done(revision, false, 1000);
        assert_eq!(autosave.state(), State::Pending);
        assert!(autosave.has_failed());
        assert!(!autosave.can_release());
        assert_eq!(autosave.deadline(), Some(1000 + RETRY_MS));
        // 失敗の後に編集しても、すぐには再試行しない。
        autosave.edited(2000);
        assert_eq!(autosave.deadline(), Some(1000 + RETRY_MS));
        let revision = autosave.begin_write().unwrap();
        autosave.write_done(revision, true, 6100);
        assert_eq!(autosave.state(), State::Backed);
        assert!(!autosave.has_failed());
    }

    #[test]
    fn a_failure_keeps_the_ten_second_limit_of_the_lost_edits() {
        let mut autosave = Autosave::new(State::Clean);
        autosave.edited(0);
        autosave.edited(900);
        let revision = autosave.begin_write().unwrap();
        autosave.edited(1500);
        autosave.write_done(revision, false, 1600);
        // 失った編集（0 ミリ秒から）の 10 秒の上限と、再試行の時刻のうち遅い方。
        assert_eq!(autosave.deadline(), Some(1600 + RETRY_MS));
        autosave.retry_at = None;
        assert_eq!(autosave.deadline(), Some(2500));
    }

    #[test]
    fn going_back_to_clean_cancels_and_asks_to_remove_the_backup() {
        let mut autosave = Autosave::new(State::Backed);
        autosave.edited(0);
        let revision = autosave.begin_write().unwrap();
        assert!(autosave.cleaned());
        assert_eq!(autosave.deadline(), None);
        // 実行中の書き込みが後から終わっても、Clean のまま。
        autosave.write_done(revision, true, 100);
        assert_eq!(autosave.state(), State::Clean);
        assert!(autosave.can_release());
        assert!(!autosave.cleaned(), "2 回目は消すものが無い");
    }

    #[test]
    fn a_restored_backup_can_be_released_until_edited() {
        let mut autosave = Autosave::new(State::Backed);
        assert!(autosave.can_release());
        assert!(!autosave.needs_write());
        autosave.edited(10);
        assert!(!autosave.can_release());
        assert!(autosave.needs_write());
    }

    #[test]
    fn a_stale_completion_is_ignored() {
        let mut autosave = Autosave::new(State::Clean);
        autosave.edited(0);
        let revision = autosave.begin_write().unwrap();
        autosave.write_done(revision + 7, true, 10);
        assert!(autosave.is_writing());
        autosave.write_done(revision, true, 20);
        assert_eq!(autosave.state(), State::Backed);
    }
}

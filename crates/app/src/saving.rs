//! 自動保存とセッションの保存（docs/ARCHITECTURE.md「自動保存の状態」「起動と終了」）。`App` のうち、書き込みにかかわる部分。
//!
//! 状態の移り変わりは `memo_core::autosave`、書き込みの順序は `crate::store` が受け持つ。ここはその間をつなぐ。

use std::cmp::Reverse;
use std::io::Write;
use std::time::Duration;

use memo_core::atomic::Staged;
use memo_core::autosave::State;
use memo_core::session::{SESSION_VERSION, Session, Source, ViewRecord, WindowRecord};
use winit::event_loop::{ActiveEventLoop, ControlFlow};

use crate::App;
use crate::doc::Doc;
use crate::store::{self, Done, Job};

/// 非アクティブなタブの本文を、最近使った順に合計でここまでメモリに残す（「メモリ設計のルール」4）。
const INACTIVE_TEXT_LIMIT: usize = 4 * 1024 * 1024;

impl App {
    /// 本文が変わった（`App::with_doc` から呼ぶ）。未保存マークと、自動保存の状態を合わせる。
    pub(crate) fn text_changed(&mut self, index: usize, now_ms: u64) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else { return };
        let dirty = tab.is_dirty(doc);
        if dirty != tab.dirty {
            tab.dirty = dirty;
            tab.label = None;
        }
        if self.store.is_none() {
            return;
        }
        if dirty {
            tab.autosave.edited(now_ms);
        } else if tab.autosave.cleaned() {
            // 元に戻った。session.json に「未保存でない」と書いてから、バックアップを消す（この順序。D7）。
            let id = tab.id.clone();
            self.save_session();
            self.send(Job::RemoveBackup(id));
        }
    }

    /// 期限の来たタブのバックアップを書き始める。イベントを処理し終えるたびに呼ぶ（`about_to_wait`）。
    pub(crate) fn write_due_backups(&mut self) {
        let now_ms = self.now_ms();
        let due: Vec<usize> = (0..self.tabs.len())
            .filter(|&index| self.tabs[index].autosave.is_due(now_ms))
            .collect();
        if due.is_empty() {
            return;
        }
        for index in due {
            self.start_backup(index);
        }
        // バックアップを書いてから session.json を書く（ワーカーは依頼した順に処理する）。
        self.save_session();
    }

    /// タブのバックアップを、期限を待たずに書き始める（待たない）。書くものが無ければ何もしない。
    /// session.json は呼び出し側が書く（`App::activate`）。
    pub(crate) fn write_now(&mut self, index: usize) {
        if self
            .tabs
            .get(index)
            .is_some_and(|tab| tab.autosave.needs_write())
        {
            self.start_backup(index);
        }
    }

    /// 次に起きる時刻を決める。書くものが無ければ、入力が来るまで眠る（アイドル時の CPU 0%）。
    pub(crate) fn schedule(&self, event_loop: &ActiveEventLoop) {
        let deadline = self
            .tabs
            .iter()
            .filter_map(|tab| tab.autosave.deadline())
            .min();
        event_loop.set_control_flow(match deadline {
            Some(ms) => ControlFlow::WaitUntil(self.started + Duration::from_millis(ms)),
            None => ControlFlow::Wait,
        });
    }

    /// タブの本文をバックアップへ書き始める。一時ファイルへ書くところまではここで行い、確定はワーカーへ依頼する。
    fn start_backup(&mut self, index: usize) {
        let now_ms = self.now_ms();
        let Some(store) = &self.store else { return };
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(doc) = &tab.doc else { return };
        let Some(revision) = tab.autosave.begin_write() else {
            return;
        };
        match store.stage_backup(&tab.id, doc) {
            Ok(staged) => store.send(Job::Commit {
                tab: tab.id.clone(),
                revision,
                staged,
            }),
            Err(error) => {
                eprintln!("「{}」のバックアップを書けません: {error}", tab.title);
                tab.autosave.write_done(revision, false, now_ms);
            }
        }
    }

    /// ワーカーから届いた結果を反映する（待たない）。
    pub(crate) fn receive_io(&mut self) {
        let done = self
            .store
            .as_ref()
            .map(|store| store.received())
            .unwrap_or_default();
        for done in done {
            self.apply_done(done);
        }
    }

    fn apply_done(&mut self, done: Done) {
        let now_ms = self.now_ms();
        match done {
            Done::Backup {
                tab,
                revision,
                result,
            } => {
                let found = self.tabs.iter_mut().find(|candidate| candidate.id == tab);
                if let Err(error) = &result {
                    let title = found.as_ref().map_or("", |tab| tab.title.as_str());
                    eprintln!("「{title}」のバックアップを書けません: {error}");
                }
                if let Some(tab) = found {
                    tab.autosave.write_done(revision, result.is_ok(), now_ms);
                }
            }
            Done::Session(Err(error)) => {
                eprintln!("session.json を書けません: {error}");
                if let Some(store) = &mut self.store {
                    store.forget_session();
                }
            }
            Done::Removed {
                tab,
                result: Err(error),
            } => eprintln!("バックアップ {tab} を消せません: {error}"),
            Done::Session(Ok(())) | Done::Removed { .. } | Done::Barrier(_) => {}
        }
    }

    /// 待たずに書き、終わるまで待つ（ウィンドウが非アクティブになったとき、終了、本文を解放する前）。
    /// `only` を指定したら、そのタブのバックアップだけ。どちらでも session.json は書く。
    pub(crate) fn flush(&mut self, only: Option<usize>) {
        if self.store.is_none() {
            return;
        }
        // 書いている最中のものを先に終わらせる（同じタブの書き込みを重ねない）。
        self.wait_io();
        let targets: Vec<usize> = match only {
            Some(index) => vec![index],
            None => (0..self.tabs.len()).collect(),
        };
        for index in targets {
            if self
                .tabs
                .get(index)
                .is_some_and(|tab| tab.autosave.needs_write())
            {
                self.start_backup(index);
            }
        }
        self.save_session();
        self.wait_io();
    }

    fn wait_io(&mut self) {
        let done = match &mut self.store {
            Some(store) => store.wait(),
            None => return,
        };
        for done in done {
            self.apply_done(done);
        }
    }

    pub(crate) fn send(&self, job: Job) {
        if let Some(store) = &self.store {
            store.send(job);
        }
    }

    /// session.json を書くよう依頼する（待たない）。内容が前と同じなら書かない。
    pub(crate) fn save_session(&mut self) {
        if self.store.is_none() {
            return;
        }
        let scale = self.scale();
        let window = self.window_record();
        let session = Session {
            version: SESSION_VERSION,
            active: self.active,
            tabs: self.tabs.iter().map(|tab| tab.record(scale)).collect(),
            window,
            view: Some(ViewRecord {
                wrap: self.wrap,
                zoom: self.zoom,
            }),
        };
        match session.encode() {
            Ok(bytes) => {
                if let Some(store) = &mut self.store {
                    store.save_session(bytes);
                }
            }
            Err(error) => eprintln!("session.json を作れません: {error}"),
        }
    }

    /// 今のウィンドウの位置と大きさ。最大化か最小化している間は、その前の大きさを書く。
    fn window_record(&mut self) -> Option<WindowRecord> {
        let Some(window) = &self.window else {
            return self.window_geometry;
        };
        let maximized = window.is_maximized();
        let minimized = window.is_minimized().unwrap_or(false);
        if !maximized
            && !minimized
            && let Ok(position) = window.outer_position()
        {
            let size = window.inner_size().to_logical::<f64>(window.scale_factor());
            self.window_geometry = Some(WindowRecord {
                x: position.x,
                y: position.y,
                width: size.width.round() as u32,
                height: size.height.round() as u32,
                maximized: false,
            });
        }
        self.window_geometry.map(|geometry| WindowRecord {
            maximized,
            ..geometry
        })
    }

    /// 非アクティブなタブの本文を、最近使った順に合計 4MB まで残し、超えた本文を解放する（「メモリ設計のルール」4）。
    /// 解放したタブは、次にアクティブになったときに、元のファイルかバックアップから再読み込みする。取り消しの履歴は失われる。
    pub(crate) fn enforce_text_limit(&mut self) {
        let mut loaded: Vec<usize> = (0..self.tabs.len())
            .filter(|&index| index != self.active && self.tabs[index].doc.is_some())
            .collect();
        loaded.sort_by_key(|&index| Reverse(self.tabs[index].used));
        let mut kept = 0;
        for index in loaded {
            let bytes = self.tabs[index].doc.as_ref().map_or(0, Doc::text_bytes);
            if kept + bytes <= INACTIVE_TEXT_LIMIT {
                kept += bytes;
            } else {
                self.release_doc(index);
            }
        }
    }

    /// タブの本文を解放する。ディスクから再読み込みできるようにしてから（未保存ならバックアップを書き終えてから）。
    fn release_doc(&mut self, index: usize) {
        let releasable = |app: &App| {
            let tab = &app.tabs[index];
            tab.autosave.can_release() && (app.store.is_some() || !tab.dirty)
        };
        if !releasable(self) {
            self.flush(Some(index));
            if !releasable(self) {
                // 書けなかった。再読み込みできないので、本文はメモリに残す。
                return;
            }
        }
        let scale = self.scale();
        let tab = &mut self.tabs[index];
        let Some(doc) = tab.doc.take() else { return };
        let mut position = doc.position();
        position.scroll_offset /= scale;
        tab.position = position;
        tab.source = match tab.autosave.state() {
            State::Backed => Source::Backup,
            State::Clean | State::Pending => tab.path.clone().map_or(Source::Empty, Source::File),
        };
    }

    /// パニックしたときに呼ぶ（`main` のパニックフック）。まだバックアップに入っていない本文を、
    /// 新しい ID のバックアップとして書く。今あるバックアップは上書きしない（パニックの途中の本文は壊れているかもしれない）。
    /// 次の起動では、どのタブからも指されていないバックアップとして、無題のタブで戻る（`SessionDir::restore`）。
    pub(crate) fn rescue(&self) {
        let Some(store) = &self.store else { return };
        for tab in &self.tabs {
            let (Some(doc), State::Pending) = (&tab.doc, tab.autosave.state()) else {
                continue;
            };
            let id = store::new_id(|id| {
                self.tabs.iter().any(|tab| tab.id == id) || store.dir.backup_file(id).exists()
            });
            let written = Staged::create(&store.dir.backup_file(&id)).and_then(|mut staged| {
                doc.write_lines(&mut staged)?;
                staged.flush()?;
                staged.commit()
            });
            match written {
                Ok(()) => eprintln!("「{}」の本文をバックアップ {id} に書いた", tab.title),
                Err(error) => eprintln!("「{}」の本文を書けなかった: {error}", tab.title),
            }
        }
    }
}

//! バックアップと session.json の書き込み（docs/ARCHITECTURE.md「書き込みの順序」「スレッド」）。
//!
//! 本文は UI スレッドで一時ファイルへ書き（`Store::stage_backup`。本文をコピーした文字列を作らない）、
//! 時間のかかる確定（fsync と rename）を I/O ワーカーで行う。ワーカーは 1 本で、依頼した順に 1 つずつ処理するので、
//! 「バックアップを書いてから session.json を書く」「session.json を書いてからバックアップを消す」の順序が保たれる。
//! 待たずに依頼する（`send`）ほか、それまでに依頼したものがすべて終わるまで待つこともできる（`wait`。タブの切り替え、終了）。

use std::fs;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use memo_core::atomic::{Staged, write_atomic};
use memo_core::session::{SessionDir, new_tab_id};

use crate::doc::Doc;

/// ワーカーへの頼みごと。
pub enum Job {
    /// 書いておいたバックアップを確定する。`revision` は書いた本文のバージョン（`memo_core::autosave`）。
    Commit {
        tab: String,
        revision: u64,
        staged: Staged,
    },
    /// session.json を書く。
    Session(Vec<u8>),
    /// バックアップを消す（タブを閉じた、本文が元に戻った）。
    RemoveBackup(String),
    /// ここまでの頼みごとが終わったことを通知する（`Store::wait`）。
    Barrier(u64),
}

/// ワーカーからの結果。依頼した順に届く。
pub enum Done {
    Backup {
        tab: String,
        revision: u64,
        result: io::Result<()>,
    },
    Session(io::Result<()>),
    Removed {
        tab: String,
        result: io::Result<()>,
    },
    Barrier(u64),
}

pub struct Store {
    pub dir: SessionDir,
    jobs: Sender<Job>,
    results: Receiver<Done>,
    barrier: u64,
    /// 最後に書くよう依頼した session.json の内容。同じ内容なら書かない。
    last_session: Vec<u8>,
}

impl Store {
    /// ワーカーを起動する。`wake` は結果を 1 つ送るたびにワーカーのスレッドで呼ぶ（イベントループを起こす）。
    pub fn start(dir: SessionDir, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        fs::create_dir_all(dir.backup_dir())?;
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (outbox, results) = mpsc::channel::<Done>();
        let worker_dir = dir.clone();
        thread::Builder::new().name("io".into()).spawn(move || {
            for job in inbox {
                let done = match job {
                    Job::Commit {
                        tab,
                        revision,
                        staged,
                    } => Done::Backup {
                        tab,
                        revision,
                        result: staged.commit(),
                    },
                    Job::Session(bytes) => {
                        Done::Session(write_atomic(&worker_dir.session_file(), &bytes))
                    }
                    Job::RemoveBackup(tab) => {
                        let result = worker_dir.remove_backup(&tab);
                        Done::Removed { tab, result }
                    }
                    Job::Barrier(n) => Done::Barrier(n),
                };
                if outbox.send(done).is_err() {
                    break;
                }
                wake();
            }
        })?;
        Ok(Self {
            dir,
            jobs,
            results,
            barrier: 0,
            last_session: Vec::new(),
        })
    }

    /// 本文を、バックアップの一時ファイルへ書く（UI スレッドで。確定はワーカーへ依頼する）。
    pub fn stage_backup(&self, tab: &str, doc: &Doc) -> io::Result<Staged> {
        let path = self.dir.backup_file(tab);
        let mut staged = match Staged::create(&path) {
            // 起動した後に backup/ を消されていても書けるようにする。
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(self.dir.backup_dir())?;
                Staged::create(&path)?
            }
            result => result?,
        };
        doc.write_lines(&mut staged)?;
        Ok(staged)
    }

    pub fn send(&self, job: Job) {
        // ワーカーが止まるのは、パニックで落ちたときだけ（そのときはプロセスごと終わる）。
        let _ = self.jobs.send(job);
    }

    /// session.json を書くよう依頼する。前に依頼したものと同じ内容なら依頼しない。
    pub fn save_session(&mut self, bytes: Vec<u8>) {
        if bytes != self.last_session {
            self.last_session.clone_from(&bytes);
            self.send(Job::Session(bytes));
        }
    }

    /// session.json の書き込みに失敗した。次は内容が同じでも書く。
    pub fn forget_session(&mut self) {
        self.last_session.clear();
    }

    /// 届いている結果（待たない）。
    pub fn received(&self) -> Vec<Done> {
        self.results.try_iter().collect()
    }

    /// それまでに依頼したものがすべて終わるまで待ち、その間に届いた結果を返す。
    pub fn wait(&mut self) -> Vec<Done> {
        self.barrier += 1;
        let barrier = self.barrier;
        self.send(Job::Barrier(barrier));
        let mut done = Vec::new();
        while let Ok(result) = self.results.recv() {
            if matches!(result, Done::Barrier(n) if n == barrier) {
                break;
            }
            done.push(result);
        }
        done
    }
}

/// このプロセスで作ったタブの数。ID を作るときに時刻と組み合わせる。
static TAB_SEQ: AtomicU32 = AtomicU32::new(0);

/// 新しいタブの ID。`taken` が真を返すものは避ける（すでにあるタブやバックアップ）。
pub fn new_id(taken: impl Fn(&str) -> bool) -> String {
    let epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    loop {
        let id = new_tab_id(epoch_ms, TAB_SEQ.fetch_add(1, Ordering::Relaxed));
        if !taken(&id) {
            return id;
        }
    }
}

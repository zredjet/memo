//! タブ状態の永続化形式（docs/ARCHITECTURE.md「セッションファイル」）。
//!
//! `session.json` はタブの一覧とメタ情報だけを持つ。本文は持たない。
//! 未保存の本文は `backup/<id>.txt` に UTF-8 で置く。
//!
//! 起動時にどのタブをどこから戻すかは `SessionDir::restore` が決める。書き込みの途中で落ちても、
//! 次の起動で本文を失わないことを、ここの単体テストで確認する（docs/ARCHITECTURE.md「書き込みの順序」）。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;

/// 形式を変えたら上げる。読めないバージョンは捨てずに `session.json.bad-<version>` へ退避する。
pub const SESSION_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    /// `tabs` 内のアクティブなタブの位置。
    pub active: usize,
    pub tabs: Vec<TabRecord>,
    #[serde(default)]
    pub window: Option<WindowRecord>,
    /// 折り返しと拡大率（すべてのタブで共通。D25）。
    #[serde(default)]
    pub view: Option<ViewRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabRecord {
    /// バックアップファイル名に使う。タブの生存中は変わらない。
    pub id: String,
    /// 保存先。無題タブは `None`。
    pub path: Option<PathBuf>,
    /// 無題タブの表示名（「無題 1」など）。`path` があれば使わない。
    #[serde(default)]
    pub title: String,
    /// `true` なら `backup/<id>.txt` を正式な内容とする。`false` なら `path` のファイルを正式な内容とする。
    pub dirty: bool,
    #[serde(default)]
    pub encoding: Encoding,
    #[serde(default)]
    pub eol: Eol,
    /// スクロール位置。先頭に見えている行の番号と、その行の中でのずれ（論理ピクセル）。
    #[serde(default)]
    pub scroll_line: usize,
    #[serde(default)]
    pub scroll_offset: f32,
    /// カーソル位置。行の番号と、行の中での UTF-8 バイトオフセット。
    #[serde(default)]
    pub cursor_line: usize,
    #[serde(default)]
    pub cursor_index: usize,
    /// 読み込み時点の元ファイルの状態。外部変更の検出に使う。
    #[serde(default)]
    pub file_stamp: Option<FileStamp>,
    /// 読めないバイトを U+FFFD に置き換えて開いた。保存する前に確認する（M3 で追加した。無ければ偽）。
    #[serde(default)]
    pub lossy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    pub mtime_ms: u64,
    pub len: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    ShiftJis,
    EucJp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Eol {
    #[default]
    Lf,
    Crlf,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowRecord {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewRecord {
    pub wrap: bool,
    /// 本文の拡大率（百分率）。
    pub zoom: u16,
}

impl TabRecord {
    /// 本文の読み元を持たない無題のタブ。表示名は空（アプリが「無題 N」を付ける）。
    pub fn untitled(id: String) -> Self {
        Self {
            id,
            path: None,
            title: String::new(),
            dirty: false,
            encoding: Encoding::default(),
            eol: Eol::default(),
            scroll_line: 0,
            scroll_offset: 0.0,
            cursor_line: 0,
            cursor_index: 0,
            file_stamp: None,
            lossy: false,
        }
    }
}

/// タブの ID を作る。乱数を使わず、時刻（1970 年からのミリ秒）と、このプロセスの中の通し番号から作る。
/// 名前の順が作った順になる。
pub fn new_tab_id(epoch_ms: u64, seq: u32) -> String {
    format!("{epoch_ms:012x}-{seq:04x}")
}

/// バックアップのファイル名に使ってよい ID か。session.json から読んだ ID がディレクトリの外を指さないように確認する。
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Session {
    pub fn empty() -> Self {
        Self {
            version: SESSION_VERSION,
            active: 0,
            tabs: Vec::new(),
            window: None,
            view: None,
        }
    }

    /// session.json の内容。
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(io::Error::other)
    }

    /// `active` が範囲外なら最後のタブへ寄せる。読み込み直後に呼ぶ。
    pub fn normalize(&mut self) {
        if self.tabs.is_empty() {
            self.active = 0;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
    }
}

/// 起動時に戻すタブの、本文の読み元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// 空の本文。
    Empty,
    /// 元のファイル（`TabRecord::path`）。
    File(PathBuf),
    /// `backup/<id>.txt`。
    Backup,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RestoredTab {
    /// `dirty` は読み元に合わせてある（バックアップから読むなら `true`）。`id` が空なら、アプリが新しく付ける。
    pub record: TabRecord,
    pub source: Source,
    /// 未保存マークがあるのにバックアップが無かった。本文は元のファイルか空になる。
    pub backup_missing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    pub active: usize,
    pub tabs: Vec<RestoredTab>,
    pub window: Option<WindowRecord>,
    pub view: Option<ViewRecord>,
    /// session.json が無いか読めなかった。タブはバックアップだけから作った（初めての起動もここに入る）。
    pub from_backups_only: bool,
}

/// セッションを保存するディレクトリ内のファイル配置。
#[derive(Debug, Clone)]
pub struct SessionDir {
    root: PathBuf,
}

impl SessionDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn session_file(&self) -> PathBuf {
        self.root.join("session.json")
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.root.join("backup")
    }

    pub fn backup_file(&self, tab_id: &str) -> PathBuf {
        self.backup_dir().join(format!("{tab_id}.txt"))
    }

    /// `backup/` にあるバックアップの ID（名前の順）。書きかけの一時ファイルは含めない。
    pub fn list_backups(&self) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(self.backup_dir()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            if let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".txt"))
                && is_valid_id(id)
            {
                ids.push(id.to_owned());
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// 起動時に戻すタブを決める。
    ///
    /// - バックアップがあるタブは、session.json のフラグによらずバックアップから読む。バックアップを書いた直後、
    ///   session.json に未保存のフラグを書く前に落ちた場合も、編集が残る。
    /// - どのタブからも指されていないバックアップは、無題のタブとして戻す。消さない
    ///   （新しいタブのバックアップを書いた直後、session.json に載せる前に落ちた場合に当たる）。
    /// - 未保存マークがあるのにバックアップが無いタブは、元のファイルか空の本文にして、`backup_missing` で通知する。
    /// - session.json が無い・壊れている・読めないときは、バックアップをすべて無題のタブとして戻す。
    pub fn restore(&self) -> Restored {
        let backups = match self.list_backups() {
            Ok(ids) => ids,
            Err(error) => {
                eprintln!("{}: {error}", self.backup_dir().display());
                Vec::new()
            }
        };
        let session = match self.load() {
            Ok(session) => session,
            Err(error) => {
                eprintln!("{}: {error}", self.session_file().display());
                None
            }
        };
        let from_backups_only = session.is_none();
        let session = session.unwrap_or_else(Session::empty);

        let has_backup: HashSet<&str> = backups.iter().map(String::as_str).collect();
        let mut seen = HashSet::new();
        let mut tabs = Vec::with_capacity(session.tabs.len());
        for mut record in session.tabs {
            if !is_valid_id(&record.id) || !seen.insert(record.id.clone()) {
                record.id = String::new();
            }
            let (source, backup_missing) = if has_backup.contains(record.id.as_str()) {
                record.dirty = true;
                (Source::Backup, false)
            } else {
                let missing = record.dirty;
                record.dirty = false;
                let source = record.path.clone().map_or(Source::Empty, Source::File);
                (source, missing)
            };
            tabs.push(RestoredTab {
                record,
                source,
                backup_missing,
            });
        }
        for id in backups.iter().filter(|id| !seen.contains(id.as_str())) {
            let mut record = TabRecord::untitled(id.clone());
            record.dirty = true;
            tabs.push(RestoredTab {
                record,
                source: Source::Backup,
                backup_missing: false,
            });
        }

        let active = if from_backups_only {
            tabs.len().saturating_sub(1)
        } else {
            session.active.min(tabs.len().saturating_sub(1))
        };
        Restored {
            active,
            tabs,
            window: session.window,
            view: session.view,
            from_backups_only,
        }
    }

    /// `session.json` が無ければ `Ok(None)`。壊れていれば退避して `Ok(None)`。
    pub fn load(&self) -> io::Result<Option<Session>> {
        let path = self.session_file();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice::<Session>(&bytes) {
            Ok(mut session) if session.version == SESSION_VERSION => {
                session.normalize();
                Ok(Some(session))
            }
            _ => {
                // ユーザーのデータを黙って消さない。読めないものは横に残す。
                quarantine(&path)?;
                Ok(None)
            }
        }
    }

    pub fn save(&self, session: &Session) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        write_atomic(&self.session_file(), &session.encode()?)
    }

    pub fn write_backup(&self, tab_id: &str, text: &str) -> io::Result<()> {
        let path = self.backup_file(tab_id);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(&path, text.as_bytes())
    }

    pub fn read_backup(&self, tab_id: &str) -> io::Result<String> {
        fs::read_to_string(self.backup_file(tab_id))
    }

    /// 無ければ何もしない。
    pub fn remove_backup(&self, tab_id: &str) -> io::Result<()> {
        match fs::remove_file(self.backup_file(tab_id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// 読めなかったファイルを `<名前>.bad`（すでにあれば `.bad-2`、`.bad-3`…）へ移す。前に退避したものを上書きしない。
fn quarantine(path: &Path) -> io::Result<()> {
    let base = path.file_name().unwrap_or_default().to_os_string();
    for n in 1u32.. {
        let mut name = base.clone();
        name.push(if n == 1 {
            ".bad".to_owned()
        } else {
            format!(".bad-{n}")
        });
        let to = path.with_file_name(name);
        if !to.exists() {
            return fs::rename(path, to);
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("memo-session-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn sample() -> Session {
        Session {
            version: SESSION_VERSION,
            active: 1,
            tabs: vec![
                TabRecord {
                    id: "t1".into(),
                    path: Some(PathBuf::from("/tmp/メモ.txt")),
                    title: String::new(),
                    dirty: false,
                    encoding: Encoding::ShiftJis,
                    eol: Eol::Crlf,
                    scroll_line: 120,
                    scroll_offset: 6.5,
                    cursor_line: 123,
                    cursor_index: 42,
                    file_stamp: Some(FileStamp {
                        mtime_ms: 1_700_000_000_000,
                        len: 1234,
                    }),
                    lossy: true,
                },
                TabRecord {
                    id: "t2".into(),
                    path: None,
                    title: "無題 1".into(),
                    dirty: true,
                    encoding: Encoding::Utf8,
                    eol: Eol::Lf,
                    scroll_line: 0,
                    scroll_offset: 0.0,
                    cursor_line: 0,
                    cursor_index: 0,
                    file_stamp: None,
                    lossy: false,
                },
            ],
            window: Some(WindowRecord {
                x: 10,
                y: 20,
                width: 900,
                height: 600,
                maximized: false,
            }),
            view: Some(ViewRecord {
                wrap: false,
                zoom: 125,
            }),
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = SessionDir::new(temp_root("roundtrip"));
        let session = sample();
        dir.save(&session).unwrap();
        assert_eq!(dir.load().unwrap(), Some(session));
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn on_disk_names_are_stable() {
        // ここが落ちたら保存済みのセッションが読めなくなる。形式を変えるなら SESSION_VERSION を上げる。
        let json = serde_json::to_string(&sample()).unwrap();
        for expected in [
            r#""version":1"#,
            r#""encoding":"shift-jis""#,
            r#""encoding":"utf8""#,
            r#""eol":"crlf""#,
            r#""eol":"lf""#,
            r#""scroll_line":120"#,
            r#""cursor_index":42"#,
            r#""file_stamp":{"mtime_ms":1700000000000,"len":1234}"#,
            r#""view":{"wrap":false,"zoom":125}"#,
            r#""lossy":true"#,
        ] {
            assert!(json.contains(expected), "{expected} が無い: {json}");
        }
    }

    #[test]
    fn missing_session_is_none() {
        let dir = SessionDir::new(temp_root("missing"));
        assert_eq!(dir.load().unwrap(), None);
    }

    #[test]
    fn corrupt_session_is_quarantined_not_deleted() {
        let dir = SessionDir::new(temp_root("corrupt"));
        fs::create_dir_all(&dir.root).unwrap();
        fs::write(dir.session_file(), b"{ not json").unwrap();
        assert_eq!(dir.load().unwrap(), None);
        assert!(!dir.session_file().exists());
        assert!(dir.root.join("session.json.bad").exists());
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn out_of_range_active_is_clamped() {
        let dir = SessionDir::new(temp_root("clamp"));
        let mut session = sample();
        session.active = 99;
        dir.save(&session).unwrap();
        assert_eq!(dir.load().unwrap().unwrap().active, 1);
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn backup_write_read_remove() {
        let dir = SessionDir::new(temp_root("backup"));
        dir.write_backup("t2", "未保存の本文\n").unwrap();
        assert_eq!(dir.read_backup("t2").unwrap(), "未保存の本文\n");
        dir.remove_backup("t2").unwrap();
        dir.remove_backup("t2").unwrap();
        assert!(dir.read_backup("t2").is_err());
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn a_session_without_view_still_loads() {
        // view は M2 で追加した。追加する前の形（無い）も読める。
        let dir = SessionDir::new(temp_root("noview"));
        fs::create_dir_all(&dir.root).unwrap();
        fs::write(
            dir.session_file(),
            br#"{"version":1,"active":0,"tabs":[{"id":"t1","path":null,"dirty":false}]}"#,
        )
        .unwrap();
        let session = dir.load().unwrap().unwrap();
        assert_eq!(session.view, None);
        assert_eq!(session.tabs[0].title, "");
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn quarantine_keeps_earlier_bad_files() {
        let dir = SessionDir::new(temp_root("quarantine"));
        fs::create_dir_all(&dir.root).unwrap();
        for content in [&b"bad 1"[..], b"bad 2", b"bad 3"] {
            fs::write(dir.session_file(), content).unwrap();
            assert_eq!(dir.load().unwrap(), None);
        }
        assert_eq!(
            fs::read(dir.root.join("session.json.bad")).unwrap(),
            b"bad 1"
        );
        assert_eq!(
            fs::read(dir.root.join("session.json.bad-2")).unwrap(),
            b"bad 2"
        );
        assert_eq!(
            fs::read(dir.root.join("session.json.bad-3")).unwrap(),
            b"bad 3"
        );
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn ids_are_ordered_and_safe() {
        let a = new_tab_id(1_700_000_000_000, 0);
        let b = new_tab_id(1_700_000_000_000, 1);
        let c = new_tab_id(1_700_000_000_001, 0);
        assert!(a < b && b < c, "{a} {b} {c}");
        for id in [&a, &b, &c] {
            assert!(is_valid_id(id), "{id}");
        }
        for bad in ["", "../x", "a/b", "a\\b", "a.txt", "名前", &"x".repeat(65)] {
            assert!(!is_valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn list_backups_skips_temp_files_and_bad_names() {
        let dir = SessionDir::new(temp_root("list"));
        dir.write_backup("b", "2").unwrap();
        dir.write_backup("a", "1").unwrap();
        let backup = dir.backup_dir();
        fs::write(backup.join("c.txt.123-0.tmp"), "書きかけ").unwrap();
        fs::write(backup.join("note.md"), "x").unwrap();
        fs::write(backup.join("a b.txt"), "x").unwrap();
        assert_eq!(dir.list_backups().unwrap(), ["a", "b"]);
        fs::remove_dir_all(&dir.root).unwrap();
    }

    // ここから下は、書き込みの順序（docs/ARCHITECTURE.md「書き込みの順序」）の各段階で落ちたときに、
    // 次の起動で本文が失われないことを確認する。

    fn file_tab(id: &str, path: &str, dirty: bool) -> TabRecord {
        let mut record = TabRecord::untitled(id.into());
        record.path = Some(PathBuf::from(path));
        record.dirty = dirty;
        record
    }

    fn untitled(id: &str, dirty: bool) -> TabRecord {
        let mut record = TabRecord::untitled(id.into());
        record.title = format!("無題 {id}");
        record.dirty = dirty;
        record
    }

    fn session_of(tabs: Vec<TabRecord>, active: usize) -> Session {
        Session {
            active,
            tabs,
            ..Session::empty()
        }
    }

    fn summary(restored: &Restored) -> Vec<(String, Source, bool, bool)> {
        restored
            .tabs
            .iter()
            .map(|tab| {
                (
                    tab.record.id.clone(),
                    tab.source.clone(),
                    tab.record.dirty,
                    tab.backup_missing,
                )
            })
            .collect()
    }

    #[test]
    fn first_launch_has_no_tabs() {
        let dir = SessionDir::new(temp_root("first"));
        let restored = dir.restore();
        assert!(restored.from_backups_only);
        assert!(restored.tabs.is_empty());
        assert_eq!(restored.active, 0);
    }

    #[test]
    fn normal_restore_reads_dirty_tabs_from_backups() {
        let dir = SessionDir::new(temp_root("normal"));
        dir.write_backup("t2", "未保存").unwrap();
        let session = session_of(
            vec![file_tab("t1", "/x/a.txt", false), untitled("t2", true)],
            1,
        );
        dir.save(&session).unwrap();
        let restored = dir.restore();
        assert!(!restored.from_backups_only);
        assert_eq!(restored.active, 1);
        assert_eq!(
            summary(&restored),
            [
                ("t1".into(), Source::File("/x/a.txt".into()), false, false),
                ("t2".into(), Source::Backup, true, false),
            ]
        );
        assert_eq!(restored.tabs[1].record.title, "無題 t2");
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn crash_after_backup_before_session_keeps_the_edit() {
        // タブが未保存になった: バックアップを書いた → （ここで落ちる）→ session.json にフラグを書く。
        let dir = SessionDir::new(temp_root("crash-dirty"));
        dir.save(&session_of(vec![file_tab("t1", "/x/a.txt", false)], 0))
            .unwrap();
        dir.write_backup("t1", "編集した本文").unwrap();
        let restored = dir.restore();
        assert_eq!(
            summary(&restored),
            [("t1".into(), Source::Backup, true, false)]
        );
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn crash_after_backup_of_a_new_tab_keeps_the_tab() {
        // 新しいタブ: バックアップを書いた → （ここで落ちる）→ session.json にタブを載せる。
        let dir = SessionDir::new(temp_root("crash-new"));
        dir.save(&session_of(vec![untitled("t1", false)], 0))
            .unwrap();
        dir.write_backup("t9", "新しいタブの本文").unwrap();
        let restored = dir.restore();
        assert_eq!(
            summary(&restored),
            [
                ("t1".into(), Source::Empty, false, false),
                ("t9".into(), Source::Backup, true, false),
            ]
        );
        assert_eq!(restored.tabs[1].record.path, None);
        assert_eq!(restored.active, 0);
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn crash_after_session_before_removing_the_backup_brings_the_tab_back() {
        // タブを閉じた: session.json からタブを外した → （ここで落ちる）→ バックアップを消す。
        // 閉じたはずのタブが戻るが、本文は失わない（消さない側に倒す）。
        let dir = SessionDir::new(temp_root("crash-close"));
        dir.write_backup("t2", "閉じたタブ").unwrap();
        dir.save(&session_of(vec![untitled("t1", false)], 0))
            .unwrap();
        let restored = dir.restore();
        assert_eq!(restored.tabs.len(), 2);
        assert_eq!(restored.tabs[1].source, Source::Backup);
        assert!(dir.backup_file("t2").exists());
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn crash_while_writing_a_backup_keeps_the_previous_one() {
        // バックアップの一時ファイルを書いている途中で落ちた。前のバックアップが残り、一時ファイルは無視する。
        let dir = SessionDir::new(temp_root("crash-temp"));
        dir.write_backup("t1", "前のバージョン").unwrap();
        dir.save(&session_of(vec![untitled("t1", true)], 0))
            .unwrap();
        fs::write(dir.backup_dir().join("t1.txt.999-3.tmp"), "書きか").unwrap();
        let restored = dir.restore();
        assert_eq!(
            summary(&restored),
            [("t1".into(), Source::Backup, true, false)]
        );
        assert_eq!(dir.read_backup("t1").unwrap(), "前のバージョン");
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn missing_session_restores_every_backup() {
        let dir = SessionDir::new(temp_root("no-session"));
        dir.write_backup("a", "1").unwrap();
        dir.write_backup("b", "2").unwrap();
        let restored = dir.restore();
        assert!(restored.from_backups_only);
        assert_eq!(
            summary(&restored),
            [
                ("a".into(), Source::Backup, true, false),
                ("b".into(), Source::Backup, true, false),
            ]
        );
        assert_eq!(restored.active, 1);
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn corrupt_session_restores_every_backup_and_keeps_the_bad_file() {
        let dir = SessionDir::new(temp_root("bad-session"));
        dir.write_backup("a", "1").unwrap();
        fs::write(dir.session_file(), b"{\"version\":1,\"tabs\":[").unwrap();
        let restored = dir.restore();
        assert!(restored.from_backups_only);
        assert_eq!(
            summary(&restored),
            [("a".into(), Source::Backup, true, false)]
        );
        assert!(dir.root.join("session.json.bad").exists());
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn newer_session_version_is_kept_aside() {
        let dir = SessionDir::new(temp_root("future"));
        dir.write_backup("a", "1").unwrap();
        fs::write(
            dir.session_file(),
            br#"{"version":99,"active":0,"tabs":[]}"#,
        )
        .unwrap();
        let restored = dir.restore();
        assert!(restored.from_backups_only);
        assert_eq!(restored.tabs.len(), 1);
        assert!(dir.root.join("session.json.bad").exists());
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn dirty_tab_without_backup_falls_back_and_says_so() {
        let dir = SessionDir::new(temp_root("no-backup"));
        dir.save(&session_of(
            vec![file_tab("t1", "/x/a.txt", true), untitled("t2", true)],
            0,
        ))
        .unwrap();
        let restored = dir.restore();
        assert_eq!(
            summary(&restored),
            [
                ("t1".into(), Source::File("/x/a.txt".into()), false, true),
                ("t2".into(), Source::Empty, false, true),
            ]
        );
        fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn unsafe_or_duplicate_ids_are_dropped() {
        let dir = SessionDir::new(temp_root("bad-ids"));
        dir.write_backup("t1", "1").unwrap();
        // ディレクトリの外を指す ID。読みに行かない。
        fs::write(dir.root.join("escape.txt"), "外").unwrap();
        dir.save(&session_of(
            vec![
                untitled("t1", true),
                untitled("t1", true),
                untitled("../escape", true),
            ],
            0,
        ))
        .unwrap();
        let restored = dir.restore();
        assert_eq!(
            summary(&restored),
            [
                ("t1".into(), Source::Backup, true, false),
                ("".into(), Source::Empty, false, true),
                ("".into(), Source::Empty, false, true),
            ]
        );
        fs::remove_dir_all(&dir.root).unwrap();
    }
}

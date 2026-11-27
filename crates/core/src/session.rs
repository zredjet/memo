//! タブ状態の永続化形式（docs/ARCHITECTURE.md「セッションファイル」）。
//!
//! `session.json` はタブの一覧とメタ情報だけを持つ。本文は持たない。
//! 未保存の本文は `backup/<id>.txt` に UTF-8 で置く。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;

/// 形式を変えたら上げる。読めない版は捨てずに `session.json.bad-<version>` へ退避する。
pub const SESSION_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    /// `tabs` 内のアクティブなタブの位置。
    pub active: usize,
    pub tabs: Vec<TabRecord>,
    #[serde(default)]
    pub window: Option<WindowRecord>,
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
    /// `true` なら `backup/<id>.txt` が正。`false` なら `path` のファイルが正。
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

impl Session {
    pub fn empty() -> Self {
        Self {
            version: SESSION_VERSION,
            active: 0,
            tabs: Vec::new(),
            window: None,
        }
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

/// セッションを保存するディレクトリ内のファイル配置。
#[derive(Debug, Clone)]
pub struct SessionDir {
    root: PathBuf,
}

impl SessionDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn session_file(&self) -> PathBuf {
        self.root.join("session.json")
    }

    pub fn backup_file(&self, tab_id: &str) -> PathBuf {
        self.root.join("backup").join(format!("{tab_id}.txt"))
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
        let bytes = serde_json::to_vec(session).map_err(io::Error::other)?;
        write_atomic(&self.session_file(), &bytes)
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

fn quarantine(path: &Path) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bad");
    fs::rename(path, path.with_file_name(name))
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
                },
            ],
            window: Some(WindowRecord {
                x: 10,
                y: 20,
                width: 900,
                height: 600,
                maximized: false,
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
}

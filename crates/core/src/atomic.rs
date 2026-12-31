//! 途中で落ちても壊れたファイルを残さない書き込み。
//!
//! 同じディレクトリの一時ファイルへ書いて fsync し、rename で置き換える。
//! 自動保存とセッション保存は必ずここを通す。
//!
//! 書く（`Staged::create` と `Write`）と確定する（`Staged::commit`。fsync と rename）を分けてある。
//! 本文は UI スレッドで一時ファイルへ書き、時間のかかる確定だけを I/O ワーカーで行うため（docs/ARCHITECTURE.md「スレッド」）。
//! 本文をコピーした文字列を作らずに済む（「メモリ設計のルール」5）。

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// 一時ファイルの名前を重ねないための通し番号。同じファイルへの書き込みが重なっても（確定を待っている間に次を書く）、別の一時ファイルになる。
static SEQ: AtomicU64 = AtomicU64::new(0);

/// 一時ファイルの名前の終わり。
pub const TEMP_SUFFIX: &str = ".tmp";

/// 書きかけの置き換え。`commit` するまで、置き換える先のファイルは変わらない。
/// `commit` せずに捨てると、一時ファイルを消す。
pub struct Staged {
    writer: Option<BufWriter<File>>,
    temp: PathBuf,
    target: PathBuf,
}

impl Staged {
    /// `path` を置き換える一時ファイルを、同じディレクトリに作る。
    pub fn create(path: &Path) -> io::Result<Self> {
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
        let file_name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
        let mut temp_name = file_name.to_os_string();
        temp_name.push(format!(
            ".{}-{}{TEMP_SUFFIX}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = dir.join(temp_name);
        let file = File::create(&temp)?;
        Ok(Self {
            writer: Some(BufWriter::with_capacity(64 * 1024, file)),
            temp,
            target: path.to_path_buf(),
        })
    }

    /// 置き換える先。
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// ディスクへ書き切ってから（fsync）、置き換える。失敗したら一時ファイルを消し、元のファイルは変えない。
    pub fn commit(mut self) -> io::Result<()> {
        let Some(writer) = self.writer.take() else {
            return Err(io::Error::other("already committed"));
        };
        let result = (|| {
            let file = writer.into_inner().map_err(|e| e.into_error())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&self.temp, &self.target)?;
            sync_dir(&self.target);
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&self.temp);
        }
        result
    }
}

impl Write for Staged {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.writer {
            Some(writer) => writer.write(buf),
            None => Err(io::Error::other("already committed")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.writer {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            drop(writer);
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// rename そのものを電源断に耐えさせる（ディレクトリの fsync）。Unix だけ。できなくても失敗にはしない。
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(dir) = File::open(dir)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// `path` の内容を `bytes` で置き換える。失敗時、元のファイルは変更されない。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut staged = Staged::create(path)?;
    staged.write_all(bytes)?;
    staged.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("memo-core-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entries(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn creates_new_file() {
        let dir = temp_dir("create");
        let path = dir.join("a.txt");
        write_atomic(&path, "こんにちは".as_bytes()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "こんにちは");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replaces_existing_file_and_leaves_no_temp() {
        let dir = temp_dir("replace");
        let path = dir.join("a.txt");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(entries(&dir), 1, "一時ファイルが残っている");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fails_without_touching_target_when_dir_is_missing() {
        let dir = temp_dir("missing");
        let path = dir.join("no-such-dir").join("a.txt");
        assert!(write_atomic(&path, b"x").is_err());
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn target_is_unchanged_until_commit() {
        let dir = temp_dir("staged");
        let path = dir.join("a.txt");
        write_atomic(&path, b"old").unwrap();
        let mut staged = Staged::create(&path).unwrap();
        staged.write_all(b"new").unwrap();
        staged.flush().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"old");
        staged.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(entries(&dir), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dropping_without_commit_removes_the_temp_and_keeps_the_target() {
        let dir = temp_dir("abandon");
        let path = dir.join("a.txt");
        write_atomic(&path, b"old").unwrap();
        let mut staged = Staged::create(&path).unwrap();
        staged.write_all(b"half").unwrap();
        drop(staged);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(entries(&dir), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn overlapping_writes_to_one_file_use_separate_temps() {
        // 1 つ目の確定を待っている間に 2 つ目を書いても、互いに壊さない。確定した順に置き換わる。
        let dir = temp_dir("overlap");
        let path = dir.join("a.txt");
        let mut first = Staged::create(&path).unwrap();
        let mut second = Staged::create(&path).unwrap();
        first.write_all(b"first").unwrap();
        second.write_all(b"second").unwrap();
        first.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        second.commit().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(entries(&dir), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}

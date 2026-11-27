//! 途中で落ちても壊れたファイルを残さない書き込み。
//!
//! 同じディレクトリの一時ファイルへ書いて fsync し、rename で置き換える。
//! 自動保存とセッション保存は必ずこの関数を通す。

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

/// `path` の内容を `bytes` で置き換える。失敗時、元のファイルは変更されない。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;

    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp_path = dir.join(tmp_name);

    let result = (|| {
        let mut tmp = File::create(&tmp_path)?;
        tmp.write_all(bytes)?;
        tmp.sync_all()?;
        drop(tmp);
        fs::rename(&tmp_path, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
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
        let leftovers = fs::read_dir(&dir).unwrap().count();
        assert_eq!(leftovers, 1, "一時ファイルが残っている");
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
}

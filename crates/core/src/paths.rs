//! セッションを置くディレクトリの解決（docs/ARCHITECTURE.md「セッションファイル」）。
//!
//! - Windows: `%LOCALAPPDATA%\Shitagaki\`
//! - macOS: `~/Library/Application Support/Shitagaki/`

use std::ffi::OsString;
use std::path::PathBuf;

/// アプリの名前（docs/DECISIONS.md D27）。保存先のディレクトリ名、ウィンドウのタイトル、メニューに使う。
/// 変えると、前のセッションが読めなくなる（移す処理を書くこと）。
pub const APP_NAME: &str = "Shitagaki";

/// 保存先を差し替える環境変数。計測や確認のときに、普段のセッションに触れずに起動するために使う。
/// 保存先ごとに 1 つだけ起動できる（`memo_core::instance`）ので、別の保存先を指せば並べて起動できる。
pub const SESSION_DIR_ENV: &str = "MEMO_SESSION_DIR";

/// セッションの保存先。OS のアプリデータ領域が分からなければ `None`。
pub fn session_root() -> Option<PathBuf> {
    resolve(std::env::var_os(SESSION_DIR_ENV), || {
        directories::BaseDirs::new().map(|dirs| dirs.data_local_dir().to_path_buf())
    })
}

/// `overridden` が空でなければそれを、無ければ `data_local`（OS のアプリデータ領域）の下のアプリの名前のディレクトリを使う。
fn resolve(
    overridden: Option<OsString>,
    data_local: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = overridden.filter(|dir| !dir.is_empty()) {
        // 相対パスのままだと、作業ディレクトリが変わったときに別の場所を指す。
        let dir = PathBuf::from(dir);
        return Some(std::path::absolute(&dir).unwrap_or(dir));
    }
    data_local().map(|base| base.join(APP_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_app_name_under_the_os_data_dir() {
        let base = PathBuf::from("/data");
        assert_eq!(
            resolve(None, || Some(base.clone())),
            Some(base.join("Shitagaki"))
        );
        assert_eq!(resolve(None, || None), None);
    }

    #[test]
    fn the_environment_overrides_and_is_made_absolute() {
        let dir = std::env::temp_dir().join("memo-session-override");
        assert_eq!(
            resolve(Some(dir.clone().into_os_string()), || None),
            Some(dir)
        );
        let relative = resolve(Some(OsString::from("rel")), || None).unwrap();
        assert!(relative.is_absolute());
        assert!(relative.ends_with("rel"));
        // 空は指定なしと同じ。
        assert_eq!(
            resolve(Some(OsString::new()), || Some(PathBuf::from("/data"))),
            Some(PathBuf::from("/data/Shitagaki"))
        );
    }

    #[test]
    fn finds_the_os_data_dir() {
        // この機械（macOS、CI の Windows）で、アプリデータ領域が見つかる。
        assert!(
            directories::BaseDirs::new().is_some(),
            "アプリデータ領域が見つからない"
        );
    }
}

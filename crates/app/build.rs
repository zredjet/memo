//! Windows の exe にリソース（アイコン、バージョン情報、マニフェスト）を入れる（docs/DECISIONS.md D42・D43）。
//!
//! .res ファイルを `build/winres.rs` で書き、リンカーに渡す。rc.exe と依存クレートは使わない。
//! ほかの OS 向けのビルドでは何もしない。

use std::env;
use std::path::PathBuf;

#[path = "build/winres.rs"]
mod winres;

/// アプリの名前（`memo_core::paths::APP_NAME`）。エクスプローラーの「プログラムから開く」の一覧やタスクマネージャーに出る。
const APP_NAME: &str = "Shitagaki";
/// 著作権の表示（`src/main.rs` の `COPYRIGHT` と同じ文）。
const COPYRIGHT: &str = "Copyright (c) 2026 zredjet";
const MANIFEST: &str = "windows/shitagaki.exe.manifest";
/// アイコン（`scripts/make-icons.py` が作る。D43）。
const ICON: &str = "icons/shitagaki.ico";
/// アイコンの組のリソースの番号。エクスプローラーは最初の組を exe のアイコンにする。`src/main.rs` もこの番号で読む。
const ICON_ID: u16 = 1;
/// 実行ファイルの名前（Cargo.toml の `[[bin]]`）。
const EXE: &str = "shitagaki.exe";

fn main() {
    println!("cargo:rerun-if-changed=build/winres.rs");
    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rerun-if-changed={ICON}");
    // バージョンはワークスペースの Cargo.toml にある。変えたら再作成する。
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // .res をそのまま受け取れるのは MSVC のリンカー（と lld-link）。GNU のツールでは .o にする手間が要るので、作らない。
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!(
            "cargo:warning=MSVC 以外の Windows 向けビルドでは、exe にバージョン情報とマニフェストを入れません"
        );
        return;
    }

    let version = env::var("CARGO_PKG_VERSION").expect("Cargo がバージョンを渡す");
    let number = |name: &str| -> u16 {
        env::var(name)
            .expect("Cargo がバージョンを渡す")
            .parse()
            .expect("バージョンの数が 0〜65535 に収まる")
    };
    let numbers = [
        number("CARGO_PKG_VERSION_MAJOR"),
        number("CARGO_PKG_VERSION_MINOR"),
        number("CARGO_PKG_VERSION_PATCH"),
        0,
    ];
    let version_info = winres::version_info(
        numbers,
        &[
            ("FileDescription", APP_NAME),
            ("FileVersion", &version),
            ("InternalName", APP_NAME),
            ("LegalCopyright", COPYRIGHT),
            ("OriginalFilename", EXE),
            ("ProductName", APP_NAME),
            ("ProductVersion", &version),
        ],
        winres::LANG_JA_JP,
    );
    let manifest = std::fs::read(MANIFEST).expect("マニフェストを読めません");
    let icon = std::fs::read(ICON).expect("アイコンを読めません");
    let mut resources = winres::icon_resources(&icon, ICON_ID, winres::LANG_NEUTRAL)
        .unwrap_or_else(|error| panic!("{ICON}: {error}"));

    resources.extend([
        winres::Resource {
            kind: winres::RT_VERSION,
            id: 1,
            lang: winres::LANG_JA_JP,
            data: version_info,
        },
        // exe のマニフェストは番号 1（CREATEPROCESS_MANIFEST_RESOURCE_ID）に置く。
        winres::Resource {
            kind: winres::RT_MANIFEST,
            id: 1,
            lang: winres::LANG_NEUTRAL,
            data: manifest,
        },
    ]);
    let res = winres::res_file(&resources);
    let path =
        PathBuf::from(env::var("OUT_DIR").expect("Cargo が置き場所を渡す")).join("shitagaki.res");
    std::fs::write(&path, res).expect(".res を書けません");
    // 実行ファイル（shitagaki.exe）のリンクにだけ渡す。
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

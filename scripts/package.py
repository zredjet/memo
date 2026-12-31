#!/usr/bin/env python3
"""配る zip を作る（docs/DECISIONS.md D41・D42）。

使い方（リポジトリの直下で）:
    macOS:   scripts/make-app.sh && python3 scripts/package.py
    Windows: cargo build --release -p memo-app && python scripts/package.py

target/dist/Shitagaki-<バージョン>-<OS>-<CPU>.zip を作り、そのパスを最後の行に出す。内容は同じ名前のフォルダー 1 つで、
アプリ（macOS は Shitagaki.app、Windows は shitagaki.exe）、LICENSE、LICENSE-AIZOME、
依存クレートのライセンス表示（THIRD-PARTY-LICENSES.txt。scripts/third-party-licenses.py で作る）を入れる。
実行の権限（macOS の実行ファイル）は zip に残す。
"""

import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSES = ["LICENSE", "LICENSE-AIZOME"]
# ターゲットの三つ組の CPU を、配る zip の名前での呼び方に。
ARCH_NAMES = {"aarch64": "arm64", "x86_64": "x64"}


def run(*args):
    # 出力は UTF-8 で読む（Windows の Python の既定はシステムのコードページ）。
    # 標準エラーは取り込まず、そのまま出す（失敗したときに理由が CI のログに残るように）。
    return subprocess.run(args, cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout


def main():
    if sys.platform == "darwin":
        os_name, app = "macos", ROOT / "target/release/Shitagaki.app"
    elif sys.platform == "win32":
        os_name, app = "windows", ROOT / "target/release/shitagaki.exe"
    else:
        sys.exit("macOS か Windows で実行してください")
    if not app.exists():
        sys.exit(f"{app.relative_to(ROOT)} がありません（先にビルドしてください。使い方はこのファイルの先頭）")

    # 例: path+file:///.../crates/app#memo-app@0.1.0 → 0.1.0
    version = run("cargo", "pkgid", "-p", "memo-app").strip().rsplit("@", 1)[-1].rsplit("#", 1)[-1]
    host = next(line.split()[1] for line in run("rustc", "-vV").splitlines() if line.startswith("host: "))
    arch = ARCH_NAMES.get(host.split("-")[0])
    if arch is None:
        sys.exit(f"配る対象ではない CPU です: {host}")
    name = f"Shitagaki-{version}-{os_name}-{arch}"

    dist = ROOT / "target/dist"
    staging = dist / name
    archive = dist / f"{name}.zip"
    shutil.rmtree(staging, ignore_errors=True)
    archive.unlink(missing_ok=True)
    staging.mkdir(parents=True)

    if app.is_dir():
        shutil.copytree(app, staging / app.name, symlinks=True)
    else:
        shutil.copy2(app, staging / app.name)
    for license in LICENSES:
        shutil.copy2(ROOT / license, staging / license)
    notices = run(sys.executable, "scripts/third-party-licenses.py", "--target", host)
    (staging / "THIRD-PARTY-LICENSES.txt").write_text(notices, encoding="utf-8", newline="\n")

    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zip:
        for path in sorted(staging.rglob("*")):
            if path.is_symlink():
                sys.exit(f"シンボリックリンクは入れられません: {path}")
            # フォルダーの項目は入れない（展開するときにファイルのパスから作られる。空のフォルダーは無い）。
            if path.is_dir():
                continue
            # from_file は、ファイルの権限（実行の権限を含む）を zip の項目にコピーする。
            info = zipfile.ZipInfo.from_file(path, path.relative_to(dist).as_posix())
            info.compress_type = zipfile.ZIP_DEFLATED
            zip.writestr(info, path.read_bytes())
    print(archive.relative_to(ROOT).as_posix())


if __name__ == "__main__":
    main()

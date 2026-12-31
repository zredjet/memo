#!/usr/bin/env bash
# リリースビルドを起動し、数秒後の常駐メモリを表示して終了させる（macOS / Linux）。
#
#   scripts/measure-mem.sh                 空の無題タブ 1 枚
#   scripts/measure-mem.sh a.txt b.txt     ファイルを開いた状態
#
# 環境変数: MEMO_BIN（実行ファイル）、MEMO_WAIT（起動後に待つ秒数、既定 5）、
#           MEMO_SESSION_DIR（セッションの保存先。既定は使い捨てのディレクトリで、終わったら消す。
#           普段のセッションを読み書きしないため。前回のタブを戻した状態を計測するときは、同じディレクトリを指定して 2 回起動する）
# Linux の値は参考。目標値との比較は macOS のフットプリントと Windows のプライベート ワーキング セットで行う。
set -euo pipefail

cd "$(dirname "$0")/.."
bin="${MEMO_BIN:-target/release/shitagaki}"
wait_seconds="${MEMO_WAIT:-5}"
session_dir=""
if [[ -z "${MEMO_SESSION_DIR:-}" ]]; then
    session_dir="$(mktemp -d)"
    export MEMO_SESSION_DIR="$session_dir"
fi

if [[ ! -x "$bin" ]]; then
    echo "実行ファイルがありません: $bin（先に cargo build --release）" >&2
    exit 1
fi

"$bin" "$@" &
pid=$!
cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    if [[ -n "$session_dir" ]]; then rm -rf "$session_dir"; fi
}
trap cleanup EXIT
sleep "$wait_seconds"

if ! kill -0 "$pid" 2>/dev/null; then
    echo "起動に失敗したか、計測前に終了しました" >&2
    exit 1
fi

rss_kb="$(ps -o rss= -p "$pid" | tr -d ' ')"
echo "files=$#  rss_mb=$((rss_kb / 1024))"

if [[ "$(uname)" == "Darwin" ]] && command -v vmmap >/dev/null; then
    # アクティビティモニタの「メモリ」列に相当する値。
    vmmap --summary "$pid" 2>/dev/null | grep -i "physical footprint" || true
fi

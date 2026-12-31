# cosmic-text 0.19.0 に適用した変更

crates.io の cosmic-text 0.19.0 を置き、次の 3 か所だけを変えた。ルートの `Cargo.toml` の `[patch.crates-io]` で、crates.io のバージョンの代わりにこれを使う。

1. `src/edit/editor.rs` の `delete_range` と `insert_at`: 複数行の削除と挿入を、行数に比例する時間で済ませる（`docs/DECISIONS.md` D21）。
2. `src/buffer_line.rs` に `release_shaping` を追加し、`src/buffer.rs` の `shape_until_scroll` で見えない行に使う:
   見えなくなった行の整形結果を、本当に解放する（D26）。
3. `src/buffer.rs` に `Buffer::release_shaping` を追加した: すべての行の結果を解放し、次の整形で見えている行を作り直させる
   （M2 で、2 の使い方の誤りを修正するために追加した。下の「非アクティブなタブ」）。

置いたのは `src`、`benches`、`Cargo.toml`、`README.md`、`CHANGELOG.md`、ライセンス。`tests`、`fonts`、`sample`、
`screenshots` とシェルスクリプトは置いていない（ビルドには使わない。`Cargo.toml` に書かれたテストは、このリポジトリでは動かさない）。
`Cargo.toml` は crates.io のバージョンと同じ。

ライセンスは元のまま（MIT OR Apache-2.0、`LICENSE-MIT` と `LICENSE-APACHE`）。

## 複数行の削除と挿入（D21）

複数の行にまたがる削除と挿入が、行数の 2 乗に比例する時間を使っていた。
すべて選択して削除する、大きな文章を貼り付ける、その操作を取り消す、のどれでも通る。

- `delete_range`: 行を 1 つずつ `Vec::remove` し、取り除いた行を別の `Vec` の先頭へ `insert(0, ..)` していた。
  取り除く行を `drain` で 1 回で外し、その場で変更記録の文字列にする。取り除いた行の配列は作らない。
- `insert_at`: 新しい行を 1 つずつ `buffer.lines.insert` していた。新しい行を集めてから `splice` で 1 回で入れる。

結果（行の内容、改行の種類、カーソル、変更記録）は元と同じ。元のバージョンと並べて、短い文書（`a`、`語`、LF、CRLF、CR を
4 つまで並べた 781 通り）のすべての位置で、削除 10,008 通りと挿入 28,392 通り、およびその取り消しを比べて確認した。

速さ（macOS、リリースビルド、10MB・93,623 行）:

| 操作 | 元 | 変更後 |
|---|---|---|
| すべて選択して削除 | 30,849ms | 6.5ms |
| その取り消し（全文の挿入） | 26,268ms | 23ms |
| 空の本文に全文を貼り付け | 25,146ms | 23ms |

## 見えなくなった行の整形結果を解放する（D26）

`shape_until_scroll` の `prune`（見えない行の結果を捨てる指定）は、`BufferLine::reset_shaping` を呼んでいた。
`reset_shaping` は結果を「未使用」のフラグを付けて持ち続ける（再作成するときに領域を使い回すため）ので、メモリは返らない。
そのため、一度でも表示した行の整形とレイアウトの結果（1 行あたり約 22KB）がすべて残り、10MB を最後までスクロールすると
フットプリントが 84MB から 3.0GB になった。

- `BufferLine::release_shaping` を追加した。整形とレイアウトの結果を空にする（`Cached::Empty`）。
- `shape_until_scroll` の `prune` の 2 か所で、`reset_shaping` の代わりに `release_shaping` を呼ぶ。
  編集のときの `reset_shaping`（同じ行をすぐ再作成する）は変えていない。
- memo-app の `Doc::drop_layout`（非アクティブなタブ）は `Buffer::release_shaping` を使う（次の節）。
- `crates/app/src/doc.rs` のテスト `scrolling_through_does_not_keep_shaped_lines` が、スクロールし終えた後に
  残るメモリを数えて確認する（元のままだと 3,000 行で 67MB 残り、テストが落ちる）。

## 非アクティブなタブ（`Buffer::release_shaping`、M2 で追加した）

M1 では `Doc::drop_layout` が行ごとに `BufferLine::release_shaping` を呼んでいた。`shape_until_scroll` は、
`Buffer` の変更のフラグが無く、どの行も「再作成が要る」（`Cached::Unused`）でなければ、何もせずに戻る。
`release_shaping` の後の行は `Cached::Empty` で、このフラグにならないため、一度読んだタブへ戻ると見えている行が再作成されず、
編集領域が空のまま描かれた（スクロールや入力をすると戻る）。

- `Buffer::release_shaping` を追加した。すべての行の結果を解放し、`DirtyFlags::RELAYOUT` を立てる。
  `RELAYOUT` は「整形結果のある行のレイアウトを捨てる」フラグで、解放した行には何もしない。次の `shape_until_scroll` が
  見えている行を再作成する。
- `crates/app/src/doc.rs` のテスト `coming_back_to_*_tab_lays_out_the_visible_lines` が確認する。

## 次のバージョンが出たら

1. 新しいバージョンの `delete_range` と `insert_at` が、行を 1 つずつ動かしていないこと、
   `prune` で見えない行の結果を解放していること、すべての行の結果を解放して見えている行を作り直させる手段があることを確認する。
   無いものだけ再適用する。
2. ルートの `Cargo.toml` の `[patch.crates-io]` から外し、このディレクトリを消す。
3. `crates/app` の `doc.rs` のテスト（大きな本文の全削除と取り消し、最後までのスクロール）が通ることを確認する。

## 上流との差を見る

```sh
for f in edit/editor.rs buffer.rs buffer_line.rs; do
  diff -u ~/.cargo/registry/src/index.crates.io-*/cosmic-text-0.19.0/src/$f vendor/cosmic-text/src/$f
done
```

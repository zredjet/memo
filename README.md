# Shitagaki（下書き）

Windows / macOS 向けの、省メモリで軽量なタブ式メモ帳。開発中。

- タブ、未保存でも失われない自動保存、次回起動時のタブ復元（Windows 11 のメモ帳と同じ考え方）
- Rust。ツールキットを使わず、winit + softbuffer + cosmic-text で自前描画
- 空の状態で 13MB、10MB のファイルを開いて 57MB（Linux での実測）。
  macOS（Retina、900×600）では空で 43MB、10MB のファイルを開いて 84MB。内訳は `docs/M0-RESULTS.md`〜`docs/M4-RESULTS.md`

## 現在の状態

編集の基本（タブ、アンドゥ、クリップボード、マウスでの選択、スクロールバー、メニュー、折り返し、拡大・縮小）と、
自動保存とセッション復元（未保存の本文はバックアップに残り、次の起動でタブごと戻る）、
ファイルの読み書き（UTF-8、UTF-16、Shift_JIS、EUC-JP の判定と変換）、検索・置換とステータスバー、
macOS の Finder・Dock と Windows のエクスプローラーの「プログラムから開く」まで。配布の準備（M6）を進めている。詳細は `docs/PLAN.md`。

配るのは macOS（Apple Silicon、macOS 13 以降）と Windows（x64、Windows 10 / 11）向けの zip。署名と公証をしていないので、
初めて開くときだけ OS の確認が出る（手順は `.github/release-notes.md`）。

セッションの保存先は macOS が `~/Library/Application Support/Shitagaki/`、Windows が `%LOCALAPPDATA%\Shitagaki\`。

## 動かす

```sh
cargo run -p memo-app -- 好きなテキストファイル.txt

# 普段のセッションに触れずに試すとき
MEMO_SESSION_DIR=/tmp/shitagaki-try cargo run -p memo-app
```

macOS で Finder の「このアプリケーションで開く」や Dock へのドロップを使うには、.app バンドルを作る。

```sh
scripts/make-app.sh     # target/release/Shitagaki.app ができる。一度開くと「このアプリケーションで開く」に出る
```

配る zip（アプリとライセンス表示。`target/dist/` にできる）を作るときは、続けて `python3 scripts/package.py`。
Windows では、先に `cargo build --release -p memo-app` をしてから同じスクリプトを動かす。
`v0.1.0` のようなタグを push すると、CI が両方の OS の zip を作って GitHub のリリースの下書きに付ける。

## Claude Code で続きを作る

このディレクトリで Claude Code を起動する。`CLAUDE.md` と `.claude/rules/` が自動で読み込まれる。
最初の依頼の例:

> docs/PLAN.md の M0 を進めてください。まずこの macOS でビルドとテストを通し、
> メモリと入力遅延を計測して docs/M0-RESULTS.md に記録してください。
> IME の確認は手順を示してくれれば私が操作します。

## ドキュメント

| ファイル | 内容 |
|---|---|
| `CLAUDE.md` | Claude Code への指示（優先順位、禁止事項、コマンド） |
| `docs/SPEC.md` | 仕様、対象外、性能の目標 |
| `docs/ARCHITECTURE.md` | 構成、メモリ設計のルール、セッションファイル |
| `docs/DECISIONS.md` | 設計判断と実測、未決事項 |
| `docs/DESIGN.md` | 見た目（デザインシステム「Aizome」から取り入れたもの。MIT の対象外） |
| `docs/PLAN.md` | マイルストーンと完了条件、実機での確認項目 |

## ライセンス

- コードとドキュメント: MIT（`LICENSE`）。
- 例外 1: デザインシステム「Aizome」（`docs/DESIGN.md`、`crates/app/src/theme/aizome.rs`、名前と値）は MIT の対象外で、
  権利は著作権者だけが持つ（`LICENSE-AIZOME`）。ほかの部分を MIT で使う場合は、この 2 つを自分の値に置き換える。
- 例外 2: `vendor/softbuffer/` と `vendor/cosmic-text/` は元のライセンス（MIT OR Apache-2.0、それぞれのディレクトリの
  `LICENSE-MIT` と `LICENSE-APACHE`）。

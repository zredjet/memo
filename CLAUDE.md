# Shitagaki（下書き）

Windows / macOS 向けの、省メモリで軽量なタブ式メモ帳。Rust 製。アプリの名前は Shitagaki（`docs/DECISIONS.md` D27）。
クレート名（`memo-core`、`memo-app`）と開発用の環境変数（`MEMO_*`）は、仮称の memo のまま。
ツールキットを使わず、winit + softbuffer + cosmic-text でウィンドウの内容をすべて自前で描く。

## 優先順位

判断に迷ったら上を優先する。機能を追加するより、予算を守る。

1. データを失わない
2. 省メモリ
3. 軽快さ（起動、入力遅延、アイドル時 CPU 0%）
4. 機能

## 最初に読むもの

- `docs/PLAN.md`: 今どこまでできていて、次に何をするか。**作業はここのマイルストーン順に進める。**
- `docs/SPEC.md`: 何を作るか、何を作らないか、性能の目標。
- `docs/ARCHITECTURE.md`: 構成、メモリ設計のルール、セッションファイル、自動保存。
- `docs/DECISIONS.md`: なぜこの構成か（実測値つき）と、ユーザーの判断が必要な未決事項（Q3、Q4）。
- `docs/DESIGN.md`: 見た目。デザインシステム「Aizome」から取り入れた色・寸法・言葉づかい。

## 変えてはいけないこと

- GPU を使う描画、Web 技術、GUI ツールキット（Slint / iced / egui など）、非同期ランタイム（tokio など）を入れない。
  理由と実測は `docs/DECISIONS.md` D2・D6。
- **整形するのは見えている行だけ。** 本文全体を整形する処理を書かない（`docs/ARCHITECTURE.md`「メモリ設計のルール」2）。
- 依存クレートを追加する前にユーザーへ確認する。`docs/DECISIONS.md` D10 の表にあるものは確認不要。
- `memo-core` を winit / softbuffer / cosmic-text に依存させない。
- セッションとバックアップの書き込みは `memo_core::atomic`（`write_atomic`、または `Staged` で書いてから確定）を通す。
  確定の順序は I/O ワーカー（`crates/app/src/store.rs`）に任せる。
- 自動保存で元のファイルを上書きしない。ユーザーのファイルやバックアップを黙って消さない。
- `docs/SPEC.md`「対象外」の機能を追加しない。
- 色や寸法の直値を画面のコードに書かない。`crates/app/src/theme.rs` の名前を使う。画像・フォント・アニメーションを追加しない。
- デザインシステム「Aizome」は MIT の対象外（`LICENSE-AIZOME`）。その値は `crates/app/src/theme/aizome.rs` だけに置き、
  説明は `docs/DESIGN.md` だけに書く。ほかのファイル（コード、ドキュメント、コミットメッセージ）に値や文章を転記しない。
- `docs/DECISIONS.md` の未決事項（Q）に当たったら、実装する前にユーザーへ確認する。

## コマンド

```sh
cargo build -p memo-app                 # デバッグビルド
cargo run -p memo-app -- <ファイル...>   # 起動（引数のファイルをタブで開く。前回のタブも戻る）
MEMO_SESSION_DIR=<ディレクトリ> cargo run -p memo-app   # 普段のセッションに触れずに起動する（保存先ごとに 1 つだけ起動できる）
cargo build --release -p memo-app       # リリースビルド（計測はこちらで行う）
scripts/make-app.sh                     # macOS の .app バンドル（target/release/Shitagaki.app。Finder や Dock から開くのに要る）
python3 scripts/package.py              # 配る zip（target/dist/。macOS は先に make-app.sh、Windows は先にリリースビルド）
python3 scripts/make-icons.py           # アイコン（crates/app/icons/）を再生成する。デザインを変えたときだけ。できたファイルもコミットする
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings

scripts/measure-mem.sh [ファイル...]     # 常駐メモリ（macOS / Linux。Windows は measure-mem.ps1）
MEMO_BENCH_KEYS=20 cargo run --release -p memo-app --features bench -- <ファイル>   # 入力遅延
```

## 構成

```
crates/core/   memo-core。画面に依存しないロジック。単体テストで守る。
crates/app/    memo-app。ウィンドウ、描画、入力。実行ファイル名は shitagaki。
docs/          仕様、設計、判断の記録、計画
scripts/       計測用のスクリプト
vendor/        手を入れた依存クレート（softbuffer、cosmic-text）。変更点と外し方は各ディレクトリの PATCHED.md。fmt / clippy / test の対象外
```

新しいロジック（保存、文字コード、検索、状態機械）は `memo-core` に書き、テストを付ける。
`memo-app` には、ウィンドウ・描画・入力に触れるコードだけを置く。

## 作業の進め方

- 1 つのマイルストーンの中でも、小さく作って動かして確認する。まとめて書いてから直さない。
- 設計上の判断をしたら `docs/DECISIONS.md` に追記する。計画が変わったら `docs/PLAN.md` を修正する。
- 使うクレートの API はバージョンごとに変わる。記憶で書かず、`~/.cargo/registry/src/` のソースか docs.rs の該当バージョンで確認する。
- コメントとドキュメントは日本語、識別子は英語。

## 自分で確認できないこと

次は人が操作しないと確認できない。必要になったら、手順を示してユーザーに依頼し、結果を聞く。

- 日本語 IME の挙動（`docs/PLAN.md` M0 の確認項目）
- Windows での動作すべて（開発機は macOS。CI の成果物をユーザーが実機で確認する）
- 入力やスクロールの手触り

確認していないことを「確認済み」と書かない。報告には、確認したことと確認していないことを分けて書く。

## 完了の定義

- fmt、clippy（警告はエラー扱い）、テストが通る。
- 画面に関わる変更は、起動して確認した（できなければその旨を書く）。
- メモリか入力遅延に影響しうる変更は、前後の計測値を報告に書いた。
- Windows に影響する変更は、手動確認の項目を報告に書いた。
- `docs/PLAN.md` のチェックを更新した。

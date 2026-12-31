---
paths:
  - "crates/app/**"
---

# 描画と入力のコードを触るときの規則

依存のバージョンは winit 0.30、softbuffer 0.4、cosmic-text 0.19。API はバージョンごとに変わるので、記憶で書かない。
softbuffer は `vendor/softbuffer/`（macOS 実装に手を入れた 0.4.8）、cosmic-text は `vendor/cosmic-text/`（複数行の削除と挿入に手を入れた 0.19.0）を使う。
変えるときは、それぞれの `PATCHED.md` も修正する。
使う前に `~/.cargo/registry/src/*/<クレート名>-<バージョン>/` のソースか docs.rs の該当バージョンで確認する。

## 整形は見えている行だけ

守らないと、メモリが本文の数百倍になる（docs/DECISIONS.md の実測値）。

- `Buffer::set_size` で高さを決めてから行を渡す（`Doc::new`）。順序を逆にしない。
- 本文は `doc::read_lines` で 1 行ずつ作る。`Buffer::set_text` に全文を渡さない（全文の文字列と、伸ばすたびに再作成する行の配列がメモリに残る。D16）。
- 編集やスクロールの後は `shape_as_needed(fonts, true)` を呼ぶ。`Doc` のメソッドはすべてこれを通している。
- 行の整形結果を捨てるときは `BufferLine::release_shaping` を使う。`reset_shaping` は結果を持ち続け、メモリを返さない（D26）。
- `buffer.lines` を全部回して `shape` や `layout` を呼ばない。全文の幅や高さが必要になる設計を選ばない。
- スクロールバーの位置は行番号から求める（全行の高さを合計しない）。

## 描画

- `request_redraw` は状態が変わったときだけ呼ぶ。`ControlFlow::Poll` を使わない。定期的に再描画するタイマーを作らない。
- カーソルを点滅させない。アニメーションを入れない。
- 寸法は論理ピクセルの定数で書き、`Layout::px` で倍率を掛ける。物理ピクセルの直値を書かない。
- 色と共通の寸法は `theme.rs` の名前を使う。直値を書かない。新しい色や、文字と面の新しい組み合わせを使うときは、
  docs/DESIGN.md に沿って値を `theme/aizome.rs` に追加し、`theme.rs` のコントラストのテストにも追加する。
  `theme/aizome.rs` と docs/DESIGN.md は MIT の対象外（`LICENSE-AIZOME`）。ほかのファイルに値を転記しない。
- ピクセルバッファを追加で確保しない。描く先は softbuffer のバッファ 1 枚だけ。
- ダイアログとメニューを自前で描かない。`rfd` と `muda` に任せる。

## 入力

- 文字の挿入は `App::insert_text` を通す。本文を変える操作は `App::with_doc` の中で行う。
  `with_doc` が本文のバージョン（`Doc::revision`）の変化を見て、未保存マークと自動保存（`App::text_changed`）を合わせる。
- キーボードの入力先は、本文か検索バーの入力欄（`findbar::Focus`）。文字、カーソル移動、編集のコマンドのように入力先へ送る操作は
  `App::with_focused` を通す。検索バーの入力欄も `Doc` だが本文ではない（未保存マークや自動保存にかかわらない）。
  macOS ではメニューのショートカットがキーより先に届くので、入力先による振り分けは `Command::run` の中で行う（D37）。
- バックアップと session.json は `crates/app/src/saving.rs` と `store.rs` を通して書く。I/O ワーカーへ依頼した順に確定する。
  本文をメモリから解放する前は、必ず書き終えてから（`App::release_doc`）。
- 本文を変える操作は `Doc` のメソッド（`type_text`、`edit_key`、`paste`、`delete_selection`）を通す。履歴に記録される。
  `Editor` を直接触って本文を変えない（アンドゥで戻せなくなる）。本文を変えない操作は `navigate` / `click` / `drag`。
- ファイルをタブで開くのは `App::open_paths` を通す（すでに開いているファイルはそのタブを使う。空の無題タブ 1 枚だけなら置き換える。D40）。
  macOS の Finder と Dock から届くファイルは `macos.rs`（D39）が受け取り、2 つ目の起動から届くものと同じ `UserEvent::Open` で渡す。
- ユーザーのファイルの読み書きは `files.rs`（文字コードと保存の内容は `memo_core::charset`）。2 択の確認は `App::choose` / `App::ask` を使い、
  1 つ目を「はい」とする問いの形で書く（Windows ではボタンの名前を変えられず「はい」「いいえ」になる。D32）。本文を失う側を既定のボタンにしない。
- メニューとショートカットは `Command` に追加する（`command.rs`）。キーの割り当ては `command::for_key`、メニューの項目は `menu.rs`。
- ショートカットの修飾キーは、macOS では Cmd、それ以外では Ctrl（`on_key` の `command`）。
- IME まわり（`Ime::Preedit` / `Ime::Commit` / `set_ime_cursor_area`）を変えたら、
  docs/PLAN.md の IME 確認項目をユーザーに依頼する。自動では確認できない。

## OS ごとの分岐

- `cfg!(target_os = ...)` / `#[cfg(...)]` は避けられない箇所だけにする。追加したら理由をコメントに書く。
- Windows に影響する変更は開発機で確認できない。報告に「Windows で手動確認してほしい項目」を必ず書く。

## 変更したら

- `cargo build -p memo-app --all-features` が警告なしで通ること。
- 起動して目で確認する。Linux なら仮想ディスプレイ（`xvfb-run`）で起動し、`import -window root shot.png` で撮れる。
  クリックやキー入力は `scripts/xvfb-input.py` で送れる（使い方はファイルの先頭）。
  ダークテーマは環境変数 `MEMO_THEME=dark` で確認できる。
- 描画や編集の経路を変えたら、計測モード（docs/ARCHITECTURE.md「計測」）の前後の値を報告する。

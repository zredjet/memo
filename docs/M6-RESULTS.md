# M6 の結果（作業中）

2026-12-04、macOS 26（Apple Silicon、Retina、倍率 2）、Rust 1.99.0。配る形は D41、作り方は D42、アイコンは D43。

## 1. まとめ

| 項目 | 結果 |
|---|---|
| 配布形態（Q5・Q8） | ユーザーが決めた（D41）。macOS 13 以降の Apple Silicon と Windows 10 / 11 の x64。署名しない zip |
| アイコン | ユーザーが 6 案から A「紙と行」を選んだ（「2」）。macOS は NSWorkspace の描画と「Shitagaki について」で確かめた（「4」）。Windows は手動確認（「5」） |
| バージョン表示 | macOS は画面で確かめた（「4」）。Windows は手動確認（「5」） |
| Windows の exe のリソース | アイコンを含めて、.res が llvm-rc の出力とバイト単位で一致した（「3」）。exe に入ったことは CI の Windows で確かめる（未実行） |
| ライセンス表示 | macOS 向け 110、Windows 向け 79 のクレートの表示を作った（「4」） |
| 配る zip | macOS で作り、展開して署名と中身を確かめた（「4」）。Windows の zip は CI で作る（未実行） |
| タグからのリリース | ワークフローを書いた。タグを push して確かめるのは、まだ |

## 2. アイコンの案

文字（フォント）と Aizome の値を使わずに描いた 6 案。macOS 用（角丸の板）と Windows 用、32px と 16px の見え方を並べてユーザーに見せた。

- A. 紙と行: 白い紙に文字の行とカーソル
- B. 重なったタブ: 見出しの位置がずれたカードが 3 枚
- C. 「下」: 下書きの「下」を線と点で描いた字
- D. 原稿用紙: マス目と書き始めのカーソル
- E. 付箋: 折れた角の付箋に行
- F. 一筆: 紙に走り書きの線を一本

ユーザーは A を選んだ。描き方と大きさごとの工夫は D43。

## 3. Windows の exe のリソース

`cargo check -p memo-app --target x86_64-pc-windows-msvc` で `build.rs` を走らせ、できた .res（2,692 バイト）を、
同じ内容（バージョン情報とマニフェスト）を書いた .rc を llvm-rc（Homebrew の LLVM 23.1.5）で変換したものと比べた。バイト単位で一致した。
.res の書き方とバージョン情報の木は、単体テスト（`build/winres.rs`）でも確かめる（読み戻して、長さと 4 バイトの境目をそろえていることを見る）。

アイコン（`crates/app/icons/shitagaki.ico`、8 つの大きさ）を足した後も、同じやり方で比べた（.rc に `1 ICON "shitagaki.ico"` を足す）。
.res は 47,852 バイトで、llvm-rc の出力とバイト単位で一致した。アイコンの組は 1 番、個々のアイコンは 1〜8 番。

開発機では Windows 向けのリンクができないので、exe に入ったことは CI の Windows で確かめる
（`ci.yml` の「exe のリソース（Windows）」: FileVersionInfo の名前と版、mt.exe で取り出したマニフェスト）。

## 4. macOS で確かめたこと

- 「Shitagaki について」（アプリのメニューの先頭）: OS 標準のパネルに「Shitagaki」「バージョン0.1.0」「Copyright (c) 2026 zredjet」が出る。
  版の後ろの括弧書き（ビルド番号）は出ない。パネルのアイコンは、.app に入れたアイコン（A）が出る。
- アイコン（.icns）の見え方: `NSWorkspace.icon(forFile:)` で .app のアイコンを描かせて見た（16、32、64、128pt は等倍と 2 倍、256 と 512pt は等倍）。
  macOS 26 は、角丸の板の形のアイコンを OS の形で切り抜き、縁の光と影を付けて出す。形が合わないと見なすと、灰色の角丸の板の上に縮めて置く。
  わかったこと（D43）:
  - 等倍の 16 と 32 を .icns に入れると、その大きさ（Retina でない画面）だけ灰色の板の上に置かれた。iconutil で作っても、
    板の縁を画素にそろえなくても同じ。入れないと、2 倍のものを縮めて使い、ほかの大きさと同じに出る。
  - PNG で入れる等倍の 16 と 32（icp4、icp5）は、色の乱れた画像として読まれた。
  - 今の .icns（PNG で 32〜1024px の 8 枚、62KB）では、どの大きさでも灰色の板に置かれず、OS の形で出る。
- `scripts/make-icons.py` を 2 回動かして、同じバイト列ができることを確かめた。
- `scripts/make-app.sh` → `python3 scripts/package.py` で `target/dist/Shitagaki-0.1.0-macos-arm64.zip`（1.6MB。アイコンを含む）ができる。
  中身は `Shitagaki-0.1.0-macos-arm64/` の下に Shitagaki.app、LICENSE、LICENSE-AIZOME、THIRD-PARTY-LICENSES.txt（330KB）。
- zip を ditto（Finder で開くのと同じ）で展開すると、実行ファイルに実行の権限が残り、`codesign --verify --deep --strict` が通る。
  Info.plist の `LSMinimumSystemVersion` は 13.0、実行ファイルは arm64 だけで、最低の版（minos）は 11.0。
- ライセンス表示: パッケージにライセンスのファイルが無いクレートは 22（macOS 向け。objc2 の一族、block2、dispatch と dispatch2、harfrust）と
  2（Windows 向け。clipboard-win、harfrust）。どれも MIT か BSL-1.0 の標準の文を載せた（D42）。

確かめていないこと: ダウンロードした zip（隔離の印が付いたもの）を開いたときの Gatekeeper の確認と「このまま開く」。
macOS 13 で動くこと（開発機は macOS 26）。macOS 13〜15 でのアイコンの見え方。Finder と Dock でのアイコンは、目では見ていない
（同じ絵を OS が描く NSWorkspace の結果で確かめた）。

## 5. Windows で手動確認してほしい項目

CI の成果物（shitagaki-windows-latest の shitagaki.exe）で:

1. エクスプローラーで shitagaki.exe を右クリック →「プロパティ」→「詳細」に、ファイルの説明「Shitagaki」、製品名「Shitagaki」、
   ファイル バージョン「0.1.0.0」、製品バージョン「0.1.0」、著作権「Copyright (c) 2026 zredjet」、言語「日本語 (日本)」が出る。
2. 起動して、メニューバーの「ヘルプ」→「Shitagaki について」で、名前と版と著作権のダイアログが出る。「OK」で閉じる。
3. メッセージダイアログ（例: 未保存のタブを閉じるときの確認）のボタンが、ほかのアプリと同じ今の Windows の見た目で出る
   （M5 までの exe では、立体的な古い見た目だったはず）。
4. 拡大率の違う 2 つのモニターの間でウィンドウを動かしても、文字がにじまない（DPI 対応。M0 から変わらないはず）。
5. タスクマネージャーの「プロセス」に「Shitagaki」の名前で出る。
6. エクスプローラーで shitagaki.exe が、縁取りのある白い紙に灰色の行と青いカーソルのアイコンで出る。表示を「特大アイコン」
   「大アイコン」「詳細」に切り替えても、絵が崩れたりぼやけたりしない。
7. 起動したウィンドウのタイトルバーの左上と、タスクバーのボタンに同じアイコンが出る（Windows の既定の絵ではない）。
   Alt+Tab の一覧にも同じアイコンが出る。
8. 表示の倍率（設定 → ディスプレイ → 拡大/縮小）を 100%、125%、150% に変えて起動し直し、7 のアイコンがにじまない。
9. タスクバーにピン留めしても、同じアイコンが出る。

## 6. 計測

メモリ（`scripts/measure-mem.sh`、空の無題タブ 1 枚、`MEMO_BACKGROUND=1`。M6 の前（HEAD）と後を交互に 3 回）:

| | 1 回目 | 2 回目 | 3 回目 |
|---|---|---|---|
| M6 の前 | 40.6MB | 41.0MB | 41.1MB |
| M6 の後 | 41.0MB | 40.9MB | 41.0MB |

変わらない（足したのはメニューの項目 1 つ）。実行ファイルは 16 バイト増えた。入力と描画の経路は変えていないので、入力遅延は測っていない。

アイコン: .app の中の実行ファイルを同じスクリプトで起動して（`MEMO_BIN=target/release/Shitagaki.app/Contents/MacOS/shitagaki`）、
アイコンを入れた .app と、アイコンと `CFBundleIconFile` を外した .app を交互に 3 回測った。

| | 1 回目 | 2 回目 | 3 回目 |
|---|---|---|---|
| アイコンなし | 42.3MB | 41.9MB | 42.3MB |
| アイコンあり | 41.9MB | 41.9MB | 41.8MB |

増えない（.app から起動すると、実行ファイルだけを起動するより 1MB ほど多い。アイコンの有無にはよらない）。
Windows では、起動時にアイコンを 2 つ（16 と 32 の論理ピクセル）読み込む。CI の値で比べる。
Windows のメモリは、マニフェスト（Common Controls 6）で読み込む DLL が増えるので、CI の値（M5 は空で 5.2MB）と比べる。

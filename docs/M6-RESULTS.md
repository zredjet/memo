# M6 の結果（作業中）

2026-12-04、macOS 26（Apple Silicon、Retina、倍率 2）、Rust 1.99.0。配る形は D41、作り方は D42、アイコンは D43。

## 1. まとめ

| 項目 | 結果 |
|---|---|
| 配布形態（Q5・Q8） | ユーザーが決めた（D41）。macOS 13 以降の Apple Silicon と Windows 10 / 11 の x64。署名しない zip |
| アイコン | ユーザーが 6 案から A「紙と行」を選んだ（「2」）。macOS は NSWorkspace の描画と「Shitagaki について」で確認した（「4」）。Windows は手動確認（「5」） |
| バージョン表示 | macOS は画面で確認した（「4」）。Windows は手動確認（「5」） |
| Windows の exe のリソース | アイコンを含めて、.res が llvm-rc の出力とバイト単位で一致した（「3」）。CI の Windows で、exe からバージョン情報、マニフェスト、アイコンを読み出せた（「7」） |
| ライセンス表示 | macOS 向け 110、Windows 向け 79 のクレートの表示を作った（「4」） |
| 配る zip | macOS は手元と CI で作り、展開して署名と内容を確認した（「4」「7」）。Windows は最初の CI で止まり（ライセンス表示の文字コード）、修正した後の CI で作れた（「7」「8」） |
| タグからのリリース | v0.1.0 のタグで、両方の OS の zip を付けたリリースの下書きができた。ユーザーの依頼で公開した（「9」） |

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
.res の書き方とバージョン情報の木は、単体テスト（`build/winres.rs`）でも確認する（読み戻して、長さと 4 バイトの境目をそろえていることを見る）。

アイコン（`crates/app/icons/shitagaki.ico`、8 つの大きさ）を追加した後も、同じやり方で比べた（.rc に `1 ICON "shitagaki.ico"` を追加する）。
.res は 47,852 バイトで、llvm-rc の出力とバイト単位で一致した。アイコンの組は 1 番、個々のアイコンは 1〜8 番。

開発機では Windows 向けのリンクができないので、exe に入ったことは CI の Windows で確認した（「7」。
`ci.yml` の「exe のリソース（Windows）」: FileVersionInfo の名前とバージョン、mt.exe で取り出したマニフェスト、アイコンの組）。

## 4. macOS で確認したこと

- 「Shitagaki について」（アプリのメニューの先頭）: OS 標準のパネルに「Shitagaki」「バージョン0.1.0」「Copyright (c) 2026 zredjet」が出る。
  バージョンの後ろの括弧書き（ビルド番号）は出ない。パネルのアイコンは、.app に入れたアイコン（A）が出る。
- アイコン（.icns）の見え方: `NSWorkspace.icon(forFile:)` で .app のアイコンを描かせて見た（16、32、64、128pt は等倍と 2 倍、256 と 512pt は等倍）。
  macOS 26 は、角丸の板の形のアイコンを OS の形で切り抜き、縁の光と影を付けて出す。形が合わないと見なすと、灰色の角丸の板の上に縮めて置く。
  わかったこと（D43）:
  - 等倍の 16 と 32 を .icns に入れると、その大きさ（Retina でない画面）だけ灰色の板の上に置かれた。iconutil で作っても、
    板の縁を画素にそろえなくても同じ。入れないと、2 倍のものを縮めて使い、ほかの大きさと同じに出る。
  - PNG で入れる等倍の 16 と 32（icp4、icp5）は、色の乱れた画像として読まれた。
  - 今の .icns（PNG で 32〜1024px の 8 枚、62KB）では、どの大きさでも灰色の板に置かれず、OS の形で出る。
- `scripts/make-icons.py` を 2 回動かして、同じバイト列ができることを確認した。
- `scripts/make-app.sh` → `python3 scripts/package.py` で `target/dist/Shitagaki-0.1.0-macos-arm64.zip`（1.6MB。アイコンを含む）ができる。
  内容は `Shitagaki-0.1.0-macos-arm64/` の下に Shitagaki.app、LICENSE、LICENSE-AIZOME、THIRD-PARTY-LICENSES.txt（330KB）。
- zip を ditto（Finder で開くのと同じ）で展開すると、実行ファイルに実行の権限が残り、`codesign --verify --deep --strict` が通る。
  Info.plist の `LSMinimumSystemVersion` は 13.0、実行ファイルは arm64 だけで、最低のバージョン（minos）は 11.0。
- ライセンス表示: パッケージにライセンスのファイルが無いクレートは 22（macOS 向け。objc2 の一族、block2、dispatch と dispatch2、harfrust）と
  2（Windows 向け。clipboard-win、harfrust）。どれも MIT か BSL-1.0 の標準の文を載せた（D42）。

確認していないこと: ダウンロードした zip（隔離フラグが付いたもの）を開いたときの Gatekeeper の確認と「このまま開く」。
macOS 13 で動くこと（開発機は macOS 26）。macOS 13〜15 でのアイコンの見え方。Finder と Dock でのアイコンは、目では見ていない
（同じ絵を OS が描く NSWorkspace の結果で確認した）。

## 5. Windows で手動確認してほしい項目

CI の成果物（shitagaki-windows-latest の shitagaki.exe）で:

1. エクスプローラーで shitagaki.exe を右クリック →「プロパティ」→「詳細」に、ファイルの説明「Shitagaki」、製品名「Shitagaki」、
   ファイル バージョン「0.1.0.0」、製品バージョン「0.1.0」、著作権「Copyright (c) 2026 zredjet」、言語「日本語 (日本)」が出る。
2. 起動して、メニューバーの「ヘルプ」→「Shitagaki について」で、名前とバージョンと著作権のダイアログが出る。「OK」で閉じる。
3. メッセージダイアログ（例: 未保存のタブを閉じるときの確認）のボタンが、ほかのアプリと同じ今の Windows の見た目で出る
   （M5 までの exe では、立体的な古い見た目だったはず）。
4. 拡大率の違う 2 つのモニターの間でウィンドウを動かしても、文字がにじまない（DPI 対応。M0 から変わらないはず）。
5. タスクマネージャーの「プロセス」に「Shitagaki」の名前で出る。
6. エクスプローラーで shitagaki.exe が、縁取りのある白い紙に灰色の行と青いカーソルのアイコンで出る。表示を「特大アイコン」
   「大アイコン」「詳細」に切り替えても、絵が崩れたりぼやけたりしない。
7. 起動したウィンドウのタイトルバーの左上と、タスクバーのボタンに同じアイコンが出る（Windows の既定の絵ではない）。
   Alt+Tab の一覧にも同じアイコンが出る。
8. 表示の倍率（設定 → ディスプレイ → 拡大/縮小）を 100%、125%、150% に変えて再起動、7 のアイコンがにじまない。
9. タスクバーにピン留めしても、同じアイコンが出る。

## 6. 計測

メモリ（`scripts/measure-mem.sh`、空の無題タブ 1 枚、`MEMO_BACKGROUND=1`。M6 の前（HEAD）と後を交互に 3 回）:

| | 1 回目 | 2 回目 | 3 回目 |
|---|---|---|---|
| M6 の前 | 40.6MB | 41.0MB | 41.1MB |
| M6 の後 | 41.0MB | 40.9MB | 41.0MB |

変わらない（追加したのはメニューの項目 1 つ）。実行ファイルは 16 バイト増えた。入力と描画の経路は変えていないので、入力遅延は計測していない。

アイコン: .app の中の実行ファイルを同じスクリプトで起動して（`MEMO_BIN=target/release/Shitagaki.app/Contents/MacOS/shitagaki`）、
アイコンを入れた .app と、アイコンと `CFBundleIconFile` を外した .app を交互に 3 回計測した。

| | 1 回目 | 2 回目 | 3 回目 |
|---|---|---|---|
| アイコンなし | 42.3MB | 41.9MB | 42.3MB |
| アイコンあり | 41.9MB | 41.9MB | 41.8MB |

増えない（.app から起動すると、実行ファイルだけを起動するより 1MB ほど多い。アイコンの有無にはよらない）。
Windows では、起動時にアイコンを 2 つ（16 と 32 の論理ピクセル）読み込み、マニフェスト（Common Controls 6）で読み込む DLL も増える。
CI の値は M5 と変わらなかった（「7」）。

## 7. CI（22529a1、run 47245524701）

macOS は通り、Windows は「配る zip」の手順で止まった。

macOS（macos-latest）:

- fmt、clippy、テスト（core 93 件、app 33 件）が通った。
- 配る zip: 内容は手元と同じ（Shitagaki.app と .icns、LICENSE、LICENSE-AIZOME、THIRD-PARTY-LICENSES.txt 329,856 バイト）。
  ditto で展開して `codesign --verify --deep --strict` が通った。
- メモリ（フットプリント）: 空 22.0MB、1MB 27.1MB、10MB 63.0MB（M5 の CI は 22.0、26.8、63.0MB）。
- 入力遅延（キー 1 回の中央値）: 空 0.07ms、1MB 1.08ms、10MB 3.63ms（M5 の CI は 0.09、3.10、5.98ms）。入力の経路は変えていないので、
  差は CI の機械のばらつきとみる。

Windows（windows-latest）:

- fmt、clippy、テスト（core 91 件、app 33 件）が通った。
- exe のリソース: FileVersionInfo に、ファイルの説明と製品名「Shitagaki」、バージョン「0.1.0」、著作権「Copyright (c) 2026 zredjet」、
  元のファイル名「shitagaki.exe」、言語「Japanese (Japan)」が出た。mt.exe で取り出したマニフェストは、書いたもの
  （supportedOS、`true/pm` と `PerMonitorV2, PerMonitor`、Common-Controls 6.0.0.0、asInvoker）と同じ。
  アイコンの組（RT_GROUP_ICON の 1 番）は 118 バイト（見出し 6 バイトと、8 つの大きさの項目 14 バイトずつ）。
- メモリ（プライベート）: 空 5.2MB、1MB 10.1MB、10MB 46.7MB（M5 の CI は 5.2、10.1、46.9MB）。変わらない。
- 配る zip で止まった。`scripts/third-party-licenses.py` が、ライセンス表示を標準出力に書くところで終了コード 1 を返した。
  `package.py` が子の標準エラーを取り込んで捨てていたので、ログに理由が出なかった。入力遅延の計測は、この後の手順なので走っていない。
  - 原因: Windows の Python は、パイプへの出力をシステムのコードページ（cp1252 など）で書く。表示には日本語と、ライセンスの文の記号が入るので、
    書けずに止まる。開発機でも `PYTHONIOENCODING=cp1252` を付けると、同じ所で同じ例外（UnicodeEncodeError）になった。
  - 修正方法: `third-party-licenses.py` は、UTF-8 のバイト列のまま出し、cargo の出力も UTF-8 で読む。`package.py` は子の出力を UTF-8 で読み、
    標準エラーは取り込まない（失敗の理由がログに残る）。修正した後、`PYTHONIOENCODING=cp1252` でも通り、出力は修正する前と
    バイト単位で同じだった（macOS 向けと Windows 向けの両方）。修正した後の CI で、Windows の zip ができた（「8」）。
- exe（`shitagaki-windows-latest`）は、止まる前の手順で上げてある。

## 8. CI（fd40b28、run 47246504354）

macOS と Windows の両方が通った。

- Windows の配る zip ができた。内容は `Shitagaki-0.1.0-windows-x64/` の下に shitagaki.exe（3,285,504 バイト）、LICENSE、LICENSE-AIZOME、
  THIRD-PARTY-LICENSES.txt（297,927 バイト。開発機で Windows 向けに作ったものと同じ大きさ）。
  LICENSE と LICENSE-AIZOME は macOS の zip より 21〜22 バイト大きい。CI の Windows の git が、取り出すときに改行を CRLF にするため。
  Windows で読むファイルなので、そのままにする。
- exe のリソースは前の CI と同じ（バージョン 0.1.0、アイコンの組 118 バイト）。テストは macOS（core 93 件、app 33 件）と
  Windows（core 91 件、app 33 件）で通った。
- メモリ:

| | 空 | 1MB | 10MB | M5 の CI（空、1MB、10MB） |
|---|---|---|---|---|
| macOS（フットプリント） | 22.2MB | 26.9MB | 62.8MB | 22.0、26.8、63.0MB |
| Windows（プライベート） | 5.1MB | 10.1MB | 46.7MB | 5.2、10.1、46.9MB |

- 入力遅延（キー 1 回の中央値）:

| | 空 | 1MB | 10MB | M5 の CI（空、1MB、10MB） |
|---|---|---|---|---|
| macOS | 0.09ms | 1.33ms | 4.32ms | 0.09、3.10、5.98ms |
| Windows | 0.31ms | 1.53ms | 2.62ms | 0.44、1.56、3.00ms |

  10MB のファイルを開く時間（中央値）は macOS 53.77ms、Windows 55.48ms（M5 の CI は 58.78、50.24ms）。
  M6 は入力と描画の経路を変えていないので、差は CI の機械のばらつきとみる。
- 「5」の手動確認は、この run の `shitagaki-windows-latest` の exe でできる（zip を作る前のものと内容は同じ）。

## 9. タグからのリリース（v0.1.0、run 47248282937）

ユーザーの依頼で、301f066 に注釈付きのタグ `v0.1.0` を付けて push した。`release.yml` の 3 つのジョブ
（macOS と Windows のビルド、リリース）が通った。

- タグと Cargo.toml のバージョン（0.1.0）が合い、テスト（macOS は core 93 件・app 33 件、Windows は core 91 件・app 33 件）が通った。
- zip の内容（ログの一覧）は、push のたびの CI と同じ（「7」「8」）。
- GitHub に下書きのリリース「Shitagaki 0.1.0」ができた（公開していない）。付いたもの:
  `Shitagaki-0.1.0-macos-arm64.zip`（1,623,120 バイト）と `Shitagaki-0.1.0-windows-x64.zip`（1,604,298 バイト）。
  説明は `.github/release-notes.md` のまま（「変更点」は、公開する前に書くプレースホルダーのまま）。

公開: ユーザーの依頼で、2026-12-04 に公開した（Latest。https://github.com/zredjet/memo/releases/tag/v0.1.0）。
「変更点」は、私が書いた案をユーザーが確認してから入れた（最初の公開版であることと、主な機能、まだできないこと）。
公開の前に、ダウンロードした zip を初めて開くこと（Gatekeeper・SmartScreen）と、Windows の手動確認（「5」と M4・M5 の残り）が
まだであることを伝え、そのまま公開することをユーザーが選んだ。

確認していないこと: 公開した zip をダウンロードして初めて開くこと（macOS の Gatekeeper の確認と「このまま開く」、
Windows の SmartScreen の「詳細情報 → 実行」）。

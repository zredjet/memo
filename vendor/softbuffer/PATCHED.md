# softbuffer 0.4.8 に当てた変更

crates.io の softbuffer 0.4.8 をそのまま置き、`src/backends/cg.rs`（macOS の実装）だけを変えた。
ルートの `Cargo.toml` の `[patch.crates-io]` で、crates.io の版の代わりにこれを使う。
判断の記録は `docs/DECISIONS.md` D15、計測は `docs/M0-RESULTS.md`「9」。

ライセンスは元のまま（MIT OR Apache-2.0、`LICENSE-MIT` と `LICENSE-APACHE`）。

## 変えたこと

元の実装は、描くたびに画面と同じ大きさの配列を `vec!` で確保し、`present` で CGImage に渡して手放していた。
macOS の malloc は解放された大きな領域を再利用のために手元に残すので、フットプリントにフレームバッファが
何枚分も載り、ウィンドウの大きさを変えるたびに、その大きさの分も残った。

- 配列を 1 枚だけ持ち、大きさが変わるまで使い回す（`Buffer`）。`age()` は 2 回目以降 1 を返す。
- 配列の持ち主は `CGDataProvider` にする。どの CGImage からも参照されなくなったときに解放されるので、
  大きさを変えた直後に古い画像が読まれても、解放済みのメモリを読むことはない。
- 配列は malloc を通さず `mmap` で確保し、解放したらすぐ OS へ返す（`map_pixels` / `unmap_pixels`）。
- 書くのは `buffer_mut` から `present` までの間だけ。QuartzCore が `CALayer.contents` を読むのは、
  同じスレッドのイベントループの 1 周の終わり（トランザクションの確定）なので、読み書きは重ならない。

上流の開発版（master、未公開）も配列を使い回す方式に変わっているが、`CGDataProviderCreateDirect` と
ロックを使う。その方式では Core Graphics が確定のたびに同じ大きさの一時バッファへ写し、解放後もそれが
メモリに残ったので（8.4MB）、こちらは採らなかった。

`Cargo.toml` は crates.io の版と同じ（依存も feature も足していない）。`mmap` などは libSystem の関数を直接宣言している。

## 次の版が出たら

1. 新しい版の macOS 実装が、フレームごとに配列を確保しないことを確かめる。
2. ルートの `Cargo.toml` の `[patch.crates-io]` を外し、このディレクトリを消す。API の変更に合わせて `crates/app` を直す。
3. `docs/M0-RESULTS.md` と同じ計測（空・1MB・10MB、ウィンドウの大きさを変え続けた後）をして、悪化していないことを確かめる。

## 上流との差を見る

```sh
diff -u ~/.cargo/registry/src/index.crates.io-*/softbuffer-0.4.8/src/backends/cg.rs vendor/softbuffer/src/backends/cg.rs
```

crates.io の版を手元に取るには、`[patch.crates-io]` を一時的に外して `cargo fetch` する。

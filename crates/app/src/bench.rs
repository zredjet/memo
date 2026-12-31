//! 計測モード。`--features bench` を付けたときだけコンパイルされる。
//!
//! `MEMO_BENCH_KEYS=<回数>` を付けて起動すると、最初の描画の後に次を計測して標準エラーへ出し、終了する。
//!
//! - `key_ms`: 1 文字入力して全面を再描画するまで
//! - `page_ms`: PageDown で 1 画面進めて全面を再描画するまで（新しい行の整形を含む）
//! - `tab_switch_ms`: 開いたファイルのタブと空のタブを切り替えて全面を再描画するまで
//! - `open_ms`: アクティブなタブのファイルを再読み込みするまで（文字コードの判定と変換、行の配列を作るまで。描画は含まない）
//! - `flush_ms`: 1 文字入力した直後に、待たずにバックアップを書き切るまで（一時ファイルへ書き、fsync して置き換え、
//!   session.json も書く）。タブを切り替える直前やウィンドウが非アクティブになったときに、UI が待つ時間
//! - `search_miss_ms` / `search_fold_miss_ms`: 本文に無い文字列を最後まで探して（一周して）再描画するまで。
//!   前者は完全一致（日本語）、後者は大文字と小文字を区別しない英字
//! - `search_far_ms`: 先頭の行と最後の行の文字列を交互に探す（毎回、本文の反対の端へ移って再描画する）
//! - `replace_all_ms` / `replace_undo_ms`: 「lazy」を大文字と小文字を区別せずに「sleepy」へすべて置換して再描画するまでと、
//!   その取り消し。`replace_history_bytes` は、すべて置換の後の履歴の大きさ
//! - `select_all_ms`: すべて選択して再描画するまで
//!
//! `MEMO_BENCH_SCROLL=1` を付けて起動すると、本文を 1 フレームに 1 画面ずつ最後まで送り、終えたら
//! かかった時間とグリフのキャッシュの大きさを標準エラーへ出して、そのまま待つ。
//! 送り終えた後のメモリを `scripts/measure-mem.sh` で外から計測する（`MEMO_WAIT` を送り終える時間より長くする）。
//! `MEMO_BENCH_ZOOM=<百分率>` で、本文の拡大率を変えてから始める。
//!
//! `MEMO_BENCH_PANIC=1` を付けると、1 文字入力を計測した直後（まだバックアップに書いていない編集がある状態）でパニックする。
//! パニックのときの緊急バックアップ（`App::rescue`）を確認するのに使う。
//!
//! 変更の前後を比べる用途で使う。メモリは `scripts/measure-mem.sh` で計測する。

use std::time::{Duration, Instant};

use cosmic_text::Motion;
use memo_core::search::Query;

use crate::App;
use crate::doc::Toward;

pub fn requested_keys() -> Option<usize> {
    std::env::var("MEMO_BENCH_KEYS").ok()?.parse().ok()
}

pub fn requested_zoom() -> Option<u16> {
    std::env::var("MEMO_BENCH_ZOOM").ok()?.parse().ok()
}

/// 最後まで送る計測の途中経過。
pub struct Scroll {
    pages: usize,
    started: Instant,
}

pub fn requested_scroll() -> Option<Scroll> {
    (std::env::var("MEMO_BENCH_SCROLL").ok()? == "1").then(|| Scroll {
        pages: 0,
        started: Instant::now(),
    })
}

/// 1 画面送る。まだ続けるなら真。最後まで来たら結果を出して偽。
pub fn scroll_step(app: &mut App, scroll: &mut Scroll) -> bool {
    app.with_doc(|doc, fonts, _| doc.move_caret(fonts, Motion::PageDown, false));
    scroll.pages += 1;
    // 最後の行が見えるまで続ける（PageDown は、最初はカーソルだけが画面の下端へ動く）。
    let lines = app.tabs[app.active]
        .doc
        .as_ref()
        .map(|doc| doc.scroll_lines());
    if lines.is_some_and(|lines| lines.first + lines.visible < lines.total) {
        return true;
    }
    let images = app.swash.image_cache.values().flatten();
    let (count, bytes) = images.fold((0, 0), |(count, bytes), image| {
        (count + 1, bytes + image.data.len())
    });
    eprintln!(
        "bench: scrolled pages={} ms={} zoom={} glyph_images={count} glyph_bytes={bytes}",
        scroll.pages,
        scroll.started.elapsed().as_millis(),
        app.zoom,
    );
    false
}

pub fn run(app: &mut App, keys: usize) {
    let text_bytes = app
        .tabs
        .get(app.active)
        .and_then(|tab| tab.doc.as_ref())
        .map_or(0, |doc| doc.text_len());

    let start = Instant::now();
    app.redraw();
    let redraw = start.elapsed();

    let path = app.tabs.get(app.active).and_then(|tab| tab.path.clone());
    let open = path.map(|path| {
        sample(keys.min(5), || {
            let opened = crate::files::open_text(&path, &app.attrs, None).expect("読めない");
            drop(opened);
        })
    });

    let key = sample(keys, || {
        app.insert_text("a");
        app.redraw();
    });
    if std::env::var("MEMO_BENCH_PANIC").is_ok_and(|value| value == "1") {
        panic!("計測モード: MEMO_BENCH_PANIC");
    }
    let page = sample(keys, || {
        app.with_doc(|doc, fonts, _| doc.move_caret(fonts, Motion::PageDown, false));
        app.redraw();
    });

    let flush = sample(keys.min(5), || {
        app.insert_text("b");
        app.flush(Some(app.active));
    });

    // 新しいタブを作り、元のタブとの間を往復する。追加・切り替え・閉じるの経路を一通り通す。
    let home = app.active;
    app.new_tab();
    let scratch = app.active;
    let mut target = home;
    let switch = sample(keys, || {
        app.activate(target);
        app.redraw();
        target = if target == home { scratch } else { home };
    });
    app.close_tab(scratch);
    app.redraw();

    // 検索。本文に無い文字列は、最後まで探して一周する（いちばん長くかかる場合）。
    let mut search = |pattern: &str, case_sensitive: bool| {
        let query = Query::new(pattern, case_sensitive).expect("空の文字列");
        sample(keys.min(5), || {
            app.with_doc(|doc, fonts, _| {
                doc.find(fonts, &query, Toward::Next);
            });
            app.redraw();
        })
    };
    let search_miss = search("存在しない文字列", true);
    let search_fold_miss = search("not found anywhere", false);
    let total = app.tabs[app.active]
        .doc
        .as_ref()
        .map_or(0, |doc| doc.scroll_lines().total);
    // 計測用のファイル（scripts/make-testdata.py）の行は「000001 」から始まる。最後の行は空。
    let ends = [
        Query::new("000001 ", true),
        Query::new(&format!("{:06} ", total.saturating_sub(1)), true),
    ];
    let mut turn = 0;
    let search_far = sample(keys.min(10), || {
        if let Some(query) = &ends[turn % 2] {
            app.with_doc(|doc, fonts, _| {
                doc.find(fonts, query, Toward::Next);
            });
        }
        turn += 1;
        app.redraw();
    });

    let lazy = Query::new("lazy", false).expect("空の文字列");
    let mut replaced = 0;
    let replace_all = sample(1, || {
        app.with_doc(|doc, fonts, now_ms| {
            replaced = doc.replace_all(fonts, &lazy, "sleepy", now_ms)
        });
        app.redraw();
    });
    let history_bytes = app.tabs[app.active]
        .doc
        .as_ref()
        .map_or(0, |doc| doc.history_bytes());
    let replace_undo = sample(1, || {
        app.with_doc(|doc, fonts, _| {
            doc.undo(fonts);
        });
        app.redraw();
    });
    let select_all = sample(1, || {
        app.with_doc(|doc, fonts, _| doc.select_all(fonts));
        app.redraw();
    });

    eprintln!("bench: text_bytes={text_bytes} keys={keys}");
    eprintln!("bench: full_redraw_ms={:.2}", millis(redraw));
    report("key_ms", &key);
    report("page_ms", &page);
    report("tab_switch_ms", &switch);
    report("flush_ms", &flush);
    if let Some(open) = &open {
        report("open_ms", open);
    }
    report("search_miss_ms", &search_miss);
    report("search_fold_miss_ms", &search_fold_miss);
    report("search_far_ms", &search_far);
    report("replace_all_ms", &replace_all);
    report("replace_undo_ms", &replace_undo);
    eprintln!("bench: replaced={replaced} replace_history_bytes={history_bytes}");
    report("select_all_ms", &select_all);
    if let Some(tab) = app.tabs.get(app.active) {
        eprintln!(
            "bench: encoding={:?} eol={:?} lossy={}",
            tab.saved_encoding, tab.saved_eol, tab.lossy
        );
    }
}

fn sample(count: usize, mut operation: impl FnMut()) -> Vec<Duration> {
    let mut samples: Vec<Duration> = (0..count)
        .map(|_| {
            let start = Instant::now();
            operation();
            start.elapsed()
        })
        .collect();
    samples.sort();
    samples
}

fn report(name: &str, samples: &[Duration]) {
    let (Some(min), Some(max)) = (samples.first(), samples.last()) else {
        return;
    };
    let median = samples[samples.len() / 2];
    eprintln!(
        "bench: {name} min={:.2} median={:.2} max={:.2}",
        millis(*min),
        millis(median),
        millis(*max)
    );
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

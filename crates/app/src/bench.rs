//! 計測モード。`--features bench` を付けたときだけコンパイルされる。
//!
//! `MEMO_BENCH_KEYS=<回数>` を付けて起動すると、最初の描画の後に次を測って標準エラーへ出し、終了する。
//!
//! - `key_ms`: 1 文字入力して全面を描き直すまで
//! - `page_ms`: PageDown で 1 画面進めて全面を描き直すまで（新しい行の整形を含む）
//! - `tab_switch_ms`: 開いたファイルのタブと空のタブを切り替えて全面を描き直すまで
//!
//! 変更の前後を比べる用途で使う。メモリは `scripts/measure-mem.sh` で測る。

use std::time::{Duration, Instant};

use cosmic_text::Motion;

use crate::App;

pub fn requested_keys() -> Option<usize> {
    std::env::var("MEMO_BENCH_KEYS").ok()?.parse().ok()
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

    let key = sample(keys, || {
        app.insert_text("a");
        app.redraw();
    });
    let page = sample(keys, || {
        app.with_doc(false, |doc, fonts| {
            doc.move_caret(fonts, Motion::PageDown, false)
        });
        app.redraw();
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

    eprintln!("bench: text_bytes={text_bytes} keys={keys}");
    eprintln!("bench: full_redraw_ms={:.2}", millis(redraw));
    report("key_ms", &key);
    report("page_ms", &page);
    report("tab_switch_ms", &switch);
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

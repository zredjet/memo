//! マウスでの選択のうち、画面に依存しない部分。連続したクリックの数え方と、ダブルクリックで選ぶ語の範囲。

use std::ops::Range;

/// 続けて押したとみなす間隔（ミリ秒）。Windows と macOS の既定値（0.5 秒）に合わせた。
pub const CLICK_INTERVAL_MS: u64 = 500;

/// 連続したクリックを数える。1 回目、2 回目（ダブルクリック）、3 回目（トリプルクリック）の後は 1 回目に戻る。
#[derive(Debug, Default)]
pub struct ClickCounter {
    last: Option<(u64, f32, f32)>,
    count: u8,
}

impl ClickCounter {
    /// 押した時刻と位置を渡し、何回目のクリックかを返す（1〜3）。
    /// `slop` より離れた位置で押したら、間隔が短くても 1 回目とみなす。
    pub fn press(&mut self, now_ms: u64, x: f32, y: f32, slop: f32) -> u8 {
        let continues = self.last.is_some_and(|(at, last_x, last_y)| {
            now_ms.saturating_sub(at) <= CLICK_INTERVAL_MS
                && (x - last_x).abs() <= slop
                && (y - last_y).abs() <= slop
        });
        self.count = if continues && self.count < 3 {
            self.count + 1
        } else {
            1
        };
        self.last = Some((now_ms, x, y));
        self.count
    }

    /// 次のクリックを 1 回目として数えさせる（タブを切り替えたときなど）。
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// 語の区切りに使う文字の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Space,
    Kanji,
    Hiragana,
    Katakana,
    /// 英数字と `_`（全角を含む）。
    Word,
    /// 記号など、上のどれでもないもの。
    Other,
    /// 直前の文字にくっつく文字（結合文字、異体字セレクタ、ゼロ幅接合子）。
    Extend,
}

fn class(c: char) -> Class {
    match c {
        '\u{0300}'..='\u{036F}'
        | '\u{3099}'..='\u{309A}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{200D}'
        | '\u{E0100}'..='\u{E01EF}' => Class::Extend,
        // 々 〆 〇 と、ヶ（「一ヶ月」のように漢字に挟まれて使う）
        '\u{3005}' | '\u{3006}' | '\u{3007}' | '\u{30F6}' => Class::Kanji,
        '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{3FFFF}' => Class::Kanji,
        '\u{3041}'..='\u{309F}' => Class::Hiragana,
        // 長音符「ー」はカタカナとして扱う（ひらがなの後ろでは `word_at` でつなぐ）。
        '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => {
            Class::Katakana
        }
        c if c.is_whitespace() => Class::Space,
        c if c.is_alphanumeric() || c == '_' || c == '＿' => Class::Word,
        _ => Class::Other,
    }
}

/// 長音符。ひらがなの後ろにもカタカナの後ろにも続く（「すごーい」「メモー」）。
fn is_prolonged_sound_mark(c: char) -> bool {
    matches!(c, 'ー' | 'ｰ')
}

/// 語を探す範囲（`index` の前後それぞれのバイト数）。長い行で行全体を走査しない。
/// 語がこれより長ければ、この範囲で切れる。
pub const WORD_SEARCH_BYTES: usize = 4096;

/// ダブルクリックで選ぶ範囲（バイト位置）。`index` の文字と同じ種類の文字が続く範囲。
///
/// 漢字、ひらがな、カタカナ、英数字、空白、記号の、それぞれのまとまりを 1 語とする。
/// UAX #29 の語の区切り（cosmic-text が使う）では、漢字とひらがなが 1 文字ずつに分かれてしまうため、自前で決める。
/// `index` が行末なら、その直前の文字を含む語を返す。空の行なら空の範囲。
pub fn word_at(text: &str, index: usize) -> Range<usize> {
    let index = floor_boundary(text, index.min(text.len()));
    let from = floor_boundary(text, index.saturating_sub(WORD_SEARCH_BYTES));
    let to = floor_boundary(text, (index + WORD_SEARCH_BYTES).min(text.len()));
    let found = word_in(&text[from..to], index - from);
    found.start + from..found.end + from
}

/// `index` 以下で、いちばん近い文字の境界。
fn floor_boundary(text: &str, index: usize) -> usize {
    (0..=index)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0)
}

fn word_in(text: &str, index: usize) -> Range<usize> {
    // (開始位置, 種類) の並び。くっつく文字は直前の文字と同じ種類にする。
    let mut chars: Vec<(usize, Class)> = Vec::new();
    for (at, c) in text.char_indices() {
        let mut kind = class(c);
        if let Some(&(_, previous)) = chars.last() {
            if kind == Class::Extend {
                kind = previous;
            } else if is_prolonged_sound_mark(c) && previous == Class::Hiragana {
                kind = Class::Hiragana;
            }
        } else if kind == Class::Extend {
            kind = Class::Other;
        }
        chars.push((at, kind));
    }
    if chars.is_empty() {
        return 0..0;
    }

    // `index` の文字（行末なら最後の文字）。
    let at = chars
        .iter()
        .rposition(|&(start, _)| start <= index)
        .unwrap_or(0);
    let at = if index == text.len() {
        chars.len() - 1
    } else {
        at
    };
    let kind = chars[at].1;

    let mut first = at;
    while first > 0 && chars[first - 1].1 == kind {
        first -= 1;
    }
    let mut last = at;
    while last + 1 < chars.len() && chars[last + 1].1 == kind {
        last += 1;
    }
    let end = chars.get(last + 1).map_or(text.len(), |&(start, _)| start);
    chars[first].0..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_double_and_triple_clicks() {
        let mut clicks = ClickCounter::default();
        assert_eq!(clicks.press(0, 10.0, 10.0, 4.0), 1);
        assert_eq!(clicks.press(200, 11.0, 10.0, 4.0), 2);
        assert_eq!(clicks.press(400, 12.0, 11.0, 4.0), 3);
        // 4 回目は 1 回目に戻る。
        assert_eq!(clicks.press(600, 12.0, 11.0, 4.0), 1);
        assert_eq!(clicks.press(700, 12.0, 11.0, 4.0), 2);
    }

    #[test]
    fn slow_or_distant_clicks_start_over() {
        let mut clicks = ClickCounter::default();
        clicks.press(0, 10.0, 10.0, 4.0);
        assert_eq!(clicks.press(CLICK_INTERVAL_MS + 1, 10.0, 10.0, 4.0), 1);
        assert_eq!(clicks.press(CLICK_INTERVAL_MS + 2, 20.0, 10.0, 4.0), 1);
        clicks.reset();
        assert_eq!(clicks.press(CLICK_INTERVAL_MS + 3, 20.0, 10.0, 4.0), 1);
    }

    /// `text` の中で `at` の文字列が始まる位置を指して、選ばれる語を返す。
    fn word(text: &str, at: &str) -> String {
        let index = text.find(at).unwrap();
        text[word_at(text, index)].to_string()
    }

    #[test]
    fn splits_japanese_by_script() {
        let text = "東京都の天気はハレ、気温25度です。";
        assert_eq!(word(text, "京"), "東京都");
        assert_eq!(word(text, "の"), "の");
        assert_eq!(word(text, "ハ"), "ハレ");
        assert_eq!(word(text, "、"), "、");
        assert_eq!(word(text, "25"), "25");
        assert_eq!(word(text, "です"), "です");
    }

    #[test]
    fn keeps_marks_with_their_words() {
        assert_eq!(word("すごーい話", "ご"), "すごーい");
        assert_eq!(word("メモー帳", "モ"), "メモー");
        assert_eq!(word("一ヶ月後", "ヶ"), "一ヶ月後");
        assert_eq!(word("人々が", "人"), "人々");
        // 結合文字の濁点（か + ゛）
        assert_eq!(word("か\u{3099}きを", "か"), "か\u{3099}きを");
        // 異体字セレクタ付きの漢字
        assert_eq!(word("葛\u{E0100}飾区", "飾"), "葛\u{E0100}飾区");
        assert_eq!(word("ｶﾀｶﾅとｶﾅ", "ﾀ"), "ｶﾀｶﾅ");
    }

    #[test]
    fn splits_latin_words_spaces_and_symbols() {
        let text = "let snake_case = foo(Ｒｕｓｔ);";
        assert_eq!(word(text, "snake"), "snake_case");
        assert_eq!(word(text, "case"), "snake_case");
        assert_eq!(word(text, " = "), " ");
        assert_eq!(word(text, "("), "(");
        assert_eq!(word(text, "Ｒ"), "Ｒｕｓｔ");
        assert_eq!(word("a   b", "   "), "   ");
        assert_eq!(word("全角　空白", "　"), "　");
    }

    #[test]
    fn looks_only_near_the_click_in_long_lines() {
        let text = format!("{}あ{}", "a".repeat(10_000), "b".repeat(10_000));
        let index = text.find('あ').unwrap();
        assert_eq!(word_at(&text, index), index..index + 3);
        let clicked = index - 1;
        let range = word_at(&text, clicked);
        assert_eq!(range.end, index);
        assert_eq!(
            range.start,
            clicked - WORD_SEARCH_BYTES,
            "前は {WORD_SEARCH_BYTES} バイトで切る"
        );
    }

    #[test]
    fn handles_line_ends_and_odd_positions() {
        assert_eq!(word_at("", 0), 0..0);
        // 行末は直前の語
        assert_eq!(word_at("abc def", 7), 4..7);
        // 範囲外は行末と同じ
        assert_eq!(word_at("abc", 10), 0..3);
        // 文字の途中の位置は、その文字の先頭として扱う
        let text = "漢字かな";
        assert_eq!(word_at(text, 1), 0..6);
        // 先頭のくっつく文字
        assert_eq!(word_at("\u{3099}a", 0), 0..3);
    }
}

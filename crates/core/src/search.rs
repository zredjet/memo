//! 検索と置換（docs/SPEC.md F6）。部分一致で、大文字と小文字を区別するかを切り替えられる。正規表現は扱わない。
//!
//! 本文は行の並びとして受け取る（画面側の行をそのまま読む。全文を 1 つの文字列にしない）。
//! 探す文字列は 1 行（検索バーの入力欄は 1 行）なので、一致はいつも 1 つの行の中に収まる。
//! 位置は、行の番号と、行の中の UTF-8 のバイト位置。
//!
//! 大文字と小文字を区別しないときは、1 文字ずつ小文字にそろえて比べる（`fold`）。小文字にすると 2 文字以上になる文字
//! （トルコ語の「İ」など）は、そのままの文字で比べる。全角と半角は区別する（「Ａ」と「A」は別の文字）。
//! 探す文字列に大文字と小文字の別がある文字が無ければ（日本語だけなど）、区別しないときも完全一致で探す（速い）。

use std::ops::Range;

/// 本文の中の位置。行の番号と、行の中のバイト位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub index: usize,
}

impl Pos {
    pub fn new(line: usize, index: usize) -> Self {
        Self { line, index }
    }
}

/// 見つけた箇所。`line` 行目の `range`（バイト位置）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub line: usize,
    pub range: Range<usize>,
    /// 本文の端まで探して、反対の端から再検索して見つけた（次へなら末尾から先頭へ、前へなら先頭から末尾へ）。
    pub wrapped: bool,
}

/// 探す文字列と、比べ方。
#[derive(Clone, Debug)]
pub struct Query {
    pattern: String,
    /// 大文字と小文字をそろえて比べるときの、探す文字列の各文字（`fold` 済み）。完全一致で探すときは空。
    folded: Vec<char>,
}

impl Query {
    /// 空の文字列は探さない（`None`）。改行は入れない（呼び出し側が 1 行にしてから渡す）。
    pub fn new(pattern: &str, case_sensitive: bool) -> Option<Self> {
        if pattern.is_empty() {
            return None;
        }
        debug_assert!(!pattern.contains(['\n', '\r']), "探す文字列に改行がある");
        let needs_fold = !case_sensitive && pattern.chars().any(|c| !caseless(c));
        Some(Self {
            pattern: pattern.to_owned(),
            folded: if needs_fold {
                pattern.chars().map(fold).collect()
            } else {
                Vec::new()
            },
        })
    }

    /// `line` の `from` 以降（`from` で始まるものを含む）で、最初に一致する箇所。`from` は文字の境目。
    pub fn find_in(&self, line: &str, from: usize) -> Option<Range<usize>> {
        let rest = line.get(from..)?;
        let found = if self.folded.is_empty() {
            rest.find(&self.pattern)
                .map(|start| start..start + self.pattern.len())
        } else {
            self.find_folded(rest)
        }?;
        Some(from + found.start..from + found.end)
    }

    /// `line` の中で、`before` より前で始まる最後の一致。重なり合う一致も数える。`before` は行の長さより大きくてよい。
    pub fn rfind_in(&self, line: &str, before: usize) -> Option<Range<usize>> {
        if before == 0 {
            return None;
        }
        if self.folded.is_empty() {
            // `before` より前で始まる一致は、`before - 1 + 文字列の長さ` までに終わる。そこまでを後ろから探す。
            let mut end = (before - 1)
                .saturating_add(self.pattern.len())
                .min(line.len());
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            return line[..end]
                .rfind(&self.pattern)
                .map(|start| start..start + self.pattern.len());
        }
        let mut last = None;
        let mut from = 0;
        while let Some(found) = self.find_in(line, from) {
            if found.start >= before {
                break;
            }
            // 次は、見つけた箇所の 1 文字後ろから（重なり合う一致も検出する）。
            from = found.start + line[found.start..].chars().next().map_or(1, char::len_utf8);
            last = Some(found);
        }
        last
    }

    /// `text` 全体が 1 つの一致か（「置換」で、選択範囲が探している文字列かを確認する）。
    pub fn matches(&self, text: &str) -> bool {
        self.find_in(text, 0)
            .is_some_and(|found| found == (0..text.len()))
    }

    /// `line` の中の一致をすべて `with` に置き換えた行を `out` に作る。一致の数を返す（0 なら `out` は空のまま）。
    /// 一致は前から重ならないように数える。`ranges` には置き換えた箇所（元の行での位置）を入れる。
    pub fn replace_in(
        &self,
        line: &str,
        with: &str,
        out: &mut String,
        ranges: &mut Vec<Range<usize>>,
    ) -> usize {
        out.clear();
        ranges.clear();
        let mut copied = 0;
        while let Some(found) = self.find_in(line, copied) {
            out.push_str(&line[copied..found.start]);
            out.push_str(with);
            copied = found.end;
            ranges.push(found);
        }
        if ranges.is_empty() {
            return 0;
        }
        out.push_str(&line[copied..]);
        ranges.len()
    }

    /// 大文字と小文字をそろえて、最初の一致を探す。
    fn find_folded(&self, hay: &str) -> Option<Range<usize>> {
        let (&first, rest) = self.folded.split_first()?;
        for (start, c) in hay.char_indices() {
            if fold(c) != first {
                continue;
            }
            let mut end = start + c.len_utf8();
            let mut chars = hay[end..].chars();
            let matched = rest.iter().all(|&want| match chars.next() {
                Some(got) if fold(got) == want => {
                    end += got.len_utf8();
                    true
                }
                _ => false,
            });
            if matched {
                return Some(start..end);
            }
        }
        None
    }
}

/// 次の一致を探す。`from` で始まる一致を含め、そこから後ろへ。末尾まで無ければ先頭から `from` まで探す。
/// `line(i)` は `i` 行目の文字列、`count` は行の数。見つからなければ `None`。
pub fn find_next<'a>(
    count: usize,
    line: impl Fn(usize) -> &'a str,
    query: &Query,
    from: Pos,
) -> Option<Found> {
    if count == 0 {
        return None;
    }
    let from_line = from.line.min(count - 1);
    if let Some(range) = query.find_in(line(from_line), from.index) {
        return Some(Found {
            line: from_line,
            range,
            wrapped: false,
        });
    }
    // `from` の行の、`from` より前は最後に探す（その行で `from` 以降に一致が無いことはもう分かっている）。
    for index in (from_line + 1..count).chain(0..=from_line) {
        if let Some(range) = query.find_in(line(index), 0) {
            return Some(Found {
                line: index,
                range,
                wrapped: index <= from_line,
            });
        }
    }
    None
}

/// 前の一致を探す。`before` より前で始まる最後の一致。先頭まで無ければ末尾から `before` まで探す。
pub fn find_prev<'a>(
    count: usize,
    line: impl Fn(usize) -> &'a str,
    query: &Query,
    before: Pos,
) -> Option<Found> {
    if count == 0 {
        return None;
    }
    let before_line = before.line.min(count - 1);
    if let Some(range) = query.rfind_in(line(before_line), before.index) {
        return Some(Found {
            line: before_line,
            range,
            wrapped: false,
        });
    }
    // 先頭へ向かって探し、無ければ末尾から `before` の行まで戻る（その行で `before` より前に一致が無いことは分かっている）。
    let order = (0..before_line).rev().chain((before_line..count).rev());
    for index in order {
        if let Some(range) = query.rfind_in(line(index), usize::MAX) {
            return Some(Found {
                line: index,
                range,
                wrapped: index >= before_line,
            });
        }
    }
    None
}

/// 大文字と小文字をそろえる（小文字にする）。小文字にすると 2 文字以上になる文字は、そのまま。
pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    // かな・漢字には大文字と小文字の別が無い。表を引かずに済ませる（日本語の本文で速くなる。テストで全文字と照合する）。
    if ('\u{3040}'..='\u{9fff}').contains(&c) {
        return c;
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// 大文字と小文字の別が無い文字か。これだけでできた文字列は、区別しないときも完全一致で探せる
/// （ほかの文字を `fold` してこの文字になることは無い。テストで全文字を確認する）。
fn caseless(c: char) -> bool {
    if c.is_ascii() {
        return !c.is_ascii_alphabetic();
    }
    if ('\u{3040}'..='\u{9fff}').contains(&c) {
        return true;
    }
    single(c.to_lowercase()) == Some(c) && single(c.to_uppercase()) == Some(c)
}

/// 1 文字だけを返すなら、その文字。
fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<&str> {
        text.split('\n').collect()
    }

    fn next(
        text: &str,
        pattern: &str,
        case: bool,
        from: (usize, usize),
    ) -> Option<(usize, usize, usize, bool)> {
        let lines = lines(text);
        let query = Query::new(pattern, case)?;
        find_next(lines.len(), |i| lines[i], &query, Pos::new(from.0, from.1)).map(|found| {
            (
                found.line,
                found.range.start,
                found.range.end,
                found.wrapped,
            )
        })
    }

    fn prev(
        text: &str,
        pattern: &str,
        case: bool,
        before: (usize, usize),
    ) -> Option<(usize, usize, usize, bool)> {
        let lines = lines(text);
        let query = Query::new(pattern, case)?;
        find_prev(
            lines.len(),
            |i| lines[i],
            &query,
            Pos::new(before.0, before.1),
        )
        .map(|found| {
            (
                found.line,
                found.range.start,
                found.range.end,
                found.wrapped,
            )
        })
    }

    #[test]
    fn finds_forward_from_the_position_and_wraps() {
        let text = "abc abc\nxyz\nabc";
        assert_eq!(next(text, "abc", true, (0, 0)), Some((0, 0, 3, false)));
        assert_eq!(next(text, "abc", true, (0, 1)), Some((0, 4, 7, false)));
        assert_eq!(next(text, "abc", true, (0, 5)), Some((2, 0, 3, false)));
        // 末尾の後ろからは、先頭へ戻って見つける。
        assert_eq!(next(text, "abc", true, (2, 1)), Some((0, 0, 3, true)));
        // 同じ行の前のほうにしか無ければ、一周してその行で見つける。
        assert_eq!(next("abc\nx", "abc", true, (0, 1)), Some((0, 0, 3, true)));
        assert_eq!(next(text, "none", true, (1, 0)), None);
        assert_eq!(next(text, "", true, (0, 0)), None);
    }

    #[test]
    fn finds_backward_before_the_position_and_wraps() {
        let text = "abc abc\nxyz\nabc";
        assert_eq!(prev(text, "abc", true, (0, 7)), Some((0, 4, 7, false)));
        assert_eq!(prev(text, "abc", true, (0, 4)), Some((0, 0, 3, false)));
        assert_eq!(prev(text, "abc", true, (1, 0)), Some((0, 4, 7, false)));
        // 先頭の前からは、末尾へ戻って見つける。
        assert_eq!(prev(text, "abc", true, (0, 0)), Some((2, 0, 3, true)));
        // 同じ行の後ろのほうにしか無ければ、一周してその行で見つける。
        assert_eq!(prev("x\nabc", "abc", true, (1, 0)), Some((1, 0, 3, true)));
        // 重なり合う一致も、1 文字ずつ戻る。
        assert_eq!(prev("aaaa", "aa", true, (0, 2)), Some((0, 1, 3, false)));
        assert_eq!(prev("aaaa", "aa", false, (0, 2)), Some((0, 1, 3, false)));
    }

    #[test]
    fn positions_are_utf8_bytes_on_char_boundaries() {
        let text = "東京と京都\n京";
        assert_eq!(next(text, "京", true, (0, 0)), Some((0, 3, 6, false)));
        assert_eq!(next(text, "京", true, (0, 6)), Some((0, 9, 12, false)));
        assert_eq!(prev(text, "京", true, (0, 9)), Some((0, 3, 6, false)));
        // 文字の途中を指す `before` でも、文字の境目で切って探す。
        assert_eq!(prev(text, "京都", true, (0, 10)), Some((0, 9, 15, false)));
    }

    #[test]
    fn case_insensitive_matching_folds_each_character() {
        assert_eq!(
            next("Hello WORLD", "world", false, (0, 0)),
            Some((0, 6, 11, false))
        );
        assert_eq!(next("Hello WORLD", "world", true, (0, 0)), None);
        // 全角の英字も大文字と小文字をそろえる。全角と半角は別の文字。
        assert_eq!(
            next("ＡＢＣ abc", "ａｂｃ", false, (0, 0)),
            Some((0, 0, 9, false))
        );
        assert_eq!(next("ＡＢＣ", "abc", false, (0, 0)), None);
        // ギリシャ文字、キリル文字。
        assert_eq!(
            next("ΣΟΦΙΑ", "σοφια", false, (0, 0)),
            Some((0, 0, 10, false))
        );
        assert_eq!(
            next("МОСКВА", "москва", false, (0, 0)),
            Some((0, 0, 12, false))
        );
        // 日本語と英字が混ざっていても、英字だけをそろえる。
        assert_eq!(
            next("メモ帳 Shitagaki", "shitagaki", false, (0, 0)),
            Some((0, 10, 19, false))
        );
        assert_eq!(
            next("メモ帳 Shitagaki", "メモ帳 SHITAGAKI", false, (0, 0)),
            Some((0, 0, 19, false))
        );
        // 長さの違う文字に小文字が変わる「İ」は、そのまま比べる（ほかの位置がずれない）。
        assert_eq!(next("xİy", "İy", false, (0, 0)), Some((0, 1, 4, false)));
    }

    #[test]
    fn matches_checks_the_whole_text() {
        let query = Query::new("abc", false).unwrap();
        assert!(query.matches("ABC"));
        assert!(!query.matches("ABCD"));
        assert!(!query.matches("xabc"));
        assert!(!query.matches(""));
    }

    #[test]
    fn replace_in_builds_the_line_and_reports_ranges() {
        let query = Query::new("ab", false).unwrap();
        let (mut out, mut ranges) = (String::new(), Vec::new());
        assert_eq!(query.replace_in("xAByabab", "ん", &mut out, &mut ranges), 3);
        assert_eq!(out, "xんyんん");
        assert_eq!(ranges, vec![1..3, 4..6, 6..8]);
        // 重ならないように数える。
        let query = Query::new("aa", true).unwrap();
        assert_eq!(query.replace_in("aaaaa", "b", &mut out, &mut ranges), 2);
        assert_eq!(out, "bba");
        assert_eq!(query.replace_in("xyz", "b", &mut out, &mut ranges), 0);
        assert!(out.is_empty() && ranges.is_empty());
        // 置き換える文字列に探す文字列が入っていても、作った行は再検索しない。
        let query = Query::new("a", true).unwrap();
        assert_eq!(query.replace_in("aXa", "aa", &mut out, &mut ranges), 2);
        assert_eq!(out, "aaXaa");
    }

    /// `fold` の高速な経路（ASCII、かな・漢字）が、表を引いた結果と同じであること。全文字で確認する。
    #[test]
    fn fold_matches_to_lowercase_for_every_char() {
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            let mut lower = c.to_lowercase();
            let expected = match (lower.next(), lower.next()) {
                (Some(single), None) => single,
                _ => c,
            };
            assert_eq!(fold(c), expected, "U+{:04X}", c as u32);
        }
    }

    /// 大文字と小文字の別が無い文字には、ほかの文字が `fold` で行き着かないこと（完全一致で探してよい理由）。
    #[test]
    fn nothing_folds_into_a_caseless_char() {
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            let folded = fold(c);
            if folded != c {
                assert!(
                    !caseless(folded),
                    "U+{:04X} が U+{:04X} になる",
                    c as u32,
                    folded as u32
                );
            }
            if caseless(c) {
                assert_eq!(folded, c, "U+{:04X}", c as u32);
            }
        }
    }

    /// 10MB の本文を、一致しない文字列で最後まで探す時間（`cargo test --release -p memo-core -- --ignored --nocapture`）。
    #[test]
    #[ignore]
    fn search_speed_on_10mb() {
        const PHRASES: [&str; 4] = [
            "自動保存とタブ復元の確認用の行です。The quick brown fox jumps over 42 lazy dogs.",
            "メモ帳の本文：ひらがな、カタカナ、漢字（藍・墨）を含む。Lorem ipsum dolor sit amet.",
            "改行コードは LF、文字コードは UTF-8。省メモリで軽快に動くことを確認する 0123456789",
            "見えている行だけを整形する。cosmic-text + softbuffer + winit / Rust 1.x build #7",
        ];
        let mut lines = Vec::new();
        let mut bytes = 0;
        while bytes < 10 << 20 {
            let line = format!("{:06} {}", lines.len() + 1, PHRASES[(lines.len() + 1) % 4]);
            bytes += line.len() + 1;
            lines.push(line);
        }
        for (pattern, case) in [
            ("存在しない文字列", true),
            ("存在しない文字列", false),
            ("not found anywhere", true),
            ("not found anywhere", false),
            ("Lazy Dogs!", false),
        ] {
            let query = Query::new(pattern, case).unwrap();
            let started = std::time::Instant::now();
            let found = find_next(lines.len(), |i| &lines[i], &query, Pos::new(0, 0));
            eprintln!("{pattern:?} case={case}: {:?} {found:?}", started.elapsed());
        }
        let query = Query::new("lazy", false).unwrap();
        let (mut out, mut ranges, mut count) = (String::new(), Vec::new(), 0);
        let started = std::time::Instant::now();
        for line in &lines {
            count += query.replace_in(line, "sleepy", &mut out, &mut ranges);
        }
        eprintln!("replace_in lazy: {count} 件 {:?}", started.elapsed());
    }
}

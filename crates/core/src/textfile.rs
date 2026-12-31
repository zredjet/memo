//! テキストを行に分ける読み込みと、行を順に書き出す書き込み（UTF-8）。
//!
//! 本文全体を 1 つのバッファに読み込まず、1 行ずつ呼び出し側へ渡す（docs/ARCHITECTURE.md「メモリ設計のルール」5）。
//! ほかの文字コードは `crate::charset` が、読みながら UTF-8 にしてからここへ通す。
//!
//! 行の分け方は cosmic-text の `Buffer::set_text` と同じにする。改行は LF、CRLF、CR、LFCR の 4 種類で、
//! 最後の行は必ず「改行なし」になる（本文が改行で終わるときは、最後に空の行が付く）。

use std::io::{self, BufRead, Write};

/// 行の終わり方。cosmic-text の `LineEnding` と同じ区別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnd {
    Lf,
    CrLf,
    Cr,
    LfCr,
    /// 本文の最後の行。
    None,
}

impl LineEnd {
    /// 改行のバイト列。
    pub fn as_bytes(self) -> &'static [u8] {
        match self {
            LineEnd::Lf => b"\n",
            LineEnd::CrLf => b"\r\n",
            LineEnd::Cr => b"\r",
            LineEnd::LfCr => b"\n\r",
            LineEnd::None => b"",
        }
    }
}

/// 読み込みの結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadSummary {
    /// 読んだバイト数。
    pub bytes: u64,
    /// 渡した行の数。
    pub lines: usize,
    /// UTF-8 として不正なバイトを U+FFFD に置き換えたか。
    pub replaced_invalid: bool,
    /// 改行の種類ごとの数。保存するときの改行を決めるのに使う（`charset::dominant_eol`）。
    pub endings: Endings,
}

/// 改行の種類ごとの数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Endings {
    pub lf: usize,
    pub crlf: usize,
    pub cr: usize,
    pub lfcr: usize,
}

impl Endings {
    fn add(&mut self, end: LineEnd) {
        match end {
            LineEnd::Lf => self.lf += 1,
            LineEnd::CrLf => self.crlf += 1,
            LineEnd::Cr => self.cr += 1,
            LineEnd::LfCr => self.lfcr += 1,
            LineEnd::None => {}
        }
    }
}

/// `read_utf8_lines` が渡す行の数を数える。読む前に行の配列をちょうどの大きさで確保するために使う
/// （少しずつ伸ばすと、再作成のたびに古い配列が解放済みのままメモリに残る）。
pub fn count_lines<R: BufRead>(reader: R) -> io::Result<usize> {
    let mut lines = 0;
    split_lines(reader, |_, _| lines += 1)?;
    Ok(lines)
}

/// UTF-8 のテキストを 1 行ずつ読み、行の文字列（改行を含まない）と終わり方を `on_line` へ渡す。
/// 不正なバイトは U+FFFD に置き換え、`ReadSummary::replaced_invalid` で通知する。
pub fn read_utf8_lines<R: BufRead>(
    reader: R,
    mut on_line: impl FnMut(&str, LineEnd),
) -> io::Result<ReadSummary> {
    let mut lines = 0;
    let mut replaced_invalid = false;
    let mut endings = Endings::default();
    // 改行のバイト（0x0A、0x0D）は UTF-8 の複数バイト文字の途中に現れないので、行ごとに変換してよい。
    let bytes = split_lines(reader, |line, end| {
        let text = String::from_utf8_lossy(line);
        replaced_invalid |= matches!(text, std::borrow::Cow::Owned(_));
        on_line(&text, end);
        endings.add(end);
        lines += 1;
    })?;
    Ok(ReadSummary {
        bytes,
        lines,
        replaced_invalid,
        endings,
    })
}

/// 行を順に UTF-8 で書き出し、書いたバイト数を返す。`read_utf8_lines` の逆で、読んだ行をそのまま渡すと元のバイト列に戻る
/// （不正なバイトを置き換えた場合を除く）。本文全体を 1 つの文字列にしない（docs/ARCHITECTURE.md「メモリ設計のルール」5）。
pub fn write_utf8_lines<'a, W: Write>(
    mut writer: W,
    lines: impl IntoIterator<Item = (&'a str, LineEnd)>,
) -> io::Result<u64> {
    let mut bytes = 0u64;
    for (text, end) in lines {
        writer.write_all(text.as_bytes())?;
        writer.write_all(end.as_bytes())?;
        bytes += (text.len() + end.as_bytes().len()) as u64;
    }
    writer.flush()?;
    Ok(bytes)
}

/// 行に分けて `on_line` へ渡し、読んだバイト数を返す。手元に持つのは最も長い 1 行分のバッファだけ。
fn split_lines<R: BufRead>(
    mut reader: R,
    mut on_line: impl FnMut(&[u8], LineEnd),
) -> io::Result<u64> {
    let mut buf = Vec::new();
    let mut bytes = 0u64;
    // 最後に渡した行が「改行なし」か。そうでなければ、最後に空の行を追加する。
    let mut ended = false;

    loop {
        buf.clear();
        // LF の直後か、ファイルの終わりまで読む。CRLF の CR は必ずこの中に入る。
        let read = reader.read_until(b'\n', &mut buf)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        let has_lf = buf.last() == Some(&b'\n');
        let body = if has_lf {
            &buf[..buf.len() - 1]
        } else {
            &buf[..]
        };

        // 行の途中の CR で分ける。LF の直前の CR は CRLF の一部。
        let mut start = 0;
        let mut crlf = false;
        for (i, _) in body.iter().enumerate().filter(|(_, b)| **b == b'\r') {
            if has_lf && i + 1 == body.len() {
                crlf = true;
                break;
            }
            on_line(&body[start..i], LineEnd::Cr);
            ended = false;
            start = i + 1;
        }

        if crlf {
            on_line(&body[start..body.len() - 1], LineEnd::CrLf);
            ended = false;
        } else if has_lf {
            // LF の直後の CR は LFCR の一部。次のバッファにまたがってもよいように覗いて確認する。
            let end = if reader.fill_buf()?.first() == Some(&b'\r') {
                reader.consume(1);
                bytes += 1;
                LineEnd::LfCr
            } else {
                LineEnd::Lf
            };
            on_line(&body[start..], end);
            ended = false;
        } else if start < body.len() {
            on_line(&body[start..], LineEnd::None);
            ended = true;
        }
    }

    if !ended {
        on_line(b"", LineEnd::None);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    fn read(bytes: &[u8], capacity: usize) -> (Vec<(String, LineEnd)>, ReadSummary) {
        let mut lines = Vec::new();
        let reader = BufReader::with_capacity(capacity, Cursor::new(bytes));
        let summary =
            read_utf8_lines(reader, |text, end| lines.push((text.to_owned(), end))).unwrap();
        (lines, summary)
    }

    /// cosmic-text 0.19 の `LineIter` と、`Buffer::set_text` が最後に空の行を追加する規則を、&str の上でコピーしたもの。
    fn reference(text: &str) -> Vec<(String, LineEnd)> {
        let mut lines = Vec::new();
        let mut start = 0;
        while let Some(i) = text[start..].find(['\r', '\n']) {
            let end = start + i;
            let after = &text[end..];
            let (ending, len) = if after.starts_with("\r\n") {
                (LineEnd::CrLf, 2)
            } else if after.starts_with("\n\r") {
                (LineEnd::LfCr, 2)
            } else if after.starts_with('\n') {
                (LineEnd::Lf, 1)
            } else {
                (LineEnd::Cr, 1)
            };
            lines.push((text[start..end].to_owned(), ending));
            start = end + len;
        }
        if start < text.len() {
            lines.push((text[start..].to_owned(), LineEnd::None));
        }
        if lines.last().map(|(_, end)| *end) != Some(LineEnd::None) {
            lines.push((String::new(), LineEnd::None));
        }
        lines
    }

    #[test]
    fn splits_like_cosmic_text() {
        let (lines, summary) = read(b"LF\nCRLF\r\nCR\rLFCR\n\rNONE", 8192);
        let expected = [
            ("LF", LineEnd::Lf),
            ("CRLF", LineEnd::CrLf),
            ("CR", LineEnd::Cr),
            ("LFCR", LineEnd::LfCr),
            ("NONE", LineEnd::None),
        ];
        let expected: Vec<_> = expected
            .iter()
            .map(|(text, end)| (text.to_string(), *end))
            .collect();
        assert_eq!(lines, expected);
        assert_eq!(summary.bytes, 22);
        assert_eq!(summary.lines, 5);
        assert!(!summary.replaced_invalid);
    }

    /// 入力と、期待する行の並び。
    type Case = (&'static [u8], &'static [(&'static str, LineEnd)]);

    #[test]
    fn last_line_has_no_ending() {
        let cases: [Case; 5] = [
            (b"", &[("", LineEnd::None)]),
            (b"abc", &[("abc", LineEnd::None)]),
            (b"abc\n", &[("abc", LineEnd::Lf), ("", LineEnd::None)]),
            (b"a\r", &[("a", LineEnd::Cr), ("", LineEnd::None)]),
            (b"\r\n", &[("", LineEnd::CrLf), ("", LineEnd::None)]),
        ];
        for (input, expected) in cases {
            let (lines, _) = read(input, 8192);
            let expected: Vec<_> = expected.iter().map(|(t, e)| (t.to_string(), *e)).collect();
            assert_eq!(lines, expected, "{input:?}");
        }
    }

    /// 改行と文字のあらゆる並び（長さ 7 まで）で、cosmic-text と同じ行になること。
    /// バッファの大きさを 1 バイトにして、CR や LF がバッファの境目にまたがる場合も通す。
    #[test]
    fn matches_cosmic_text_for_every_short_input() {
        let alphabet = ["a", "\r", "\n", "語"];
        let mut inputs = vec![String::new()];
        let mut frontier = vec![String::new()];
        for _ in 0..7 {
            frontier = frontier
                .iter()
                .flat_map(|prefix| alphabet.iter().map(move |c| format!("{prefix}{c}")))
                .collect();
            inputs.extend(frontier.iter().cloned());
        }
        for input in &inputs {
            let expected = reference(input);
            for capacity in [1, 2, 3, 8192] {
                let (lines, summary) = read(input.as_bytes(), capacity);
                assert_eq!(lines, expected, "{input:?} capacity={capacity}");
                assert_eq!(summary.bytes, input.len() as u64, "{input:?}");
                assert_eq!(summary.lines, expected.len(), "{input:?}");
                let counted = count_lines(BufReader::with_capacity(capacity, input.as_bytes()));
                assert_eq!(counted.unwrap(), expected.len(), "{input:?}");
            }
        }
    }

    #[test]
    fn replaces_invalid_utf8_and_reports_it() {
        let (lines, summary) = read(b"ok\n\xff\xfe\xe3\x81\n\xe6\x97\xa5", 8192);
        let texts: Vec<_> = lines.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(texts, ["ok", "\u{fffd}\u{fffd}\u{fffd}", "日"]);
        assert!(summary.replaced_invalid);
    }

    #[test]
    fn writing_the_lines_back_gives_the_same_bytes() {
        let alphabet = ["a", "\r", "\n", "語"];
        let mut frontier = vec![String::new()];
        for _ in 0..6 {
            frontier = frontier
                .iter()
                .flat_map(|prefix| alphabet.iter().map(move |c| format!("{prefix}{c}")))
                .collect();
            for input in &frontier {
                let (lines, _) = read(input.as_bytes(), 8192);
                let mut out = Vec::new();
                let written =
                    write_utf8_lines(&mut out, lines.iter().map(|(t, e)| (t.as_str(), *e)))
                        .unwrap();
                assert_eq!(out, input.as_bytes(), "{input:?}");
                assert_eq!(written, input.len() as u64);
            }
        }
    }

    #[test]
    fn keeps_a_utf8_bom() {
        // ここは UTF-8 をそのまま行に分けるだけで、BOM も文字として残す。
        // ファイルの先頭の BOM は `charset` が取り除き、文字コードとして覚える（`Encoding::Utf8Bom`）。
        let (lines, _) = read(b"\xef\xbb\xbfabc", 8192);
        assert_eq!(lines, [("\u{feff}abc".to_string(), LineEnd::None)]);
    }

    #[test]
    fn counts_each_kind_of_line_ending() {
        let (_, summary) = read(b"a\nb\r\nc\r\nd\re\n\rf", 8192);
        assert_eq!(
            summary.endings,
            Endings {
                lf: 1,
                crlf: 2,
                cr: 1,
                lfcr: 1
            }
        );
    }
}

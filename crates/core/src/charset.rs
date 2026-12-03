//! 文字コードの判定と変換、ユーザーのファイルへの保存（docs/SPEC.md F5、docs/DECISIONS.md D33・D34）。
//!
//! メモリ上の本文は常に UTF-8。変換は読み込みと保存のときだけ行い、全文を 1 つの文字列にしない
//! （docs/ARCHITECTURE.md「メモリ設計のルール」5・6）。
//!
//! - 読み込み: `Decoded`（読みながら UTF-8 にする `Read`）を、`textfile` の行の分け方に通す（`read_lines`）。
//! - 判定: BOM があればそれで決める。無ければ全体が UTF-8 として正しいかを見る。正しくなければ、chardetng の推定と、
//!   Shift_JIS・EUC-JP として化けずに読めるかを合わせて決める（`detect`）。
//! - 保存: 書き始める前に、全文がその文字コードで表せるかを確かめる（`find_unencodable`）。表せない文字があれば、
//!   ファイルに触れずに知らせる（黙って置き換えない）。それから、元のファイルをその場で上書きする（`save`。Q9 → D34）。

use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;
use std::time::UNIX_EPOCH;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{CoderResult, EUC_JP, EncoderResult, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE};

use crate::session::{Encoding, Eol, FileStamp};
use crate::textfile::{self, LineEnd, ReadSummary};

/// 読み書きの単位。
const CHUNK: usize = 64 * 1024;
/// chardetng に渡すのは先頭のここまで。全体を渡すと 10MB で数百 ms かかる（docs/M3-RESULTS.md）。
/// 化けずに読めるかは、全体で確かめる（`Probe`）。
const GUESS_BYTES: usize = 1024 * 1024;

impl Encoding {
    /// メニューに並べる順。
    pub const ALL: [Encoding; 6] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::ShiftJis,
        Encoding::EucJp,
    ];

    fn charset(self) -> &'static encoding_rs::Encoding {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => UTF_8,
            Encoding::Utf16Le => UTF_16LE,
            Encoding::Utf16Be => UTF_16BE,
            Encoding::ShiftJis => SHIFT_JIS,
            Encoding::EucJp => EUC_JP,
        }
    }

    /// ファイルの先頭に書く BOM。
    pub fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8Bom => b"\xef\xbb\xbf",
            Encoding::Utf16Le => b"\xff\xfe",
            Encoding::Utf16Be => b"\xfe\xff",
            Encoding::Utf8 | Encoding::ShiftJis | Encoding::EucJp => b"",
        }
    }
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::Crlf => "\r\n",
        }
    }

    /// 新しいファイルの改行。OS の標準（docs/SPEC.md F5）。
    pub fn native() -> Eol {
        if cfg!(windows) { Eol::Crlf } else { Eol::Lf }
    }
}

/// 判定の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detection {
    pub encoding: Encoding,
    /// BOM があった、UTF-8 として正しかった、または chardetng の推定と化けずに読める文字コードが一致した。
    /// 偽なら、ユーザーに知らせる（docs/SPEC.md F5）。
    pub confident: bool,
}

/// 文字コードを判定する。読み終えた位置は決まっていない（呼び出し側が先頭へ戻す）。
pub fn detect<R: Read + Seek>(reader: &mut R) -> io::Result<Detection> {
    reader.rewind()?;
    let mut head = [0u8; 3];
    let n = read_full(reader, &mut head)?;
    let head = &head[..n];
    for (bom, encoding) in [
        (Encoding::Utf8Bom.bom(), Encoding::Utf8Bom),
        (Encoding::Utf16Le.bom(), Encoding::Utf16Le),
        (Encoding::Utf16Be.bom(), Encoding::Utf16Be),
    ] {
        if head.starts_with(bom) {
            return Ok(Detection {
                encoding,
                confident: true,
            });
        }
    }

    reader.rewind()?;
    let mut buf = vec![0u8; CHUNK];
    if is_utf8(reader, &mut buf)? {
        return Ok(Detection {
            encoding: Encoding::Utf8,
            confident: true,
        });
    }

    // UTF-8 ではない。日本語の 2 つの文字コードのどちらで化けずに読めるかと、chardetng の推定を合わせる。
    reader.rewind()?;
    // ISO-2022-JP は読めない（docs/SPEC.md F5 の対象外）ので、推定にも出さない。
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    let mut sjis = Probe::new(Encoding::ShiftJis);
    let mut euc = Probe::new(Encoding::EucJp);
    let mut fed = 0;
    loop {
        let n = read_full(reader, &mut buf)?;
        let last = n == 0;
        if fed < GUESS_BYTES {
            let take = n.min(GUESS_BYTES - fed);
            // 先頭だけを渡すときは、続きがあるので `last` を立てない（chardetng の説明のとおり）。
            detector.feed(&buf[..take], last && take == n);
            fed += take;
        }
        sjis.feed(&buf[..n], last);
        euc.feed(&buf[..n], last);
        if last || (!sjis.clean && !euc.clean) {
            break;
        }
    }
    let guess = detector.guess(None, Utf8Detection::Deny);
    let guessed = if guess == SHIFT_JIS {
        Some(Encoding::ShiftJis)
    } else if guess == EUC_JP {
        Some(Encoding::EucJp)
    } else {
        None
    };
    let clean = |encoding| match encoding {
        Encoding::ShiftJis => sjis.clean,
        Encoding::EucJp => euc.clean,
        _ => false,
    };
    Ok(match guessed {
        Some(encoding) if clean(encoding) => Detection {
            encoding,
            confident: true,
        },
        _ => Detection {
            encoding: if sjis.clean {
                Encoding::ShiftJis
            } else if euc.clean {
                Encoding::EucJp
            } else {
                guessed.unwrap_or(Encoding::ShiftJis)
            },
            confident: false,
        },
    })
}

/// 化けずに読めるかを確かめるための読み流し。
struct Probe {
    decoder: encoding_rs::Decoder,
    scratch: Vec<u8>,
    clean: bool,
}

impl Probe {
    fn new(encoding: Encoding) -> Self {
        let decoder = encoding.charset().new_decoder_without_bom_handling();
        let scratch = vec![0u8; CHUNK * 2];
        Self {
            decoder,
            scratch,
            clean: true,
        }
    }

    fn feed(&mut self, mut src: &[u8], last: bool) {
        if !self.clean {
            return;
        }
        loop {
            let (result, read, _, had_errors) =
                self.decoder.decode_to_utf8(src, &mut self.scratch, last);
            src = &src[read..];
            if had_errors {
                self.clean = false;
                return;
            }
            if result == CoderResult::InputEmpty {
                return;
            }
        }
    }
}

/// 全体が UTF-8 として正しいか。手元に持つのは `buf` 1 つ分だけ。
fn is_utf8<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    // 前の読み込みの終わりで切れた文字のバイト（3 バイトまで）を、先頭に残して続きを読む。
    let mut carry = 0;
    loop {
        let n = read_full(reader, &mut buf[carry..])?;
        if n == 0 {
            return Ok(carry == 0);
        }
        let len = carry + n;
        match std::str::from_utf8(&buf[..len]) {
            Ok(_) => carry = 0,
            Err(error) if error.error_len().is_none() => {
                let valid = error.valid_up_to();
                buf.copy_within(valid..len, 0);
                carry = len - valid;
            }
            Err(_) => return Ok(false),
        }
    }
}

/// `buf` がいっぱいになるか、終わりまで読む。
fn read_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// 読みながら UTF-8 にする。BOM は取り除く。変換できないバイトは U+FFFD に置き換え、`malformed` で知らせる。
pub struct Decoded<R> {
    inner: R,
    decoder: encoding_rs::Decoder,
    input: Box<[u8]>,
    in_start: usize,
    in_end: usize,
    eof: bool,
    output: Box<[u8]>,
    out_start: usize,
    out_end: usize,
    finished: bool,
    malformed: bool,
}

impl<R: Read> Decoded<R> {
    pub fn new(inner: R, encoding: Encoding) -> Self {
        let decoder = match encoding {
            Encoding::Utf8Bom | Encoding::Utf16Le | Encoding::Utf16Be => {
                encoding.charset().new_decoder_with_bom_removal()
            }
            Encoding::Utf8 | Encoding::ShiftJis | Encoding::EucJp => {
                encoding.charset().new_decoder_without_bom_handling()
            }
        };
        Self {
            inner,
            decoder,
            input: vec![0u8; CHUNK].into_boxed_slice(),
            in_start: 0,
            in_end: 0,
            eof: false,
            output: vec![0u8; CHUNK * 2].into_boxed_slice(),
            out_start: 0,
            out_end: 0,
            finished: false,
            malformed: false,
        }
    }

    /// 変換できないバイトがあった（U+FFFD に置き換えた）。
    pub fn malformed(&self) -> bool {
        self.malformed
    }

    /// 出力が空のときに、次の出力を作る。
    fn fill(&mut self) -> io::Result<()> {
        loop {
            if self.in_start == self.in_end && !self.eof {
                let n = read_full(&mut self.inner, &mut self.input)?;
                self.in_start = 0;
                self.in_end = n;
                self.eof = n == 0;
            }
            let (result, read, written, had_errors) = self.decoder.decode_to_utf8(
                &self.input[self.in_start..self.in_end],
                &mut self.output,
                self.eof,
            );
            self.in_start += read;
            self.malformed |= had_errors;
            self.out_start = 0;
            self.out_end = written;
            match result {
                CoderResult::OutputFull => return Ok(()),
                CoderResult::InputEmpty if self.eof => {
                    self.finished = true;
                    return Ok(());
                }
                CoderResult::InputEmpty if written > 0 => return Ok(()),
                CoderResult::InputEmpty => {}
            }
        }
    }
}

impl<R: Read> Read for Decoded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.out_start == self.out_end {
            if self.finished {
                return Ok(0);
            }
            self.fill()?;
        }
        let n = buf.len().min(self.out_end - self.out_start);
        buf[..n].copy_from_slice(&self.output[self.out_start..self.out_start + n]);
        self.out_start += n;
        Ok(n)
    }
}

/// `encoding` のテキストを 1 行ずつ読み、行の文字列と終わり方を `on_line` へ渡す（`textfile::read_utf8_lines` と同じ分け方）。
pub fn read_lines<R: Read>(
    reader: R,
    encoding: Encoding,
    on_line: impl FnMut(&str, LineEnd),
) -> io::Result<ReadSummary> {
    let mut decoded = Decoded::new(reader, encoding);
    let mut summary =
        textfile::read_utf8_lines(BufReader::with_capacity(CHUNK, &mut decoded), on_line)?;
    summary.replaced_invalid |= decoded.malformed();
    Ok(summary)
}

/// `read_lines` が渡す行の数（行の配列をちょうどの大きさで確保するため。D16）。
pub fn count_lines<R: Read>(reader: R, encoding: Encoding) -> io::Result<usize> {
    textfile::count_lines(BufReader::with_capacity(
        CHUNK,
        Decoded::new(reader, encoding),
    ))
}

/// 読んだ本文の改行から、保存するときの改行を決める。多いほう。改行が無ければ `None`（呼び出し側が決める）。
/// CR だけ、LF+CR の改行は、保存すると LF になる（docs/DECISIONS.md D33）。
pub fn dominant_eol(summary: &ReadSummary) -> Option<Eol> {
    let endings = summary.endings;
    if endings.crlf > endings.lf + endings.cr + endings.lfcr {
        Some(Eol::Crlf)
    } else if endings.lf + endings.cr + endings.lfcr + endings.crlf > 0 {
        Some(Eol::Lf)
    } else {
        None
    }
}

#[derive(Debug)]
pub enum SaveError {
    /// `line` 行目（0 から）の `ch` を、選んだ文字コードで表せない。ファイルには触れていない。
    Unencodable {
        line: usize,
        ch: char,
    },
    Io(io::Error),
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        SaveError::Io(error)
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Unencodable { line, ch } => {
                write!(f, "{} 行目の「{ch}」を表せません", line + 1)
            }
            SaveError::Io(error) => error.fmt(f),
        }
    }
}

/// `encoding` で表せない最初の文字（行の番号と文字）。UTF-8 と UTF-16 はすべての文字を表せる。
pub fn find_unencodable<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    encoding: Encoding,
) -> Option<(usize, char)> {
    if !matches!(encoding, Encoding::ShiftJis | Encoding::EucJp) {
        return None;
    }
    let mut encoder = encoding.charset().new_encoder();
    let mut scratch = [0u8; 4096];
    for (line, mut text) in lines.into_iter().enumerate() {
        loop {
            let (result, read, _) =
                encoder.encode_from_utf8_without_replacement(text, &mut scratch, false);
            text = &text[read..];
            match result {
                EncoderResult::InputEmpty => break,
                EncoderResult::OutputFull => {}
                EncoderResult::Unmappable(ch) => return Some((line, ch)),
            }
        }
    }
    None
}

/// 行を `encoding` に変換して順に書き出し、書いたバイト数を返す。改行はすべて `eol` にする（最後の行には付けない）。
/// 表せない文字に当たったら、そこで止めて `SaveError::Unencodable` を返す（先に `find_unencodable` で確かめる）。
pub fn write_lines<'a, W: Write>(
    writer: W,
    lines: impl IntoIterator<Item = (&'a str, LineEnd)>,
    encoding: Encoding,
    eol: Eol,
) -> Result<u64, SaveError> {
    let mut out = Encoded::new(writer, encoding);
    out.raw(encoding.bom())?;
    for (line, (text, end)) in lines.into_iter().enumerate() {
        out.text(text, line)?;
        if end != LineEnd::None {
            out.text(eol.as_str(), line)?;
        }
    }
    out.finish()
}

/// 変換しながら書く。
struct Encoded<W> {
    writer: W,
    encoding: Encoding,
    encoder: Option<encoding_rs::Encoder>,
    buf: Vec<u8>,
    written: u64,
}

impl<W: Write> Encoded<W> {
    fn new(writer: W, encoding: Encoding) -> Self {
        let encoder = matches!(encoding, Encoding::ShiftJis | Encoding::EucJp)
            .then(|| encoding.charset().new_encoder());
        Self {
            writer,
            encoding,
            encoder,
            buf: vec![0u8; CHUNK],
            written: 0,
        }
    }

    fn raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    fn text(&mut self, mut text: &str, line: usize) -> Result<(), SaveError> {
        match self.encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => self.raw(text.as_bytes())?,
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let little = self.encoding == Encoding::Utf16Le;
                let mut filled = 0;
                for unit in text.encode_utf16() {
                    if filled + 2 > self.buf.len() {
                        self.writer.write_all(&self.buf[..filled])?;
                        self.written += filled as u64;
                        filled = 0;
                    }
                    let bytes = if little {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    };
                    self.buf[filled..filled + 2].copy_from_slice(&bytes);
                    filled += 2;
                }
                self.writer.write_all(&self.buf[..filled])?;
                self.written += filled as u64;
            }
            Encoding::ShiftJis | Encoding::EucJp => {
                let encoder = self.encoder.as_mut().expect("encoder");
                loop {
                    let (result, read, written) =
                        encoder.encode_from_utf8_without_replacement(text, &mut self.buf, false);
                    text = &text[read..];
                    self.writer.write_all(&self.buf[..written])?;
                    self.written += written as u64;
                    match result {
                        EncoderResult::InputEmpty => break,
                        EncoderResult::OutputFull => {}
                        EncoderResult::Unmappable(ch) => {
                            return Err(SaveError::Unencodable { line, ch });
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<u64, SaveError> {
        if let Some(encoder) = self.encoder.as_mut() {
            let (_, _, written) =
                encoder.encode_from_utf8_without_replacement("", &mut self.buf, true);
            self.writer.write_all(&self.buf[..written])?;
            self.written += written as u64;
        }
        self.writer.flush()?;
        Ok(self.written)
    }
}

/// ユーザーのファイルに、その場で上書きして保存する（Q9 → D34）。`lines` は 2 回呼ぶ（確かめる、書く）。
///
/// - 書き始める前に、全文が `encoding` で表せるかを確かめる。表せなければ、ファイルに触れずに `Unencodable` を返す。
/// - ファイルを開き直さずに上書きし、余った後ろを切り詰める。ファイルの属性（ACL、拡張属性、代替データストリーム）、
///   ハードリンク、作成日時はそのまま残る。シンボリックリンクは、リンク先を書き換える（リンクのまま残る）。
/// - 書き終えたら fsync する。途中で落ちるとファイルは途中までになるので、呼び出し側は、本文をバックアップに書き終えてから呼び、
///   成功するまでバックアップを消さない。
/// - 無ければ作る（名前を付けて保存、消されたファイル）。
pub fn save<'a, I>(
    path: &Path,
    lines: impl Fn() -> I,
    encoding: Encoding,
    eol: Eol,
) -> Result<FileStamp, SaveError>
where
    I: Iterator<Item = (&'a str, LineEnd)>,
{
    if let Some((line, ch)) = find_unencodable(lines().map(|(text, _)| text), encoding) {
        return Err(SaveError::Unencodable { line, ch });
    }
    // 開くときには切り詰めない（書き終えてから、余った後ろだけを `set_len` で切る）。
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let mut writer = BufWriter::with_capacity(CHUNK, &file);
    let written = write_lines(&mut writer, lines(), encoding, eol)?;
    drop(writer);
    file.set_len(written)?;
    file.sync_all()?;
    Ok(stamp_of(&file.metadata()?))
}

/// ファイルの更新時刻と大きさ（外部での変更の検出。docs/SPEC.md F9）。
pub fn stamp_of(metadata: &Metadata) -> FileStamp {
    let mtime_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    FileStamp {
        mtime_ms,
        len: metadata.len(),
    }
}

pub fn stamp(path: &Path) -> io::Result<FileStamp> {
    Ok(stamp_of(&fs::metadata(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::PathBuf;

    /// 読んだ行（文字列と改行）、判定、読み込みの結果。
    fn open(bytes: &[u8]) -> (Vec<(String, LineEnd)>, Detection, ReadSummary) {
        let mut cursor = Cursor::new(bytes);
        let detection = detect(&mut cursor).unwrap();
        cursor.rewind().unwrap();
        let mut lines = Vec::new();
        let summary = read_lines(cursor, detection.encoding, |text, end| {
            lines.push((text.to_owned(), end))
        })
        .unwrap();
        (lines, detection, summary)
    }

    fn write(lines: &[(String, LineEnd)], encoding: Encoding, eol: Eol) -> Vec<u8> {
        let mut out = Vec::new();
        write_lines(
            &mut out,
            lines.iter().map(|(text, end)| (text.as_str(), *end)),
            encoding,
            eol,
        )
        .unwrap();
        out
    }

    /// 日本語の文章（Shift_JIS と EUC-JP の判定に十分な長さ）。半角カナと記号を含む。
    const JAPANESE: &str = "吾輩は猫である。名前はまだ無い。どこで生れたかとんと見当がつかぬ。\n\
        何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。\n\
        半角カナ｢ｶﾀｶﾅ｣と全角記号「」『』【】、数字 0123 と英字 ABC。\n";

    fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
        let mut bytes = encoding.bom().to_vec();
        match encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => bytes.extend_from_slice(text.as_bytes()),
            Encoding::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Encoding::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
            Encoding::ShiftJis | Encoding::EucJp => {
                let (encoded, _, unmappable) = encoding.charset().encode(text);
                assert!(!unmappable);
                bytes.extend_from_slice(&encoded);
            }
        }
        bytes
    }

    #[test]
    fn every_encoding_round_trips_byte_for_byte() {
        for encoding in Encoding::ALL {
            for (eol, text) in [
                (Eol::Lf, JAPANESE.to_owned()),
                (Eol::Crlf, JAPANESE.replace('\n', "\r\n")),
            ] {
                let original = encode(&text, encoding);
                let (lines, detection, summary) = open(&original);
                assert_eq!(
                    detection,
                    Detection {
                        encoding,
                        confident: true
                    },
                    "{encoding:?} {eol:?}"
                );
                assert!(!summary.replaced_invalid, "{encoding:?}");
                assert_eq!(dominant_eol(&summary), Some(eol), "{encoding:?}");
                assert_eq!(
                    lines[0].0,
                    "吾輩は猫である。名前はまだ無い。どこで生れたかとんと見当がつかぬ。"
                );
                assert_eq!(
                    write(&lines, encoding, eol),
                    original,
                    "{encoding:?} {eol:?}"
                );
            }
        }
    }

    #[test]
    fn a_file_without_a_trailing_newline_stays_without_one() {
        for encoding in Encoding::ALL {
            let original = encode("一行目\r\n二行目", encoding);
            let (lines, _, summary) = open(&original);
            assert_eq!(lines.len(), 2);
            let eol = dominant_eol(&summary).unwrap();
            assert_eq!(write(&lines, encoding, eol), original, "{encoding:?}");
        }
    }

    #[test]
    fn the_bom_is_removed_from_the_text_and_written_back() {
        let (lines, detection, _) = open(b"\xef\xbb\xbfabc");
        assert_eq!(detection.encoding, Encoding::Utf8Bom);
        assert_eq!(lines[0].0, "abc");
        let (lines, detection, _) = open(b"\xff\xfea\x00");
        assert_eq!(detection.encoding, Encoding::Utf16Le);
        assert_eq!(lines[0].0, "a");
    }

    #[test]
    fn empty_and_ascii_files_are_utf8() {
        for bytes in [&b""[..], b"plain ascii\n"] {
            let (_, detection, summary) = open(bytes);
            assert_eq!(
                detection,
                Detection {
                    encoding: Encoding::Utf8,
                    confident: true
                }
            );
            assert!(!summary.replaced_invalid);
        }
        assert_eq!(dominant_eol(&open(b"").2), None);
    }

    #[test]
    fn utf8_split_across_reads_is_still_utf8() {
        // 64KB の境目に複数バイト文字がまたがるように並べる。
        let text = format!("{}{}", "a".repeat(CHUNK - 1), "あいう".repeat(10));
        let (_, detection, _) = open(text.as_bytes());
        assert_eq!(detection.encoding, Encoding::Utf8);
    }

    #[test]
    fn mixed_line_endings_become_the_majority() {
        let (lines, _, summary) = open(b"a\r\nb\r\nc\nd");
        assert_eq!(dominant_eol(&summary), Some(Eol::Crlf));
        assert_eq!(
            write(&lines, Encoding::Utf8, Eol::Crlf),
            b"a\r\nb\r\nc\r\nd".to_vec()
        );
    }

    #[test]
    fn broken_bytes_are_reported_not_hidden() {
        // Shift_JIS の先頭バイトで終わる（続きが無い）。
        let mut bytes = encode(JAPANESE, Encoding::ShiftJis);
        bytes.push(0x82);
        let (_, detection, summary) = open(&bytes);
        assert_eq!(detection.encoding, Encoding::ShiftJis);
        assert!(summary.replaced_invalid);
        // UTF-8 として読んでいる途中の不正なバイトも。
        let mut cursor = Cursor::new(b"ok\xff\n".to_vec());
        let summary = read_lines(&mut cursor, Encoding::Utf8, |_, _| {}).unwrap();
        assert!(summary.replaced_invalid);
    }

    #[test]
    fn latin1_text_is_not_confident() {
        // ISO-8859-1 の「café crème」。日本語の文字コードとして読めても、自信があるとは言わない。
        let (_, detection, _) = open(b"caf\xe9 cr\xe8me br\xfbl\xe9e\n");
        assert!(!detection.confident, "{detection:?}");
    }

    #[test]
    fn characters_that_cannot_be_encoded_are_found_before_writing() {
        let lines = ["日本語", "絵文字 😀 を含む"];
        assert_eq!(find_unencodable(lines, Encoding::ShiftJis), Some((1, '😀')));
        assert_eq!(find_unencodable(lines, Encoding::EucJp), Some((1, '😀')));
        assert_eq!(find_unencodable(lines, Encoding::Utf8), None);
        assert_eq!(find_unencodable(lines, Encoding::Utf16Be), None);
        assert_eq!(find_unencodable(["日本語"], Encoding::ShiftJis), None);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("memo-charset-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn save_text(
        path: &Path,
        text: &str,
        encoding: Encoding,
        eol: Eol,
    ) -> Result<FileStamp, SaveError> {
        let (lines, _, _) = open(text.as_bytes());
        save(
            path,
            || lines.iter().map(|(text, end)| (text.as_str(), *end)),
            encoding,
            eol,
        )
    }

    #[test]
    fn save_overwrites_and_truncates_the_tail() {
        let dir = temp_dir("save");
        let path = dir.join("a.txt");
        fs::write(&path, "とても長い元の本文\n".repeat(100)).unwrap();
        let stamp = save_text(&path, "短い\n", Encoding::Utf8, Eol::Crlf).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"\xe7\x9f\xad\xe3\x81\x84\r\n");
        assert_eq!(stamp, super::stamp(&path).unwrap());
        assert_eq!(stamp.len, 8);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unencodable_character_leaves_the_file_untouched() {
        let dir = temp_dir("unencodable");
        let path = dir.join("a.txt");
        fs::write(&path, b"original").unwrap();
        let result = save_text(&path, "😀\n", Encoding::ShiftJis, Eol::Lf);
        assert!(matches!(
            result,
            Err(SaveError::Unencodable {
                line: 0, ch: '😀'
            })
        ));
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_read_only_file_is_an_error_and_is_untouched() {
        let dir = temp_dir("readonly");
        let path = dir.join("a.txt");
        fs::write(&path, b"original").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        let result = save_text(&path, "new\n", Encoding::Utf8, Eol::Lf);
        assert!(matches!(result, Err(SaveError::Io(_))), "{result:?}");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_symlink_keeps_the_link() {
        let dir = temp_dir("symlink");
        let target = dir.join("target.txt");
        let link = dir.join("link.txt");
        fs::write(&target, b"old").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        save_text(&link, "new\n", Encoding::Utf8, Eol::Lf).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&target).unwrap(), b"new\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_hard_links_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("hardlink");
        let path = dir.join("a.txt");
        let other = dir.join("b.txt");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        fs::hard_link(&path, &other).unwrap();
        save_text(&path, "new\n", Encoding::Utf8, Eol::Lf).unwrap();
        assert_eq!(
            fs::read(&other).unwrap(),
            b"new\n",
            "ハードリンクの先も同じ中身"
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_creates_a_missing_file() {
        let dir = temp_dir("create");
        let path = dir.join("new.txt");
        save_text(&path, "新しい\n", Encoding::Utf16Le, Eol::Crlf).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            encode("新しい\r\n", Encoding::Utf16Le)
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

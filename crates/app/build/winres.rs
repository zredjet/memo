//! Windows のリソースファイル（.res）を書く（docs/DECISIONS.md D42）。
//!
//! `build.rs` が使う。リソースコンパイラ（rc.exe）も依存クレートも使わず、形式のとおりにバイト列を並べる。
//! テストは memo-app の単体テストとして、どの OS でも走る（`main.rs` が `#[cfg(test)]` で読み込む）。
//!
//! - .res は、リソースを 1 つずつ「ヘッダーと内容」で並べたもの。先頭に空のリソースを 1 つ置く（32 ビットの .res の識別子）。
//!   リンカー（link.exe、lld-link）は .res をそのまま受け取って、exe のリソースにする。
//!   <https://learn.microsoft.com/windows/win32/menurc/resourceheader>
//! - バージョン情報は、名前と値を持つ要素の木（VS_VERSIONINFO）。要素は 4 バイトの境目から始める。
//!   <https://learn.microsoft.com/windows/win32/menurc/vs-versioninfo>

/// リソースの種類: アイコンの画像 1 枚。
pub const RT_ICON: u16 = 3;
/// リソースの種類: アイコンの画像の組（エクスプローラーやウィンドウが、大きさに合うものを選ぶ）。
pub const RT_GROUP_ICON: u16 = 14;
/// リソースの種類: バージョン情報。
pub const RT_VERSION: u16 = 16;
/// リソースの種類: マニフェスト。
pub const RT_MANIFEST: u16 = 24;
/// 言語を問わないリソース（LANG_NEUTRAL）。
pub const LANG_NEUTRAL: u16 = 0;
/// 日本語（日本）。バージョン情報の文字列の言語として使う（エクスプローラーのプロパティの「言語」に出る）。
pub const LANG_JA_JP: u16 = 0x0411;
/// バージョン情報の文字列のコードページ（UTF-16）。
const CODEPAGE_UNICODE: u16 = 1200;
/// リソースのヘッダーの大きさ。種類と名前を番号で表すので、いつもこの大きさ。
const HEADER_SIZE: u32 = 32;
/// リソースのメモリの扱いのフラグ（MOVEABLE | PURE。アイコンの画像は MOVEABLE | DISCARDABLE、その組は MOVEABLE | PURE | DISCARDABLE）。
/// 今の Windows は見ないが、rc.exe と同じ値にしておく。
fn memory_flags(kind: u16) -> u16 {
    match kind {
        RT_ICON => 0x1010,
        RT_GROUP_ICON => 0x1030,
        _ => 0x0030,
    }
}

/// .res に入れる 1 つのリソース。種類も名前（`id`）も番号で表す。
pub struct Resource {
    pub kind: u16,
    pub id: u16,
    pub lang: u16,
    pub data: Vec<u8>,
}

/// .res ファイルの内容。
pub fn res_file(resources: &[Resource]) -> Vec<u8> {
    let mut out = Vec::new();
    // 先頭の空のリソース。種類も名前も 0、内容なし。
    write_entry(&mut out, 0, 0, 0, 0, &[]);
    for resource in resources {
        write_entry(
            &mut out,
            resource.kind,
            resource.id,
            resource.lang,
            memory_flags(resource.kind),
            &resource.data,
        );
    }
    out
}

fn write_entry(out: &mut Vec<u8>, kind: u16, id: u16, lang: u16, flags: u16, data: &[u8]) {
    let size = u32::try_from(data.len()).expect("リソースが大きすぎます");
    push_u32(out, size);
    push_u32(out, HEADER_SIZE);
    // 種類と名前は、0xFFFF に続けて番号を書く（文字列の名前は使わない）。
    push_u16(out, 0xFFFF);
    push_u16(out, kind);
    push_u16(out, 0xFFFF);
    push_u16(out, id);
    push_u32(out, 0); // DataVersion
    push_u16(out, flags);
    push_u16(out, lang);
    push_u32(out, 0); // Version
    push_u32(out, 0); // Characteristics
    out.extend_from_slice(data);
    pad4(out);
}

/// .ico ファイルを、画像ごとのリソース（RT_ICON。番号は 1 から）と、それをまとめる組（RT_GROUP_ICON。番号は `group_id`）にする。
/// .ico の項目（16 バイト）の「ファイルの中の位置」を、組の項目（14 バイト）では「画像のリソースの番号」に置き換える。
pub fn icon_resources(ico: &[u8], group_id: u16, lang: u16) -> Result<Vec<Resource>, String> {
    let u16_at = |at: usize| -> Result<u16, String> {
        ico.get(at..at + 2)
            .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
            .ok_or_else(|| "アイコンのファイルが途中で切れています".to_owned())
    };
    let u32_at = |at: usize| -> Result<u32, String> {
        Ok(u32::from(u16_at(at)?) | (u32::from(u16_at(at + 2)?) << 16))
    };
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return Err("アイコンのファイル（.ico）ではありません".to_owned());
    }
    let count = u16_at(4)?;
    let mut resources = Vec::new();
    let mut group = Vec::new();
    push_u16(&mut group, 0);
    push_u16(&mut group, 1);
    push_u16(&mut group, count);
    for index in 0..count {
        let entry = 6 + usize::from(index) * 16;
        let size = u32_at(entry + 8)?;
        let offset = u32_at(entry + 12)? as usize;
        let data = ico
            .get(offset..offset + size as usize)
            .ok_or_else(|| "アイコンの画像がファイルの外を指しています".to_owned())?;
        let id = index + 1;
        resources.push(Resource {
            kind: RT_ICON,
            id,
            lang,
            data: data.to_vec(),
        });
        // 幅、高さ、色の数、予約、面の数、色の深さは .ico の項目をそのままコピーする。
        group.extend_from_slice(&ico[entry..entry + 8]);
        push_u32(&mut group, size);
        push_u16(&mut group, id);
    }
    resources.push(Resource {
        kind: RT_GROUP_ICON,
        id: group_id,
        lang,
        data: group,
    });
    Ok(resources)
}

/// バージョン情報（VS_VERSIONINFO）。`version` は「メジャー、マイナー、パッチ、ビルド」の 4 つ。
/// `strings` は「名前と値」の組（FileDescription、ProductName など）で、言語 `lang` の文字列として入れる。
pub fn version_info(version: [u16; 4], strings: &[(&str, &str)], lang: u16) -> Vec<u8> {
    let strings: Vec<Vec<u8>> = strings
        .iter()
        .map(|(key, value)| node(key, Value::Text(value), &[]))
        .collect();
    let table = node(
        &format!("{lang:04X}{CODEPAGE_UNICODE:04X}"),
        Value::None,
        &strings,
    );
    let string_file_info = node("StringFileInfo", Value::None, &[table]);
    // 文字列がどの言語とコードページで書いてあるか（下位 16 ビットが言語、上位がコードページ）。
    let mut translation = Vec::new();
    push_u16(&mut translation, lang);
    push_u16(&mut translation, CODEPAGE_UNICODE);
    let var_file_info = node(
        "VarFileInfo",
        Value::None,
        &[node("Translation", Value::Binary(&translation), &[])],
    );
    node(
        "VS_VERSION_INFO",
        Value::Binary(&fixed_file_info(version)),
        &[string_file_info, var_file_info],
    )
}

/// VS_FIXEDFILEINFO（52 バイト）。エクスプローラーは「ファイル バージョン」をここから出す。
fn fixed_file_info([major, minor, patch, build]: [u16; 4]) -> Vec<u8> {
    let ms = (u32::from(major) << 16) | u32::from(minor);
    let ls = (u32::from(patch) << 16) | u32::from(build);
    let fields = [
        0xFEEF_04BD, // シグネチャ
        0x0001_0000, // この構造のバージョン
        ms,          // ファイルのバージョン
        ls,
        ms, // 製品のバージョン
        ls,
        0x3F,        // 下のフラグのうち意味のあるもの（すべて）
        0,           // フラグ: デバッグ版でも試作版でもない
        0x0004_0004, // VOS_NT_WINDOWS32
        1,           // VFT_APP
        0,
        0, // 日付（使わない）
        0,
    ];
    let mut out = Vec::new();
    for field in fields {
        push_u32(&mut out, field);
    }
    out
}

enum Value<'a> {
    /// 値を持たない要素（子だけを持つ）。
    None,
    Binary(&'a [u8]),
    Text(&'a str),
}

/// バージョン情報の要素 1 つ。長さ（wLength）、値の長さ（wValueLength）、種類（wType）、名前、値、子の順。
/// 長さは、最後の子の後ろの詰め物を含まない（rc.exe と同じ）。値の長さは、文字列なら終端を含む文字数、それ以外はバイト数。
fn node(key: &str, value: Value, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 6];
    push_utf16z(&mut out, key);
    pad4(&mut out);
    let (value_length, kind) = match value {
        Value::None => (0, 1),
        Value::Binary(bytes) => {
            out.extend_from_slice(bytes);
            (bytes.len(), 0)
        }
        Value::Text(text) => (push_utf16z(&mut out, text), 1),
    };
    for child in children {
        pad4(&mut out);
        out.extend_from_slice(child);
    }
    let length = u16::try_from(out.len()).expect("バージョン情報が大きすぎます");
    let value_length = u16::try_from(value_length).expect("バージョン情報の値が長すぎます");
    out[0..2].copy_from_slice(&length.to_le_bytes());
    out[2..4].copy_from_slice(&value_length.to_le_bytes());
    out[4..6].copy_from_slice(&u16::to_le_bytes(kind));
    out
}

/// UTF-16 にして終端の 0 を付けて書く。書いた文字数（終端を含む）を返す。
fn push_utf16z(out: &mut Vec<u8>, text: &str) -> usize {
    let mut units = 0;
    for unit in text.encode_utf16().chain([0]) {
        push_u16(out, unit);
        units += 1;
    }
    units
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// 4 バイトの境目まで 0 で埋める。
fn pad4(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// .res を読み戻す: （種類、名前、言語、内容）の並び。
    fn read_res(bytes: &[u8]) -> Vec<(u16, u16, u16, Vec<u8>)> {
        let mut entries = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            assert!(at.is_multiple_of(4), "リソースは 4 バイトの境目から始まる");
            let size = u32_at(bytes, at) as usize;
            assert_eq!(u32_at(bytes, at + 4), HEADER_SIZE);
            assert_eq!(u16_at(bytes, at + 8), 0xFFFF);
            assert_eq!(u16_at(bytes, at + 12), 0xFFFF);
            let data_start = at + HEADER_SIZE as usize;
            entries.push((
                u16_at(bytes, at + 10),
                u16_at(bytes, at + 14),
                u16_at(bytes, at + 22),
                bytes[data_start..data_start + size].to_vec(),
            ));
            at = (data_start + size).next_multiple_of(4);
        }
        assert_eq!(at, bytes.len());
        entries
    }

    /// バージョン情報の要素を読み戻す。
    struct Node {
        key: String,
        kind: u16,
        value_length: u16,
        value: Vec<u8>,
        children: Vec<Node>,
    }

    fn read_node(bytes: &[u8]) -> Node {
        let length = u16_at(bytes, 0) as usize;
        assert!(length <= bytes.len());
        let value_length = u16_at(bytes, 2);
        let kind = u16_at(bytes, 4);
        let mut at = 6;
        let mut key = Vec::new();
        loop {
            let unit = u16_at(bytes, at);
            at += 2;
            if unit == 0 {
                break;
            }
            key.push(unit);
        }
        at = at.next_multiple_of(4);
        let value_bytes = if kind == 1 {
            value_length as usize * 2
        } else {
            value_length as usize
        };
        let value = bytes[at..at + value_bytes].to_vec();
        at += value_bytes;
        let mut children = Vec::new();
        while at < length {
            at = at.next_multiple_of(4);
            let child = read_node(&bytes[at..]);
            at += u16_at(bytes, at) as usize;
            children.push(child);
        }
        assert_eq!(at, length, "子の長さの合計が親の長さに合う");
        Node {
            key: String::from_utf16(&key).unwrap(),
            kind,
            value_length,
            value,
            children,
        }
    }

    fn text(node: &Node) -> String {
        let units: Vec<u16> = node
            .value
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(units.last(), Some(&0), "文字列は 0 で終わる");
        String::from_utf16(&units[..units.len() - 1]).unwrap()
    }

    #[test]
    fn res_file_starts_with_the_empty_resource_and_keeps_entries_aligned() {
        let bytes = res_file(&[
            Resource {
                kind: RT_MANIFEST,
                id: 1,
                lang: LANG_NEUTRAL,
                data: b"<xml/>".to_vec(),
            },
            Resource {
                kind: RT_VERSION,
                id: 1,
                lang: LANG_JA_JP,
                data: vec![1, 2, 3],
            },
        ]);
        // 32 ビットの .res の識別子（空のリソース）。
        let mut empty = vec![0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0];
        empty.resize(32, 0);
        assert_eq!(&bytes[..32], &empty[..]);
        let entries = read_res(&bytes);
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[1],
            (RT_MANIFEST, 1, LANG_NEUTRAL, b"<xml/>".to_vec())
        );
        assert_eq!(entries[2], (RT_VERSION, 1, LANG_JA_JP, vec![1, 2, 3]));
    }

    /// 画像 2 枚の .ico（内容は識別用の値だけ）。
    fn sample_ico() -> Vec<u8> {
        let images: [(u8, &[u8]); 2] = [(16, b"small"), (0, b"large!")];
        let mut ico = Vec::new();
        push_u16(&mut ico, 0);
        push_u16(&mut ico, 1);
        push_u16(&mut ico, 2);
        let mut offset = 6 + 16 * 2;
        for (side, data) in images {
            ico.extend_from_slice(&[side, side, 0, 0]);
            push_u16(&mut ico, 1);
            push_u16(&mut ico, 32);
            push_u32(&mut ico, data.len() as u32);
            push_u32(&mut ico, offset as u32);
            offset += data.len();
        }
        for (_, data) in images {
            ico.extend_from_slice(data);
        }
        ico
    }

    #[test]
    fn icon_resources_split_the_images_and_number_them_in_the_group() {
        let resources = icon_resources(&sample_ico(), 1, LANG_NEUTRAL).unwrap();
        let kinds: Vec<(u16, u16)> = resources.iter().map(|r| (r.kind, r.id)).collect();
        assert_eq!(kinds, [(RT_ICON, 1), (RT_ICON, 2), (RT_GROUP_ICON, 1)]);
        assert_eq!(resources[0].data, b"small");
        assert_eq!(resources[1].data, b"large!");
        let group = &resources[2].data;
        assert_eq!(group.len(), 6 + 14 * 2);
        assert_eq!(&group[..6], &[0, 0, 1, 0, 2, 0]);
        // 1 枚目: 16 × 16、32 ビット、5 バイト、番号 1。
        assert_eq!(
            &group[6..20],
            &[16, 16, 0, 0, 1, 0, 32, 0, 5, 0, 0, 0, 1, 0]
        );
        // 2 枚目: 256 × 256（0 で表す）、6 バイト、番号 2。
        assert_eq!(&group[20..34], &[0, 0, 0, 0, 1, 0, 32, 0, 6, 0, 0, 0, 2, 0]);
        // .res では、アイコンの画像と組に rc.exe と同じメモリのフラグが付く。
        let bytes = res_file(&resources);
        assert_eq!(u16_at(&bytes, 32 + 20), 0x1010);
    }

    #[test]
    fn icon_resources_reject_broken_files() {
        assert!(icon_resources(b"not an icon", 1, LANG_NEUTRAL).is_err());
        let mut ico = sample_ico();
        ico.truncate(ico.len() - 1);
        assert!(icon_resources(&ico, 1, LANG_NEUTRAL).is_err());
    }

    #[test]
    fn version_info_has_the_fixed_info_strings_and_translation() {
        let bytes = version_info(
            [1, 2, 3, 0],
            &[("ProductName", "Shitagaki"), ("FileDescription", "下書き")],
            LANG_JA_JP,
        );
        assert_eq!(u16_at(&bytes, 0) as usize, bytes.len());
        let root = read_node(&bytes);
        assert_eq!(root.key, "VS_VERSION_INFO");
        assert_eq!((root.kind, root.value_length), (0, 52));
        assert_eq!(u32_at(&root.value, 0), 0xFEEF_04BD);
        assert_eq!(u32_at(&root.value, 8), (1 << 16) | 2);
        assert_eq!(u32_at(&root.value, 12), 3 << 16);
        assert_eq!(u32_at(&root.value, 16), (1 << 16) | 2);

        assert_eq!(root.children.len(), 2);
        let string_file_info = &root.children[0];
        assert_eq!(string_file_info.key, "StringFileInfo");
        let table = &string_file_info.children[0];
        assert_eq!(table.key, "041104B0");
        let strings: Vec<(String, String)> = table
            .children
            .iter()
            .map(|node| {
                assert_eq!(node.kind, 1);
                assert_eq!(node.value_length as usize, node.value.len() / 2);
                (node.key.clone(), text(node))
            })
            .collect();
        assert_eq!(
            strings,
            [
                ("ProductName".to_owned(), "Shitagaki".to_owned()),
                ("FileDescription".to_owned(), "下書き".to_owned()),
            ]
        );

        let var_file_info = &root.children[1];
        assert_eq!(var_file_info.key, "VarFileInfo");
        let translation = &var_file_info.children[0];
        assert_eq!(translation.key, "Translation");
        assert_eq!((translation.kind, translation.value_length), (0, 4));
        assert_eq!(translation.value, [0x11, 0x04, 0xB0, 0x04]);
    }
}

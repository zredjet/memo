//! デザインシステム「Aizome」の値（色、寸法、書体の並び）。
//!
//! このファイルは MIT の対象外。権利は著作権者だけが持つ（リポジトリ直下の `LICENSE-AIZOME`）。
//! 使っている値の一覧と、採らなかったものは `docs/DESIGN.md`（同じく MIT の対象外）。
//! 色や寸法を追加するときはこのファイルに追加し、`theme.rs` のコントラストのテストにも追加する。

use super::{Theme, hex};

pub const LIGHT: Theme = Theme {
    bg: hex(0xf6f7fa),            // sumi-50
    surface: hex(0xffffff),       // sumi-0
    surface_hover: hex(0xeef0f4), // sumi-100
    border: hex(0xdfe3ea),        // sumi-200
    border_strong: hex(0x89909a), // sumi-400
    text: hex(0x161e2d),          // sumi-900
    text_muted: hex(0x59616d),    // sumi-600
    primary: hex(0x13316d),       // ai-800
    primary_text: hex(0x1d448a),  // ai-700
    selection: hex(0xbad8f8),     // ai-200
    focus: hex(0x3d72c1),         // ai-500
    danger: hex(0xc52f15),        // shu-600
};

pub const DARK: Theme = Theme {
    bg: hex(0x0d1523),            // sumi-950
    surface: hex(0x161e2d),       // sumi-900
    surface_hover: hex(0x202837), // sumi-850
    border: hex(0x2e3644),        // sumi-800
    border_strong: hex(0x6e7581), // sumi-500
    text: hex(0xf6f7fa),          // sumi-50
    text_muted: hex(0xc5cbd4),    // sumi-300
    primary: hex(0x91bbed),       // ai-300
    primary_text: hex(0x91bbed),  // ai-300
    selection: hex(0x1d448a),     // ai-700
    focus: hex(0x91bbed),         // ai-300
    danger: hex(0xf8907f),        // shu-300
};

// 寸法は論理ピクセル。描くときに倍率を掛ける（`Layout::px`）。

/// size.control-md。タブバーと、検索バーの 1 段の高さ。
pub const CONTROL_MD: f32 = 36.0;
pub const TAB_BAR_HEIGHT: f32 = CONTROL_MD;
/// size.control-sm。ステータスバーの高さ、検索バーの入力欄とボタンの高さ。
pub const CONTROL_SM: f32 = 28.0;
/// space-1。タブ名と「×」の間。
pub const SPACE_1: f32 = 4.0;
/// space-2。編集領域の上の余白。
pub const SPACE_2: f32 = 8.0;
/// space-3。タブ名の左、編集領域の左右の余白。
pub const SPACE_3: f32 = 12.0;
/// type.body（14px / 22px）。本文。
pub const BODY_SIZE: f32 = 14.0;
pub const BODY_LINE_HEIGHT: f32 = 22.0;
/// type.label（14px / 20px）。タブ名。太さ 500 は採らない（別の書体ファイルを読み込むことになるため）。
pub const LABEL_SIZE: f32 = 14.0;
pub const LABEL_LINE_HEIGHT: f32 = 20.0;
/// type.caption（12px / 18px）。ステータスバー。
pub const CAPTION_SIZE: f32 = 12.0;
pub const CAPTION_LINE_HEIGHT: f32 = 18.0;
/// 区切り線の太さ。
pub const BORDER_WIDTH: f32 = 1.0;
/// Tabs コンポーネントの、選択中タブの下線の太さ。
pub const TAB_UNDERLINE: f32 = 2.0;

/// type.families.sans の順。フォントは同梱せず、OS に入っているものを上から探す。
/// "Noto Sans CJK JP" は "Noto Sans JP" と同じ書体の、Linux での配布名。
pub(super) const FONT_SANS: &[&str] = &[
    "IBM Plex Sans JP",
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "Noto Sans JP",
    "Noto Sans CJK JP",
    "Yu Gothic UI",
];

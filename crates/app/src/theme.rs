//! 色・文字・余白。値はデザインシステム「Aizome」から取り、`theme/aizome.rs` に置く（docs/DESIGN.md）。
//! `aizome.rs` と `docs/DESIGN.md` は MIT の対象外（`LICENSE-AIZOME`）。このファイルは MIT。
//!
//! 画面のコードに色や寸法の直値を書かず、ここの名前を使う。
//! ここにあるのは定数だけで、画像もフォントも持たない。見た目を変えてもメモリは増えない。

mod aizome;

pub use aizome::{
    BODY_LINE_HEIGHT, BODY_SIZE, BORDER_WIDTH, CAPTION_LINE_HEIGHT, CAPTION_SIZE, CONTROL_MD,
    CONTROL_SM, DARK, LABEL_LINE_HEIGHT, LABEL_SIZE, LIGHT, SPACE_1, SPACE_2, SPACE_3,
    TAB_BAR_HEIGHT, TAB_UNDERLINE,
};

use cosmic_text::{Attrs, Color, Family, FontSystem};
use winit::window::Window;

/// Aizome のセマンティックカラーのうち、このアプリが使うもの。
pub struct Theme {
    /// タブバーの地。
    pub bg: Color,
    /// 編集領域の地。
    pub surface: Color,
    /// マウスが乗ったタブとボタンの地。
    pub surface_hover: Color,
    /// タブバーと編集領域の区切り線。
    pub border: Color,
    /// スクロールバーのつまみ。
    pub border_strong: Color,
    /// 本文。マウスが乗ったタブの名前。
    pub text: Color,
    /// 選択されていないタブの名前、「×」と「+」。マウスが乗ったスクロールバーのつまみ。
    pub text_muted: Color,
    /// カーソル。
    pub primary: Color,
    /// 選択中のタブの名前と下線。
    pub primary_text: Color,
    /// 文字の選択範囲。Aizome に無いので、このアプリで追加したトークン（docs/DESIGN.md）。
    pub selection: Color,
    /// キーボードの入力先になっている入力欄の枠（検索バー）。
    pub focus: Color,
    /// エラーの文字（「見つかりません」）。色だけに頼らず、必ず言葉で示す。
    pub danger: Color,
}

/// 描かない色（入力先でない欄のカーソル）。
pub const HIDDEN: Color = Color::rgba(0, 0, 0, 0);

/// 使う書体の名前。どれも入っていなければ `None`（cosmic-text の既定に任せる）。
pub fn pick_family(fonts: &FontSystem) -> Option<&'static str> {
    aizome::FONT_SANS.iter().copied().find(|name| {
        fonts
            .db()
            .faces()
            .any(|face| face.families.iter().any(|(family, _)| family == name))
    })
}

pub fn attrs(family: Option<&'static str>) -> Attrs<'static> {
    match family {
        Some(name) => Attrs::new().family(Family::Name(name)),
        None => Attrs::new(),
    }
}

/// OS のライト／ダーク設定に合わせる。
/// 確認用に、環境変数 `MEMO_THEME=light|dark` で上書きできる。
pub fn for_window(window: &Window) -> &'static Theme {
    match std::env::var("MEMO_THEME").as_deref() {
        Ok("dark") => return &DARK,
        Ok("light") => return &LIGHT,
        _ => {}
    }
    match window.theme() {
        Some(winit::window::Theme::Dark) => &DARK,
        _ => &LIGHT,
    }
}

const fn hex(rgb: u32) -> Color {
    Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color) -> f64 {
        let channel = |value: u8| {
            let value = value as f64 / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// OS に必ず入っている和文の書体が選ばれること（docs/PLAN.md M0）。
    /// 先頭の IBM Plex Sans JP は同梱しないが、ユーザーが入れていればそちらが選ばれてよい。
    /// Linux は書体の入り方が環境ごとに違うので確認しない。
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn picks_the_os_japanese_family() {
        let expected = if cfg!(target_os = "macos") {
            "Hiragino Sans"
        } else {
            "Yu Gothic UI"
        };
        let picked = pick_family(&FontSystem::new());
        eprintln!("pick_family: {picked:?}");
        assert!(
            matches!(picked, Some(name) if name == expected || name == "IBM Plex Sans JP"),
            "{picked:?} が選ばれた（{expected} のはず）"
        );
    }

    /// Aizome の基準: 文字は置かれる面に対して 4.5:1 以上、操作の手がかりは 3:1 以上。
    /// 色を変えたり、新しい組み合わせで使ったりしたら、ここに追加する。
    #[test]
    fn text_meets_aizome_contrast_in_both_themes() {
        for (name, theme) in [("light", &LIGHT), ("dark", &DARK)] {
            let text_pairs = [
                ("text on surface", theme.text, theme.surface),
                ("text on bg", theme.text, theme.bg),
                ("text on surface-hover", theme.text, theme.surface_hover),
                ("text on selection", theme.text, theme.selection),
                ("text-muted on bg", theme.text_muted, theme.bg),
                ("text-muted on surface", theme.text_muted, theme.surface),
                (
                    "text-muted on surface-hover",
                    theme.text_muted,
                    theme.surface_hover,
                ),
                ("primary-text on bg", theme.primary_text, theme.bg),
                (
                    "primary-text on surface-hover",
                    theme.primary_text,
                    theme.surface_hover,
                ),
                ("danger on bg", theme.danger, theme.bg),
            ];
            for (pair, foreground, background) in text_pairs {
                let ratio = contrast(foreground, background);
                assert!(ratio >= 4.5, "{name}: {pair} が {ratio:.2}:1");
            }
            let cues = [
                ("caret on surface", theme.primary, theme.surface),
                ("scrollbar on surface", theme.border_strong, theme.surface),
                (
                    "hovered scrollbar on surface",
                    theme.text_muted,
                    theme.surface,
                ),
                ("field frame on bg", theme.border_strong, theme.bg),
                ("focused field frame on bg", theme.focus, theme.bg),
                ("focused field frame on surface", theme.focus, theme.surface),
            ];
            for (cue, foreground, background) in cues {
                let ratio = contrast(foreground, background);
                assert!(ratio >= 3.0, "{name}: {cue} が {ratio:.2}:1");
            }
        }
    }
}

//! メニューとショートカットから呼ぶ操作。キーの組み合わせとメニューの項目は、どちらもここの `Command` に行き着く。

use memo_core::session::{Encoding, Eol};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::App;
use crate::findbar::{self, Focus};
use crate::layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    NewTab,
    Open,
    Save,
    SaveAs,
    CloseTab,
    NextTab,
    PrevTab,
    /// アクティブなタブを保存するときの文字コード（D35）。
    SetEncoding(Encoding),
    /// アクティブなタブを保存するときの改行。
    SetEol(Eol),
    /// アクティブなタブのファイルを、文字コードを指定して再読み込みする。
    Reopen(Encoding),
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    /// 検索バーを開く（検索だけ / 置換も）。
    Find,
    Replace,
    /// 次を検索 / 前を検索。
    FindNext,
    FindPrev,
    /// 大文字と小文字を区別するかを切り替える。
    ToggleCase,
    ToggleWrap,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// 「Shitagaki について」（名前とバージョン）。macOS では使わない（OS 標準のパネルを muda が出す。`menu::about_metadata`）。
    About,
    Quit,
}

impl Command {
    /// すべての操作（メニューの項目の ID を引くため）。
    pub fn all() -> Vec<Command> {
        let mut all = vec![
            Command::NewTab,
            Command::Open,
            Command::Save,
            Command::SaveAs,
            Command::CloseTab,
            Command::NextTab,
            Command::PrevTab,
            Command::Undo,
            Command::Redo,
            Command::Cut,
            Command::Copy,
            Command::Paste,
            Command::SelectAll,
            Command::Find,
            Command::Replace,
            Command::FindNext,
            Command::FindPrev,
            Command::ToggleCase,
            Command::ToggleWrap,
            Command::ZoomIn,
            Command::ZoomOut,
            Command::ZoomReset,
            Command::About,
            Command::Quit,
        ];
        all.extend(Encoding::ALL.map(Command::SetEncoding));
        all.extend([Eol::Lf, Eol::Crlf].map(Command::SetEol));
        all.extend(Encoding::ALL.map(Command::Reopen));
        all
    }

    /// メニューの項目の ID。
    pub fn id(self) -> String {
        let fixed = match self {
            Command::NewTab => "new-tab",
            Command::Open => "open",
            Command::Save => "save",
            Command::SaveAs => "save-as",
            Command::CloseTab => "close-tab",
            Command::NextTab => "next-tab",
            Command::PrevTab => "prev-tab",
            Command::Undo => "undo",
            Command::Redo => "redo",
            Command::Cut => "cut",
            Command::Copy => "copy",
            Command::Paste => "paste",
            Command::SelectAll => "select-all",
            Command::Find => "find",
            Command::Replace => "replace",
            Command::FindNext => "find-next",
            Command::FindPrev => "find-prev",
            Command::ToggleCase => "toggle-case",
            Command::ToggleWrap => "toggle-wrap",
            Command::ZoomIn => "zoom-in",
            Command::ZoomOut => "zoom-out",
            Command::ZoomReset => "zoom-reset",
            Command::About => "about",
            Command::Quit => "quit",
            Command::SetEncoding(encoding) => {
                return format!("encoding-{}", encoding_key(encoding));
            }
            Command::Reopen(encoding) => return format!("reopen-{}", encoding_key(encoding)),
            Command::SetEol(Eol::Lf) => "eol-lf",
            Command::SetEol(Eol::Crlf) => "eol-crlf",
        };
        fixed.to_owned()
    }

    pub fn from_id(id: &str) -> Option<Command> {
        Command::all()
            .into_iter()
            .find(|command| command.id() == id)
    }
}

fn encoding_key(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf8 => "utf8",
        Encoding::Utf8Bom => "utf8-bom",
        Encoding::Utf16Le => "utf16le",
        Encoding::Utf16Be => "utf16be",
        Encoding::ShiftJis => "shift-jis",
        Encoding::EucJp => "euc-jp",
    }
}

/// ショートカットの修飾キー。macOS では Cmd、それ以外では Ctrl（docs/SPEC.md「ショートカット」）。
pub fn command_key(modifiers: ModifiersState) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.super_key()
    } else {
        modifiers.control_key()
    }
}

/// キーの組み合わせに当たる操作。
pub fn for_key(key: &Key, modifiers: ModifiersState) -> Option<Command> {
    let shift = modifiers.shift_key();
    // タブの巡回は macOS でも Ctrl+Tab（Cmd+Tab は OS がアプリ切り替えに使う）。
    if modifiers.control_key() && *key == Key::Named(NamedKey::Tab) {
        return Some(if shift {
            Command::PrevTab
        } else {
            Command::NextTab
        });
    }
    // 次を検索 / 前を検索。Windows の慣習（macOS では Cmd+G / Cmd+Shift+G も使える）。
    if *key == Key::Named(NamedKey::F3) && !command_key(modifiers) {
        return Some(if shift {
            Command::FindPrev
        } else {
            Command::FindNext
        });
    }
    if !command_key(modifiers) {
        return None;
    }
    let Key::Character(text) = key else {
        return None;
    };
    let is = |name: &str| text.eq_ignore_ascii_case(name);
    let command = if is("n") && !shift {
        Command::NewTab
    } else if is("o") && !shift {
        Command::Open
    } else if is("s") {
        if shift {
            Command::SaveAs
        } else {
            Command::Save
        }
    } else if is("w") && !shift {
        Command::CloseTab
    } else if is("a") && !shift {
        Command::SelectAll
    } else if is("f") && !shift && !modifiers.alt_key() {
        Command::Find
    } else if is("h") && !shift && !cfg!(target_os = "macos") {
        // macOS の Cmd+H は「隠す」（OS の慣習）。置換は Cmd+Option+F（メニューが受け取る。D37）。
        Command::Replace
    } else if is("g") && cfg!(target_os = "macos") {
        if shift {
            Command::FindPrev
        } else {
            Command::FindNext
        }
    } else if is("x") && !shift {
        Command::Cut
    } else if is("c") && !shift {
        Command::Copy
    } else if is("v") && !shift {
        Command::Paste
    } else if is("z") {
        if shift { Command::Redo } else { Command::Undo }
    } else if is("+") || is("=") || is(";") {
        // 「+」は US 配列では Shift+=、JIS 配列では Shift+; で打つ。Shift なしでも拡大にする。
        Command::ZoomIn
    } else if is("-") && !shift {
        Command::ZoomOut
    } else if is("0") && !shift {
        Command::ZoomReset
    } else if is("y") && !shift && !cfg!(target_os = "macos") {
        // Windows の慣習。macOS の Cmd+Y はやり直しではない。
        Command::Redo
    } else {
        return None;
    };
    Some(command)
}

impl App {
    pub(crate) fn run(&mut self, command: Command) {
        match command {
            Command::NewTab => self.new_tab(),
            Command::Open => self.open_dialog(),
            Command::Save => {
                self.save_active(false);
            }
            Command::SaveAs => {
                self.save_active(true);
            }
            Command::SetEncoding(encoding) => self.set_format(Some(encoding), None),
            Command::SetEol(eol) => self.set_format(None, Some(eol)),
            Command::Reopen(encoding) => self.reopen(encoding),
            Command::CloseTab => self.close_tab(self.active),
            Command::NextTab | Command::PrevTab => {
                let count = self.tabs.len();
                let step = if command == Command::PrevTab {
                    count - 1
                } else {
                    1
                };
                self.activate((self.active + step) % count);
            }
            // 編集の操作は、入力先（本文か、検索バーの入力欄）に対して行う。
            Command::Undo => self.with_focused(|doc, fonts, _| {
                doc.undo(fonts);
            }),
            Command::Redo => self.with_focused(|doc, fonts, _| {
                doc.redo(fonts);
            }),
            Command::Cut => {
                // クリップボードに入ったことを確認してから消す。入らなければ本文はそのまま。
                if let Some(text) = self.selected_text()
                    && self.set_clipboard(text)
                {
                    self.with_focused(|doc, fonts, now_ms| doc.delete_selection(fonts, now_ms));
                }
            }
            Command::Copy => {
                if let Some(text) = self.selected_text() {
                    self.set_clipboard(text);
                }
            }
            Command::Paste => {
                let Some(text) =
                    self.clipboard()
                        .and_then(|clipboard| match clipboard.get_text() {
                            Ok(text) => Some(text),
                            Err(error) => {
                                // 文字列以外（画像など）が入っているときもここに来る。
                                eprintln!("クリップボードから文字列を読めません: {error}");
                                None
                            }
                        })
                else {
                    return;
                };
                let text = if self.find.focus == Focus::Editor {
                    text.as_str()
                } else {
                    findbar::single_line(&text)
                };
                self.with_focused(|doc, fonts, now_ms| doc.paste(fonts, text, now_ms));
            }
            Command::SelectAll => self.with_focused(|doc, fonts, _| doc.select_all(fonts)),
            Command::Find => self.open_find(false),
            Command::Replace => self.open_find(true),
            Command::FindNext => self.search_step(true),
            Command::FindPrev => self.search_step(false),
            Command::ToggleCase => self.toggle_case(),
            Command::ToggleWrap => {
                self.wrap = !self.wrap;
                if let Some(menu) = &self.menu {
                    menu.set_wrap(self.wrap);
                }
                self.prepare_active();
                self.request_redraw();
            }
            Command::ZoomIn => self.set_zoom(layout::step_zoom(self.zoom, 1)),
            Command::ZoomOut => self.set_zoom(layout::step_zoom(self.zoom, -1)),
            Command::ZoomReset => self.set_zoom(layout::ZOOM_DEFAULT),
            Command::About => self.show_about(),
            Command::Quit => self.quit_requested = true,
        }
    }

    fn set_zoom(&mut self, zoom: u16) {
        if zoom != self.zoom {
            self.zoom = zoom;
            self.prepare_active();
            self.request_redraw();
        }
    }

    /// 入力先（本文か、検索バーの入力欄）で選んでいる文字列。
    fn selected_text(&mut self) -> Option<String> {
        match self.find.focus {
            Focus::Editor => self.tabs.get(self.active)?.doc.as_ref()?.copy(),
            focus => self.find.field_mut(focus)?.copy(),
        }
    }

    /// クリップボードを、初めて使うときに用意する（起動時には作らない）。
    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            match arboard::Clipboard::new() {
                Ok(clipboard) => self.clipboard = Some(clipboard),
                Err(error) => {
                    eprintln!("クリップボードを使えません: {error}");
                    return None;
                }
            }
        }
        self.clipboard.as_mut()
    }

    /// 文字列をクリップボードに入れる。入ったら真。
    fn set_clipboard(&mut self, text: String) -> bool {
        // 本文の行は LF でつながって渡ってくる。Windows のアプリの多くは、クリップボードの改行を CRLF と見なす。
        let text = if cfg!(windows) {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        let Some(clipboard) = self.clipboard() else {
            return false;
        };
        match clipboard.set_text(text) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("クリップボードに入れられません: {error}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_are_unique_and_map_back() {
        let all = Command::all();
        for command in &all {
            assert_eq!(Command::from_id(&command.id()), Some(*command));
        }
        let mut ids: Vec<_> = all.iter().map(|command| command.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
    }

    #[test]
    fn shortcuts_use_the_platform_command_key() {
        let command = if cfg!(target_os = "macos") {
            ModifiersState::SUPER
        } else {
            ModifiersState::CONTROL
        };
        let key = |text: &str| Key::Character(text.into());
        assert_eq!(for_key(&key("z"), command), Some(Command::Undo));
        assert_eq!(
            for_key(&key("Z"), command | ModifiersState::SHIFT),
            Some(Command::Redo)
        );
        assert_eq!(for_key(&key("v"), command), Some(Command::Paste));
        assert_eq!(for_key(&key("o"), command), Some(Command::Open));
        assert_eq!(for_key(&key("s"), command), Some(Command::Save));
        assert_eq!(
            for_key(&key("S"), command | ModifiersState::SHIFT),
            Some(Command::SaveAs)
        );
        assert_eq!(
            for_key(&key("+"), command | ModifiersState::SHIFT),
            Some(Command::ZoomIn)
        );
        assert_eq!(for_key(&key(";"), command), Some(Command::ZoomIn));
        assert_eq!(for_key(&key("f"), command), Some(Command::Find));
        let f3 = Key::Named(NamedKey::F3);
        assert_eq!(
            for_key(&f3, ModifiersState::empty()),
            Some(Command::FindNext)
        );
        assert_eq!(for_key(&f3, ModifiersState::SHIFT), Some(Command::FindPrev));
        if cfg!(target_os = "macos") {
            // Cmd+H は OS の「隠す」に残す。
            assert_eq!(for_key(&key("h"), command), None);
            assert_eq!(for_key(&key("g"), command), Some(Command::FindNext));
        } else {
            assert_eq!(for_key(&key("h"), command), Some(Command::Replace));
        }
        assert_eq!(for_key(&key("z"), ModifiersState::empty()), None);
        // タブの巡回は、macOS でも Ctrl+Tab。
        let tab = Key::Named(NamedKey::Tab);
        assert_eq!(
            for_key(&tab, ModifiersState::CONTROL),
            Some(Command::NextTab)
        );
        assert_eq!(
            for_key(&tab, ModifiersState::CONTROL | ModifiersState::SHIFT),
            Some(Command::PrevTab)
        );
    }
}

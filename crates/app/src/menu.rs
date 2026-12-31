//! OS 標準のメニュー（`muda`、docs/DECISIONS.md D10・D12）。自前で描かない。
//!
//! - macOS: アプリのメニューバー。Windows: ウィンドウのメニューバー。どちらも本文の右クリックメニューを持つ。
//! - 項目を選ぶと、項目の ID（`Command::id`）が `EventLoopProxy` 経由で届く（`UserEvent::Menu`）。
//! - キーの処理は `command::for_key` が受け持つ。ここで付けるショートカットは、macOS ではメニューが先にキーを受け取って
//!   同じ操作を送る。Windows では表示だけ（winit は `TranslateAcceleratorW` を呼ばないので、キーは `on_key` に届く）。

use muda::accelerator::{Accelerator, CMD_OR_CTRL, Code, Modifiers};
use muda::{CheckMenuItem, ContextMenu, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use memo_core::paths::APP_NAME;
use memo_core::session::{Encoding, Eol};

use crate::command::Command;

pub struct AppMenu {
    bar: Menu,
    context: Menu,
    wrap: CheckMenuItem,
    /// 「大文字と小文字を区別する」。
    case: CheckMenuItem,
    /// アクティブなタブの文字コードと改行のチェックマーク（`set_format`）。
    encodings: Vec<(Encoding, CheckMenuItem)>,
    eols: Vec<(Eol, CheckMenuItem)>,
    /// 「文字コードを指定して再度開く」。無題のタブでは使えない。
    reopen: Submenu,
    /// メニューバーが参照している項目。`Menu` が持つが、念のため手元にも置いて、生きている間は解放させない。
    _submenus: Vec<Submenu>,
}

impl AppMenu {
    pub fn new(wrap: bool, case_sensitive: bool) -> Self {
        let wrap_item = CheckMenuItem::with_id(
            Command::ToggleWrap.id(),
            label("右端で折り返す", 'W'),
            true,
            wrap,
            None,
        );
        let case_item = CheckMenuItem::with_id(
            Command::ToggleCase.id(),
            label("大文字と小文字を区別する", 'I'),
            true,
            case_sensitive,
            None,
        );

        // 文字コードと改行は、アクティブなタブの保存に使う（D35）。チェックマークは `set_format` で合わせる。
        let encodings: Vec<(Encoding, CheckMenuItem)> = Encoding::ALL
            .into_iter()
            .map(|encoding| {
                let item = CheckMenuItem::with_id(
                    Command::SetEncoding(encoding).id(),
                    encoding_name(encoding),
                    true,
                    encoding == Encoding::default(),
                    None,
                );
                (encoding, item)
            })
            .collect();
        let eols: Vec<(Eol, CheckMenuItem)> = [Eol::Lf, Eol::Crlf]
            .into_iter()
            .map(|eol| {
                let item = CheckMenuItem::with_id(
                    Command::SetEol(eol).id(),
                    eol_name(eol),
                    true,
                    eol == Eol::native(),
                    None,
                );
                (eol, item)
            })
            .collect();
        let encoding_refs: Vec<&dyn IsMenuItem> = encodings
            .iter()
            .map(|(_, item)| item as &dyn IsMenuItem)
            .collect();
        let encoding_menu = Submenu::with_items(label("文字コード", 'E'), true, &encoding_refs)
            .expect("メニューを作れません");
        let eol_refs: Vec<&dyn IsMenuItem> = eols
            .iter()
            .map(|(_, item)| item as &dyn IsMenuItem)
            .collect();
        let eol_menu = Submenu::with_items(label("改行コード", 'L'), true, &eol_refs)
            .expect("メニューを作れません");
        let reopen_items: Vec<MenuItem> = Encoding::ALL
            .into_iter()
            .map(|encoding| item(Command::Reopen(encoding)))
            .collect();
        let reopen_refs: Vec<&dyn IsMenuItem> = reopen_items
            .iter()
            .map(|item| item as &dyn IsMenuItem)
            .collect();
        let reopen = Submenu::with_items(
            label("文字コードを指定して再度開く", 'R'),
            false,
            &reopen_refs,
        )
        .expect("メニューを作れません");

        let file = Submenu::with_items(
            label("ファイル", 'F'),
            true,
            &[
                &item(Command::NewTab),
                &item(Command::Open),
                &PredefinedMenuItem::separator(),
                &item(Command::Save),
                &item(Command::SaveAs),
                &PredefinedMenuItem::separator(),
                &encoding_menu,
                &eol_menu,
                &reopen,
                &PredefinedMenuItem::separator(),
                &item(Command::CloseTab),
            ],
        )
        .expect("メニューを作れません");
        // Windows の終了は「ファイル」の最後に置く（macOS はアプリのメニュー）。
        if cfg!(target_os = "windows") {
            let _ = file.append_items(&[&PredefinedMenuItem::separator(), &item(Command::Quit)]);
        }

        let bar_edit_items = edit_items();
        let mut edit_refs: Vec<&dyn IsMenuItem> =
            bar_edit_items.iter().map(|item| item.as_ref()).collect();
        // 検索は、メニューバーの「編集」にだけ置く（右クリックのメニューには出さない）。
        let find_items = [
            item(Command::Find),
            item(Command::Replace),
            item(Command::FindNext),
            item(Command::FindPrev),
        ];
        let (separator, separator2) = (
            PredefinedMenuItem::separator(),
            PredefinedMenuItem::separator(),
        );
        edit_refs.push(&separator);
        edit_refs.extend(find_items.iter().map(|item| item as &dyn IsMenuItem));
        edit_refs.push(&separator2);
        edit_refs.push(&case_item);
        let edit = Submenu::with_items(label("編集", 'E'), true, &edit_refs)
            .expect("メニューを作れません");

        let view = Submenu::with_items(
            label("表示", 'V'),
            true,
            &[
                &wrap_item,
                &PredefinedMenuItem::separator(),
                &item(Command::ZoomIn),
                &item(Command::ZoomOut),
                &item(Command::ZoomReset),
                &PredefinedMenuItem::separator(),
                &item(Command::NextTab),
                &item(Command::PrevTab),
            ],
        )
        .expect("メニューを作れません");

        let bar = Menu::new();
        let mut submenus = Vec::new();
        if cfg!(target_os = "macos") {
            // 最初の項目はアプリのメニュー（タイトルは OS がアプリ名にする）。
            let app = Submenu::with_items(
                APP_NAME,
                true,
                &[
                    &PredefinedMenuItem::about(
                        Some(&format!("{APP_NAME} について")),
                        Some(about_metadata()),
                    ),
                    &PredefinedMenuItem::separator(),
                    &PredefinedMenuItem::services(Some("サービス")),
                    &PredefinedMenuItem::separator(),
                    &PredefinedMenuItem::hide(Some(&format!("{APP_NAME} を隠す"))),
                    &PredefinedMenuItem::hide_others(Some("ほかを隠す")),
                    &PredefinedMenuItem::show_all(Some("すべてを表示")),
                    &PredefinedMenuItem::separator(),
                    &item(Command::Quit),
                ],
            )
            .expect("メニューを作れません");
            let _ = bar.append(&app);
            submenus.push(app);
        }
        let _ = bar.append_items(&[&file, &edit, &view]);
        submenus.extend([file, edit, view]);
        if cfg!(target_os = "macos") {
            let window = Submenu::with_items(
                "ウインドウ",
                true,
                &[
                    &PredefinedMenuItem::minimize(Some("しまう")),
                    &PredefinedMenuItem::maximize(Some("拡大/縮小")),
                    &PredefinedMenuItem::separator(),
                    &PredefinedMenuItem::bring_all_to_front(Some("すべてを手前に移動")),
                ],
            )
            .expect("メニューを作れません");
            let _ = bar.append(&window);
            #[cfg(target_os = "macos")]
            window.set_as_windows_menu_for_nsapp();
            submenus.push(window);
        }
        // macOS の「Shitagaki について」はアプリのメニューに置く（上）。
        if cfg!(target_os = "windows") {
            let help = Submenu::with_items(label("ヘルプ", 'H'), true, &[&item(Command::About)])
                .expect("メニューを作れません");
            let _ = bar.append(&help);
            submenus.push(help);
        }

        let context = Menu::new();
        let context_items = edit_items();
        let context_refs: Vec<&dyn IsMenuItem> =
            context_items.iter().map(|item| item.as_ref()).collect();
        let _ = context.append_items(&context_refs);

        submenus.extend([encoding_menu, eol_menu, reopen.clone()]);
        Self {
            bar,
            context,
            wrap: wrap_item,
            case: case_item,
            encodings,
            eols,
            reopen,
            _submenus: submenus,
        }
    }

    /// メニューバーを付ける。macOS はアプリに、Windows はウィンドウに。ほかの OS では何もしない。
    pub fn attach(&self, window: &Window) {
        #[cfg(target_os = "macos")]
        {
            let _ = window;
            self.bar.init_for_nsapp();
        }
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = hwnd(window) {
            // SAFETY: winit のウィンドウの HWND で、ウィンドウはこのメニューより長く生きる（どちらも App が持つ）。
            unsafe {
                let _ = self
                    .bar
                    .init_for_hwnd_with_theme(hwnd, muda::MenuTheme::Auto);
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = (window, &self.bar);
    }

    /// 本文の右クリックメニューを、マウスの位置に出す。選ぶまで戻らない。
    pub fn show_context(&self, window: &Window) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        match handle.as_raw() {
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(handle) => {
                // SAFETY: winit のウィンドウの NSView。表示している間はウィンドウが生きている。
                unsafe {
                    self.context
                        .show_context_menu_for_nsview(handle.ns_view.as_ptr(), None);
                }
            }
            #[cfg(target_os = "windows")]
            RawWindowHandle::Win32(handle) => {
                // SAFETY: winit のウィンドウの HWND。
                unsafe {
                    self.context
                        .show_context_menu_for_hwnd(handle.hwnd.get(), None);
                }
            }
            _ => {}
        }
    }

    /// 「右端で折り返す」のチェックマークを合わせる。
    pub fn set_wrap(&self, wrap: bool) {
        self.wrap.set_checked(wrap);
    }

    /// 「大文字と小文字を区別する」のチェックマークを合わせる。
    pub fn set_case_sensitive(&self, case_sensitive: bool) {
        self.case.set_checked(case_sensitive);
    }

    /// アクティブなタブの文字コードと改行に、チェックマークを合わせる。`has_file` が偽（無題のタブ）なら、再度開く操作を使えなくする。
    pub fn set_format(&self, encoding: Encoding, eol: Eol, has_file: bool) {
        for (candidate, item) in &self.encodings {
            item.set_checked(*candidate == encoding);
        }
        for (candidate, item) in &self.eols {
            item.set_checked(*candidate == eol);
        }
        self.reopen.set_enabled(has_file);
    }
}

#[cfg(target_os = "windows")]
fn hwnd(window: &Window) -> Option<isize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// メニューの見出し。Windows では Alt キーで開けるように、`(&F)` のようなアクセスキーの記号を付ける（macOS には付けない）。
fn label(text: &str, key: char) -> String {
    if cfg!(target_os = "windows") {
        format!("{text}(&{key})")
    } else {
        text.to_string()
    }
}

/// 「編集」の項目。メニューバーと右クリックメニューで、別々に作る。
fn edit_items() -> Vec<Box<dyn IsMenuItem>> {
    vec![
        Box::new(item(Command::Undo)),
        Box::new(item(Command::Redo)),
        Box::new(PredefinedMenuItem::separator()),
        Box::new(item(Command::Cut)),
        Box::new(item(Command::Copy)),
        Box::new(item(Command::Paste)),
        Box::new(PredefinedMenuItem::separator()),
        Box::new(item(Command::SelectAll)),
    ]
}

fn item(command: Command) -> MenuItem {
    let quit = format!("{APP_NAME} を終了");
    let about = format!("{APP_NAME} について");
    let (text, key) = match command {
        Command::NewTab => ("新しいタブ", 'T'),
        Command::Open => ("開く…", 'O'),
        Command::Save => ("保存", 'S'),
        Command::SaveAs => ("名前を付けて保存…", 'A'),
        Command::SetEncoding(encoding) | Command::Reopen(encoding) => {
            (encoding_name(encoding), ' ')
        }
        Command::SetEol(eol) => (eol_name(eol), ' '),
        Command::CloseTab => ("タブを閉じる", 'C'),
        Command::Quit => (
            if cfg!(target_os = "macos") {
                &quit
            } else {
                "終了"
            },
            'X',
        ),
        Command::Undo => ("元に戻す", 'U'),
        Command::Redo => ("やり直す", 'R'),
        Command::Cut => ("切り取り", 'T'),
        Command::Copy => ("コピー", 'C'),
        Command::Paste => ("貼り付け", 'P'),
        Command::SelectAll => ("すべて選択", 'A'),
        Command::Find => ("検索…", 'F'),
        Command::Replace => ("置換…", 'H'),
        Command::FindNext => ("次を検索", 'N'),
        Command::FindPrev => ("前を検索", 'V'),
        Command::ToggleCase => ("大文字と小文字を区別する", 'I'),
        Command::ToggleWrap => ("右端で折り返す", 'W'),
        Command::ZoomIn => ("拡大", 'I'),
        Command::ZoomOut => ("縮小", 'O'),
        Command::ZoomReset => ("既定のサイズに戻す", 'D'),
        Command::NextTab => ("次のタブ", 'N'),
        Command::PrevTab => ("前のタブ", 'P'),
        Command::About => (about.as_str(), 'A'),
    };
    // 文字コードと改行の名前には、アクセスキーの記号を付けない（同じ文字が多い）。
    let text = if key == ' ' {
        text.to_owned()
    } else {
        label(text, key)
    };
    MenuItem::with_id(command.id(), text, true, accelerator(command))
}

/// macOS の「Shitagaki について」に出す内容。OS 標準のパネルが、.app のアイコンと一緒に出す。
fn about_metadata() -> muda::AboutMetadata {
    muda::AboutMetadata {
        name: Some(APP_NAME.to_owned()),
        version: Some(crate::VERSION.to_owned()),
        // バージョンの後ろの括弧書き（ビルド番号）。空にすると出さない（指定しないと Info.plist の CFBundleVersion を出し、バージョンが 2 度並ぶ）。
        short_version: Some(String::new()),
        copyright: Some(crate::COPYRIGHT.to_owned()),
        ..Default::default()
    }
}

/// 項目に表示するショートカット（docs/SPEC.md「ショートカット」）。
fn accelerator(command: Command) -> Option<Accelerator> {
    let shift = Modifiers::SHIFT;
    let (modifiers, code) = match command {
        Command::NewTab => (CMD_OR_CTRL, Code::KeyN),
        Command::Open => (CMD_OR_CTRL, Code::KeyO),
        Command::Save => (CMD_OR_CTRL, Code::KeyS),
        Command::SaveAs => (CMD_OR_CTRL | shift, Code::KeyS),
        Command::CloseTab => (CMD_OR_CTRL, Code::KeyW),
        // Windows の終了は Alt+F4（OS が受け持つ）。
        Command::Quit if cfg!(target_os = "macos") => (CMD_OR_CTRL, Code::KeyQ),
        Command::Undo => (CMD_OR_CTRL, Code::KeyZ),
        Command::Redo if cfg!(target_os = "macos") => (CMD_OR_CTRL | shift, Code::KeyZ),
        Command::Redo => (CMD_OR_CTRL, Code::KeyY),
        Command::Cut => (CMD_OR_CTRL, Code::KeyX),
        Command::Copy => (CMD_OR_CTRL, Code::KeyC),
        Command::Paste => (CMD_OR_CTRL, Code::KeyV),
        Command::SelectAll => (CMD_OR_CTRL, Code::KeyA),
        Command::Find => (CMD_OR_CTRL, Code::KeyF),
        // macOS の Cmd+H は「隠す」。置換は、macOS のアプリの慣習の Cmd+Option+F（D37）。
        Command::Replace if cfg!(target_os = "macos") => (CMD_OR_CTRL | Modifiers::ALT, Code::KeyF),
        Command::Replace => (Modifiers::CONTROL, Code::KeyH),
        Command::FindNext if cfg!(target_os = "macos") => (CMD_OR_CTRL, Code::KeyG),
        Command::FindNext => (Modifiers::empty(), Code::F3),
        Command::FindPrev if cfg!(target_os = "macos") => (CMD_OR_CTRL | shift, Code::KeyG),
        Command::FindPrev => (shift, Code::F3),
        Command::ZoomIn => (CMD_OR_CTRL, Code::Equal),
        Command::ZoomOut => (CMD_OR_CTRL, Code::Minus),
        Command::ZoomReset => (CMD_OR_CTRL, Code::Digit0),
        // macOS ではメニューに付けない。付けるとメニューが IME より先に Ctrl+Tab を受け取り、
        // 変換中でもタブが切り替わる（変換中は IME に任せる。D19）。Windows では表示だけ。
        Command::NextTab if cfg!(target_os = "windows") => (Modifiers::CONTROL, Code::Tab),
        Command::PrevTab if cfg!(target_os = "windows") => (Modifiers::CONTROL | shift, Code::Tab),
        _ => return None,
    };
    Some(Accelerator::new(modifiers, code))
}

/// 文字コードの表示名（メニューと通知）。
pub fn encoding_name(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf8 => "UTF-8",
        Encoding::Utf8Bom => "UTF-8（BOM 付き）",
        Encoding::Utf16Le => "UTF-16 LE",
        Encoding::Utf16Be => "UTF-16 BE",
        Encoding::ShiftJis => "Shift_JIS",
        Encoding::EucJp => "EUC-JP",
    }
}

/// 改行の表示名。
pub fn eol_name(eol: Eol) -> &'static str {
    match eol {
        Eol::Lf => "LF",
        Eol::Crlf => "CRLF",
    }
}

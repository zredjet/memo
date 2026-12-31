// ツールキットを使わず、ウィンドウの内容をすべて自前で描く。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "bench")]
mod bench;
mod command;
mod doc;
mod files;
mod findbar;
mod input;
mod layout;
// Finder と Dock から開くファイルを受け取る（D39）。macOS だけの仕組み。
#[cfg(target_os = "macos")]
mod macos;
// Windows のリソースファイルを書く処理（build.rs が使う）。テストをここで走らせる。
mod menu;
mod paint;
mod render;
mod saving;
mod scrollbar;
mod statusbar;
mod store;
mod tab;
mod tabbar;
mod theme;
#[cfg(test)]
#[path = "../build/winres.rs"]
mod winres;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use cosmic_text::{Attrs, FontSystem, SwashCache};
use memo_core::instance::{self, Instance};
use memo_core::paths::APP_NAME;
use memo_core::select::ClickCounter;
use memo_core::session::{Encoding, SessionDir, Source, WindowRecord};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use command::Command;
use doc::{Doc, Position};
use findbar::{FindBar, Focus};
use layout::{Hover, Layout};
use scrollbar::Scrollbar;
use store::Store;
use tab::Tab;
use tabbar::{Marks, Strip};
use theme::Theme;

/// アプリのバージョン（Cargo.toml のワークスペースのバージョン）。「Shitagaki について」に出す。
/// .app の Info.plist（`scripts/make-app.sh`）と exe のバージョン情報（`build.rs`）も、同じバージョンから作る。
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 著作権の表示（LICENSE と同じ）。Info.plist と `build.rs` にも同じ文がある。
const COPYRIGHT: &str = "Copyright (c) 2026 zredjet";

/// Windows: タイトルバーとタスクバーのアイコンを、exe のリソースのアイコン（`build.rs` が入れる。D43）から、
/// 画面の倍率に合う大きさで読んで付ける。winit はウィンドウにアイコンを付けないので、付けないと OS の既定の絵になる。
/// macOS は .app のアイコンを OS が使うので要らない。
#[cfg(target_os = "windows")]
fn set_window_icons(window: &Window) {
    use winit::dpi::PhysicalSize;
    use winit::platform::windows::{IconExtWindows, WindowExtWindows};
    use winit::window::Icon;

    /// `build.rs` の `ICON_ID`。
    const ICON_ID: u16 = 1;
    let scale = window.scale_factor();
    let load = |logical: f64| {
        let side = (logical * scale).round() as u32;
        Icon::from_resource(ICON_ID, Some(PhysicalSize::new(side, side)))
    };
    // 小さいアイコン（タイトルバー）は 16、大きいアイコン（タスクバー、Alt+Tab）は 32 の論理ピクセル。
    match (load(16.0), load(32.0)) {
        (Ok(small), Ok(large)) => {
            window.set_window_icon(Some(small));
            window.set_taskbar_icon(Some(large));
        }
        (Err(error), _) | (_, Err(error)) => eprintln!("アイコンを読めません: {error}"),
    }
}

/// 既定のウィンドウの大きさ（論理ピクセル）。計測もこの大きさで行う（docs/SPEC.md「性能の目標」）。
const DEFAULT_WIDTH: f64 = 900.0;
const DEFAULT_HEIGHT: f64 = 600.0;
const MIN_WIDTH: f64 = 320.0;
const MIN_HEIGHT: f64 = 200.0;

/// イベントループに、ウィンドウのイベント以外で届くもの。
enum UserEvent {
    /// メニューの項目が選ばれた（`menu::AppMenu`）。
    Menu(muda::MenuId),
    /// I/O ワーカーが結果を送った（`store::Store`）。
    Io,
    /// 2 つ目の起動（`memo_core::instance`）か、macOS の Finder や Dock（`macos`）が、ファイルを開くよう依頼してきた。
    /// 空ならウィンドウを前に出すだけ。
    Open(Vec<PathBuf>),
}

struct App {
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    /// OS 標準のメニュー。ウィンドウを作ったときに作る。
    menu: Option<menu::AppMenu>,
    fonts: FontSystem,
    swash: SwashCache,
    theme: &'static Theme,
    /// 文字の属性（書体）。起動時に 1 度決める。
    attrs: Attrs<'static>,
    hover: Hover,
    tabs: Vec<Tab>,
    active: usize,
    /// タブバーの横のスクロール量（物理ピクセル。`tabbar::Strip`）。
    tab_scroll: i32,
    untitled_seq: u32,
    /// タブをアクティブにした回数。`Tab::used` に入れる。
    use_tick: u64,
    modifiers: ModifiersState,
    pointer: (f32, f32),
    /// 本文か検索バーの入力欄の上でボタンを押したまま（ドラッグで選択範囲を伸ばす）。押した先。
    drag: Option<Focus>,
    /// スクロールバーのつまみをつかんでいる。値は、つかんだ位置とつまみの上端との差（物理ピクセル）。
    thumb_grab: Option<i32>,
    /// 右端で折り返すか。すべてのタブで共通。
    wrap: bool,
    /// 本文の拡大率（百分率）。すべてのタブで共通。
    zoom: u16,
    /// IME で変換中の文字列。本文には入れず、カーソル位置に重ねて描く。
    preedit: String,
    marks: Marks,
    /// 検索バー（入力欄、検索の条件、キーボードの入力先）。
    find: FindBar,
    /// ステータスバーの文字の整形結果。
    status: statusbar::StatusBar,
    /// 編集領域での連続したクリックの数え方（ダブルクリック、トリプルクリック）。
    clicks: ClickCounter,
    /// 初めて使うときに作る（`App::clipboard`）。
    clipboard: Option<arboard::Clipboard>,
    /// セッションの保存先と I/O ワーカー。保存先が見つからなければ `None`（自動保存も復元もしない）。
    store: Option<Store>,
    /// 最大化していないときのウィンドウの位置と大きさ。起動時はセッションから読んだもの。
    window_geometry: Option<WindowRecord>,
    /// 描き終えた後で通知すること（起動時の復元で見つけた問題、本文を読んだときの文字コードの問題）。`about_to_wait` で出す。
    notices: Vec<String>,
    /// 「終了」を選んだ。イベントを 1 つ処理し終えたら、書き込んでからイベントループを止める。
    quit_requested: bool,
    /// 終了の書き込みを済ませた。
    shut_down: bool,
    /// 起動した時刻。入力をまとめるかどうかと、自動保存の期限を、ここからの経過時間で決める。
    started: Instant,
    /// 開発用: `MEMO_BACKGROUND=1` で起動した。ファイルを開くよう依頼されても、ウィンドウを前に出さない（`main` の同じ指定を参照）。
    background: bool,
    #[cfg(feature = "bench")]
    bench_keys: Option<usize>,
    #[cfg(feature = "bench")]
    bench_scroll: Option<bench::Scroll>,
}

impl App {
    /// 前回のタブを戻し（本文はまだ読まない）、引数のファイルを追加する。
    fn new(paths: Vec<PathBuf>, store: Option<Store>) -> Self {
        let fonts = FontSystem::new();
        let attrs = theme::attrs(theme::pick_family(&fonts));
        let mut app = Self {
            window: None,
            surface: None,
            menu: None,
            fonts,
            swash: SwashCache::new(),
            theme: &theme::LIGHT,
            attrs,
            hover: Hover::None,
            tabs: Vec::new(),
            active: 0,
            tab_scroll: 0,
            untitled_seq: 0,
            use_tick: 0,
            modifiers: ModifiersState::empty(),
            // ウィンドウの外。マウスが入ってくるまで、どのタブにも乗っていない扱いにする。
            pointer: (-1.0, -1.0),
            drag: None,
            thumb_grab: None,
            wrap: true,
            zoom: layout::ZOOM_DEFAULT,
            preedit: String::new(),
            marks: Marks::default(),
            find: FindBar::new(),
            status: statusbar::StatusBar::default(),
            clicks: ClickCounter::default(),
            clipboard: None,
            store,
            window_geometry: None,
            notices: Vec::new(),
            quit_requested: false,
            shut_down: false,
            started: Instant::now(),
            background: std::env::var_os("MEMO_BACKGROUND").is_some(),
            #[cfg(feature = "bench")]
            bench_keys: bench::requested_keys(),
            #[cfg(feature = "bench")]
            bench_scroll: bench::requested_scroll(),
        };
        app.restore();
        #[cfg(feature = "bench")]
        if let Some(zoom) = bench::requested_zoom() {
            app.zoom = zoom;
        }
        if let Some(index) = app.open_paths(paths) {
            app.active = index;
        }
        if app.tabs.is_empty() {
            app.push_untitled();
            app.active = 0;
        }
        app.mark_used(app.active);
        app
    }

    /// session.json とバックアップから、前回のタブを戻す（`SessionDir::restore`）。
    fn restore(&mut self) {
        let Some(store) = &self.store else { return };
        let restored = store.dir.restore();
        if let Some(view) = restored.view {
            self.wrap = view.wrap;
            if layout::ZOOM_STEPS.contains(&view.zoom) {
                self.zoom = view.zoom;
            }
        }
        self.window_geometry = restored.window;
        for restored_tab in restored.tabs {
            let mut record = restored_tab.record;
            if record.id.is_empty() {
                record.id = self.new_id();
            }
            let title = match &record.path {
                Some(path) => file_title(path),
                None => record.title.clone(),
            };
            if restored_tab.backup_missing {
                let name = if title.is_empty() { "無題" } else { &title };
                self.notices.push(format!(
                    "「{name}」の未保存の変更が見つかりませんでした。{}",
                    if record.path.is_some() {
                        "ファイルの内容で開きます。"
                    } else {
                        "空のタブで開きます。"
                    }
                ));
            }
            self.tabs
                .push(Tab::restored(record, restored_tab.source, title));
        }
        self.active = restored.active;
        // 無題のタブの番号は、戻したものの続きから付ける。名前の無いもの（バックアップだけから戻したタブ）にも付ける。
        self.untitled_seq = self
            .tabs
            .iter()
            .filter_map(|tab| tab.title.strip_prefix("無題 ")?.parse().ok())
            .max()
            .unwrap_or(0);
        for index in 0..self.tabs.len() {
            if self.tabs[index].path.is_none() && self.tabs[index].title.is_empty() {
                self.tabs[index].title = self.next_untitled_title();
            }
        }
    }

    /// ファイルをタブで開く。すでに開いているファイルは、新しく開かずにそのタブを使う。
    /// 最後に開いた（または見つけた）タブの位置を返す。本文は、アクティブになったときに読む。
    fn open_paths(&mut self, paths: Vec<PathBuf>) -> Option<usize> {
        // タブが、何も書いていない無題のタブ 1 枚だけなら、開いたファイルのタブに置き換える（D40）。
        // 起動したときや、最後のタブを閉じたときにできる空のタブを残さない（引数で開いて起動したときと同じになる）。
        let replace_blank = self.tabs.len() == 1 && self.tabs[0].is_blank();
        let mut last = None;
        for path in paths {
            // 相対パスのまま覚えると、次の起動で作業ディレクトリが変わったときに別のファイルを指す。
            let path = std::path::absolute(&path).unwrap_or(path);
            if let Some(index) = self
                .tabs
                .iter()
                .position(|tab| tab.path.as_ref() == Some(&path))
            {
                last = Some(index);
                continue;
            }
            if !self.confirm_large(&path) {
                continue;
            }
            let id = self.new_id();
            self.tabs.push(Tab::new(id, file_title(&path), Some(path)));
            last = Some(self.tabs.len() - 1);
        }
        if let Some(index) = last.filter(|&index| replace_blank && index > 0) {
            // 空のタブにはバックアップが無いので、消すものは無い。次に書く session.json から外れる。
            self.tabs.remove(0);
            // 取り除いたタブに触れないよう、アクティブなタブを先に合わせる（呼び出し元が続けて `activate` を呼ぶ）。
            self.active = index - 1;
            return Some(index - 1);
        }
        last
    }

    fn new_id(&self) -> String {
        store::new_id(|id| {
            self.tabs.iter().any(|tab| tab.id == id)
                || self
                    .store
                    .as_ref()
                    .is_some_and(|store| store.dir.backup_file(id).exists())
        })
    }

    fn next_untitled_title(&mut self) -> String {
        self.untitled_seq += 1;
        format!("無題 {}", self.untitled_seq)
    }

    fn push_untitled(&mut self) {
        let title = self.next_untitled_title();
        let id = self.new_id();
        self.tabs.push(Tab::new(id, title, None));
    }

    fn mark_used(&mut self, index: usize) {
        self.use_tick += 1;
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.used = self.use_tick;
        }
    }

    fn layout(&self) -> Option<Layout> {
        let window = self.window.as_ref()?;
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        Some(Layout {
            scale: window.scale_factor() as f32,
            width: size.width as i32,
            height: size.height as i32,
            find_rows: self.find.rows(),
        })
    }

    /// 画面の倍率。ウィンドウを作る前は 1。
    fn scale(&self) -> f32 {
        self.window
            .as_ref()
            .map_or(1.0, |window| window.scale_factor() as f32)
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// アクティブなタブの本文を（まだメモリに無ければ）読み、表示領域に合わせる。
    fn prepare_active(&mut self) {
        let Some(layout) = self.layout() else { return };
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let (metrics, area, wrap) = (layout.text_metrics(self.zoom), layout.editor(), self.wrap);
        if let Some(doc) = &mut tab.doc {
            doc.set_view(&mut self.fonts, metrics, area, wrap);
            return;
        }
        // 読んだ後に通知すること（文字コードの判定に自信が無い、読めないバイトがあった、読めなかった）。
        let mut notice = None;
        let lines = match &tab.source {
            Source::File(path) => match files::open_text(path, &self.attrs, tab.load_encoding) {
                Ok(opened) => {
                    notice = App::notice_for(&tab.title, &opened);
                    tab.encoding = opened.encoding;
                    tab.saved_encoding = opened.encoding;
                    tab.load_encoding = Some(opened.encoding);
                    // 改行の無いファイルは、今の設定（新しいファイルなら OS の標準）のまま。
                    if let Some(eol) = opened.eol {
                        tab.eol = eol;
                    }
                    tab.saved_eol = tab.eol;
                    tab.lossy = opened.lossy;
                    tab.file_stamp = Some(opened.stamp);
                    opened.lines
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // まだ無いファイル（引数で新しい名前を渡した）は、空の本文で開く。保存すると作る。
                    // 前に読んだファイルが消えていたら、そのことを通知する（docs/SPEC.md F9）。
                    if tab.file_stamp.is_some() && !tab.missing {
                        tab.missing = true;
                        notice = Some(format!(
                            "「{}」のファイルが見つかりません（移動したか、消されたようです）。\n{}",
                            tab.title,
                            path.display()
                        ));
                    }
                    tab.file_stamp = None;
                    doc::empty_lines(&self.attrs)
                }
                Err(error) => {
                    // 空の本文で開くと、保存したときにファイルを空で上書きしてしまう。開かずに通知する。
                    eprintln!("{}: {error}", path.display());
                    if !tab.load_failed {
                        tab.load_failed = true;
                        let message = format!(
                            "「{}」を読めません。\n{}\n{error}",
                            tab.title,
                            path.display()
                        );
                        self.alert(&message);
                    }
                    return;
                }
            },
            Source::Backup => {
                let Some(store) = &self.store else { return };
                let path = store.dir.backup_file(&tab.id);
                // バックアップは、いつも UTF-8（このアプリが書いたもの）。
                let read = std::fs::File::open(&path)
                    .and_then(|file| doc::read_lines(file, &self.attrs, Encoding::Utf8));
                match read {
                    Ok((lines, _)) => lines,
                    Err(error) => {
                        // 空の本文で開くと、次の自動保存でバックアップを空で上書きしてしまう。開かずに通知する。
                        eprintln!("{}: {error}", path.display());
                        if !tab.load_failed {
                            tab.load_failed = true;
                            let message = format!(
                                "「{}」の未保存の変更を読めません。\n{}\n{error}",
                                tab.title,
                                path.display()
                            );
                            self.alert(&message);
                        }
                        return;
                    }
                }
            }
            Source::Empty => doc::empty_lines(&self.attrs),
        };
        let mut doc = Doc::new(&mut self.fonts, lines, metrics, area, wrap);
        if tab.source == Source::Backup {
            doc.forget_clean();
        }
        if tab.position != Position::default() {
            let mut position = tab.position;
            position.scroll_offset *= layout.scale;
            doc.set_position(&mut self.fonts, position);
        }
        if tab.missing {
            // 元のファイルが無い。本文はこのタブにしか無いので、未保存として扱う（バックアップへ書く）。
            doc.forget_clean();
        }
        tab.dirty = tab.is_dirty(&doc);
        tab.label = None;
        tab.load_failed = false;
        tab.doc = Some(doc);
        if let Some(notice) = notice {
            // 本文を描いてから通知する（`about_to_wait`）。起動直後に、何も描いていないウィンドウの上に出さない。
            self.notices.push(notice);
        }
    }

    fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if index != self.active {
            // 離れるタブの未保存の編集を、期限を待たずにバックアップへ書き始める（docs/SPEC.md F3）。
            // 書き終わるのは待たない（1MB で約 27ms。fsync が大半）。本文はメモリに残るので失われない。
            // 本文を解放するときは、書き終わるまで待つ（`App::release_doc`）。
            self.write_now(self.active);
            if let Some(doc) = self.tabs[self.active].doc.as_mut() {
                doc.drop_layout();
            }
            // 検索バーの通知（見つからない、置換した件数）は、離れるタブのこと。
            self.find.message = None;
        }
        self.active = index;
        self.mark_used(index);
        self.preedit.clear();
        self.clicks.reset();
        if let Some(layout) = self.layout() {
            self.tab_scroll = self.strip(layout).scroll_to_show(index);
        }
        self.prepare_active();
        self.check_external();
        self.enforce_text_limit();
        self.save_session();
        self.sync_menu();
        self.refresh_hover();
        self.request_redraw();
    }

    /// マウスの位置から `hover` を再計算する。変わったら再描画する。
    fn refresh_hover(&mut self) {
        let (x, y) = self.pointer;
        let hover = match self.layout() {
            Some(layout) if y < layout.bar_height() as f32 => self.strip(layout).hover(x, y),
            Some(layout) if layout.find_bar().is_some_and(|bar| bar.contains(x, y)) => {
                // 入力欄の上では、地の色を変えない。
                match findbar::Geometry::new(&layout).and_then(|geometry| geometry.hit(x, y)) {
                    Some(findbar::Part::FindField | findbar::Part::ReplaceField) | None => {
                        Hover::None
                    }
                    Some(part) => Hover::Find(part),
                }
            }
            Some(layout) => match self.scrollbar(&layout) {
                Some(bar) if bar.thumb.contains(x, y) => Hover::Thumb,
                _ => Hover::None,
            },
            None => Hover::None,
        };
        if hover != self.hover {
            self.hover = hover;
            self.request_redraw();
        }
    }

    fn new_tab(&mut self) {
        self.push_untitled();
        self.activate(self.tabs.len() - 1);
    }

    /// タブを閉じる。未保存の変更があれば、先に確認する。
    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.tabs[index].dirty && !self.confirm_close(index) {
            return;
        }
        let closed = self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.push_untitled();
        }
        let next = if index < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        // 取り除いた後なので、古い位置のタブに drop_layout を掛けないよう先に合わせる。
        self.active = next;
        // session.json からタブを外してから、バックアップを消す（この順序。docs/ARCHITECTURE.md「書き込みの順序」）。
        // activate が session.json を書く。
        self.activate(next);
        self.send(store::Job::RemoveBackup(closed.id));
    }

    /// 未保存の変更があるタブを閉じる前に、保存するかを聞く（docs/SPEC.md F4、D32）。閉じてよければ真。
    /// 閉じるタブが見えるように、先にそのタブをアクティブにする（保存はアクティブなタブに対して行う）。
    fn confirm_close(&mut self, index: usize) -> bool {
        if index != self.active {
            self.activate(index);
        }
        // 聞く前に、閉じるタブを描く。
        self.redraw();
        let title = self.tabs[index].title.clone();
        let (save, discard) = ("保存".to_owned(), "保存しない".to_owned());
        let mut dialog = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title(APP_NAME)
            .set_description(format!(
                "「{title}」への変更を保存しますか？\n保存しないと、変更は失われます。"
            ))
            .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
                save.clone(),
                discard.clone(),
                "キャンセル".to_owned(),
            ));
        if let Some(window) = &self.window {
            dialog = dialog.set_parent(window.as_ref());
        }
        // Windows（MessageBoxW）では、ボタンの名前を変えられず「はい」「いいえ」「キャンセル」になる。
        match dialog.show() {
            rfd::MessageDialogResult::Yes => self.save_active(false),
            rfd::MessageDialogResult::No => true,
            rfd::MessageDialogResult::Custom(label) if label == save => self.save_active(false),
            rfd::MessageDialogResult::Custom(label) => label == discard,
            _ => false,
        }
    }

    /// 問題を通知する（OS 標準のメッセージダイアログ）。
    fn alert(&self, message: &str) {
        let mut dialog = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title(APP_NAME)
            .set_description(message);
        if let Some(window) = &self.window {
            dialog = dialog.set_parent(window.as_ref());
        }
        dialog.show();
    }

    /// 「Shitagaki について」（macOS 以外）。名前、バージョン、著作権、ライセンスの置き場所を出す。
    fn show_about(&self) {
        let mut dialog = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Info)
            .set_title(format!("{APP_NAME} について"))
            .set_description(format!(
                "{APP_NAME} {VERSION}\n{COPYRIGHT}\n\n\
                 ライセンスは、配布した zip の LICENSE、LICENSE-AIZOME、THIRD-PARTY-LICENSES.txt にあります。"
            ))
            .set_buttons(rfd::MessageButtons::Ok);
        if let Some(window) = &self.window {
            dialog = dialog.set_parent(window.as_ref());
        }
        dialog.show();
    }

    /// 今のタブの並び（横のスクロールを含む）。
    fn strip(&self, layout: Layout) -> Strip {
        Strip::new(layout, self.tabs.len(), self.tab_scroll)
    }

    /// アクティブなタブのスクロールバー。本文が全部見えていれば `None`。
    fn scrollbar(&self, layout: &Layout) -> Option<Scrollbar> {
        let doc = self.tabs.get(self.active)?.doc.as_ref()?;
        Scrollbar::new(layout, doc.scroll_lines())
    }

    /// 起動からの経過時間（ミリ秒）。
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// アクティブなタブの本文を操作する。本文が変わったら、未保存マークと自動保存を合わせる（`text_changed`）。
    /// `operation` の 3 つ目の引数は、起動からの経過時間（ミリ秒）。
    fn with_doc(&mut self, operation: impl FnOnce(&mut Doc, &mut FontSystem, u64)) {
        let now_ms = self.now_ms();
        let Some(doc) = self
            .tabs
            .get_mut(self.active)
            .and_then(|tab| tab.doc.as_mut())
        else {
            return;
        };
        let before = doc.revision();
        operation(doc, &mut self.fonts, now_ms);
        if doc.revision() != before {
            self.text_changed(self.active, now_ms);
        }
        self.request_redraw();
    }

    /// 文字を入れる（キー、IME の確定）。入力先が検索バーの入力欄なら、改行から後ろは入れない。
    fn insert_text(&mut self, text: &str) {
        let text = if self.find.focus == Focus::Editor {
            text
        } else {
            findbar::single_line(text)
        };
        if text.is_empty() {
            return;
        }
        self.with_focused(|doc, fonts, now_ms| doc.type_text(fonts, text, now_ms));
    }

    fn on_resize(&mut self) {
        for tab in &mut self.tabs {
            tab.label = None;
        }
        self.marks.clear();
        self.find.clear_labels();
        self.status.clear();
        self.prepare_active();
        self.prepare_fields();
        self.request_redraw();
    }

    /// 2 つ目の起動から依頼されたファイルを開き、ウィンドウを前に出す。
    fn on_open_request(&mut self, paths: Vec<PathBuf>) {
        if let Some(index) = self.open_paths(paths) {
            self.activate(index);
        }
        if let Some(window) = &self.window
            && !self.background
        {
            window.set_minimized(false);
            window.focus_window();
        }
    }

    /// 書き込んでから、イベントループを止める。ダイアログは出さない（docs/SPEC.md F4）。
    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        if !self.shut_down {
            self.flush(None);
            self.shut_down = true;
        }
        event_loop.exit();
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (attributes, position) = self.window_attributes(event_loop);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Rc::new(window),
            Err(error) => {
                eprintln!("ウィンドウを作れません: {error}");
                event_loop.exit();
                return;
            }
        };
        if let Some(position) = position {
            window.set_outer_position(position);
            window.set_visible(true);
        }
        window.set_ime_allowed(true);
        #[cfg(target_os = "windows")]
        set_window_icons(&window);

        let surface = softbuffer::Context::new(window.clone())
            .and_then(|context| softbuffer::Surface::new(&context, window.clone()));
        match surface {
            Ok(surface) => self.surface = Some(surface),
            Err(error) => {
                eprintln!("描画先を用意できません: {error}");
                event_loop.exit();
                return;
            }
        }
        self.theme = theme::for_window(&window);
        let menu = menu::AppMenu::new(self.wrap, self.find.case_sensitive);
        menu.attach(&window);
        self.menu = Some(menu);
        self.window = Some(window);
        self.prepare_active();
        self.sync_menu();
        // 戻したタブ、新しく付けた ID、引数で開いたファイルを、すぐに session.json へ書く。
        self.save_session();
        self.request_redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.shutdown(event_loop),
            // ほかのアプリへ移った。未保存の編集をすぐに書く（docs/SPEC.md F3）。
            WindowEvent::Focused(false) => self.flush(None),
            // 戻ってきた。ほかのアプリでファイルが変えられていないかを確認する（docs/SPEC.md F9）。
            WindowEvent::Focused(true) => self.check_external(),
            // ウィンドウへのドラッグ＆ドロップ（docs/SPEC.md F2）。複数のファイルは 1 つずつ届く。
            WindowEvent::DroppedFile(path) => {
                if let Some(index) = self.open_paths(vec![path]) {
                    self.activate(index);
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                #[cfg(feature = "bench")]
                if let Some(keys) = self.bench_keys.take() {
                    bench::run(self, keys);
                    self.shutdown(event_loop);
                }
                #[cfg(feature = "bench")]
                if let Some(mut scroll) = self.bench_scroll.take()
                    && bench::scroll_step(self, &mut scroll)
                {
                    self.bench_scroll = Some(scroll);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.on_resize(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::ThemeChanged(_) => {
                if let Some(window) = &self.window {
                    self.theme = theme::for_window(window);
                }
                self.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = (position.x as f32, position.y as f32);
                if self.thumb_grab.is_some() {
                    self.on_thumb_drag();
                } else if self.drag.is_some() {
                    self.on_drag();
                } else {
                    self.refresh_hover();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                // ウィンドウの外。どのタブにも乗っていない位置にしておく。
                self.pointer = (-1.0, -1.0);
                self.refresh_hover();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => self.on_press(),
                ElementState::Released => {
                    self.drag = None;
                    if self.thumb_grab.take().is_some() {
                        self.refresh_hover();
                        self.request_redraw();
                    }
                }
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => self.on_context_menu(),
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.on_key(event);
            }
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                self.preedit = text;
                self.request_redraw();
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.preedit.clear();
                self.insert_text(&text);
            }
            _ => {}
        }
        self.exit_if_requested(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Menu(id) => {
                if let Some(command) = Command::from_id(id.as_ref()) {
                    self.run(command);
                }
            }
            UserEvent::Io => self.receive_io(),
            UserEvent::Open(paths) => self.on_open_request(paths),
        }
        self.exit_if_requested(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.shut_down {
            return;
        }
        // 通知することがあれば、描き終えたここで出す（起動時の復元、本文を読んだとき）。
        for notice in std::mem::take(&mut self.notices) {
            self.alert(&notice);
        }
        self.write_due_backups();
        self.schedule(event_loop);
    }

    /// OS から終了を求められたとき（macOS のログアウトなど）もここに来る。
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if !self.shut_down {
            self.flush(None);
            self.shut_down = true;
        }
    }
}

impl App {
    fn exit_if_requested(&mut self, event_loop: &ActiveEventLoop) {
        if self.quit_requested {
            self.shutdown(event_loop);
        }
    }

    /// 前回のウィンドウの位置と大きさ。画面の外になる位置は使わず、画面より大きくしない。
    ///
    /// 位置は、ウィンドウを作った後に `set_outer_position` で置く（返す値の 2 つ目）。`with_position` は macOS では
    /// 内容の左上、Windows では枠の左上を指し、保存した `outer_position`（どちらも枠の左上）と合わないため。
    /// 置き直すまで見せないよう、そのときは見えない状態で作る。
    fn window_attributes(
        &self,
        event_loop: &ActiveEventLoop,
    ) -> (
        winit::window::WindowAttributes,
        Option<PhysicalPosition<i32>>,
    ) {
        let mut attributes = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT));
        let Some(geometry) = self.window_geometry else {
            return (attributes, None);
        };
        // 左上の少し内側（タイトルバー）が、どれかの画面に入っていること。
        let probe = (geometry.x + 40, geometry.y + 16);
        let monitor = event_loop.available_monitors().find(|monitor| {
            let (origin, size) = (monitor.position(), monitor.size());
            (origin.x..origin.x + size.width as i32).contains(&probe.0)
                && (origin.y..origin.y + size.height as i32).contains(&probe.1)
        });
        let screen = monitor
            .clone()
            .or_else(|| event_loop.primary_monitor())
            .map(|monitor| monitor.size().to_logical::<f64>(monitor.scale_factor()));
        let (mut width, mut height) = (f64::from(geometry.width), f64::from(geometry.height));
        if let Some(screen) = screen {
            width = width.min(screen.width);
            height = height.min(screen.height);
        }
        attributes = attributes.with_inner_size(LogicalSize::new(
            width.max(MIN_WIDTH),
            height.max(MIN_HEIGHT),
        ));
        let position = monitor
            .is_some()
            .then(|| PhysicalPosition::new(geometry.x, geometry.y));
        if position.is_some() {
            attributes = attributes.with_visible(false);
        }
        (attributes.with_maximized(geometry.maximized), position)
    }
}

/// タブに出すファイルの名前。
pub(crate) fn file_title(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

thread_local! {
    /// パニックフックから本文を書くための、App の場所。UI スレッドでだけ持つ（`main`）。
    static RESCUE: Cell<*const App> = const { Cell::new(std::ptr::null()) };
}

/// パニックしたら、まだバックアップに入っていない本文を書く（`App::rescue`）。
///
/// `panic = "abort"` なので、パニックの後に App を安全に触る方法は無い。フックの中で、イベントループが持っている App を
/// 生のポインタから読む。パニックした処理の途中の本文は壊れているかもしれないので、今あるバックアップは上書きせず、
/// 新しい ID のファイルに書く（`App::rescue`）。UI スレッド以外（I/O ワーカーなど）のパニックでは何もしない。
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let app = RESCUE.with(|cell| cell.replace(std::ptr::null()));
        if !app.is_null() {
            // SAFETY: `main` が `run_app` の間だけ置くポインタで、App はその間 `main` のスタックにある。
            // 同じスレッドのパニックの途中なので、ほかに App を書き換えているものは無い（パニックした処理は止まっている）。
            unsafe { (*app).rescue() };
        }
    }));
}

/// セッションの保存先。計測モードでは、指定が無ければ使い捨てのディレクトリにする（普段のセッションに触れない）。
fn session_root() -> Option<PathBuf> {
    #[cfg(feature = "bench")]
    if std::env::var_os(memo_core::paths::SESSION_DIR_ENV).is_none() {
        return Some(std::env::temp_dir().join(format!("memo-bench-{}", std::process::id())));
    }
    memo_core::paths::session_root()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    // 同じ保存先で動いているものがあれば、ファイルを渡して終わる（docs/DECISIONS.md D28）。
    let root = session_root();
    let mut primary = None;
    if let Some(root) = &root {
        match instance::acquire(root) {
            Ok(Instance::Primary(instance)) => primary = Some(instance),
            Ok(Instance::Secondary) => {
                return instance::forward(root, &paths).map_err(|error| {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title(APP_NAME)
                        .set_description(format!(
                            "{APP_NAME} はすでに起動していますが、ファイルを渡せませんでした。\n{error}"
                        ))
                        .show();
                    error.into()
                });
            }
            Err(error) => eprintln!("{}: {error}", root.display()),
        }
    }

    let mut builder = EventLoop::<UserEvent>::with_user_event();
    // 開発用: `MEMO_BACKGROUND=1` を付けて起動すると、起動したときに前に出ない（ほかのアプリで作業している人の入力を奪わずに、
    // 画面操作ツールで確認するため）。macOS だけ（winit の起動時の前面化を切る。Windows には同じ指定が無い）。
    // ファイルを開くよう依頼されたときに前に出さないのは、どの OS でも（`App::background`）。
    #[cfg(target_os = "macos")]
    if std::env::var_os("MEMO_BACKGROUND").is_some() {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        builder.with_activate_ignoring_other_apps(false);
    }
    let event_loop = builder.build()?;
    // メニューの項目は、muda が OS から受け取ってここへ渡す。イベントループへ送り、App::user_event で処理する。
    let proxy = event_loop.create_proxy();
    muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
        let _ = proxy.send_event(UserEvent::Menu(event.id));
    }));
    // macOS の Finder の「このアプリケーションで開く」と Dock へのドロップは、引数ではなく OS からのイベントで届く（D39）。
    // 2 つ目の起動から届いたときと同じに扱う。
    #[cfg(target_os = "macos")]
    {
        let proxy = event_loop.create_proxy();
        if let Err(error) = macos::install(move |paths| {
            let _ = proxy.send_event(UserEvent::Open(paths));
        }) {
            eprintln!("Finder や Dock からファイルを受け取れません: {error}");
        }
    }

    // 保存先のロックを取れたときだけ、セッションを読み書きする。取れなければ、復元も自動保存もしない。
    let store = match (&root, &primary) {
        (Some(root), Some(primary)) => {
            let proxy = event_loop.create_proxy();
            if let Err(error) = primary.listen(move |paths| {
                let _ = proxy.send_event(UserEvent::Open(paths));
            }) {
                eprintln!("二重起動の受け付けを始められません: {error}");
            }
            let proxy = event_loop.create_proxy();
            match Store::start(SessionDir::new(root), move || {
                let _ = proxy.send_event(UserEvent::Io);
            }) {
                Ok(store) => Some(store),
                Err(error) => {
                    eprintln!("{}: {error}", root.display());
                    None
                }
            }
        }
        _ => None,
    };

    // 既定の ControlFlow::Wait で始める。自動保存を待つ間だけ WaitUntil にする（App::schedule）。
    let mut app = App::new(paths, store);
    install_panic_hook();
    RESCUE.with(|cell| cell.set(&app));
    let result = event_loop.run_app(&mut app);
    RESCUE.with(|cell| cell.set(std::ptr::null()));
    drop(app);
    drop(primary);
    #[cfg(feature = "bench")]
    if std::env::var_os(memo_core::paths::SESSION_DIR_ENV).is_none()
        && let Some(root) = &root
    {
        let _ = std::fs::remove_dir_all(root);
    }
    result?;
    Ok(())
}

// ツールキットを使わず、ウィンドウの中身をすべて自前で描く。
// セッション復元・自動保存・文字コード判定は未接続（docs/PLAN.md）。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "bench")]
mod bench;
mod command;
mod doc;
mod input;
mod layout;
mod menu;
mod paint;
mod render;
mod scrollbar;
mod tabbar;
mod theme;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use cosmic_text::{Attrs, FontSystem, SwashCache};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Ime, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use command::Command;
use doc::Doc;
use layout::{Hover, Layout};
use memo_core::select::ClickCounter;
use scrollbar::Scrollbar;
use tabbar::{Marks, Strip, Tab};
use theme::Theme;

/// イベントループに、ウィンドウのイベント以外で届くもの。
enum UserEvent {
    /// メニューの項目が選ばれた（`menu::AppMenu`）。
    Menu(muda::MenuId),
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
    modifiers: ModifiersState,
    pointer: (f32, f32),
    /// 本文の上でボタンを押したまま（ドラッグで選択範囲を伸ばす）。
    dragging: bool,
    /// スクロールバーのつまみをつかんでいる。値は、つかんだ位置とつまみの上端との差（物理ピクセル）。
    thumb_grab: Option<i32>,
    /// 右端で折り返すか。すべてのタブで共通。
    wrap: bool,
    /// 本文の拡大率（百分率）。すべてのタブで共通。
    zoom: u16,
    /// IME で変換中の文字列。本文には入れず、カーソル位置に重ねて描く。
    preedit: String,
    marks: Marks,
    /// 編集領域での連続したクリックの数え方（ダブルクリック、トリプルクリック）。
    clicks: ClickCounter,
    /// 初めて使うときに作る（`App::clipboard`）。
    clipboard: Option<arboard::Clipboard>,
    /// 「終了」を選んだ。イベントを 1 つ処理し終えたら、イベントループを止める。
    quit_requested: bool,
    /// 起動した時刻。入力をまとめるかどうかを、ここからの経過時間で決める（`memo_core::history`）。
    started: Instant,
    #[cfg(feature = "bench")]
    bench_keys: Option<usize>,
    #[cfg(feature = "bench")]
    bench_scroll: Option<bench::Scroll>,
}

impl App {
    fn new(paths: Vec<PathBuf>) -> Self {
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
            modifiers: ModifiersState::empty(),
            // ウィンドウの外。マウスが入ってくるまで、どのタブにも乗っていない扱いにする。
            pointer: (-1.0, -1.0),
            dragging: false,
            thumb_grab: None,
            wrap: true,
            zoom: layout::ZOOM_DEFAULT,
            preedit: String::new(),
            marks: Marks::default(),
            clicks: ClickCounter::default(),
            clipboard: None,
            quit_requested: false,
            started: Instant::now(),
            #[cfg(feature = "bench")]
            bench_keys: bench::requested_keys(),
            #[cfg(feature = "bench")]
            bench_scroll: bench::requested_scroll(),
        };
        #[cfg(feature = "bench")]
        if let Some(zoom) = bench::requested_zoom() {
            app.zoom = zoom;
        }
        for path in paths {
            let title = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            app.tabs.push(Tab::new(title, Some(path)));
        }
        if app.tabs.is_empty() {
            app.push_untitled();
        }
        app
    }

    fn push_untitled(&mut self) {
        self.untitled_seq += 1;
        let title = format!("無題 {}", self.untitled_seq);
        self.tabs.push(Tab::new(title, None));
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
        })
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// アクティブなタブの本文を（未読なら）読み、表示領域に合わせる。
    fn prepare_active(&mut self) {
        let Some(layout) = self.layout() else { return };
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let (metrics, area, wrap) = (layout.text_metrics(self.zoom), layout.editor(), self.wrap);
        match &mut tab.doc {
            Some(doc) => doc.set_view(&mut self.fonts, metrics, area, wrap),
            None => {
                // 検証用: UTF-8 として読む。文字コード判定と、読めないときの表示は M3。
                let lines = match tab.pending_path.take() {
                    Some(path) => {
                        let read = std::fs::File::open(&path).and_then(|file| {
                            doc::read_lines(std::io::BufReader::new(file), &self.attrs)
                        });
                        match read {
                            Ok((lines, summary)) => {
                                if summary.replaced_invalid {
                                    eprintln!(
                                        "{}: UTF-8 として読めないバイトを置き換えた",
                                        path.display()
                                    );
                                }
                                lines
                            }
                            Err(error) => {
                                eprintln!("{}: {error}", path.display());
                                doc::empty_lines(&self.attrs)
                            }
                        }
                    }
                    None => doc::empty_lines(&self.attrs),
                };
                tab.doc = Some(Doc::new(&mut self.fonts, lines, metrics, area, wrap));
            }
        }
    }

    fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if index != self.active
            && let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut())
        {
            doc.drop_layout();
        }
        self.active = index;
        self.preedit.clear();
        self.clicks.reset();
        if let Some(layout) = self.layout() {
            self.tab_scroll = self.strip(layout).scroll_to_show(index);
        }
        self.prepare_active();
        self.refresh_hover();
        self.request_redraw();
    }

    /// マウスの位置から `hover` を求め直す。変わったら描き直す。
    fn refresh_hover(&mut self) {
        let (x, y) = self.pointer;
        let hover = match self.layout() {
            Some(layout) if y < layout.bar_height() as f32 => self.strip(layout).hover(x, y),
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

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        // TODO(M2): 未保存の変更があるタブは確認してから閉じる。
        self.tabs.remove(index);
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
        self.activate(next);
    }

    /// アクティブなタブの本文を操作する。操作の後、未保存の印を本文の状態に合わせる。
    /// `operation` の 3 つ目の引数は、起動からの経過時間（ミリ秒）。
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

    fn with_doc(&mut self, operation: impl FnOnce(&mut Doc, &mut FontSystem, u64)) {
        let now_ms = self.now_ms();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let Some(doc) = tab.doc.as_mut() else { return };
        operation(doc, &mut self.fonts, now_ms);
        let dirty = !doc.is_clean();
        if dirty != tab.dirty {
            tab.dirty = dirty;
            tab.label = None;
        }
        self.request_redraw();
    }

    fn insert_text(&mut self, text: &str) {
        self.with_doc(|doc, fonts, now_ms| doc.type_text(fonts, text, now_ms));
    }

    fn on_resize(&mut self) {
        for tab in &mut self.tabs {
            tab.label = None;
        }
        self.marks.clear();
        self.prepare_active();
        self.request_redraw();
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("memo")
            .with_inner_size(LogicalSize::new(900.0, 600.0))
            .with_min_inner_size(LogicalSize::new(320.0, 200.0));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Rc::new(window),
            Err(error) => {
                eprintln!("ウィンドウを作れません: {error}");
                event_loop.exit();
                return;
            }
        };
        window.set_ime_allowed(true);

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
        let menu = menu::AppMenu::new(self.wrap);
        menu.attach(&window);
        self.menu = Some(menu);
        self.window = Some(window);
        self.prepare_active();
        self.request_redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                self.redraw();
                #[cfg(feature = "bench")]
                if let Some(keys) = self.bench_keys.take() {
                    bench::run(self, keys);
                    event_loop.exit();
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
                } else if self.dragging {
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
                    self.dragging = false;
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
        }
        self.exit_if_requested(event_loop);
    }
}

impl App {
    fn exit_if_requested(&mut self, event_loop: &ActiveEventLoop) {
        if self.quit_requested {
            // TODO(M2): 終了する前に、アクティブなタブのバックアップと session.json を書く。
            event_loop.exit();
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    // メニューの項目は、muda が OS から受け取ってここへ渡す。イベントループへ送り、App::user_event で処理する。
    let proxy = event_loop.create_proxy();
    muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
        let _ = proxy.send_event(UserEvent::Menu(event.id));
    }));
    // 既定の ControlFlow::Wait のまま使う。入力が無い間は何も動かさない。
    let mut app = App::new(paths);
    event_loop.run_app(&mut app)?;
    Ok(())
}

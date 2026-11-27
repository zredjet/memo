// M0 検証用の最小シェル。ツールキットを使わず、ウィンドウの中身をすべて自前で描く。
// セッション復元・自動保存・文字コード判定・クリップボード・メニューは未接続（docs/PLAN.md）。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "bench")]
mod bench;
mod doc;
mod paint;
mod theme;

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;

use cosmic_text::{
    Action, Attrs, Buffer, Color, FontSystem, Metrics, Motion, Shaping, SwashCache, Wrap,
};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use doc::{Doc, DocColors};
use paint::{Canvas, Rect};
use theme::Theme;

// タブの幅など、このアプリ固有の寸法（論理ピクセル）。色と共通の寸法は theme.rs にある。
const TAB_MAX_WIDTH: f32 = 180.0;
const TAB_MIN_WIDTH: f32 = 48.0;
const TAB_CLOSE_WIDTH: f32 = 28.0;
const NEW_TAB_WIDTH: f32 = 36.0;

/// グリフの画像のキャッシュに置く数の上限。超えたら空にする（docs/ARCHITECTURE.md「メモリ設計のルール」7）。
/// 実測（docs/M0-RESULTS.md）で 1 字あたり約 1KB（14px、倍率 2）。4,096 字で約 4MB。
/// 画面いっぱいに見える字の種類より十分多くし、空にした直後に毎回描き直すことにならないようにする。
const GLYPH_CACHE_LIMIT: usize = 4096;

/// マウスが乗っている場所。変わったときだけ描き直す。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hover {
    None,
    Tab(usize),
    Close(usize),
    NewTab,
}

struct Tab {
    title: String,
    dirty: bool,
    /// まだ読んでいないファイル。初めてアクティブになったときに読む（起動時に全タブを読まない）。
    pending_path: Option<PathBuf>,
    doc: Option<Doc>,
    /// タブ名の整形結果。タブ名か倍率が変わったら `None` に戻す。
    label: Option<Buffer>,
}

/// ウィンドウ内の配置。単位は物理ピクセル。
#[derive(Clone, Copy)]
struct Layout {
    scale: f32,
    width: i32,
    height: i32,
}

impl Layout {
    fn px(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    fn bar_height(&self) -> i32 {
        self.px(theme::TAB_BAR_HEIGHT)
    }

    fn editor(&self) -> Rect {
        let side = self.px(theme::SPACE_3);
        let top = self.bar_height() + self.px(theme::SPACE_2);
        Rect::new(
            side,
            top,
            (self.width - side * 2).max(1),
            (self.height - top).max(1),
        )
    }

    /// 座標がタブバーのどこに当たるか。
    fn hover(&self, x: f32, y: f32, count: usize) -> Hover {
        for index in 0..count {
            if self.tab_close(index, count).contains(x, y) {
                return Hover::Close(index);
            }
            if self.tab(index, count).contains(x, y) {
                return Hover::Tab(index);
            }
        }
        if self.new_tab(count).contains(x, y) {
            return Hover::NewTab;
        }
        Hover::None
    }

    // TODO(M1): タブが収まらないときの横スクロール。
    fn tab_width(&self, count: usize) -> i32 {
        let available = self.width - self.px(NEW_TAB_WIDTH);
        (available / count.max(1) as i32).clamp(self.px(TAB_MIN_WIDTH), self.px(TAB_MAX_WIDTH))
    }

    fn tab(&self, index: usize, count: usize) -> Rect {
        let width = self.tab_width(count);
        Rect::new(index as i32 * width, 0, width, self.bar_height())
    }

    fn tab_close(&self, index: usize, count: usize) -> Rect {
        let tab = self.tab(index, count);
        let width = self.px(TAB_CLOSE_WIDTH);
        Rect::new(tab.x + tab.w - width, tab.y, width, tab.h)
    }

    fn new_tab(&self, count: usize) -> Rect {
        let x = count as i32 * self.tab_width(count);
        Rect::new(x, 0, self.px(NEW_TAB_WIDTH), self.bar_height())
    }

    fn text_metrics(&self) -> Metrics {
        Metrics::new(
            theme::BODY_SIZE * self.scale,
            theme::BODY_LINE_HEIGHT * self.scale,
        )
    }

    fn label_metrics(&self) -> Metrics {
        Metrics::new(
            theme::LABEL_SIZE * self.scale,
            theme::LABEL_LINE_HEIGHT * self.scale,
        )
    }
}

struct App {
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    fonts: FontSystem,
    swash: SwashCache,
    theme: &'static Theme,
    /// 文字の属性（書体）。起動時に 1 度決める。
    attrs: Attrs<'static>,
    hover: Hover,
    tabs: Vec<Tab>,
    active: usize,
    untitled_seq: u32,
    modifiers: ModifiersState,
    pointer: (f32, f32),
    dragging: bool,
    /// IME で変換中の文字列。本文には入れず、カーソル位置に重ねて描く。
    preedit: String,
    close_label: Option<Buffer>,
    plus_label: Option<Buffer>,
    #[cfg(feature = "bench")]
    bench_keys: Option<usize>,
}

impl App {
    fn new(paths: Vec<PathBuf>) -> Self {
        let fonts = FontSystem::new();
        let attrs = theme::attrs(theme::pick_family(&fonts));
        let mut app = Self {
            window: None,
            surface: None,
            fonts,
            swash: SwashCache::new(),
            theme: &theme::LIGHT,
            attrs,
            hover: Hover::None,
            tabs: Vec::new(),
            active: 0,
            untitled_seq: 0,
            modifiers: ModifiersState::empty(),
            // ウィンドウの外。マウスが入ってくるまで、どのタブにも乗っていない扱いにする。
            pointer: (-1.0, -1.0),
            dragging: false,
            preedit: String::new(),
            close_label: None,
            plus_label: None,
            #[cfg(feature = "bench")]
            bench_keys: bench::requested_keys(),
        };
        for path in paths {
            let title = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            app.tabs.push(Tab {
                title,
                dirty: false,
                pending_path: Some(path),
                doc: None,
                label: None,
            });
        }
        if app.tabs.is_empty() {
            app.push_untitled();
        }
        app
    }

    fn push_untitled(&mut self) {
        self.untitled_seq += 1;
        self.tabs.push(Tab {
            title: format!("無題 {}", self.untitled_seq),
            dirty: false,
            pending_path: None,
            doc: None,
            label: None,
        });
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
        let (metrics, area) = (layout.text_metrics(), layout.editor());
        match &mut tab.doc {
            Some(doc) => doc.set_view(&mut self.fonts, metrics, area),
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
                tab.doc = Some(Doc::new(&mut self.fonts, lines, metrics, area));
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
        self.prepare_active();
        self.refresh_hover();
        self.request_redraw();
    }

    /// マウスの位置から `hover` を求め直す。変わったら描き直す。
    fn refresh_hover(&mut self) {
        let hover = match self.layout() {
            Some(layout) => layout.hover(self.pointer.0, self.pointer.1, self.tabs.len()),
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

    /// アクティブなタブの本文を操作する。`edits` が真なら未保存の印を付ける。
    fn with_doc(&mut self, edits: bool, operation: impl FnOnce(&mut Doc, &mut FontSystem)) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let Some(doc) = tab.doc.as_mut() else { return };
        operation(doc, &mut self.fonts);
        if edits && !tab.dirty {
            tab.dirty = true;
            tab.label = None;
        }
        self.request_redraw();
    }

    fn insert_text(&mut self, text: &str) {
        self.with_doc(true, |doc, fonts| doc.insert_str(fonts, text));
    }

    fn on_key(&mut self, event: KeyEvent) {
        let shift = self.modifiers.shift_key();
        let command = if cfg!(target_os = "macos") {
            self.modifiers.super_key()
        } else {
            self.modifiers.control_key()
        };

        // タブの巡回は macOS でも Ctrl+Tab（Cmd+Tab は OS がアプリ切り替えに使う）。
        if self.modifiers.control_key() && event.logical_key == Key::Named(NamedKey::Tab) {
            let count = self.tabs.len();
            let step = if shift { count - 1 } else { 1 };
            self.activate((self.active + step) % count);
            return;
        }

        if command {
            match &event.logical_key {
                Key::Character(key) if key.eq_ignore_ascii_case("n") => self.new_tab(),
                Key::Character(key) if key.eq_ignore_ascii_case("w") => self.close_tab(self.active),
                Key::Character(key) if key.eq_ignore_ascii_case("a") => {
                    self.with_doc(false, |doc, fonts| doc.select_all(fonts));
                }
                _ => {}
            }
            return;
        }

        let motion = match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => Some(Motion::Left),
            Key::Named(NamedKey::ArrowRight) => Some(Motion::Right),
            Key::Named(NamedKey::ArrowUp) => Some(Motion::Up),
            Key::Named(NamedKey::ArrowDown) => Some(Motion::Down),
            Key::Named(NamedKey::Home) => Some(Motion::Home),
            Key::Named(NamedKey::End) => Some(Motion::End),
            Key::Named(NamedKey::PageUp) => Some(Motion::PageUp),
            Key::Named(NamedKey::PageDown) => Some(Motion::PageDown),
            _ => None,
        };
        if let Some(motion) = motion {
            self.with_doc(false, |doc, fonts| doc.move_caret(fonts, motion, shift));
            return;
        }

        let action = match &event.logical_key {
            Key::Named(NamedKey::Enter) => Some(Action::Enter),
            Key::Named(NamedKey::Backspace) => Some(Action::Backspace),
            Key::Named(NamedKey::Delete) => Some(Action::Delete),
            Key::Named(NamedKey::Tab) => Some(Action::Insert('\t')),
            _ => None,
        };
        if let Some(action) = action {
            self.with_doc(true, |doc, fonts| doc.action(fonts, action));
            return;
        }

        if let Some(text) = &event.text {
            let printable: String = text.chars().filter(|c| !c.is_control()).collect();
            if !printable.is_empty() {
                self.insert_text(&printable);
            }
        }
    }

    fn on_press(&mut self) {
        let Some(layout) = self.layout() else { return };
        let (x, y) = self.pointer;
        let count = self.tabs.len();

        if y < layout.bar_height() as f32 {
            match layout.hover(x, y, count) {
                Hover::Close(index) => self.close_tab(index),
                Hover::Tab(index) => self.activate(index),
                Hover::NewTab => self.new_tab(),
                Hover::None => {}
            }
            return;
        }

        let area = layout.editor();
        self.dragging = true;
        self.with_doc(false, |doc, fonts| {
            doc.action(
                fonts,
                Action::Click {
                    x: x as i32 - area.x,
                    y: y as i32 - area.y,
                },
            );
        });
    }

    fn on_drag(&mut self) {
        let Some(layout) = self.layout() else { return };
        let area = layout.editor();
        let (x, y) = self.pointer;
        self.with_doc(false, |doc, fonts| {
            doc.action(
                fonts,
                Action::Drag {
                    x: x as i32 - area.x,
                    y: y as i32 - area.y,
                },
            );
        });
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        self.with_doc(false, |doc, fonts| {
            let pixels = match delta {
                MouseScrollDelta::LineDelta(_, lines) => -lines * doc.line_height() * 3.0,
                MouseScrollDelta::PixelDelta(position) => -position.y as f32,
            };
            doc.action(fonts, Action::Scroll { pixels });
        });
    }

    fn on_resize(&mut self) {
        for tab in &mut self.tabs {
            tab.label = None;
        }
        self.close_label = None;
        self.plus_label = None;
        self.prepare_active();
        self.request_redraw();
    }

    fn redraw(&mut self) {
        let Some(layout) = self.layout() else { return };
        let (Some(width), Some(height)) = (
            NonZeroU32::new(layout.width as u32),
            NonZeroU32::new(layout.height as u32),
        ) else {
            return;
        };
        let Self {
            window,
            surface,
            fonts,
            swash,
            theme,
            attrs,
            hover,
            tabs,
            active,
            preedit,
            close_label,
            plus_label,
            ..
        } = self;
        let (theme, hover, active) = (*theme, *hover, *active);
        let Some(surface) = surface else { return };
        if surface.resize(width, height).is_err() {
            return;
        }
        let Ok(mut frame) = surface.buffer_mut() else {
            return;
        };

        {
            let mut canvas = Canvas::new(&mut frame, width.get(), height.get());
            let mut pen = Pen {
                fonts,
                swash,
                canvas: &mut canvas,
            };
            let bar = layout.bar_height();
            let border = layout.px(theme::BORDER_WIDTH).max(1);
            pen.canvas
                .fill(Rect::new(0, 0, layout.width, bar), theme.bg);
            pen.canvas.fill(
                Rect::new(0, bar, layout.width, layout.height - bar),
                theme.surface,
            );
            // 面は影ではなく線で区切る。
            pen.canvas.fill(
                Rect::new(0, bar - border, layout.width, border),
                theme.border,
            );

            let count = tabs.len();
            let metrics = layout.label_metrics();
            let label_top = (bar - layout.px(theme::LABEL_LINE_HEIGHT)) / 2;
            let close = close_label.get_or_insert_with(|| label(pen.fonts, "×", attrs, metrics));
            let close_inset = (layout.px(TAB_CLOSE_WIDTH) - label_width(close).ceil() as i32) / 2;
            for (index, tab) in tabs.iter_mut().enumerate() {
                let rect = layout.tab(index, count);
                let close_rect = layout.tab_close(index, count);
                let is_active = index == active;
                let is_hovered = hover == Hover::Tab(index) || hover == Hover::Close(index);

                if is_hovered && !is_active {
                    let area = Rect::new(rect.x, rect.y, rect.w, rect.h - border);
                    pen.canvas.fill(area, theme.surface_hover);
                }
                if is_active {
                    // 選択中のタブは、藍の文字と 2px の下線で示す。
                    let underline = layout.px(theme::TAB_UNDERLINE).max(1);
                    pen.canvas.fill(
                        Rect::new(rect.x, bar - underline, rect.w, underline),
                        theme.primary_text,
                    );
                }

                let title = tab.label.get_or_insert_with(|| {
                    let mark = if tab.dirty { "• " } else { "" };
                    label(pen.fonts, &format!("{mark}{}", tab.title), attrs, metrics)
                });
                let color = if is_active {
                    theme.primary_text
                } else if is_hovered {
                    theme.text
                } else {
                    theme.text_muted
                };
                let text_x = rect.x + layout.px(theme::SPACE_3);
                let text_end = close_rect.x - layout.px(theme::SPACE_1);
                let clip = Rect::new(text_x, rect.y, text_end - text_x, rect.h);
                pen.label(title, text_x, label_top, clip, color);

                // 「×」は、選択中か、マウスが乗っているタブにだけ出す。
                if is_active || is_hovered {
                    let color = if hover == Hover::Close(index) {
                        theme.text
                    } else {
                        theme.text_muted
                    };
                    let x = close_rect.x + close_inset;
                    pen.label(close, x, label_top, close_rect, color);
                }
            }

            let plus = plus_label.get_or_insert_with(|| label(pen.fonts, "+", attrs, metrics));
            let plus_rect = layout.new_tab(count);
            let plus_color = if hover == Hover::NewTab {
                let area = Rect::new(plus_rect.x, plus_rect.y, plus_rect.w, plus_rect.h - border);
                pen.canvas.fill(area, theme.surface_hover);
                theme.text
            } else {
                theme.text_muted
            };
            let plus_x = plus_rect.x + (plus_rect.w - label_width(plus).ceil() as i32) / 2;
            pen.label(plus, plus_x, label_top, plus_rect, plus_color);

            let area = layout.editor();
            if let Some(doc) = tabs.get_mut(active).and_then(|tab| tab.doc.as_mut()) {
                let colors = DocColors {
                    text: theme.text,
                    caret: theme.primary,
                    selection: theme.selection,
                    selected_text: theme.text,
                };
                doc.draw(pen.fonts, pen.swash, pen.canvas, area, &colors);

                if let Some((caret_x, caret_y)) = doc.caret() {
                    let (x, y) = (area.x + caret_x, area.y + caret_y);
                    let line = doc.line_height().round() as i32;
                    if let Some(window) = window {
                        // IME の候補ウィンドウをカーソルの位置に出させる。
                        window.set_ime_cursor_area(
                            PhysicalPosition::new(x, y),
                            PhysicalSize::new(1, line.max(1) as u32),
                        );
                    }
                    if !preedit.is_empty() {
                        // 変換中の文字列。下線を付けて本文の上に重ねる。
                        let mut composing = label(pen.fonts, preedit, attrs, layout.text_metrics());
                        let width = label_width(&composing).ceil() as i32;
                        pen.canvas.fill(Rect::new(x, y, width, line), theme.surface);
                        pen.label(&mut composing, x, y, area, theme.text);
                        pen.canvas
                            .fill(Rect::new(x, y + line - border, width, border), theme.text);
                    }
                }
            }
        }

        let _ = frame.present();
        trim_glyph_cache(swash);
    }
}

/// グリフのキャッシュが上限を超えたら空にする。次の描画で、見えている字だけを作り直す。
fn trim_glyph_cache(swash: &mut SwashCache) {
    if swash.image_cache.len() > GLYPH_CACHE_LIMIT {
        swash.image_cache.clear();
    }
    if swash.outline_command_cache.len() > GLYPH_CACHE_LIMIT {
        swash.outline_command_cache.clear();
    }
}

/// 1 行の短い文字列（タブ名など）を整形する。
fn label(fonts: &mut FontSystem, text: &str, attrs: &Attrs, metrics: Metrics) -> Buffer {
    let mut buffer = Buffer::new(fonts, metrics);
    buffer.set_size(None, Some(metrics.line_height));
    buffer.set_wrap(Wrap::None);
    buffer.set_text(text, attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
}

fn label_width(buffer: &Buffer) -> f32 {
    buffer
        .layout_runs()
        .map(|run| run.line_w)
        .fold(0.0, f32::max)
}

/// 描画に要るものの束。
struct Pen<'a, 'b> {
    fonts: &'a mut FontSystem,
    swash: &'a mut SwashCache,
    canvas: &'a mut Canvas<'b>,
}

impl Pen<'_, '_> {
    /// 整形済みの 1 行を `(x, y)` に描く。`clip` からはみ出す分は描かない。
    fn label(&mut self, buffer: &mut Buffer, x: i32, y: i32, clip: Rect, color: Color) {
        self.canvas.set_clip(Some(clip));
        let canvas = &mut *self.canvas;
        buffer.draw(self.fonts, self.swash, color, |dx, dy, w, h, color| {
            canvas.fill(Rect::new(x + dx, y + dy, w as i32, h as i32), color);
        });
        self.canvas.set_clip(None);
    }
}

impl ApplicationHandler for App {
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
                if self.dragging {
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
                ElementState::Released => self.dragging = false,
            },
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
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let event_loop = EventLoop::new()?;
    // 既定の ControlFlow::Wait のまま使う。入力が無い間は何も動かさない。
    let mut app = App::new(paths);
    event_loop.run_app(&mut app)?;
    Ok(())
}

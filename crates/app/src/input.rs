//! キーとマウスの入力の振り分け。

use cosmic_text::{Action, Motion};
use winit::event::{KeyEvent, MouseScrollDelta};
use winit::keyboard::{Key, NamedKey};

use crate::App;
use crate::command;
use crate::layout::{Hover, Layout};
use crate::scrollbar::Scrollbar;

/// ホイール 1 目盛りで動かす行数。
const WHEEL_LINES: f32 = 3.0;

/// 続けて押したクリックとみなす、位置のずれの上限（論理ピクセル）。
const CLICK_SLOP: f32 = 4.0;

impl App {
    pub(crate) fn on_key(&mut self, event: KeyEvent) {
        let shift = self.modifiers.shift_key();
        if let Some(command) = command::for_key(&event.logical_key, self.modifiers) {
            self.run(command);
            return;
        }
        // 割り当てのない Cmd（macOS）/ Ctrl との組み合わせは、文字として入れない。
        if command::command_key(self.modifiers) {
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
            self.with_doc(|doc, fonts, _| doc.move_caret(fonts, motion, shift));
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
            self.with_doc(|doc, fonts, now_ms| doc.edit_key(fonts, action, now_ms));
            return;
        }

        if let Some(text) = &event.text {
            let printable: String = text.chars().filter(|c| !c.is_control()).collect();
            if !printable.is_empty() {
                self.insert_text(&printable);
            }
        }
    }

    pub(crate) fn on_press(&mut self) {
        let Some(layout) = self.layout() else { return };
        let (x, y) = self.pointer;

        if y < layout.bar_height() as f32 {
            match self.strip(layout).hover(x, y) {
                Hover::Close(index) => self.close_tab(index),
                Hover::Tab(index) => self.activate(index),
                Hover::NewTab => self.new_tab(),
                Hover::None | Hover::Thumb => {}
            }
            return;
        }

        // スクロールバーが出ていないときは、右の余白も本文のクリックとして扱う。
        if Scrollbar::column(&layout).contains(x, y) && self.scrollbar(&layout).is_some() {
            self.on_scrollbar_press(&layout);
            return;
        }

        let area = layout.editor();
        let now_ms = self.now_ms();
        let count = self
            .clicks
            .press(now_ms, x, y, layout.px(CLICK_SLOP) as f32);
        let extend = self.modifiers.shift_key();
        self.dragging = true;
        self.with_doc(|doc, fonts, _| {
            doc.click(fonts, x as i32 - area.x, y as i32 - area.y, count, extend);
        });
    }

    pub(crate) fn on_drag(&mut self) {
        let Some(layout) = self.layout() else { return };
        let area = layout.editor();
        let (x, y) = self.pointer;
        self.with_doc(|doc, fonts, _| doc.drag(fonts, x as i32 - area.x, y as i32 - area.y));
    }

    /// 右クリック。本文の上なら「編集」の項目を出す。選択範囲が無ければ、先にカーソルをその位置へ動かす。
    pub(crate) fn on_context_menu(&mut self) {
        let Some(layout) = self.layout() else { return };
        let (x, y) = self.pointer;
        let area = layout.editor();
        if !area.contains(x, y) {
            return;
        }
        self.with_doc(|doc, fonts, _| {
            if !doc.has_selection() {
                doc.click(fonts, x as i32 - area.x, y as i32 - area.y, 1, false);
            }
        });
        self.redraw();
        if let (Some(menu), Some(window)) = (&self.menu, &self.window) {
            menu.show_context(window);
        }
    }

    /// スクロールバーの列で押した。つまみならつかみ、それより上か下なら 1 画面分スクロールする。
    fn on_scrollbar_press(&mut self, layout: &Layout) {
        let Some(bar) = self.scrollbar(layout) else {
            return;
        };
        let y = self.pointer.1 as i32;
        if (bar.thumb.y..bar.thumb.y + bar.thumb.h).contains(&y) {
            self.thumb_grab = Some(y - bar.thumb.y);
            self.request_redraw();
            return;
        }
        let page = layout.editor().h as f32;
        let pixels = if y < bar.thumb.y { -page } else { page };
        self.with_doc(|doc, fonts, _| doc.navigate(fonts, Action::Scroll { pixels }));
    }

    /// つまみをつかんだまま動かした。
    pub(crate) fn on_thumb_drag(&mut self) {
        let (Some(layout), Some(grab)) = (self.layout(), self.thumb_grab) else {
            return;
        };
        let Some(bar) = self.scrollbar(&layout) else {
            return;
        };
        let line = bar.line_at(self.pointer.1 as i32 - grab);
        self.with_doc(|doc, fonts, _| doc.scroll_to_line(fonts, line));
    }

    pub(crate) fn on_wheel(&mut self, delta: MouseScrollDelta) {
        // タブバーの上では、タブの並びを横に動かす（縦のホイールでも）。
        if let Some(layout) = self.layout()
            && self.pointer.1 < layout.bar_height() as f32
        {
            let strip = self.strip(layout);
            // winit は、内容を右・下へ動かす向き（左・上を見せる向き）を正とする。
            let scroll = match delta {
                MouseScrollDelta::LineDelta(x, y) => strip.scroll_by_lines(-(x + y)),
                MouseScrollDelta::PixelDelta(position) => {
                    strip.scroll_by_pixels(-(position.x + position.y) as f32)
                }
            };
            if scroll != self.tab_scroll {
                self.tab_scroll = scroll;
                self.refresh_hover();
                self.request_redraw();
            }
            return;
        }
        let shift = self.modifiers.shift_key();
        self.with_doc(|doc, fonts, _| {
            // 1 目盛りで 3 行。winit は、内容を右・下へ動かす向きを正とする。
            let line = doc.line_height() * WHEEL_LINES;
            let (mut x, mut y) = match delta {
                MouseScrollDelta::LineDelta(x, y) => (-x * line, -y * line),
                MouseScrollDelta::PixelDelta(position) => (-position.x as f32, -position.y as f32),
            };
            // Shift を押しながらの縦のホイールは横に動かす（Windows の慣習。macOS は OS が横に変えて渡す）。
            if shift && x == 0.0 {
                (x, y) = (y, 0.0);
            }
            if y != 0.0 {
                doc.navigate(fonts, Action::Scroll { pixels: y });
            }
            if x != 0.0 {
                doc.scroll_horizontally(fonts, x);
            }
        });
    }
}

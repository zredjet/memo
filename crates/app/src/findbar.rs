//! 検索バー（docs/SPEC.md F6、docs/DECISIONS.md D37）。タブバーの下に出す。1 段目は検索、2 段目は置換。
//!
//! - 入力欄は、編集領域と同じ部品（`Doc`）を 1 行で使う。カーソル移動、選択、取り消し、IME はそのまま効く。
//!   改行は入れない（Enter は「次へ」、貼り付けは 1 行目だけ）。
//! - 一致した箇所は、本文の選択範囲で示す。検索の文字列を打つたびに、今の位置から再検索する。
//! - ボタンは文字だけで描く（画像を持たない）。見た目は docs/DESIGN.md「これから作る部品の指針」。
//! - 探す処理は `memo_core::search`。10MB の本文を最後まで探して約 10ms なので、UI スレッドで行う（docs/M4-RESULTS.md）。

use cosmic_text::{Attrs, Buffer, FontSystem};
use memo_core::search::Query;

use crate::App;
use crate::doc::{self, Doc, DocColors, Toward};
use crate::layout::{Hover, Layout};
use crate::paint::Rect;
use crate::render::{Pen, label, label_width};
use crate::theme::{self, Theme};

// 検索バー固有の寸法（論理ピクセル）。色と共通の寸法は theme.rs にある。
const FIELD_MAX_WIDTH: f32 = 280.0;
const FIELD_MIN_WIDTH: f32 = 120.0;
const BUTTON_WIDTH: f32 = 48.0;
/// 「すべて置換」。
const WIDE_BUTTON_WIDTH: f32 = 96.0;
/// 「Aa」（大文字と小文字を区別する）。
const TOGGLE_WIDTH: f32 = 40.0;
const CLOSE_WIDTH: f32 = 28.0;

/// 検索の文字列にする、選択範囲の長さの上限（文字）。長い選択は検索の文字列にしない。
const SEED_MAX_CHARS: usize = 200;

/// キーボードの入力先。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Find,
    Replace,
}

/// 検索バーの部品。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    FindField,
    ReplaceField,
    Prev,
    Next,
    Case,
    Close,
    ReplaceOne,
    ReplaceAll,
}

/// 検索の結果の通知。ボタンの右に出す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    NotFound,
    /// 末尾まで探して、先頭から再検索して見つけた。
    WrappedToTop,
    /// 先頭まで探して、末尾から再検索して見つけた。
    WrappedToBottom,
    Replaced(usize),
}

impl Message {
    fn text(self) -> String {
        match self {
            Message::NotFound => "見つかりません".to_owned(),
            Message::WrappedToTop => "先頭に戻って見つけました".to_owned(),
            Message::WrappedToBottom => "末尾に戻って見つけました".to_owned(),
            Message::Replaced(count) => format!("{count} 件を置換しました"),
        }
    }
}

pub struct FindBar {
    pub open: bool,
    /// 置換の段を出しているか。
    pub replace: bool,
    pub focus: Focus,
    pub case_sensitive: bool,
    pub message: Option<Message>,
    /// 入力欄。初めて開くときに作る。閉じても残す（「次を検索」で、前の文字列を使う）。
    find: Option<Doc>,
    with: Option<Doc>,
    labels: Labels,
}

/// ボタンと通知の整形結果。倍率が変わったら再作成する。
#[derive(Default)]
struct Labels {
    prev: Option<Buffer>,
    next: Option<Buffer>,
    case: Option<Buffer>,
    close: Option<Buffer>,
    replace_one: Option<Buffer>,
    replace_all: Option<Buffer>,
    find_hint: Option<Buffer>,
    replace_hint: Option<Buffer>,
    message: Option<(Message, Buffer)>,
}

impl FindBar {
    pub fn new() -> Self {
        Self {
            open: false,
            replace: false,
            focus: Focus::Editor,
            case_sensitive: false,
            message: None,
            find: None,
            with: None,
            labels: Labels::default(),
        }
    }

    /// 倍率が変わった。整形した文字を再作成する。
    pub fn clear_labels(&mut self) {
        self.labels = Labels::default();
    }

    /// 検索バーの段の数（`Layout::find_rows`）。
    pub fn rows(&self) -> i32 {
        match (self.open, self.replace) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        }
    }

    pub fn field_mut(&mut self, focus: Focus) -> Option<&mut Doc> {
        match focus {
            Focus::Editor => None,
            Focus::Find => self.find.as_mut(),
            Focus::Replace => self.with.as_mut(),
        }
    }

    /// 今の検索の条件。検索の文字列が空なら `None`。
    pub fn query(&self) -> Option<Query> {
        let pattern = self.find.as_ref()?.first_line();
        Query::new(&pattern, self.case_sensitive)
    }

    /// 置き換える文字列。
    fn replacement(&self) -> String {
        self.with.as_ref().map(Doc::first_line).unwrap_or_default()
    }

    pub fn draw(
        &mut self,
        pen: &mut Pen,
        layout: &Layout,
        theme: &Theme,
        attrs: &Attrs<'static>,
        hover: Hover,
    ) {
        let (Some(bar), Some(geometry)) = (layout.find_bar(), Geometry::new(layout)) else {
            return;
        };
        let border = layout.border();
        pen.canvas.fill(bar, theme.bg);
        // 面は影ではなく線で区切る。
        pen.canvas.fill(
            Rect::new(0, bar.y + bar.h - border, layout.width, border),
            theme.border,
        );
        let metrics = layout.label_metrics();
        let labels = &mut self.labels;
        let make = |slot: &mut Option<Buffer>, text: &str, fonts: &mut FontSystem| {
            if slot.is_none() {
                *slot = Some(label(fonts, text, attrs, metrics));
            }
        };
        make(&mut labels.prev, "前へ", pen.fonts);
        make(&mut labels.next, "次へ", pen.fonts);
        make(&mut labels.case, "Aa", pen.fonts);
        make(&mut labels.close, "×", pen.fonts);
        make(&mut labels.find_hint, "検索", pen.fonts);
        if geometry.replace_field.is_some() {
            make(&mut labels.replace_one, "置換", pen.fonts);
            make(&mut labels.replace_all, "すべて置換", pen.fonts);
            make(&mut labels.replace_hint, "置換後の文字列", pen.fonts);
        }

        draw_field(
            pen,
            layout,
            theme,
            geometry.find_field,
            self.find.as_mut(),
            self.focus == Focus::Find,
            labels.find_hint.as_mut(),
        );
        if let Some(rect) = geometry.replace_field {
            draw_field(
                pen,
                layout,
                theme,
                rect,
                self.with.as_mut(),
                self.focus == Focus::Replace,
                labels.replace_hint.as_mut(),
            );
        }

        let buttons = [
            (Part::Prev, Some(geometry.prev), labels.prev.as_mut()),
            (Part::Next, Some(geometry.next), labels.next.as_mut()),
            (Part::Case, Some(geometry.case), labels.case.as_mut()),
            (Part::Close, Some(geometry.close), labels.close.as_mut()),
            (
                Part::ReplaceOne,
                geometry.replace_one,
                labels.replace_one.as_mut(),
            ),
            (
                Part::ReplaceAll,
                geometry.replace_all,
                labels.replace_all.as_mut(),
            ),
        ];
        for (part, rect, text) in buttons {
            let (Some(rect), Some(text)) = (rect, text) else {
                continue;
            };
            let hovered = hover == Hover::Find(part);
            if hovered {
                pen.canvas.fill(rect, theme.surface_hover);
            }
            let color = if part == Part::Case && self.case_sensitive {
                // 区別するときは、藍の文字と下線で示す（色だけに頼らない）。
                let underline = layout.px(theme::TAB_UNDERLINE).max(1);
                pen.canvas.fill(
                    Rect::new(rect.x, rect.y + rect.h - underline, rect.w, underline),
                    theme.primary_text,
                );
                theme.primary_text
            } else if hovered {
                theme.text
            } else {
                theme.text_muted
            };
            let x = rect.x + (rect.w - label_width(text).ceil() as i32) / 2;
            let y = rect.y + (rect.h - layout.px(theme::LABEL_LINE_HEIGHT)) / 2;
            pen.label(text, x, y, rect, color);
        }

        if let Some(message) = self.message {
            if labels
                .message
                .as_ref()
                .is_none_or(|(shown, _)| *shown != message)
            {
                labels.message = Some((message, label(pen.fonts, &message.text(), attrs, metrics)));
            }
            if let Some((_, text)) = labels.message.as_mut() {
                let rect = geometry.message;
                let y = rect.y + (rect.h - layout.px(theme::LABEL_LINE_HEIGHT)) / 2;
                let color = if message == Message::NotFound {
                    theme.danger
                } else {
                    theme.text_muted
                };
                pen.label(text, rect.x, y, rect, color);
            }
        }
    }
}

/// 入力欄を描く。枠は、入力先なら `focus`、そうでなければ `border-strong`。空なら、何を入れる欄かを薄く出す。
fn draw_field(
    pen: &mut Pen,
    layout: &Layout,
    theme: &Theme,
    rect: Rect,
    doc: Option<&mut Doc>,
    focused: bool,
    hint: Option<&mut Buffer>,
) {
    let border = layout.border();
    pen.canvas.fill(
        rect,
        if focused {
            theme.focus
        } else {
            theme.border_strong
        },
    );
    pen.canvas.fill(
        Rect::new(
            rect.x + border,
            rect.y + border,
            rect.w - border * 2,
            rect.h - border * 2,
        ),
        theme.surface,
    );
    let area = Geometry::text_area(layout, rect);
    let empty = doc.as_ref().is_none_or(|doc| doc.is_empty());
    if empty && let Some(hint) = hint {
        pen.label(hint, area.x, area.y, area, theme.text_muted);
    }
    if let Some(doc) = doc {
        let colors = DocColors {
            text: theme.text,
            caret: if focused {
                theme.primary
            } else {
                theme::HIDDEN
            },
            selection: theme.selection,
            selected_text: theme.text,
        };
        doc.draw(pen.fonts, pen.swash, pen.canvas, area, &colors);
    }
}

/// 検索バーの中の配置（物理ピクセル）。
///
/// 1 段目: 検索の入力欄、「前へ」「次へ」「Aa」、通知、右端に「×」。
/// 2 段目: 置き換える文字列の入力欄、「置換」「すべて置換」。
/// 入力欄の幅は、収まる範囲で最大 280。狭いウィンドウでは 120 まで縮め、それでも収まらなければ「×」が重なる。
pub struct Geometry {
    pub find_field: Rect,
    pub prev: Rect,
    pub next: Rect,
    pub case: Rect,
    pub close: Rect,
    message: Rect,
    pub replace_field: Option<Rect>,
    pub replace_one: Option<Rect>,
    pub replace_all: Option<Rect>,
}

impl Geometry {
    pub fn new(layout: &Layout) -> Option<Self> {
        let bar = layout.find_bar()?;
        let px = |logical: f32| layout.px(logical);
        let row = px(theme::CONTROL_MD);
        let control = px(theme::CONTROL_SM);
        let gap = px(theme::SPACE_1);
        let left = px(theme::SPACE_3);
        let y1 = bar.y + (row - control) / 2;
        let close = Rect::new(
            layout.width - px(theme::SPACE_1) - px(CLOSE_WIDTH),
            y1,
            px(CLOSE_WIDTH),
            control,
        );
        let buttons = gap + px(BUTTON_WIDTH) + gap + px(BUTTON_WIDTH) + gap + px(TOGGLE_WIDTH);
        let field_width = (close.x - left - buttons - px(theme::SPACE_3))
            .clamp(px(FIELD_MIN_WIDTH), px(FIELD_MAX_WIDTH));
        let find_field = Rect::new(left, y1, field_width, control);
        let mut x = left + field_width + gap;
        let mut button = |width: f32, y: i32| {
            let rect = Rect::new(x, y, px(width), control);
            x += px(width) + gap;
            rect
        };
        let prev = button(BUTTON_WIDTH, y1);
        let next = button(BUTTON_WIDTH, y1);
        let case = button(TOGGLE_WIDTH, y1);
        let message_x = case.x + case.w + px(theme::SPACE_3);
        let message = Rect::new(
            message_x,
            y1,
            (close.x - px(theme::SPACE_2) - message_x).max(0),
            control,
        );
        let (mut replace_field, mut replace_one, mut replace_all) = (None, None, None);
        if layout.find_rows >= 2 {
            let y2 = y1 + row;
            replace_field = Some(Rect::new(left, y2, field_width, control));
            x = left + field_width + gap;
            let mut button = |width: f32| {
                let rect = Rect::new(x, y2, px(width), control);
                x += px(width) + gap;
                rect
            };
            replace_one = Some(button(BUTTON_WIDTH));
            replace_all = Some(button(WIDE_BUTTON_WIDTH));
        }
        Some(Self {
            find_field,
            prev,
            next,
            case,
            close,
            message,
            replace_field,
            replace_one,
            replace_all,
        })
    }

    /// `(x, y)` にある部品。「×」は入力欄より手前にある（狭いウィンドウで重なったとき）。
    pub fn hit(&self, x: f32, y: f32) -> Option<Part> {
        let parts = [
            (Part::Close, Some(self.close)),
            (Part::FindField, Some(self.find_field)),
            (Part::Prev, Some(self.prev)),
            (Part::Next, Some(self.next)),
            (Part::Case, Some(self.case)),
            (Part::ReplaceField, self.replace_field),
            (Part::ReplaceOne, self.replace_one),
            (Part::ReplaceAll, self.replace_all),
        ];
        parts
            .into_iter()
            .find(|(_, rect)| rect.is_some_and(|rect| rect.contains(x, y)))
            .map(|(part, _)| part)
    }

    /// 入力欄の中の、文字を置く領域（枠の内側の余白を除く。高さは 1 行分）。
    pub fn text_area(layout: &Layout, field: Rect) -> Rect {
        let pad = layout.px(theme::SPACE_2);
        let line = layout.px(theme::LABEL_LINE_HEIGHT);
        Rect::new(
            field.x + pad,
            field.y + (field.h - line) / 2,
            (field.w - pad * 2).max(1),
            line,
        )
    }

    pub fn field(&self, focus: Focus) -> Option<Rect> {
        match focus {
            Focus::Editor => None,
            Focus::Find => Some(self.find_field),
            Focus::Replace => self.replace_field,
        }
    }
}

/// 入力欄に入れる文字列。改行から後ろは捨てる（入力欄は 1 行）。
pub fn single_line(text: &str) -> &str {
    text.split(['\r', '\n']).next().unwrap_or_default()
}

impl App {
    /// 検索バーを開き、検索の入力欄へ移る（Ctrl+F / Ctrl+H）。本文で選んでいる文字列があれば、それを探す文字列にする。
    pub(crate) fn open_find(&mut self, replace: bool) {
        let seed = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.doc.as_ref())
            .and_then(Doc::copy)
            .filter(|text| !text.contains('\n') && text.chars().count() <= SEED_MAX_CHARS);
        self.find.open = true;
        self.find.replace = replace;
        self.find.focus = Focus::Find;
        self.find.message = None;
        self.ensure_fields();
        if let Some(field) = self.find.find.as_mut() {
            if let Some(seed) = seed {
                // 入力欄の取り消しの履歴に残す（入れ替える前の文字列へ戻せる）。
                field.select_all(&mut self.fonts);
                field.paste(
                    &mut self.fonts,
                    &seed,
                    self.started.elapsed().as_millis() as u64,
                );
            }
            field.select_all(&mut self.fonts);
        }
        self.layout_changed();
    }

    /// 検索バーを閉じ、本文へ戻る（Esc、「×」）。選んだ一致はそのまま。
    pub(crate) fn close_find(&mut self) {
        if !self.find.open {
            return;
        }
        self.find.open = false;
        self.find.focus = Focus::Editor;
        self.find.message = None;
        self.preedit.clear();
        self.layout_changed();
    }

    /// 検索バーの開け閉めで、編集領域と入力欄の大きさが変わった。
    fn layout_changed(&mut self) {
        self.prepare_active();
        self.prepare_fields();
        self.refresh_hover();
        self.request_redraw();
    }

    fn ensure_fields(&mut self) {
        let Some(layout) = self.layout() else { return };
        for slot in [&mut self.find.find, &mut self.find.with] {
            if slot.is_none() {
                *slot = Some(Doc::new(
                    &mut self.fonts,
                    doc::empty_lines(&self.attrs),
                    layout.label_metrics(),
                    Rect::new(0, 0, 1, 1),
                    false,
                ));
            }
        }
    }

    /// 入力欄の大きさを、今の配置に合わせる（開いたとき、ウィンドウの大きさや倍率が変わったとき）。
    pub(crate) fn prepare_fields(&mut self) {
        let (Some(layout), true) = (self.layout(), self.find.open) else {
            return;
        };
        let Some(geometry) = Geometry::new(&layout) else {
            return;
        };
        for focus in [Focus::Find, Focus::Replace] {
            let field = geometry.field(focus).unwrap_or(geometry.find_field);
            let area = Geometry::text_area(&layout, field);
            if let Some(doc) = self.find.field_mut(focus) {
                doc.set_view(&mut self.fonts, layout.label_metrics(), area, false);
            }
        }
    }

    /// 入力先の本文（本文か、検索バーの入力欄）を操作する。
    pub(crate) fn with_focused(&mut self, operation: impl FnOnce(&mut Doc, &mut FontSystem, u64)) {
        match self.find.focus {
            Focus::Editor => self.with_doc(operation),
            focus => self.with_field(focus, operation),
        }
    }

    /// 検索バーの入力欄を操作する。検索の文字列が変わったら、今の位置から再検索する。
    fn with_field(&mut self, focus: Focus, operation: impl FnOnce(&mut Doc, &mut FontSystem, u64)) {
        let now_ms = self.now_ms();
        let Some(field) = self.find.field_mut(focus) else {
            return;
        };
        let before = field.revision();
        operation(field, &mut self.fonts, now_ms);
        if focus == Focus::Find && field.revision() != before {
            self.search(Toward::Here);
        }
        self.request_redraw();
    }

    /// 探して、一致を選ぶ。検索の文字列が空なら何もしない。
    pub(crate) fn search(&mut self, toward: Toward) {
        let Some(query) = self.find.query() else {
            self.find.message = None;
            return;
        };
        let mut result = None;
        self.with_doc(|doc, fonts, _| result = doc.find(fonts, &query, toward));
        self.find.message = match result {
            None => Some(Message::NotFound),
            Some(true) if toward == Toward::Prev => Some(Message::WrappedToBottom),
            Some(true) => Some(Message::WrappedToTop),
            Some(false) => None,
        };
    }

    /// 次を検索 / 前を検索（F3、Enter、「次へ」「前へ」）。探す文字列がまだ無ければ、検索バーを開く。
    pub(crate) fn search_step(&mut self, forward: bool) {
        if self.find.query().is_none() {
            self.open_find(self.find.open && self.find.replace);
            return;
        }
        self.search(if forward { Toward::Next } else { Toward::Prev });
        self.request_redraw();
    }

    /// 選んでいる一致を置き換えて、次の一致を選ぶ（「置換」）。選んでいるのが一致でなければ、次の一致を選ぶだけ。
    pub(crate) fn replace_one(&mut self) {
        let Some(query) = self.find.query() else {
            return;
        };
        let with = self.find.replacement();
        self.with_doc(|doc, fonts, now_ms| {
            doc.replace_selection(fonts, &query, &with, now_ms);
        });
        self.search(Toward::Next);
    }

    /// すべて置換。1 回の取り消しで戻せる（`Doc::replace_all`）。
    pub(crate) fn replace_all(&mut self) {
        let Some(query) = self.find.query() else {
            return;
        };
        let with = self.find.replacement();
        let mut count = 0;
        self.with_doc(|doc, fonts, now_ms| count = doc.replace_all(fonts, &query, &with, now_ms));
        self.find.message = Some(if count == 0 {
            Message::NotFound
        } else {
            Message::Replaced(count)
        });
    }

    /// 大文字と小文字を区別するかを切り替える。検索バーを開いていれば、今の位置から再検索する。
    pub(crate) fn toggle_case(&mut self) {
        self.find.case_sensitive = !self.find.case_sensitive;
        if let Some(menu) = &self.menu {
            menu.set_case_sensitive(self.find.case_sensitive);
        }
        if self.find.open {
            self.search(Toward::Here);
        }
        self.request_redraw();
    }

    /// 検索バーの上で押した。
    pub(crate) fn on_find_press(&mut self, layout: &Layout, part: Part) {
        match part {
            Part::FindField | Part::ReplaceField => {
                let focus = if part == Part::FindField {
                    Focus::Find
                } else {
                    Focus::Replace
                };
                let Some(field) = Geometry::new(layout).and_then(|geometry| geometry.field(focus))
                else {
                    return;
                };
                let area = Geometry::text_area(layout, field);
                let (x, y) = self.pointer;
                let now_ms = self.now_ms();
                let count =
                    self.clicks
                        .press(now_ms, x, y, layout.px(crate::input::CLICK_SLOP) as f32);
                let extend = self.modifiers.shift_key();
                self.set_focus(focus);
                self.drag = Some(focus);
                self.with_field(focus, |doc, fonts, _| {
                    doc.click(fonts, x as i32 - area.x, y as i32 - area.y, count, extend);
                });
            }
            Part::Prev => self.search_step(false),
            Part::Next => self.search_step(true),
            Part::Case => self.toggle_case(),
            Part::Close => self.close_find(),
            Part::ReplaceOne => self.replace_one(),
            Part::ReplaceAll => self.replace_all(),
        }
    }

    /// 入力先を変える。変換中の文字列は捨てる（入力先が変わると、IME は確定しないことがある）。
    pub(crate) fn set_focus(&mut self, focus: Focus) {
        if self.find.focus != focus {
            self.find.focus = focus;
            self.preedit.clear();
            self.request_redraw();
        }
    }

    /// 検索バーの入力欄でのキー。扱ったら真（扱わなかったキーは、入力欄の文字の入力と移動になる）。
    pub(crate) fn on_field_key(&mut self, key: &winit::keyboard::Key) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let shift = self.modifiers.shift_key();
        match key {
            Key::Named(NamedKey::Enter) => {
                match self.find.focus {
                    Focus::Replace if crate::command::command_key(self.modifiers) => {
                        self.replace_all();
                    }
                    Focus::Replace => self.replace_one(),
                    _ => self.search_step(!shift),
                }
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Tab) => {
                // 検索と置換の入力欄を行き来する。置換の段が無ければ何もしない（本文にタブ文字を入れない）。
                if self.find.replace {
                    let next = if self.find.focus == Focus::Find {
                        Focus::Replace
                    } else {
                        Focus::Find
                    };
                    self.set_focus(next);
                    self.with_field(next, |doc, fonts, _| doc.select_all(fonts));
                }
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(width: i32, rows: i32) -> Layout {
        Layout {
            scale: 1.0,
            width,
            height: 600,
            find_rows: rows,
        }
    }

    #[test]
    fn parts_sit_in_their_rows_and_do_not_overlap() {
        let layout = layout(900, 2);
        let geometry = Geometry::new(&layout).unwrap();
        let bar = layout.find_bar().unwrap();
        let first = [
            geometry.find_field,
            geometry.prev,
            geometry.next,
            geometry.case,
            geometry.close,
        ];
        let second = [
            geometry.replace_field.unwrap(),
            geometry.replace_one.unwrap(),
            geometry.replace_all.unwrap(),
        ];
        for row in [&first[..], &second[..]] {
            for pair in row.windows(2) {
                assert!(pair[0].x + pair[0].w <= pair[1].x, "{pair:?}");
            }
            for rect in row {
                assert!(
                    rect.y >= bar.y && rect.y + rect.h <= bar.y + bar.h,
                    "{rect:?}"
                );
            }
        }
        assert_eq!(geometry.find_field.w, layout.px(FIELD_MAX_WIDTH));
        assert_eq!(
            geometry.hit(geometry.next.x as f32 + 1.0, geometry.next.y as f32 + 1.0),
            Some(Part::Next)
        );
        assert_eq!(geometry.hit(1.0, bar.y as f32 + 1.0), None);
        // 検索だけのときは、置換の段が無い。
        let geometry = Geometry::new(&self::layout(900, 1)).unwrap();
        assert!(geometry.replace_field.is_none());
        assert!(Geometry::new(&self::layout(900, 0)).is_none());
    }

    #[test]
    fn narrow_windows_shrink_the_field_and_keep_close_on_top() {
        let layout = layout(320, 1);
        let geometry = Geometry::new(&layout).unwrap();
        assert_eq!(geometry.find_field.w, layout.px(FIELD_MIN_WIDTH));
        let close = geometry.close;
        assert_eq!(close.x + close.w, layout.width - layout.px(theme::SPACE_1));
        assert_eq!(
            geometry.hit(close.x as f32 + 1.0, close.y as f32 + 1.0),
            Some(Part::Close)
        );
    }

    #[test]
    fn pasted_text_keeps_only_the_first_line() {
        assert_eq!(single_line("abc\r\ndef"), "abc");
        assert_eq!(single_line("abc\ndef"), "abc");
        assert_eq!(single_line("\nabc"), "");
        assert_eq!(single_line("abc"), "abc");
    }
}

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle, Div, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, ImageFormat, InspectorElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, SharedString, Style, Task, TextAlign,
    TextRun, TextStyle, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill,
    point, prelude::*, px, relative, rgb, rgba, size,
};

use super::text_buffer::TextBuffer;
use super::theme;

const KEY_CONTEXT: &str = "TextInput";
const EMPTY_KEY_CONTEXT: &str = "TextInput empty";
const SELECTED_KEY_CONTEXT: &str = "TextInput has_selection";
const MULTILINE_KEY_CONTEXT: &str = "TextInput multiline";
const MULTILINE_EMPTY_KEY_CONTEXT: &str = "TextInput multiline empty";
const MULTILINE_SELECTED_KEY_CONTEXT: &str = "TextInput multiline has_selection";
const HAS_TEXT_CONTEXT: &str = "TextInput && !empty";
const HAS_SELECTION_CONTEXT: &str = "TextInput && has_selection";
const CURSOR_WIDTH: Pixels = px(1.5);
const CURSOR_INSET: Pixels = px(2.);
const BLINK_INTERVAL: Duration = Duration::from_millis(530);
const SELECTION_COLOR: u32 = 0xd4a2_544d;
const MASK: &str = "•";

actions!(
    text_input,
    [
        Backspace,
        Copy,
        Cut,
        Delete,
        DeleteToStart,
        DeleteWord,
        DeleteWordForward,
        End,
        Home,
        InsertNewline,
        Left,
        MoveDown,
        MoveUp,
        Paste,
        Redo,
        Right,
        SelectAll,
        SelectDown,
        SelectEnd,
        SelectHome,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectWordLeft,
        SelectWordRight,
        Undo,
        WordLeft,
        WordRight,
    ]
);

pub fn key_bindings() -> [KeyBinding; 29] {
    let context = Some(KEY_CONTEXT);
    let has_text = Some(HAS_TEXT_CONTEXT);
    let has_selection = Some(HAS_SELECTION_CONTEXT);
    let multiline = Some("multiline");
    [
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("ctrl-c", Copy, has_selection),
        KeyBinding::new("ctrl-x", Cut, has_selection),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("ctrl-u", DeleteToStart, context),
        KeyBinding::new("ctrl-backspace", DeleteWord, context),
        KeyBinding::new("ctrl-delete", DeleteWordForward, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("left", Left, has_text),
        KeyBinding::new("ctrl-left", WordLeft, has_text),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("right", Right, has_text),
        KeyBinding::new("ctrl-right", WordRight, has_text),
        KeyBinding::new("ctrl-a", SelectAll, context),
        KeyBinding::new("shift-left", SelectLeft, has_text),
        KeyBinding::new("shift-right", SelectRight, has_text),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, has_text),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, has_text),
        KeyBinding::new("shift-home", SelectHome, has_text),
        KeyBinding::new("shift-end", SelectEnd, has_text),
        KeyBinding::new("ctrl-z", Undo, context),
        KeyBinding::new("ctrl-shift-z", Redo, context),
        KeyBinding::new("ctrl-y", Redo, context),
        KeyBinding::new("shift-enter", InsertNewline, multiline),
        KeyBinding::new("down", MoveDown, multiline),
        KeyBinding::new("up", MoveUp, multiline),
        KeyBinding::new("shift-down", SelectDown, multiline),
        KeyBinding::new("shift-up", SelectUp, multiline),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    Edited(String),
    ImagePasted,
}

enum Caret {
    Idle,
    Blinking { visible: bool, _task: Task<()> },
}

impl Caret {
    const fn is_active(&self) -> bool {
        matches!(self, Self::Blinking { .. })
    }

    const fn is_visible(&self) -> bool {
        matches!(self, Self::Blinking { visible: true, .. })
    }
}

pub struct TextInput {
    focus: FocusHandle,
    placeholder: SharedString,
    rows: u8,
    max_rows: u8,
    is_masked: bool,
    is_selecting: bool,
    buffer: TextBuffer,
    layout: Option<Rc<TextLayout>>,
    caret: Caret,
}

struct TextLayout {
    lines: Vec<(usize, WrappedLine)>,
    line_height: Pixels,
    origin: Point<Pixels>,
    scroll: Point<Pixels>,
}

impl TextLayout {
    fn position(&self, offset: usize) -> Point<Pixels> {
        let mut top = px(0.);
        for (start, line) in &self.lines {
            if offset <= start + line.len() {
                let within = line
                    .position_for_index(offset.saturating_sub(*start), self.line_height)
                    .unwrap_or_default();
                return point(within.x, top + within.y);
            }
            top += line.size(self.line_height).height;
        }
        point(px(0.), top)
    }

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        if position.y < px(0.) {
            return 0;
        }
        let mut top = px(0.);
        for (start, line) in &self.lines {
            let bottom = top + line.size(self.line_height).height;
            if position.y < bottom {
                let within = point(position.x, position.y - top);
                let (Ok(index) | Err(index)) =
                    line.closest_index_for_position(within, self.line_height);
                return start + index;
            }
            top = bottom;
        }
        self.lines
            .last()
            .map_or(0, |(start, line)| start + line.len())
    }

    fn row_below(&self, offset: usize, rows: f32) -> usize {
        let position = self.position(offset);
        let middle = self.line_height * (rows + 0.5);
        self.offset_at(point(position.x, position.y + middle))
    }

    fn selected_rows(&self, selection: &Range<usize>, width: Pixels) -> Vec<Bounds<Pixels>> {
        let start = self.position(selection.start);
        let end = self.position(selection.end);
        let half_row = self.line_height * 0.5;
        let mut rows = Vec::new();
        let mut top = start.y;
        while top < end.y + half_row {
            let left = if rows.is_empty() { start.x } else { px(0.) };
            let right = if top + half_row < end.y { width } else { end.x };
            rows.push(Bounds::from_corners(
                self.origin + point(left, top),
                self.origin + point(right, top + self.line_height),
            ));
            top += self.line_height;
        }
        rows
    }
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn single_line(
        placeholder: impl Into<SharedString>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            placeholder: placeholder.into(),
            rows: 1,
            max_rows: 1,
            is_masked: false,
            is_selecting: false,
            buffer: TextBuffer::new(text, false),
            layout: None,
            caret: Caret::Idle,
        }
    }

    pub fn masked(placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            is_masked: true,
            ..Self::single_line(placeholder, "", cx)
        }
    }

    pub fn multiline(
        placeholder: &'static str,
        text: &str,
        rows: u8,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut buffer = TextBuffer::new(text, true);
        if text.contains('\n') {
            buffer.move_to(0);
        }
        Self {
            focus: cx.focus_handle(),
            placeholder: placeholder.into(),
            rows,
            max_rows: rows,
            is_masked: false,
            is_selecting: false,
            buffer,
            layout: None,
            caret: Caret::Idle,
        }
    }

    pub fn growing(self, max_rows: u8) -> Self {
        Self { max_rows, ..self }
    }

    const fn grows(&self) -> bool {
        self.max_rows > self.rows
    }

    const fn wraps(&self) -> bool {
        self.buffer.is_multiline() || self.grows()
    }

    pub fn set_placeholder(&mut self, placeholder: String, cx: &mut Context<Self>) {
        if self.placeholder != placeholder {
            self.placeholder = placeholder.into();
            cx.notify();
        }
    }

    pub fn insert_newline(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |buffer| buffer.insert(None, "\n"));
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer = TextBuffer::new(text, self.buffer.is_multiline());
        self.layout = None;
        cx.emit(InputEvent::Edited(self.buffer.text().to_string()));
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.text().is_empty()
    }

    pub fn clear(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |buffer| {
            buffer.select_all();
            buffer.backspace();
        });
    }

    pub fn select_all(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.edit(window, cx, TextBuffer::select_all);
    }

    fn edit(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut TextBuffer),
    ) {
        let before = self.buffer.text().to_string();
        change(&mut self.buffer);
        if self.buffer.text() == before {
            window.notify_text_selection_changed(&self.focus);
        } else {
            window.notify_text_input_changed(&self.focus);
            cx.emit(InputEvent::Edited(self.buffer.text().to_string()));
        }
        if self.focus.is_focused(window) {
            self.reset_blink(cx);
        }
        cx.notify();
    }

    fn reset_blink(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let alive = this.update(cx, |this, cx| {
                    if let Caret::Blinking { visible, .. } = &mut this.caret {
                        *visible = !*visible;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        self.caret = Caret::Blinking {
            visible: true,
            _task: task,
        };
    }

    fn stop_blink(&mut self) {
        self.caret = Caret::Idle;
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if self.is_masked {
            return;
        }
        let selected = self.buffer.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_string()));
        }
    }

    fn cut(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.is_masked || self.buffer.selection().is_empty() {
            return;
        }
        self.copy(cx);
        self.edit(window, cx, |buffer| buffer.insert(None, ""));
    }

    fn paste(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(text) = item.text() {
            self.edit(window, cx, |buffer| buffer.insert(None, &text));
        } else if item.entries().iter().any(is_png) {
            cx.emit(InputEvent::ImagePasted);
        }
    }

    fn move_rows(&mut self, rows: f32, extend: bool, window: &Window, cx: &mut Context<Self>) {
        if let Some(layout) = self.layout.as_ref().filter(|_| !self.is_empty()) {
            let offset = layout.row_below(self.buffer.cursor(), rows);
            self.edit(window, cx, |buffer| {
                if extend {
                    buffer.select_to(offset);
                } else {
                    buffer.move_to(offset);
                }
            });
        }
    }

    fn place_cursor(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.offset_at(event.position).unwrap_or_default();
        self.is_selecting = true;
        self.edit(window, cx, |buffer| match event.click_count {
            3 => buffer.select_line_at(offset),
            2 => buffer.select_word_at(offset),
            _ if event.modifiers.shift => buffer.select_to(offset),
            _ => buffer.move_to(offset),
        });
        window.focus(&self.focus, cx);
    }

    fn drag_selection(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            return;
        }
        let offset = self.offset_at(event.position).unwrap_or_default();
        if offset != self.buffer.cursor() {
            self.edit(window, cx, |buffer| buffer.select_to(offset));
        }
    }

    fn key_context(&self) -> &'static str {
        let has_selection = !self.buffer.selection().is_empty();
        match (self.buffer.is_multiline(), self.is_empty(), has_selection) {
            (true, true, _) => MULTILINE_EMPTY_KEY_CONTEXT,
            (true, false, true) => MULTILINE_SELECTED_KEY_CONTEXT,
            (true, false, false) => MULTILINE_KEY_CONTEXT,
            (false, true, _) => EMPTY_KEY_CONTEXT,
            (false, false, true) => SELECTED_KEY_CONTEXT,
            (false, false, false) => KEY_CONTEXT,
        }
    }

    fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref().filter(|_| !self.is_empty())?;
        let shown = layout.offset_at(position - layout.origin);
        Some(if self.is_masked {
            self.buffer.grapheme_offset(shown / MASK.len())
        } else {
            shown
        })
    }

    fn shown_text(&self) -> String {
        if self.is_masked {
            MASK.repeat(self.buffer.graphemes_before(self.buffer.text().len()))
        } else {
            self.buffer.text().to_string()
        }
    }

    fn shown_offset(&self, offset: usize) -> usize {
        if self.is_masked {
            self.buffer.graphemes_before(offset) * MASK.len()
        } else {
            offset
        }
    }

    fn shown_range(&self, range: &Range<usize>) -> Range<usize> {
        self.shown_offset(range.start)..self.shown_offset(range.end)
    }

    fn shown(&self, style: &TextStyle) -> (SharedString, Vec<TextRun>) {
        let (text, color) = if self.is_empty() {
            (self.placeholder.clone(), rgb(theme::TEXT_FAINT).into())
        } else {
            (SharedString::from(self.shown_text()), style.color)
        };
        let runs = self.text_runs(&TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        (text, runs)
    }

    fn text_runs(&self, base: &TextRun) -> Vec<TextRun> {
        let Some(marked) = self.buffer.marked().map(|range| self.shown_range(range)) else {
            return vec![base.clone()];
        };
        let plain = |len| TextRun {
            len,
            ..base.clone()
        };
        let composed = TextRun {
            underline: Some(UnderlineStyle {
                color: Some(base.color),
                thickness: px(1.),
                wavy: false,
            }),
            ..plain(marked.len())
        };
        [plain(marked.start), composed, plain(base.len - marked.end)]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.is_masked {
            return None;
        }
        let range = self.buffer.utf8_range(&range_utf16);
        adjusted_range.replace(self.buffer.utf16_range(&range));
        self.buffer.text().get(range).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.utf16_range(self.buffer.selection()),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer
            .marked()
            .map(|range| self.buffer.utf16_range(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, TextBuffer::finish_composition);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|range| self.buffer.utf8_range(&range));
        self.edit(window, cx, |buffer| buffer.insert(range, text));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selection_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16.map(|range| self.buffer.utf8_range(&range));
        self.edit(window, cx, |buffer| {
            buffer.compose(range, text, selection_utf16);
        });
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.buffer.utf8_range(&range_utf16);
        self.edit(window, cx, |buffer| buffer.select(range));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.shown_range(&self.buffer.utf8_range(&range_utf16));
        layout
            .selected_rows(&range, bounds.size.width)
            .into_iter()
            .next()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.offset_at(point)
            .map(|offset| self.buffer.to_utf16(offset))
    }
}

impl TextInput {
    fn bind_actions(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &Backspace, window, cx| {
            this.edit(window, cx, TextBuffer::backspace);
        }))
        .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
        .on_action(cx.listener(|this, _: &Cut, window, cx| this.cut(window, cx)))
        .on_action(cx.listener(|this, _: &Delete, window, cx| {
            this.edit(window, cx, TextBuffer::delete);
        }))
        .on_action(cx.listener(|this, _: &DeleteToStart, window, cx| {
            this.edit(window, cx, TextBuffer::delete_to_start);
        }))
        .on_action(cx.listener(|this, _: &DeleteWord, window, cx| {
            this.edit(window, cx, TextBuffer::delete_word);
        }))
        .on_action(cx.listener(|this, _: &DeleteWordForward, window, cx| {
            this.edit(window, cx, TextBuffer::delete_word_forward);
        }))
        .on_action(cx.listener(|this, _: &End, window, cx| {
            this.edit(window, cx, TextBuffer::end);
        }))
        .on_action(cx.listener(|this, _: &Home, window, cx| {
            this.edit(window, cx, TextBuffer::home);
        }))
        .on_action(cx.listener(|this, _: &InsertNewline, window, cx| {
            this.insert_newline(window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveDown, window, cx| {
            this.move_rows(1., false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MoveUp, window, cx| {
            this.move_rows(-1., false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectDown, window, cx| {
            this.move_rows(1., true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectUp, window, cx| {
            this.move_rows(-1., true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &Left, window, cx| {
            this.edit(window, cx, TextBuffer::left);
        }))
        .on_action(cx.listener(|this, _: &Right, window, cx| {
            this.edit(window, cx, TextBuffer::right);
        }))
        .on_action(cx.listener(|this, _: &WordLeft, window, cx| {
            this.edit(window, cx, TextBuffer::word_left);
        }))
        .on_action(cx.listener(|this, _: &WordRight, window, cx| {
            this.edit(window, cx, TextBuffer::word_right);
        }))
        .on_action(cx.listener(|this, _: &SelectLeft, window, cx| {
            this.edit(window, cx, TextBuffer::select_left);
        }))
        .on_action(cx.listener(|this, _: &SelectRight, window, cx| {
            this.edit(window, cx, TextBuffer::select_right);
        }))
        .on_action(cx.listener(|this, _: &SelectWordLeft, window, cx| {
            this.edit(window, cx, TextBuffer::select_word_left);
        }))
        .on_action(cx.listener(|this, _: &SelectWordRight, window, cx| {
            this.edit(window, cx, TextBuffer::select_word_right);
        }))
        .on_action(cx.listener(|this, _: &SelectHome, window, cx| {
            this.edit(window, cx, TextBuffer::select_home);
        }))
        .on_action(cx.listener(|this, _: &SelectEnd, window, cx| {
            this.edit(window, cx, TextBuffer::select_end);
        }))
        .on_action(cx.listener(|this, _: &Paste, window, cx| this.paste(window, cx)))
        .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
            this.select_all(window, cx);
        }))
        .on_action(cx.listener(|this, _: &Undo, window, cx| {
            this.edit(window, cx, |buffer| {
                let _ = buffer.undo();
            });
        }))
        .on_action(cx.listener(|this, _: &Redo, window, cx| {
            this.edit(window, cx, |buffer| {
                let _ = buffer.redo();
            });
        }))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_focused = self.focus.is_focused(window);
        if is_focused && !self.caret.is_active() {
            self.reset_blink(cx);
        } else if !is_focused && self.caret.is_active() {
            self.is_selecting = false;
            self.stop_blink();
        }
        Self::bind_actions(div(), cx)
            .key_context(self.key_context())
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::place_cursor))
            .on_mouse_move(cx.listener(Self::drag_selection))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.is_selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.is_selecting = false),
            )
            .w_full()
            .py(px(4.))
            .child(InputText { input: cx.entity() })
    }
}

struct InputText {
    input: Entity<TextInput>,
}

struct InputTextPrepaint {
    layout: Rc<TextLayout>,
    highlights: Vec<Bounds<Pixels>>,
    highlight_color: Rgba,
}

impl Element for InputText {
    type RequestLayoutState = ();
    type PrepaintState = InputTextPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let line_height = window.line_height();
        let min_height = line_height * f32::from(input.rows);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !input.grows() {
            style.size.height = min_height.into();
            return (window.request_layout(style, [], cx), ());
        }

        let max_height = line_height * f32::from(input.max_rows);
        let (text, runs) = input.shown(&window.text_style());
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
            });
            let height = shape(text.clone(), &runs, width, window)
                .iter()
                .fold(px(0.), |height, line| {
                    height + line.size(line_height).height
                });
            size(
                width.unwrap_or_default(),
                height.max(min_height).min(max_height),
            )
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let buffer = &input.buffer;
        let (text, runs) = input.shown(&window.text_style());
        let line_height = window.line_height();
        let wrap_width = input.wraps().then_some(bounds.size.width);
        let shaped = shape(text, &runs, wrap_width, window);
        let mut start = 0;
        let lines = shaped
            .into_iter()
            .map(|line| {
                let line_start = start;
                start += line.len() + 1;
                (line_start, line)
            })
            .collect();
        let mut layout = TextLayout {
            lines,
            line_height,
            origin: bounds.origin,
            scroll: point(px(0.), px(0.)),
        };

        let cursor = layout.position(input.shown_offset(buffer.cursor()));
        let previous = input.layout.as_ref().map(|layout| layout.scroll);
        let previous = previous.unwrap_or_default();
        if input.focus.is_focused(window) {
            layout.scroll = point(
                reveal(
                    previous.x,
                    cursor.x..cursor.x + CURSOR_WIDTH,
                    bounds.size.width,
                ),
                reveal(
                    previous.y,
                    cursor.y..cursor.y + line_height,
                    bounds.size.height,
                ),
            );
        }
        layout.origin = bounds.origin - layout.scroll;

        let selection = input.shown_range(buffer.selection());
        let (highlights, highlight_color) = if selection.is_empty() {
            let caret = input.caret.is_visible().then(|| {
                let caret_height = (line_height - CURSOR_INSET * 2.).max(px(10.));
                let caret_origin = layout.origin + cursor + point(px(0.), CURSOR_INSET);
                Bounds::new(caret_origin, size(CURSOR_WIDTH, caret_height))
            });
            (caret.into_iter().collect(), rgb(theme::TEXT))
        } else {
            (
                layout.selected_rows(&selection, bounds.size.width),
                rgba(SELECTION_COLOR),
            )
        };
        InputTextPrepaint {
            layout: Rc::new(layout),
            highlights,
            highlight_color,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.focus_handle(cx);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        let layout = &prepaint.layout;
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if focus.is_focused(window) {
                for highlight in &prepaint.highlights {
                    window.paint_quad(fill(*highlight, prepaint.highlight_color));
                }
            }
            let mut top = layout.origin.y;
            for (_, line) in &layout.lines {
                let bottom = top + line.size(layout.line_height).height;
                if bottom > bounds.top() && top < bounds.bottom() {
                    let painted = line.paint(
                        point(layout.origin.x, top),
                        layout.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    if let Err(err) = painted {
                        tracing::warn!(error = %err, "failed to paint the input text");
                    }
                }
                top = bottom;
            }
        });

        let layout = Rc::clone(layout);
        self.input
            .update(cx, |input, _| input.layout = Some(layout));
    }
}

fn shape(
    text: SharedString,
    runs: &[TextRun],
    wrap_width: Option<Pixels>,
    window: &Window,
) -> Vec<WrappedLine> {
    let font_size = window.text_style().font_size.to_pixels(window.rem_size());
    window
        .text_system()
        .shape_text(text, font_size, runs, wrap_width, None)
        .inspect_err(|err| tracing::warn!(error = %err, "failed to shape the input text"))
        .map_or_default(|lines| lines.into_iter().collect())
}

fn reveal(scroll: Pixels, target: Range<Pixels>, viewport: Pixels) -> Pixels {
    scroll
        .min(target.start)
        .max(target.end - viewport)
        .max(px(0.))
}

fn is_png(entry: &ClipboardEntry) -> bool {
    matches!(entry, ClipboardEntry::Image(image) if image.format == ImageFormat::Png)
}

use std::ops::Range;

use gpui::{
    App, Bounds, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div,
    fill, point, prelude::*, px, relative, rgb, rgba, size,
};

use super::text_buffer::TextBuffer;
use super::theme;

const KEY_CONTEXT: &str = "SearchInput";
const PLACEHOLDER: &str = "Search vault... (e.g. kind:screenshot tag:rust)";
const CURSOR_WIDTH: Pixels = px(2.);
const SELECTION_COLOR: u32 = 0x7aa2_f74d;

actions!(
    search_input,
    [
        Backspace,
        Delete,
        DeleteToStart,
        DeleteWord,
        End,
        Home,
        Left,
        Paste,
        Right,
        SelectAll,
    ]
);

pub fn key_bindings() -> [KeyBinding; 10] {
    let context = Some(KEY_CONTEXT);
    [
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("ctrl-u", DeleteToStart, context),
        KeyBinding::new("ctrl-w", DeleteWord, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("ctrl-a", SelectAll, context),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryEdited(pub String);

pub struct SearchInput {
    focus: FocusHandle,
    buffer: TextBuffer,
    layout: Option<LineLayout>,
}

struct LineLayout {
    line: ShapedLine,
    origin: Point<Pixels>,
}

impl EventEmitter<QueryEdited> for SearchInput {}

impl SearchInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            buffer: TextBuffer::default(),
            layout: None,
        }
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
            cx.emit(QueryEdited(self.buffer.text().to_string()));
        }
        cx.notify();
    }

    fn paste(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.edit(window, cx, |buffer| buffer.insert(None, &text));
        }
    }

    fn place_cursor(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.offset_at(event.position).unwrap_or_default();
        self.edit(window, cx, |buffer| buffer.move_to(offset));
        window.focus(&self.focus, cx);
    }

    fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref().filter(|_| !self.is_empty())?;
        Some(
            layout
                .line
                .closest_index_for_x(position.x - layout.origin.x),
        )
    }

    fn text_runs(&self, base: &TextRun) -> Vec<TextRun> {
        let Some(marked) = self.buffer.marked() else {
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

impl Focusable for SearchInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for SearchInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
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
        let LineLayout { line, origin } = self.layout.as_ref()?;
        let range = self.buffer.utf8_range(&range_utf16);
        Some(Bounds::from_corners(
            point(origin.x + line.x_for_index(range.start), bounds.top()),
            point(origin.x + line.x_for_index(range.end), bounds.bottom()),
        ))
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

impl Render for SearchInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|this, _: &Backspace, window, cx| {
                this.edit(window, cx, TextBuffer::backspace);
            }))
            .on_action(cx.listener(|this, _: &Delete, window, cx| {
                this.edit(window, cx, TextBuffer::delete);
            }))
            .on_action(cx.listener(|this, _: &DeleteToStart, window, cx| {
                this.edit(window, cx, TextBuffer::delete_to_start);
            }))
            .on_action(cx.listener(|this, _: &DeleteWord, window, cx| {
                this.edit(window, cx, TextBuffer::delete_word);
            }))
            .on_action(cx.listener(|this, _: &End, window, cx| {
                this.edit(window, cx, TextBuffer::end);
            }))
            .on_action(cx.listener(|this, _: &Home, window, cx| {
                this.edit(window, cx, TextBuffer::home);
            }))
            .on_action(cx.listener(|this, _: &Left, window, cx| {
                this.edit(window, cx, TextBuffer::left);
            }))
            .on_action(cx.listener(|this, _: &Paste, window, cx| this.paste(window, cx)))
            .on_action(cx.listener(|this, _: &Right, window, cx| {
                this.edit(window, cx, TextBuffer::right);
            }))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                this.select_all(window, cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::place_cursor))
            .w_full()
            .py(px(4.))
            .child(InputLine { input: cx.entity() })
    }
}

struct InputLine {
    input: Entity<SearchInput>,
}

struct InputLinePrepaint {
    layout: LineLayout,
    highlight: PaintQuad,
}

impl Element for InputLine {
    type RequestLayoutState = ();
    type PrepaintState = InputLinePrepaint;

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
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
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
        let style = window.text_style();
        let (text, color) = if input.is_empty() {
            (
                SharedString::from(PLACEHOLDER),
                rgb(theme::TEXT_FAINT).into(),
            )
        } else {
            (SharedString::from(buffer.text().to_string()), style.color)
        };
        let runs = input.text_runs(&TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);

        let cursor_x = line.x_for_index(buffer.cursor());
        let overflow = (cursor_x + CURSOR_WIDTH - bounds.size.width).max(px(0.));
        let origin = point(bounds.left() - overflow, bounds.top());
        let selection = buffer.selection();
        let highlight = if selection.is_empty() {
            fill(
                Bounds::new(
                    point(origin.x + cursor_x, bounds.top()),
                    size(CURSOR_WIDTH, bounds.size.height),
                ),
                rgb(theme::ACCENT),
            )
        } else {
            fill(
                Bounds::from_corners(
                    point(origin.x + line.x_for_index(selection.start), bounds.top()),
                    point(origin.x + line.x_for_index(selection.end), bounds.bottom()),
                ),
                rgba(SELECTION_COLOR),
            )
        };
        InputLinePrepaint {
            layout: LineLayout { line, origin },
            highlight,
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

        let LineLayout { line, origin } = &prepaint.layout;
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if focus.is_focused(window) {
                window.paint_quad(prepaint.highlight.clone());
            }
            let painted = line.paint(
                *origin,
                window.line_height(),
                TextAlign::Left,
                None,
                window,
                cx,
            );
            if let Err(err) = painted {
                tracing::warn!(error = %err, "failed to paint the search text");
            }
        });

        let layout = LineLayout {
            line: line.clone(),
            origin: *origin,
        };
        self.input
            .update(cx, |input, _| input.layout = Some(layout));
    }
}

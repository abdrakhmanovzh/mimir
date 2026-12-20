use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Div, Element, ElementId, EntityId, GlobalElementId,
    Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Position, ScrollHandle, Style,
    UniformListScrollHandle, Window, div, fill, point, prelude::*, px, rgb, size,
};

use super::theme;

const THUMB_WIDTH: Pixels = px(4.);
const THUMB_RADIUS: Pixels = px(2.);
const EDGE_INSET: Pixels = px(2.);
const TRACK_MARGIN: Pixels = px(4.);
const MIN_THUMB: Pixels = px(28.);
const HIT_WIDTH: Pixels = px(12.);
const REST_OPACITY: f32 = 0.32;
const HOVER_OPACITY: f32 = 0.55;
const DRAG_OPACITY: f32 = 0.72;

type Grab = Rc<Cell<Option<Pixels>>>;

pub struct Scrollbar {
    id: ElementId,
    handle: ScrollHandle,
}

pub fn vertical(id: impl Into<ElementId>, handle: &ScrollHandle) -> Scrollbar {
    Scrollbar {
        id: id.into(),
        handle: handle.clone(),
    }
}

pub fn for_list(id: impl Into<ElementId>, handle: &UniformListScrollHandle) -> Scrollbar {
    vertical(id, &handle.0.borrow().base_handle)
}

pub fn overlay(viewport: impl IntoElement, scrollbar: Scrollbar) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(viewport)
        .child(scrollbar)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    top: Pixels,
    length: Pixels,
    thumb_start: Pixels,
    thumb_length: Pixels,
    max_scroll: Pixels,
}

impl Track {
    fn measure(
        viewport_top: Pixels,
        viewport_height: Pixels,
        max_scroll: Pixels,
        offset: Pixels,
    ) -> Option<Self> {
        let length = viewport_height - TRACK_MARGIN * 2.;
        if max_scroll <= px(0.) || length <= px(0.) {
            return None;
        }
        let visible = viewport_height / (viewport_height + max_scroll);
        let thumb_length = (length * visible).max(MIN_THUMB).min(length);
        let progress = (-offset / max_scroll).clamp(0., 1.);
        Some(Self {
            top: viewport_top + TRACK_MARGIN,
            length,
            thumb_start: (length - thumb_length) * progress,
            thumb_length,
            max_scroll,
        })
    }

    fn thumb_top(&self) -> Pixels {
        self.top + self.thumb_start
    }

    fn grab(&self, pointer: Pixels) -> Pixels {
        let within = pointer - self.thumb_top();
        if within >= px(0.) && within <= self.thumb_length {
            within
        } else {
            self.thumb_length / 2.
        }
    }

    fn offset_for(&self, pointer: Pixels, grab: Pixels) -> Pixels {
        let travel = self.length - self.thumb_length;
        if travel <= px(0.) {
            return px(0.);
        }
        let start = (pointer - self.top - grab).clamp(px(0.), travel);
        -(self.max_scroll * (start / travel))
    }
}

pub struct Prepared {
    track: Track,
    right: Pixels,
    hitbox: Hitbox,
    grab: Grab,
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<Prepared>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        let grab = id.map_or_default(|id| {
            window.with_element_state(id, |state: Option<Grab>, _| {
                let state = state.unwrap_or_default();
                (Rc::clone(&state), state)
            })
        });
        let viewport = self.handle.bounds();
        let Some(track) = Track::measure(
            viewport.top(),
            viewport.size.height,
            self.handle.max_offset().y,
            self.handle.offset().y,
        ) else {
            grab.set(None);
            return None;
        };
        let strip = Bounds::new(
            point(viewport.right() - HIT_WIDTH, viewport.top()),
            size(HIT_WIDTH, viewport.size.height),
        );
        Some(Prepared {
            track,
            right: viewport.right(),
            hitbox: window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll),
            grab,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        prepared: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        let Some(Prepared {
            track,
            right,
            hitbox,
            grab,
        }) = prepared.take()
        else {
            return;
        };
        let hovered = hitbox.is_hovered(window);
        let opacity = match (grab.get(), hovered) {
            (Some(_), _) => DRAG_OPACITY,
            (None, true) => HOVER_OPACITY,
            (None, false) => REST_OPACITY,
        };
        let thumb = Bounds::new(
            point(right - EDGE_INSET - THUMB_WIDTH, track.thumb_top()),
            size(THUMB_WIDTH, track.thumb_length),
        );
        window.paint_quad(
            fill(thumb, Hsla::from(rgb(theme::TEXT_FAINT)).opacity(opacity))
                .corner_radii(THUMB_RADIUS),
        );
        window.set_cursor_style(CursorStyle::Arrow, &hitbox);

        let view = window.current_view();
        listen_down(&self.handle, track, &hitbox, &grab, view, window);
        listen_move(
            &self.handle,
            track,
            hitbox,
            Rc::clone(&grab),
            view,
            hovered,
            window,
        );
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && grab.take().is_some()
            {
                cx.notify(view);
            }
        });
    }
}

fn scroll_to(handle: &ScrollHandle, y: Pixels) {
    handle.set_offset(point(handle.offset().x, y));
}

fn listen_down(
    handle: &ScrollHandle,
    track: Track,
    hitbox: &Hitbox,
    grab: &Grab,
    view: EntityId,
    window: &mut Window,
) {
    let handle = handle.clone();
    let hitbox = hitbox.clone();
    let grab = Rc::clone(grab);
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble
            || event.button != MouseButton::Left
            || !hitbox.is_hovered(window)
        {
            return;
        }
        let pointer = event.position.y;
        let held = track.grab(pointer);
        grab.set(Some(held));
        scroll_to(&handle, track.offset_for(pointer, held));
        window.capture_pointer(hitbox.id);
        cx.stop_propagation();
        cx.notify(view);
    });
}

fn listen_move(
    handle: &ScrollHandle,
    track: Track,
    hitbox: Hitbox,
    grab: Grab,
    view: EntityId,
    hovered: bool,
    window: &mut Window,
) {
    let handle = handle.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        match grab.get() {
            Some(held) if event.dragging() => {
                scroll_to(&handle, track.offset_for(event.position.y, held));
                cx.stop_propagation();
                cx.notify(view);
            }
            Some(_) => {
                grab.set(None);
                cx.notify(view);
            }
            None if hitbox.is_hovered(window) != hovered => cx.notify(view),
            None => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_geometry_follows_scroll_offset() {
        let cases = [
            (px(208.), px(0.), px(0.), None),
            (px(8.), px(100.), px(0.), None),
            (px(208.), px(208.), px(0.), Some((px(0.), px(100.)))),
            (px(208.), px(208.), px(-104.), Some((px(50.), px(100.)))),
            (px(208.), px(208.), px(-208.), Some((px(100.), px(100.)))),
            (px(208.), px(208.), px(-500.), Some((px(100.), px(100.)))),
            (px(208.), px(208.), px(40.), Some((px(0.), px(100.)))),
            (px(208.), px(100_000.), px(0.), Some((px(0.), MIN_THUMB))),
            (px(20.), px(100.), px(0.), Some((px(0.), px(12.)))),
        ];
        for (height, max_scroll, offset, expected) in cases {
            let thumb = Track::measure(px(10.), height, max_scroll, offset)
                .map(|track| (track.thumb_start, track.thumb_length));
            assert_eq!(thumb, expected, "{height:?} {max_scroll:?} {offset:?}");
        }
    }

    #[test]
    fn dragging_maps_pointer_to_clamped_scroll_offset() {
        let track = Track::measure(px(0.), px(208.), px(208.), px(0.));
        let flat = Track::measure(px(0.), px(20.), px(100.), px(0.));
        let cases = [
            (track, px(54.), px(54.), px(0.)),
            (track, px(54.), px(104.), px(-104.)),
            (track, px(54.), px(1_000.), px(-208.)),
            (track, px(54.), px(-100.), px(0.)),
            (track, px(4.), px(4.), px(0.)),
            (track, px(129.), px(129.), px(-156.)),
            (track, px(204.), px(204.), px(-208.)),
            (flat, px(10.), px(500.), px(0.)),
        ];
        for (track, press, pointer, expected) in cases {
            let offset = track.map(|track| track.offset_for(pointer, track.grab(press)));
            assert_eq!(offset, Some(expected), "{press:?} {pointer:?}");
        }
    }
}

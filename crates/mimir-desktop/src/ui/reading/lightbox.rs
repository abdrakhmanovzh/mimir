use mimir_cli::presentation::{self, single_line};
use rune::{Color, El, Image, SurfaceFit, col, el, row, text};

use super::super::state::Ui;
use super::super::theme::{
    self, CONTROL_HEIGHT, CONTROL_RADIUS, GUTTER, RING_WIDTH, SHEET_BAR, SHEET_INSET,
};
use super::super::widgets::{pixels, pressable};

fn light_ink() -> Color {
    Color::srgb(0x00f1_ece6)
}

fn dark_button(key: &str, name: &str) -> El {
    pressable(row(), name)
        .key(key)
        .h(CONTROL_HEIGHT)
        .px(14.0)
        .center()
        .radius(CONTROL_RADIUS)
        .fill(light_ink().alpha(0.09))
        .hover_fill(light_ink().alpha(0.16))
        .focus_ring(RING_WIDTH, 1.0, light_ink())
        .child(
            text(name)
                .font(theme::ui(13.0, 550.0))
                .color(light_ink().alpha(0.88)),
        )
}

#[must_use]
pub fn image(ui: &Ui) -> Option<Image> {
    let is_loaded = ui.recall.selected_detail().is_some();
    ui.images
        .preview()
        .filter(|_| is_loaded && ui.recall.preview.ready().is_some())
        .cloned()
        .or_else(|| {
            ui.recall
                .selected_item()
                .and_then(|item| ui.images.thumbnail(item))
        })
        .filter(|image| image.error().is_none())
}

#[must_use]
pub fn lightbox(ui: &Ui, is_zoomed: bool, size: (f32, f32)) -> Option<El> {
    let image = image(ui)?;
    let stage = if let (true, Some([wide, tall])) = (is_zoomed, image.size()) {
        el().key("lightbox-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll_xy()
            .child(
                el().size(pixels(wide), pixels(tall))
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            )
    } else {
        el().w_full()
            .grow(1.0)
            .min_h(0.0)
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
    };
    let title = ui
        .recall
        .selected_item()
        .map_or_default(|item| single_line(&presentation::title(item)));
    let bar = row()
        .w_full()
        .h(SHEET_BAR)
        .pl(GUTTER)
        .pr(SHEET_INSET)
        .gap(8.0)
        .center_y()
        .child(
            text(title)
                .font(theme::title(14.5))
                .color(light_ink())
                .truncate()
                .grow(1.0)
                .shrink(),
        )
        .children(image.size().map(|[wide, tall]| {
            text(format!("{wide} × {tall}"))
                .font(theme::ui(12.5, 400.0))
                .color(light_ink().alpha(0.55))
                .pr(6.0)
        }))
        .child(
            dark_button(
                "lightbox-zoom",
                if is_zoomed { "Fit" } else { "Actual size" },
            )
            .on_press(|ui: &mut Ui| {
                ui.lightbox = ui.lightbox.map(|is_zoomed| !is_zoomed);
            }),
        )
        .child(dark_button("lightbox-close", "Close").on_press(|ui: &mut Ui| ui.lightbox = None));
    Some(
        col()
            .key("lightbox")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .size(size.0, size.1)
            .fill(Color::srgb(0x0011_0f0e))
            .modal_tx(false, |ui: &mut Ui, _| ui.lightbox = None)
            .child(bar)
            .child(
                pressable(col(), "Toggle the zoom")
                    .key("lightbox-stage")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .px(32.0)
                    .pb(32.0)
                    .child(stage)
                    .on_press(|ui: &mut Ui| {
                        ui.lightbox = ui.lightbox.map(|is_zoomed| !is_zoomed);
                    }),
            ),
    )
}

use std::fmt;

use ksni::menu::StandardItem;
use ksni::{Handle, Icon, MenuItem, OfflineReason, ToolTip, Tray, TrayMethods};
use tokio::sync::mpsc::UnboundedSender;

use super::TrayEvent;
use crate::error::{PlatformError, PlatformResult};

const APP_ID: &str = "mimir";
const TITLE: &str = "Mimir";
const TOOLTIP: &str = "Mimir — Personal Capture Vault";

const ICON_SIZE: u16 = 32;
const SUBSAMPLES: u16 = 4;
const SAMPLES_PER_PIXEL: u32 = 16;
const CENTER: f32 = 16.;
const PLATE_HALF_SIZE: f32 = 15.;
const PLATE_RADIUS: f32 = 7.;
const GRID_CENTER: f32 = 12.;
const GRID_SCALE: f32 = 17. / 14.;
const STROKE_HALF_THICKNESS: f32 = 1.5 / GRID_SCALE;
const RUNE_TOP: f32 = 3.;
const RUNE_BOTTOM: f32 = 21.;
const MANNAZ_STROKES: [[(f32, f32); 2]; 4] = [
    [(5., 3.), (5., 21.)],
    [(19., 3.), (19., 21.)],
    [(5., 3.), (19., 12.)],
    [(19., 3.), (5., 12.)],
];
const PLATE_RGB: [u8; 3] = [0x15, 0x19, 0x1c];
const RUNE_RGB: [u8; 3] = [0xd4, 0xa2, 0x54];

pub struct TrayService(Handle<MimirTray>);

impl fmt::Debug for TrayService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrayService").finish_non_exhaustive()
    }
}

impl TrayService {
    pub async fn spawn(events: UnboundedSender<TrayEvent>) -> PlatformResult<Self> {
        MimirTray { events }
            .assume_sni_available(true)
            .spawn()
            .await
            .map(Self)
            .map_err(|err| PlatformError::Tray(err.to_string()))
    }
}

impl Drop for TrayService {
    fn drop(&mut self) {
        drop(self.0.shutdown());
    }
}

struct MimirTray {
    events: UnboundedSender<TrayEvent>,
}

impl MimirTray {
    fn emit(&self, event: TrayEvent) {
        if self.events.send(event).is_err() {
            tracing::debug!(?event, "tray event arrived after shutdown");
        }
    }
}

impl Tray for MimirTray {
    fn id(&self) -> String {
        APP_ID.into()
    }

    fn title(&self) -> String {
        TITLE.into()
    }

    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![Icon {
            width: ICON_SIZE.into(),
            height: ICON_SIZE.into(),
            data: render_icon(),
        }]
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: TOOLTIP.into(),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32) {
        self.emit(TrayEvent::Toggle);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            item("Open Mimir", TrayEvent::Toggle),
            item("Capture Clipboard", TrayEvent::Capture),
            item("Capture Screenshot", TrayEvent::CaptureScreenshot),
            MenuItem::Separator,
            item("Quit", TrayEvent::Quit),
        ]
    }

    fn watcher_online(&self) {
        tracing::debug!("system tray host is available");
    }

    fn watcher_offline(&self, reason: OfflineReason) -> bool {
        tracing::info!(?reason, "no system tray host, waiting for one to appear");
        true
    }
}

fn item(label: &str, event: TrayEvent) -> MenuItem<MimirTray> {
    StandardItem {
        label: label.into(),
        activate: Box::new(move |tray: &mut MimirTray| tray.emit(event)),
        ..StandardItem::default()
    }
    .into()
}

fn render_icon() -> Vec<u8> {
    (0..ICON_SIZE)
        .flat_map(|row| (0..ICON_SIZE).flat_map(move |column| icon_pixel(column, row)))
        .collect()
}

fn icon_pixel(column: u16, row: u16) -> [u8; 4] {
    let (mut plate, mut rune) = (0, 0);
    for step_y in 0..SUBSAMPLES {
        for step_x in 0..SUBSAMPLES {
            let x = sample_offset(column, step_x);
            let y = sample_offset(row, step_y);
            if is_on_plate(x, y) {
                plate += 1;
                rune += u32::from(is_on_rune(x, y));
            }
        }
    }
    let [red, green, blue] = [0, 1, 2].map(|channel| {
        let mixed =
            u32::from(RUNE_RGB[channel]) * rune + u32::from(PLATE_RGB[channel]) * (plate - rune);
        to_byte(mixed / plate.max(1))
    });
    [to_byte(plate * 255 / SAMPLES_PER_PIXEL), red, green, blue]
}

fn sample_offset(pixel: u16, step: u16) -> f32 {
    f32::from(pixel) + (f32::from(step) + 0.5) / f32::from(SUBSAMPLES) - CENTER
}

fn is_on_plate(x: f32, y: f32) -> bool {
    let inner = PLATE_HALF_SIZE - PLATE_RADIUS;
    (x.abs() - inner)
        .max(0.)
        .hypot((y.abs() - inner).max(0.))
        .le(&PLATE_RADIUS)
}

fn is_on_rune(x: f32, y: f32) -> bool {
    let point = (x / GRID_SCALE + GRID_CENTER, y / GRID_SCALE + GRID_CENTER);
    (RUNE_TOP..=RUNE_BOTTOM).contains(&point.1)
        && MANNAZ_STROKES
            .iter()
            .any(|stroke| distance_to_stroke(point, stroke) <= STROKE_HALF_THICKNESS)
}

fn distance_to_stroke((x, y): (f32, f32), [start, end]: &[(f32, f32); 2]) -> f32 {
    let (run, rise) = (end.0 - start.0, end.1 - start.1);
    let (from_start_x, from_start_y) = (x - start.0, y - start.1);
    let along = (from_start_x * run + from_start_y * rise) / (run * run + rise * rise);
    let along = along.clamp(0., 1.);
    (from_start_x - along * run).hypot(from_start_y - along * rise)
}

fn to_byte(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

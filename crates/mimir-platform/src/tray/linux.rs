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
const PLATE_RADIUS: f32 = 8.;
const WAVE_HALF_LENGTH: f32 = 10.;
const WAVE_AMPLITUDE: f32 = 5.5;
const WAVE_HALF_THICKNESS: f32 = 1.75;
const PLATE_RGB: [u8; 3] = [0x7a, 0xa2, 0xf7];
const WAVE_RGB: [u8; 3] = [0x16, 0x17, 0x1b];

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
    let (mut plate, mut wave) = (0, 0);
    for step_y in 0..SUBSAMPLES {
        for step_x in 0..SUBSAMPLES {
            let x = sample_offset(column, step_x);
            let y = sample_offset(row, step_y);
            if is_on_plate(x, y) {
                plate += 1;
                wave += u32::from(is_on_wave(x, y));
            }
        }
    }
    let [red, green, blue] = [0, 1, 2].map(|channel| {
        let mixed =
            u32::from(WAVE_RGB[channel]) * wave + u32::from(PLATE_RGB[channel]) * (plate - wave);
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

fn is_on_wave(x: f32, y: f32) -> bool {
    let along = x.clamp(-WAVE_HALF_LENGTH, WAVE_HALF_LENGTH);
    let (sin, cos) = (along * std::f32::consts::PI / WAVE_HALF_LENGTH).sin_cos();
    let slope = cos * WAVE_AMPLITUDE * std::f32::consts::PI / WAVE_HALF_LENGTH;
    let across = (-WAVE_AMPLITUDE).mul_add(sin, y) / slope.hypot(1.);
    across.hypot(x - along) <= WAVE_HALF_THICKNESS
}

fn to_byte(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

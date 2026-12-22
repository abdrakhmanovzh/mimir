use mimir_platform::{PlatformError, PlatformResult};
use rune::{SvgRasterOptions, Tray, TrayError, TrayEvent, TrayIcon, TrayItem, TraySpec};
use tokio::sync::mpsc;

use super::{APP_ID, APP_NAME};
use crate::ui::icons::{MARK, MARK_GEM};

const TOOLTIP: &str = "Mimir — Personal Capture Vault";
const APP_ICON: &str = include_str!("../../../../packaging/mimir.svg");
const ICON_SIZE: u32 = 32;
const EXTRA_ICON_SIZES: [u32; 4] = [16, 22, 44, 64];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Toggle,
    Capture,
    CaptureScreenshot,
    Quit,
}

impl TrayCommand {
    const ALL: [Self; 4] = [
        Self::Toggle,
        Self::Capture,
        Self::CaptureScreenshot,
        Self::Quit,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Capture => "capture",
            Self::CaptureScreenshot => "capture-screenshot",
            Self::Quit => "quit",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Toggle => "Open Mimir",
            Self::Capture => "Capture Clipboard",
            Self::CaptureScreenshot => "Capture Screenshot",
            Self::Quit => "Quit",
        }
    }

    fn item(self) -> TrayItem {
        TrayItem::Action {
            id: self.id().into(),
            label: self.label().into(),
            enabled: true,
        }
    }

    fn from_event(event: &TrayEvent) -> Option<Self> {
        match event {
            TrayEvent::Activate { .. } => Some(Self::Toggle),
            TrayEvent::Menu(id) => Self::ALL.into_iter().find(|command| command.id() == id),
            _ => None,
        }
    }
}

pub struct RuneTray {
    commands: mpsc::UnboundedReceiver<TrayCommand>,
    _tray: Tray,
}

impl RuneTray {
    pub fn new() -> PlatformResult<Self> {
        let (sender, commands) = mpsc::unbounded_channel();
        let spec = TraySpec::new(APP_ID, APP_NAME, icon(cfg!(target_os = "macos"))?)
            .tooltip(TOOLTIP)
            .menu(menu());
        let tray = Tray::new(spec, move |event| {
            if let TrayEvent::HostChanged(is_shown) = event {
                tracing::debug!(is_shown, "system tray host changed");
            }
            if let Some(command) = TrayCommand::from_event(&event)
                && sender.send(command).is_err()
            {
                tracing::debug!(?command, "tray command arrived after shutdown");
            }
        })
        .map_err(|err| match err {
            TrayError::Unsupported => PlatformError::Unsupported(err.to_string()),
            _ => PlatformError::Tray(err.to_string()),
        })?;
        Ok(Self {
            commands,
            _tray: tray,
        })
    }

    pub async fn next_command(&mut self) -> Option<TrayCommand> {
        self.commands.recv().await
    }
}

fn menu() -> Vec<TrayItem> {
    vec![
        TrayCommand::Toggle.item(),
        TrayCommand::Capture.item(),
        TrayCommand::CaptureScreenshot.item(),
        TrayItem::Separator,
        TrayCommand::Quit.item(),
    ]
}

fn icon(is_template: bool) -> PlatformResult<TrayIcon> {
    let svg = if is_template {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{}{}</svg>"#,
            MARK.body, MARK_GEM.body
        )
    } else {
        APP_ICON.into()
    };
    let bitmap = |size| {
        rune::svg_rgba_with_options(svg.as_bytes(), &SvgRasterOptions::new(size))
            .map(|(width, height, pixels)| TrayIcon::rgba(width, height, pixels))
            .map_err(|err| PlatformError::Tray(format!("failed to draw the icon: {err}")))
    };
    EXTRA_ICON_SIZES
        .into_iter()
        .try_fold(bitmap(ICON_SIZE)?, |icon, size| {
            Ok(icon.with_representation(bitmap(size)?))
        })
        .map(|icon| icon.template(is_template))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_item_and_the_primary_click_map_to_a_command() {
        let picked: Vec<_> = menu()
            .into_iter()
            .filter_map(|item| match item {
                TrayItem::Action { id, .. } => TrayCommand::from_event(&TrayEvent::Menu(id)),
                _ => None,
            })
            .collect();

        assert_eq!(picked, TrayCommand::ALL);
        assert_eq!(
            TrayCommand::from_event(&TrayEvent::Activate { token: None }),
            Some(TrayCommand::Toggle)
        );
    }

    #[test]
    fn both_icons_rasterize_at_every_size() {
        for is_template in [false, true] {
            let icon = icon(is_template).unwrap();
            let sizes: Vec<_> = icon
                .bitmaps()
                .map(|bitmap| {
                    assert!(bitmap.rgba.iter().any(|byte| *byte != 0));
                    (bitmap.width, bitmap.height)
                })
                .collect();

            assert_eq!(sizes, [32, 16, 22, 44, 64].map(|size| (size, size)));
        }
    }
}

use async_trait::async_trait;
use mimir_platform::{Clipboard, ClipboardContent, PlatformError, PlatformResult};
use rune::clipboard::{
    ClipboardOffer, clipboard_available_formats, clipboard_read_format, clipboard_write_formats,
};
use tokio::task::spawn_blocking;

const PNG: &str = "image/png";
const PLAIN_TEXT: &str = "text/plain";
const UTF8_TEXT: &str = "text/plain;charset=utf-8";
const X11_TEXT_TARGETS: [&str; 3] = ["UTF8_STRING", "STRING", "TEXT"];

#[derive(Debug, Clone, Copy, Default)]
pub struct RuneClipboard;

#[async_trait]
impl Clipboard for RuneClipboard {
    async fn read(&self) -> PlatformResult<Option<ClipboardContent>> {
        run_blocking(read).await
    }

    async fn write_text(&self, text: &str) -> PlatformResult<()> {
        write(ClipboardOffer::new().text(text)).await
    }

    async fn write_png(&self, png: &[u8]) -> PlatformResult<()> {
        write(ClipboardOffer::new().mime(PNG, png)).await
    }
}

fn read() -> PlatformResult<Option<ClipboardContent>> {
    let formats = clipboard_available_formats();
    if formats.iter().any(|format| format == PNG) {
        let png = clipboard_read_format(PNG).ok_or_else(|| unreadable("image"))?;
        return Ok((!png.is_empty()).then(|| ClipboardContent::ImagePng(png.into())));
    }
    match clipboard_read_format(UTF8_TEXT) {
        Some(text) if text.is_empty() => Ok(None),
        Some(text) => Ok(Some(ClipboardContent::Text(
            String::from_utf8_lossy(&text).into_owned(),
        ))),
        None if formats.iter().any(|format| is_text(format)) => Err(unreadable("text")),
        None => Ok(None),
    }
}

async fn write(offer: ClipboardOffer) -> PlatformResult<()> {
    if offer.is_empty() {
        return Err(PlatformError::Clipboard(
            "the content is too large for the clipboard".into(),
        ));
    }
    run_blocking(move || {
        clipboard_write_formats(offer).map_err(|err| PlatformError::Clipboard(err.to_string()))
    })
    .await
}

async fn run_blocking<T: Send + 'static>(
    task: impl FnOnce() -> PlatformResult<T> + Send + 'static,
) -> PlatformResult<T> {
    spawn_blocking(task)
        .await
        .map_err(|err| PlatformError::Clipboard(format!("clipboard task failed: {err}")))?
}

fn is_text(format: &str) -> bool {
    [PLAIN_TEXT, UTF8_TEXT]
        .iter()
        .any(|text| format.eq_ignore_ascii_case(text))
        || X11_TEXT_TARGETS.contains(&format)
}

fn unreadable(kind: &str) -> PlatformError {
    PlatformError::Clipboard(format!("the copied {kind} could not be read"))
}

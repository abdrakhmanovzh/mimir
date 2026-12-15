use std::future::Future;
use std::io;
use std::os::fd::OwnedFd;
use std::time::Duration;

use bytes::Bytes;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::process::Command;
use tokio::time::timeout;
use wl_clipboard_rs::{copy, paste};

use super::ClipboardContent;
use crate::command;
use crate::error::{PlatformError, PlatformResult};

const PNG_MIME: &str = "image/png";
const TEXT_MIMES: [&str; 6] = [
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(10);

enum Session {
    Wayland,
    X11,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer<'a> {
    Png,
    Text(&'a str),
}

impl<'a> Offer<'a> {
    fn preferred(available: &[&'a str]) -> Option<Self> {
        if available.contains(&PNG_MIME) {
            return Some(Self::Png);
        }
        TEXT_MIMES.iter().find_map(|known| {
            available
                .iter()
                .find(|mime| *mime == known)
                .map(|mime| Self::Text(mime))
        })
    }

    const fn mime(self) -> &'a str {
        match self {
            Self::Png => PNG_MIME,
            Self::Text(mime) => mime,
        }
    }

    fn into_content(self, data: Vec<u8>) -> Option<ClipboardContent> {
        if data.is_empty() {
            return None;
        }
        Some(match self {
            Self::Png => ClipboardContent::ImagePng(Bytes::from(data)),
            Self::Text(_) => ClipboardContent::Text(String::from_utf8_lossy(&data).into_owned()),
        })
    }
}

#[derive(Clone, Copy)]
enum Payload<'a> {
    Text(&'a str),
    Png(&'a [u8]),
}

impl<'a> Payload<'a> {
    const fn bytes(self) -> &'a [u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Png(png) => png,
        }
    }
}

pub(super) async fn read() -> PlatformResult<Option<ClipboardContent>> {
    with_transfer_timeout(async {
        match current_session()? {
            Session::Wayland => read_wayland().await,
            Session::X11 => read_x11().await,
        }
    })
    .await
}

pub(super) async fn write_text(text: &str) -> PlatformResult<()> {
    write(Payload::Text(text)).await
}

pub(super) async fn write_png(png: &[u8]) -> PlatformResult<()> {
    write(Payload::Png(png)).await
}

async fn write(payload: Payload<'_>) -> PlatformResult<()> {
    with_transfer_timeout(async {
        match current_session()? {
            Session::Wayland => write_wayland(payload).await,
            Session::X11 => write_x11(payload).await,
        }
    })
    .await
}

async fn with_transfer_timeout<T>(
    transfer: impl Future<Output = PlatformResult<T>>,
) -> PlatformResult<T> {
    timeout(TRANSFER_TIMEOUT, transfer).await.map_err(|_| {
        PlatformError::Clipboard(format!(
            "transfer did not complete within {TRANSFER_TIMEOUT:?}"
        ))
    })?
}

fn current_session() -> PlatformResult<Session> {
    let is_set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if is_set("WAYLAND_DISPLAY") {
        Ok(Session::Wayland)
    } else if is_set("DISPLAY") {
        Ok(Session::X11)
    } else {
        Err(PlatformError::Unsupported(
            "no Wayland or X11 session was found for clipboard access".into(),
        ))
    }
}

async fn read_wayland() -> PlatformResult<Option<ClipboardContent>> {
    let mimes = run_blocking(|| {
        paste::get_mime_types_ordered(paste::ClipboardType::Regular, paste::Seat::Unspecified)
    })
    .await?;
    let mimes = match mimes {
        Ok(mimes) => mimes,
        Err(err) if is_empty_clipboard(&err) => return Ok(None),
        Err(paste::Error::MissingProtocol { .. }) => return read_wl_paste().await,
        Err(err) => return Err(clipboard_error(&err)),
    };
    let available: Vec<&str> = mimes.iter().map(String::as_str).collect();
    let Some(offer) = Offer::preferred(&available) else {
        return Ok(None);
    };

    let mime = offer.mime().to_string();
    let contents = run_blocking(move || {
        paste::get_contents(
            paste::ClipboardType::Regular,
            paste::Seat::Unspecified,
            paste::MimeType::Specific(&mime),
        )
    })
    .await?;
    let reader = match contents {
        Ok((reader, _)) => reader,
        Err(err) if is_empty_clipboard(&err) => return Ok(None),
        Err(err) => return Err(clipboard_error(&err)),
    };

    let mut data = Vec::new();
    pipe::Receiver::from_owned_fd(OwnedFd::from(reader))
        .map_err(PlatformError::io("failed to open clipboard pipe"))?
        .read_to_end(&mut data)
        .await
        .map_err(PlatformError::io("failed to read clipboard"))?;
    Ok(offer.into_content(data))
}

async fn write_wayland(payload: Payload<'_>) -> PlatformResult<()> {
    let source = copy::Source::Bytes(payload.bytes().into());
    let mime = match payload {
        Payload::Text(_) => copy::MimeType::Text,
        Payload::Png(_) => copy::MimeType::Specific(PNG_MIME.into()),
    };
    match run_blocking(move || copy::Options::new().copy(source, mime)).await? {
        Ok(()) => Ok(()),
        Err(copy::Error::MissingProtocol { .. }) => {
            let mime = match payload {
                Payload::Text(_) => TEXT_MIMES[0],
                Payload::Png(_) => PNG_MIME,
            };
            write_with("wl-copy", &["--type", mime], payload).await
        }
        Err(err) => Err(clipboard_error(&err)),
    }
}

async fn read_wl_paste() -> PlatformResult<Option<ClipboardContent>> {
    let Some(listing) = capture_selection("wl-paste", &["--list-types"]).await? else {
        return Ok(None);
    };
    let listing = String::from_utf8_lossy(&listing);
    let Some(offer) = Offer::preferred(&listing.lines().collect::<Vec<_>>()) else {
        return Ok(None);
    };
    let data = capture_selection("wl-paste", &["--no-newline", "--type", offer.mime()]).await?;
    Ok(data.and_then(|data| offer.into_content(data)))
}

async fn read_x11() -> PlatformResult<Option<ClipboardContent>> {
    let targets = ["-selection", "clipboard", "-out", "-target", "TARGETS"];
    let listing = match capture_selection("xclip", &targets).await {
        Ok(Some(listing)) => listing,
        Ok(None) => return Ok(None),
        Err(err) if is_missing_program(&err) => return read_xsel().await,
        Err(err) => return Err(err),
    };
    let listing = String::from_utf8_lossy(&listing);
    let Some(offer) = Offer::preferred(&listing.lines().collect::<Vec<_>>()) else {
        return Ok(None);
    };
    let contents = ["-selection", "clipboard", "-out", "-target", offer.mime()];
    let data = capture_selection("xclip", &contents).await?;
    Ok(data.and_then(|data| offer.into_content(data)))
}

async fn read_xsel() -> PlatformResult<Option<ClipboardContent>> {
    let data = capture_selection("xsel", &["--clipboard", "--output"]).await?;
    Ok(data.and_then(|data| Offer::Text(TEXT_MIMES[0]).into_content(data)))
}

async fn write_x11(payload: Payload<'_>) -> PlatformResult<()> {
    let target = match payload {
        Payload::Text(_) => "UTF8_STRING",
        Payload::Png(_) => PNG_MIME,
    };
    let args = ["-selection", "clipboard", "-in", "-target", target];
    match (write_with("xclip", &args, payload).await, payload) {
        (Err(err), Payload::Text(_)) if is_missing_program(&err) => {
            write_with("xsel", &["--clipboard", "--input"], payload).await
        }
        (result, _) => result,
    }
}

async fn capture_selection(program: &str, args: &[&str]) -> PlatformResult<Option<Vec<u8>>> {
    let output = command::capture(tool(program, args))
        .await
        .map_err(PlatformError::io(format!("failed to run {program}")))?;
    if output.status.success() {
        return Ok(Some(output.stdout));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let is_empty = ["Nothing is copied", "No selection", "not available"]
        .iter()
        .any(|message| stderr.contains(message));
    if is_empty {
        Ok(None)
    } else {
        Err(PlatformError::Clipboard(format!(
            "{program} failed: {}",
            stderr.trim()
        )))
    }
}

async fn write_with(program: &str, args: &[&str], payload: Payload<'_>) -> PlatformResult<()> {
    let status = command::feed(tool(program, args), payload.bytes())
        .await
        .map_err(PlatformError::io(format!("failed to run {program}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(PlatformError::Clipboard(format!(
            "{program} failed: {status}"
        )))
    }
}

fn tool(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    command
}

async fn run_blocking<T: Send + 'static>(
    task: impl FnOnce() -> T + Send + 'static,
) -> PlatformResult<T> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|err| PlatformError::Clipboard(format!("clipboard task failed: {err}")))
}

const fn is_empty_clipboard(err: &paste::Error) -> bool {
    matches!(
        err,
        paste::Error::NoSeats | paste::Error::ClipboardEmpty | paste::Error::NoMimeType
    )
}

fn is_missing_program(err: &PlatformError) -> bool {
    matches!(err, PlatformError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound)
}

fn clipboard_error(err: &dyn std::error::Error) -> PlatformError {
    PlatformError::Clipboard(
        err.source()
            .map_or_else(|| err.to_string(), |source| format!("{err}: {source}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_offer_ranks_png_then_utf8_text_and_ignores_markup() {
        let cases: [(&[&str], Option<Offer<'_>>); 5] = [
            (&["text/plain", "text/html", "image/png"], Some(Offer::Png)),
            (
                &["STRING", "text/plain", "text/plain;charset=utf-8"],
                Some(Offer::Text("text/plain;charset=utf-8")),
            ),
            (&["TARGETS", "STRING"], Some(Offer::Text("STRING"))),
            (&["text/html", "image/jpeg"], None),
            (&[], None),
        ];

        for (available, expected) in cases {
            assert_eq!(Offer::preferred(available), expected, "{available:?}");
        }
    }
}

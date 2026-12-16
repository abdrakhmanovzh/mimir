use std::future::{Ready, ready};

use super::ClipboardContent;
use crate::error::{PlatformError, PlatformResult};

pub(super) fn read() -> Ready<PlatformResult<Option<ClipboardContent>>> {
    ready(Err(unsupported()))
}

pub(super) fn write_text(_text: &str) -> Ready<PlatformResult<()>> {
    ready(Err(unsupported()))
}

pub(super) fn write_png(_png: &[u8]) -> Ready<PlatformResult<()>> {
    ready(Err(unsupported()))
}

fn unsupported() -> PlatformError {
    PlatformError::Unsupported("clipboard access is not available on this platform".into())
}

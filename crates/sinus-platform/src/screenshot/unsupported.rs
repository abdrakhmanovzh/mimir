use std::future::{Ready, ready};

use bytes::Bytes;

use crate::error::{PlatformError, PlatformResult};

pub(super) fn capture_region() -> Ready<PlatformResult<Bytes>> {
    ready(Err(PlatformError::Unsupported(
        "region screenshots are not available on this platform".into(),
    )))
}

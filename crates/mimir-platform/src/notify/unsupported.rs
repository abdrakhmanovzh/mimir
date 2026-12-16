use std::future::{Ready, ready};

use crate::error::{PlatformError, PlatformResult};

pub(super) fn notify(_title: &str, _body: &str) -> Ready<PlatformResult<()>> {
    ready(Err(PlatformError::Unsupported(
        "desktop notifications are not available on this platform".into(),
    )))
}

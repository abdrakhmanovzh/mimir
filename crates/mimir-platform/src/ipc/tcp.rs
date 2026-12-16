use std::io;
use std::net::Ipv4Addr;
use std::path::Path;

use tokio::net::{TcpListener, TcpStream};

use crate::error::{PlatformError, PlatformResult};

pub(super) type Listener = TcpListener;
pub(super) type Stream = TcpStream;

pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

pub(super) async fn connect(path: &Path) -> io::Result<Stream> {
    let raw = tokio::fs::read_to_string(path).await?;
    let port: u16 = raw
        .trim()
        .parse()
        .map_err(|err| io::Error::new(io::ErrorKind::ConnectionRefused, err))?;
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await
}

pub(super) async fn listen(path: &Path) -> io::Result<Listener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    tokio::fs::write(path, port.to_string()).await?;
    Ok(listener)
}

pub(super) async fn clear_stale(path: &Path) -> PlatformResult<()> {
    match tokio::fs::remove_file(path).await {
        Err(source) if source.kind() != io::ErrorKind::NotFound => Err(PlatformError::Io {
            context: format!("failed to remove stale endpoint {}", path.display()),
            source,
        }),
        _ => Ok(()),
    }
}

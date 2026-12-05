use device_hub_protocol::{Action, HubSnapshot, Reply, Request, ServiceState, PROTOCOL_VERSION};
use serde::{de::DeserializeOwned, Serialize};
use std::{fs, io, path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod local;

const MAX_MESSAGE: usize = 4 * 1024;
const TIMEOUT: Duration = Duration::from_secs(2);

async fn read_message<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    let size = usize::try_from(stream.read_u32().await?)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid message size"))?;
    if !(1..=MAX_MESSAGE).contains(&size) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid message size",
        ));
    }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

async fn write_message<T: Serialize>(
    stream: &mut (impl AsyncWrite + Unpin),
    message: &T,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(message).map_err(io::Error::other)?;
    if bytes.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await
}

pub async fn request(runtime: &Path, action: Action) -> io::Result<Option<Reply>> {
    tokio::time::timeout(TIMEOUT, async {
        let Some(mut stream) = local::connect(runtime).await? else {
            return Ok(None);
        };
        let request = Request {
            protocol_version: PROTOCOL_VERSION,
            action,
        };
        write_message(&mut stream, &request).await?;
        read_message(&mut stream).await.map(Some)
    })
    .await
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "no response from the transfer service",
        )
    })?
}

pub async fn serve(runtime: &Path) -> io::Result<()> {
    let runtime = local::private_directory(runtime)?;
    let lock = local::lock_file(&runtime)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "transfer service already running",
            ));
        }
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
    let mut listener = local::Listener::bind(&runtime)?;
    loop {
        let mut stream = match listener.accept().await {
            Ok(stream) => stream,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => continue,
            Err(error) => return Err(error),
        };
        let served = tokio::time::timeout(TIMEOUT, respond(&mut stream)).await;
        if matches!(served, Ok(Ok(true))) {
            return Ok(());
        }
    }
}

async fn respond(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> io::Result<bool> {
    let request: Request = read_message(stream).await?;
    let (reply, stop) = if request.protocol_version != PROTOCOL_VERSION {
        (
            Reply::Incompatible {
                supported: PROTOCOL_VERSION,
            },
            false,
        )
    } else {
        match request.action {
            Action::Snapshot => (
                Reply::Snapshot {
                    snapshot: HubSnapshot::new(ServiceState::Idle),
                },
                false,
            ),
            Action::Stop => (Reply::Stopped, true),
        }
    };
    write_message(stream, &reply).await?;
    Ok(stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incompatible_version_cannot_stop_service() {
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        executor.block_on(async {
            let (mut client, mut server) = tokio::io::duplex(MAX_MESSAGE);
            write_message(
                &mut client,
                &Request {
                    protocol_version: PROTOCOL_VERSION + 1,
                    action: Action::Stop,
                },
            )
            .await
            .unwrap();
            assert!(!respond(&mut server).await.unwrap());
            assert_eq!(
                read_message::<Reply>(&mut client).await.unwrap(),
                Reply::Incompatible {
                    supported: PROTOCOL_VERSION
                }
            );
        });
    }

    #[test]
    fn messages_over_the_limit_are_rejected_before_reading_body() {
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        executor.block_on(async {
            let (mut client, mut server) = tokio::io::duplex(8);
            client.write_u32((MAX_MESSAGE + 1) as u32).await.unwrap();
            let error = read_message::<Request>(&mut server).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        });
    }
}

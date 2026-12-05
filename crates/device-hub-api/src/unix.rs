use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use tokio::net::{UnixListener, UnixStream};

fn uid() -> u32 {
    // This call reads the process identity and does not borrow external memory.
    unsafe { libc::geteuid() }
}

fn verify_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && metadata.uid() == uid() && metadata.mode() & 0o077 == 0 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "runtime directory is not private",
    ))
}

pub fn private_directory(path: &Path) -> io::Result<PathBuf> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    verify_directory(path)?;
    fs::canonicalize(path)
}

pub fn lock_file(runtime: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("daemon.lock"))
}

pub async fn connect(runtime: &Path) -> io::Result<Option<UnixStream>> {
    match verify_directory(runtime) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    }
    let endpoint = fs::canonicalize(runtime)?.join("hub.sock");
    match UnixStream::connect(endpoint).await {
        Ok(stream) if stream.peer_cred()?.uid() == uid() => Ok(Some(stream)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected service owner",
        )),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

pub struct Listener {
    socket: UnixListener,
    endpoint: PathBuf,
}

impl Listener {
    pub fn bind(runtime: &Path) -> io::Result<Self> {
        let endpoint = runtime.join("hub.sock");
        match fs::symlink_metadata(&endpoint) {
            Ok(metadata) if metadata.file_type().is_socket() && metadata.uid() == uid() => {
                fs::remove_file(&endpoint)?;
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "invalid IPC endpoint",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let socket = UnixListener::bind(&endpoint)?;
        Ok(Self { socket, endpoint })
    }

    pub async fn accept(&mut self) -> io::Result<UnixStream> {
        let (stream, _) = self.socket.accept().await?;
        if stream.peer_cred()?.uid() != uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unexpected client owner",
            ));
        }
        Ok(stream)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.endpoint);
    }
}

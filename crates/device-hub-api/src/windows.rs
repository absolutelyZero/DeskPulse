use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr,
};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        },
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    },
    Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO,
    },
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

pub fn file_identity(file: &File) -> io::Result<(u64, u128)> {
    let handle = file.as_raw_handle();
    let mut info = FILE_ID_INFO::default();
    // Both calls borrow the open handle and write into the indicated structure.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } != 0
    {
        return Ok((
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier),
        ));
    }

    let mut legacy = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut legacy) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u128::from(legacy.nFileIndexHigh) << 32) | u128::from(legacy.nFileIndexLow);
    Ok((u64::from(legacy.dwVolumeSerialNumber), index))
}

fn verify_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "invalid runtime directory",
    ))
}

pub fn private_directory(path: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(path)?;
    verify_directory(path)?;
    fs::canonicalize(path)
}

pub fn lock_file(runtime: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(runtime.join("daemon.lock"))?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid lock file",
        ));
    }
    Ok(file)
}

fn endpoint(runtime: &Path, user: &str) -> String {
    let digest = Sha256::new()
        .chain_update(user.as_bytes())
        .chain_update(runtime.as_os_str().as_encoded_bytes())
        .finalize();
    let prefix = u128::from_be_bytes(digest[..16].try_into().expect("SHA-256 prefix"));
    format!(r"\\.\pipe\DeskPulse.DeviceHub.{prefix:032x}")
}

pub async fn connect(runtime: &Path) -> io::Result<Option<NamedPipeClient>> {
    match verify_directory(runtime) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    }
    let user = process_user(unsafe { GetCurrentProcess() })?;
    let name = endpoint(&fs::canonicalize(runtime)?, &user);
    loop {
        match ClientOptions::new().open(&name) {
            Ok(stream) => {
                if pipe_server_user(&stream)? != user {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "unexpected service owner",
                    ));
                }
                return Ok(Some(stream));
            }
            Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
                return Ok(None)
            }
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
            Err(error) => return Err(error),
        }
    }
}

pub struct Listener {
    name: String,
    user: String,
    server: NamedPipeServer,
}

impl Listener {
    pub fn bind(runtime: &Path) -> io::Result<Self> {
        let user = process_user(unsafe { GetCurrentProcess() })?;
        let name = endpoint(runtime, &user);
        let server = create_pipe(&name, &user, true)?;
        Ok(Self { name, user, server })
    }

    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.server.connect().await?;
        let next = create_pipe(&self.name, &self.user, false)?;
        Ok(std::mem::replace(&mut self.server, next))
    }
}

fn create_pipe(name: &str, user: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor: Vec<u16> = format!("D:P(A;;GA;;;{user})")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut raw: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // The descriptor is copied by CreateNamedPipe before it is released below.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            descriptor.as_ptr(),
            1,
            &mut raw,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: raw,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                name,
                (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
            );
        LocalFree(raw);
        result
    }
}

fn pipe_server_user(pipe: &NamedPipeClient) -> io::Result<String> {
    let mut pid = 0;
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle::from_raw_handle(process);
        process_user(process.as_raw_handle())
    }
}

fn process_user(process: HANDLE) -> io::Result<String> {
    // TOKEN_USER contains a pointer so the backing buffer uses pointer alignment.
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut length = 0;
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut length,
        );
        if (length as usize) < size_of::<TOKEN_USER>() {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut sid = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut units = 0;
        while *sid.add(units) != 0 {
            units += 1;
        }
        let result =
            String::from_utf16(std::slice::from_raw_parts(sid, units)).map_err(io::Error::other);
        LocalFree(sid.cast());
        result
    }
}

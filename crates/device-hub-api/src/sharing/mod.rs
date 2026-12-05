mod http;

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use device_hub_protocol::{
    Action, Device, Direction, HubSnapshot, ServiceState, ShareSnapshot, Transfer, TransferStatus,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt::Write,
    fs::{self, Metadata},
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
    sync::{Arc, LockResult, Mutex},
    time::{Duration, Instant},
};
use tempfile::{Builder, NamedTempFile};
use tokio::{
    net::TcpListener,
    sync::{oneshot, Mutex as AsyncMutex},
    task::JoinHandle,
};

const PAIR_TIMEOUT: Duration = Duration::from_secs(300);
const SESSION_TIMEOUT: Duration = Duration::from_secs(3600);
const MAX_DEVICES: usize = 8;
const MAX_TRANSFERS: usize = 256;
const MAX_FILE: u64 = 10 * 1024 * 1024 * 1024;
const MAX_UPLOAD_ALLOCATION: u64 = 30 * 1024 * 1024 * 1024;
const CHUNK: usize = 4 * 1024 * 1024;

type Result<T> = std::result::Result<T, TransferError>;

pub(crate) struct TransferError(StatusCode, &'static str);

impl TransferError {
    pub(crate) fn message(&self) -> &str {
        self.1
    }
}

impl IntoResponse for TransferError {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

impl From<io::Error> for TransferError {
    fn from(_: io::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, "文件或网络操作失败")
    }
}

fn invalid(message: &'static str) -> TransferError {
    TransferError(StatusCode::BAD_REQUEST, message)
}

fn denied() -> TransferError {
    TransferError(StatusCode::UNAUTHORIZED, "配对未完成或会话已断开")
}

fn missing() -> TransferError {
    TransferError(StatusCode::NOT_FOUND, "找不到这项传输")
}

fn limit() -> TransferError {
    TransferError(StatusCode::TOO_MANY_REQUESTS, "当前任务或设备数量已达上限")
}

fn locked<T>(result: LockResult<T>) -> Result<T> {
    result.map_err(|_| TransferError(StatusCode::INTERNAL_SERVER_ERROR, "后台服务状态不可用"))
}

fn random_id() -> Result<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes)
        .map_err(|_| TransferError(StatusCode::INTERNAL_SERVER_ERROR, "无法生成会话凭证"))?;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut output, "{byte:02x}").expect("writing to a string");
    }
    Ok(output)
}

struct Code {
    value: String,
    deadline: Instant,
}

impl Code {
    fn new() -> Result<Self> {
        Ok(Self {
            value: random_id()?,
            deadline: Instant::now() + PAIR_TIMEOUT,
        })
    }
}

struct Session {
    device: Device,
    deadline: Instant,
}

struct Upload {
    temp: Option<NamedTempFile>,
    hasher: Sha256,
}

enum FileData {
    Upload(Arc<AsyncMutex<Upload>>),
    Download {
        path: PathBuf,
        fingerprint: Fingerprint,
    },
}

struct Task {
    device_id: String,
    transfer: Transfer,
    data: FileData,
}

#[derive(Clone, Eq, PartialEq)]
struct Fingerprint {
    size: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl Fingerprint {
    fn new(meta: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
        }
    }
}

struct State {
    open: bool,
    page_opened: bool,
    code: Option<Code>,
    sessions: BTreeMap<String, Session>,
    tasks: VecDeque<Task>,
    committed_bytes: u64,
}

struct Share {
    address: SocketAddrV4,
    receive_directory: PathBuf,
    pending: tempfile::TempDir,
    state: Mutex<State>,
    transfers: Arc<tokio::sync::Semaphore>,
}

impl Share {
    fn snapshot(&self) -> Result<ShareSnapshot> {
        let state = locked(self.state.lock())?;
        let code = state
            .code
            .as_ref()
            .filter(|code| code.deadline > Instant::now());
        Ok(ShareSnapshot {
            origin: format!("http://{}", self.address),
            page_opened: state.page_opened,
            url: code.map(|code| format!("http://{}/#{}", self.address, code.value)),
            expires_in_seconds: code.map_or(0, |code| {
                code.deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs()
            }),
            receive_directory: self.receive_directory.clone(),
            devices: state
                .sessions
                .values()
                .filter(|session| session.deadline > Instant::now())
                .map(|session| session.device.clone())
                .collect(),
            transfers: state
                .tasks
                .iter()
                .rev()
                .take(25)
                .map(|task| task.transfer.clone())
                .collect(),
        })
    }
}

struct Running {
    share: Arc<Share>,
    shutdown: oneshot::Sender<()>,
    server: JoinHandle<io::Result<()>>,
}

#[derive(Default)]
pub(crate) struct Sharing {
    running: Option<Running>,
}

impl Sharing {
    pub(crate) async fn apply(&mut self, action: Action) -> Result<HubSnapshot> {
        match action {
            Action::OpenShare {
                address,
                receive_directory,
            } => {
                if self
                    .running
                    .as_ref()
                    .is_some_and(|running| !running.server.is_finished())
                {
                    return self.snapshot();
                }
                self.close();
                self.open(address, receive_directory).await?;
            }
            Action::CloseShare => self.close(),
            Action::Snapshot => {}
            other => self.apply_to_share(other).await?,
        }
        self.snapshot()
    }

    fn snapshot(&mut self) -> Result<HubSnapshot> {
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.server.is_finished())
        {
            self.close();
        }
        let mut snapshot = HubSnapshot::new(ServiceState::Idle);
        snapshot.sharing = self
            .running
            .as_ref()
            .map(|running| running.share.snapshot())
            .transpose()?;
        Ok(snapshot)
    }

    fn close(&mut self) {
        if let Some(running) = self.running.take() {
            if let Ok(mut state) = running.share.state.lock() {
                state.open = false;
                state.sessions.clear();
                state.tasks.clear();
                state.code = None;
            }
            let _ = running.shutdown.send(());
        }
    }

    async fn open(&mut self, address: Ipv4Addr, receive_directory: PathBuf) -> Result<()> {
        if !(address.is_private() || address.is_link_local() || address.is_loopback()) {
            return Err(invalid("请选择局域网地址"));
        }
        if !receive_directory.is_absolute() {
            return Err(invalid("接收位置无效"));
        }
        let (receive_directory, pending) = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&receive_directory)?;
            let directory = fs::canonicalize(receive_directory)?;
            let pending = Builder::new()
                .prefix(".deskpulse-")
                .tempdir_in(&directory)?;
            Ok::<_, io::Error>((directory, pending))
        })
        .await
        .map_err(io::Error::other)??;
        let listener = TcpListener::bind(SocketAddrV4::new(address, 0))
            .await
            .map_err(|_| invalid("无法监听所选网卡"))?;
        let share = Arc::new(Share {
            address: SocketAddrV4::new(address, listener.local_addr()?.port()),
            receive_directory,
            pending,
            state: Mutex::new(State {
                open: true,
                page_opened: false,
                code: Some(Code::new()?),
                sessions: BTreeMap::new(),
                tasks: VecDeque::new(),
                committed_bytes: 0,
            }),
            transfers: Arc::new(tokio::sync::Semaphore::new(3)),
        });
        let (shutdown, receiver) = oneshot::channel();
        let router = http::router(share.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = receiver.await;
                })
                .await
        });
        self.running = Some(Running {
            share,
            shutdown,
            server,
        });
        Ok(())
    }

    async fn apply_to_share(&mut self, action: Action) -> Result<()> {
        let share = &self
            .running
            .as_ref()
            .ok_or_else(|| invalid("请先开启局域网互传"))?
            .share;
        match action {
            Action::RefreshCode => {
                let code = Code::new()?;
                let mut state = locked(share.state.lock())?;
                state.code = Some(code);
                state.page_opened = false;
            }
            Action::DecidePairing { device_id, allow } => {
                let mut state = locked(share.state.lock())?;
                let key = state
                    .sessions
                    .iter()
                    .find(|(_, session)| {
                        session.device.id == device_id && session.deadline > Instant::now()
                    })
                    .map(|(key, _)| key.clone())
                    .ok_or_else(denied)?;
                if allow {
                    if let Some(session) = state.sessions.get_mut(&key) {
                        session.device.approved = true;
                        session.deadline = Instant::now() + SESSION_TIMEOUT;
                    }
                } else {
                    state.revoke(&device_id);
                }
            }
            Action::Disconnect { device_id } => locked(share.state.lock())?.revoke(&device_id),
            Action::OfferFiles { device_id, paths } => {
                if paths.is_empty() || paths.len() > 100 {
                    return Err(invalid("一次可选择 1 至 100 个文件"));
                }
                let offers = tokio::task::spawn_blocking(move || {
                    paths
                        .into_iter()
                        .map(|path| offer(path, &device_id))
                        .collect::<Result<Vec<_>>>()
                })
                .await
                .map_err(io::Error::other)??;
                let mut state = locked(share.state.lock())?;
                if !state.sessions.values().any(|session| {
                    session.device.id == offers[0].device_id
                        && session.device.approved
                        && session.deadline > Instant::now()
                }) {
                    return Err(denied());
                }
                state.make_room(offers.len())?;
                state.tasks.extend(offers);
            }
            Action::CancelTransfer { transfer_id } => {
                cancel(share, &transfer_id).await?;
            }
            _ => return Err(invalid("无效操作")),
        }
        Ok(())
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.close();
    }
}

impl State {
    fn revoke(&mut self, device_id: &str) {
        self.sessions
            .retain(|_, session| session.device.id != device_id);
        self.tasks.retain(|task| {
            task.device_id != device_id || task.transfer.status == TransferStatus::Complete
        });
    }

    fn make_room(&mut self, count: usize) -> Result<()> {
        while self.tasks.len() + count > MAX_TRANSFERS {
            let index = self
                .tasks
                .iter()
                .position(|task| {
                    matches!(
                        task.transfer.status,
                        TransferStatus::Complete | TransferStatus::Cancelled
                    )
                })
                .ok_or_else(limit)?;
            self.tasks.remove(index);
        }
        Ok(())
    }
}

async fn cancel(share: &Share, id: &str) -> Result<()> {
    let upload = {
        let mut state = locked(share.state.lock())?;
        let task = state
            .tasks
            .iter_mut()
            .find(|task| task.transfer.id == id)
            .ok_or_else(missing)?;
        if task.transfer.status == TransferStatus::Complete {
            return Ok(());
        }
        task.transfer.status = TransferStatus::Cancelled;
        match &task.data {
            FileData::Upload(upload) => Some(upload.clone()),
            _ => None,
        }
    };
    if let Some(upload) = upload {
        tokio::spawn(async move {
            upload.lock().await.temp.take();
        });
    }
    Ok(())
}

fn offer(path: PathBuf, device_id: &str) -> Result<Task> {
    let path = fs::canonicalize(path)?;
    let metadata = fs::metadata(&path)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err(invalid("请选择不超过 10 GiB 的普通文件"));
    }
    let name = safe_name(
        &path
            .file_name()
            .ok_or_else(|| invalid("文件名无效"))?
            .to_string_lossy(),
    )?;
    Ok(Task {
        device_id: device_id.to_owned(),
        transfer: Transfer {
            id: random_id()?,
            name,
            total_bytes: metadata.len(),
            transferred_bytes: 0,
            direction: Direction::Download,
            status: TransferStatus::Waiting,
        },
        data: FileData::Download {
            path,
            fingerprint: Fingerprint::new(&metadata),
        },
    })
}

fn safe_name(name: &str) -> Result<String> {
    let clean = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .take(65)
        .collect::<String>();
    let trimmed = clean.trim().trim_matches('.').trim_end();
    if trimmed.is_empty() {
        return Err(invalid("文件名无效"));
    }
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    Ok(if reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    })
}

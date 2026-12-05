use super::*;
use axum::{
    body::Body,
    extract::{Path as RoutePath, State as Extract},
    http::{header, HeaderMap, Method},
};
use futures_util::stream;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use std::{
    fs::{File, Metadata, OpenOptions},
    ops::Range,
    time::SystemTime,
};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::OwnedSemaphorePermit,
};

const BUFFER_SIZE: usize = 64 * 1024;
const MAX_DISJOINT_RANGES: usize = 128;

#[derive(Clone)]
pub(super) struct Source {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    identity: (u64, u128),
}

pub(super) fn offer(path: PathBuf, device_id: &str) -> Result<Task> {
    let path = fs::canonicalize(path)?;
    let file = open_source(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err(invalid("请选择不超过 10 GiB 的普通文件"));
    }
    let name = safe_name(
        &path
            .file_name()
            .ok_or_else(|| invalid("文件名无效"))?
            .to_string_lossy(),
    )?;
    let size = metadata.len();
    Ok(Task {
        device_id: device_id.to_owned(),
        transfer: Transfer {
            id: random_id()?,
            name,
            total_bytes: size,
            transferred_bytes: 0,
            direction: Direction::Download,
            status: TransferStatus::Waiting,
        },
        data: FileData::Download {
            source: Source {
                path,
                size,
                modified: metadata.modified()?,
                identity: identity(&file, &metadata)?,
            },
            coverage: Coverage::default(),
        },
    })
}

impl Source {
    fn open(&self) -> Result<File> {
        let file = open_source(&self.path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                source_changed()
            } else {
                error.into()
            }
        })?;
        let metadata = file.metadata()?;
        if !self.matches_metadata(&metadata) || identity(&file, &metadata)? != self.identity {
            return Err(source_changed());
        }
        Ok(file)
    }

    fn matches_metadata(&self, metadata: &Metadata) -> bool {
        metadata.is_file()
            && metadata.len() == self.size
            && metadata
                .modified()
                .is_ok_and(|modified| self.modified == modified)
    }
}

fn source_changed() -> TransferError {
    TransferError(StatusCode::CONFLICT, "电脑上的源文件已改变，请重新分享")
}

fn open_source(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // A path replaced by a FIFO must not block the file-open worker.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

#[cfg(unix)]
fn identity(_: &File, metadata: &Metadata) -> io::Result<(u64, u128)> {
    use std::os::unix::fs::MetadataExt;
    Ok((metadata.dev(), u128::from(metadata.ino())))
}

#[cfg(windows)]
fn identity(file: &File, _: &Metadata) -> io::Result<(u64, u128)> {
    crate::local::file_identity(file)
}

#[derive(Default)]
pub(super) struct Coverage {
    spans: Vec<Range<u64>>,
}

impl Coverage {
    fn record(&mut self, mut next: Range<u64>) -> u64 {
        if !next.is_empty() {
            let start = self.spans.partition_point(|span| span.end < next.start);
            let end = self.spans.partition_point(|span| span.start <= next.end);
            if let Some(first) = self.spans.get(start).filter(|_| start < end) {
                next.start = next.start.min(first.start);
                next.end = next.end.max(self.spans[end - 1].end);
            }
            self.spans.splice(start..end, [next]);
            // Retain the ranges nearest the start if a client probes many scattered offsets.
            self.spans.truncate(MAX_DISJOINT_RANGES);
        }
        self.spans
            .first()
            .filter(|span| span.start == 0)
            .map_or(0, |span| span.end)
    }
}

fn range(bounds: Option<&str>, size: u64) -> Option<Range<u64>> {
    let Some(bounds) = bounds else {
        return Some(0..size);
    };
    if size == 0 {
        return None;
    }
    let (start, end) = bounds.split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        return (suffix != 0).then(|| size.saturating_sub(suffix)..size);
    }
    let start = start.parse::<u64>().ok()?;
    let stop = if end.is_empty() {
        size
    } else {
        end.parse::<u64>().ok()?.saturating_add(1).min(size)
    };
    (start < stop).then_some(start..stop)
}

fn download_task<'a>(state: &'a mut State, device: &str, id: &str) -> Result<&'a mut Task> {
    if !state.open
        || !state.sessions.values().any(|session| {
            session.device.id == device
                && session.device.approved
                && session.deadline > Instant::now()
        })
    {
        return Err(denied());
    }
    state
        .tasks
        .iter_mut()
        .find(|task| {
            task.transfer.id == id
                && task.device_id == device
                && matches!(task.data, FileData::Download { .. })
                && task.transfer.status != TransferStatus::Cancelled
        })
        .ok_or_else(missing)
}

fn record_bytes(share: &Share, device: &str, id: &str, bytes: Range<u64>) -> Result<()> {
    let mut state = locked(share.state.lock())?;
    let task = download_task(&mut state, device, id)?;
    let FileData::Download { coverage, .. } = &mut task.data else {
        return Err(missing());
    };
    let contiguous = coverage.record(bytes);
    task.transfer.transferred_bytes = contiguous;
    task.transfer.status = if contiguous == task.transfer.total_bytes {
        TransferStatus::Complete
    } else {
        TransferStatus::Running
    };
    Ok(())
}

struct DownloadStream {
    share: Arc<Share>,
    id: String,
    device: String,
    source: Source,
    file: tokio::fs::File,
    remaining: Range<u64>,
    _permit: OwnedSemaphorePermit,
}

impl DownloadStream {
    async fn next(mut self) -> io::Result<Option<(Vec<u8>, Self)>> {
        if self.remaining.is_empty() {
            return Ok(None);
        }
        let start = self.remaining.start;
        let count = (self.remaining.end - start).min(BUFFER_SIZE as u64) as usize;
        let mut bytes = vec![0; count];
        self.file.read_exact(&mut bytes).await?;
        self.remaining.start += count as u64;
        if self.remaining.is_empty() && !self.source.matches_metadata(&self.file.metadata().await?)
        {
            return Err(io::Error::other("download source changed"));
        }
        record_bytes(
            &self.share,
            &self.device,
            &self.id,
            start..self.remaining.start,
        )
        .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error.message()))?;
        Ok(Some((bytes, self)))
    }
}

pub(super) async fn serve(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response> {
    let (device, name, source) = {
        let mut state = locked(share.state.lock())?;
        let device = http::approved(&state, &headers)?;
        let task = download_task(&mut state, &device, &id)?;
        let FileData::Download { source, .. } = &task.data else {
            return Err(missing());
        };
        (device, task.transfer.name.clone(), source.clone())
    };
    let permit = share
        .transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| limit())?;
    let size = source.size;
    let etag = format!("\"{id}\"");
    let requested_range = headers
        .get(header::RANGE)
        .and_then(|header| header.to_str().ok()?.split_once('='))
        .filter(|(unit, _)| {
            unit.eq_ignore_ascii_case("bytes")
                && method == Method::GET
                && headers
                    .get(header::IF_RANGE)
                    .is_none_or(|validator| *validator == etag.as_str())
        })
        .map(|(_, bounds)| bounds);
    let file = {
        let source = source.clone();
        tokio::task::spawn_blocking(move || source.open())
            .await
            .map_err(io::Error::other)??
    };
    {
        let mut state = locked(share.state.lock())?;
        download_task(&mut state, &device, &id)?;
    }
    let Some(offsets) = range(requested_range, size) else {
        return Ok((
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{size}"))],
        )
            .into_response());
    };
    let encoded_name = utf8_percent_encode(&name, NON_ALPHANUMERIC);
    let mut response = Response::builder()
        .header(header::ETAG, etag)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename*=UTF-8''{encoded_name}"),
        )
        .header(header::CONTENT_LENGTH, offsets.end - offsets.start);
    if requested_range.is_some() {
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{size}", offsets.start, offsets.end - 1),
        );
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else if offsets.is_empty() {
        record_bytes(&share, &device, &id, offsets)?;
        Body::empty()
    } else {
        let mut file = tokio::fs::File::from_std(file);
        file.seek(io::SeekFrom::Start(offsets.start)).await?;
        let state = DownloadStream {
            share,
            id,
            device,
            source,
            file,
            remaining: offsets,
            _permit: permit,
        };
        Body::from_stream(stream::try_unfold(state, DownloadStream::next))
    };
    response
        .body(body)
        .map_err(|_| TransferError(StatusCode::INTERNAL_SERVER_ERROR, "无法生成下载响应"))
}

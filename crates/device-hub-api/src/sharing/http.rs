use super::*;
use axum::{
    body::{to_bytes, Body},
    extract::{DefaultBodyLimit, Path as RoutePath, State as Extract},
    http::{header, HeaderMap, HeaderValue, Request},
    middleware::{self, Next},
    response::Html,
    routing::{get, post, put},
    Json, Router,
};
use futures_util::StreamExt;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

const COOKIE: &str = "deskpulse_session";

pub(super) fn router(share: Arc<Share>) -> Router {
    Router::new()
        .route("/", get(landing_page))
        .route(
            "/phone.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("phone.css"),
                )
            }),
        )
        .route(
            "/phone.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("phone.js"),
                )
            }),
        )
        .route("/api/pair", post(pair))
        .route("/api/session", get(session))
        .route("/api/uploads", post(create_upload))
        .route("/api/uploads/{id}", get(upload_status))
        .route("/api/uploads/{id}/chunk", put(upload_chunk))
        .route("/api/uploads/{id}/complete", post(finish_upload))
        .route("/api/downloads/{id}", get(download))
        .layer(DefaultBodyLimit::max(8 * 1024))
        .layer(middleware::from_fn_with_state(share.clone(), guard))
        .with_state(share)
}

async fn landing_page(
    Extract(share): Extract<Arc<Share>>,
    method: axum::http::Method,
) -> Result<Html<&'static str>> {
    let mut state = locked(share.state.lock())?;
    if !state.open {
        return Err(TransferError(
            StatusCode::SERVICE_UNAVAILABLE,
            "局域网互传已关闭",
        ));
    }
    if method == axum::http::Method::GET {
        state.page_opened = true;
    }
    Ok(Html(include_str!("phone.html")))
}

async fn guard(
    Extract(share): Extract<Arc<Share>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let address = share.address.to_string();
    let origin = format!("http://{address}");
    let headers = request.headers();
    let host_ok = headers
        .get(header::HOST)
        .is_some_and(|host| *host == address.as_str());
    let origin_ok = headers
        .get(header::ORIGIN)
        .is_none_or(|value| *value == origin.as_str());
    let same_site = headers
        .get("sec-fetch-site")
        .is_none_or(|value| *value != "cross-site");
    let read_only =
        request.method() == axum::http::Method::GET || request.method() == axum::http::Method::HEAD;
    let app_request = headers
        .get("x-deskpulse")
        .is_some_and(|value| *value == "1");

    let landing_page = read_only && request.uri().path() == "/";
    if !host_ok || !origin_ok || !(same_site || landing_page) || !(read_only || app_request) {
        return (StatusCode::FORBIDDEN, "请求来源无效").into_response();
    }
    if !share.state.lock().is_ok_and(|state| state.open) {
        return (StatusCode::SERVICE_UNAVAILABLE, "局域网互传已关闭").into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    ));
    response
}

#[derive(Deserialize)]
struct PairRequest {
    code: String,
    name: String,
}

async fn pair(
    Extract(share): Extract<Arc<Share>>,
    Json(request): Json<PairRequest>,
) -> Result<Response> {
    let name = request
        .name
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(32)
        .collect::<String>();
    let mut state = locked(share.state.lock())?;
    if !state.open {
        return Err(denied());
    }
    let now = Instant::now();
    let expired = state
        .sessions
        .values()
        .filter(|session| session.deadline <= now)
        .map(|session| session.device.id.clone())
        .collect::<Vec<_>>();
    for id in expired {
        state.revoke(&id);
    }
    if !state
        .code
        .as_ref()
        .is_some_and(|code| code.deadline > now && code.value == request.code)
    {
        return Err(invalid("二维码已使用或过期，请在电脑上刷新"));
    }
    if state.sessions.len() >= MAX_DEVICES {
        return Err(limit());
    }
    let token = random_id()?;
    let id = random_id()?;
    state.code = None;
    state.sessions.insert(
        token.clone(),
        Session {
            device: Device {
                id,
                name: if name.is_empty() {
                    "手机浏览器".to_owned()
                } else {
                    name
                },
                approved: false,
            },
            deadline: now + PAIR_TIMEOUT,
        },
    );
    let cookie = HeaderValue::from_str(&format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=3900"
    ))
    .map_err(io::Error::other)?;
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::ACCEPTED).into_response())
}

fn session_from<'a>(state: &'a State, headers: &HeaderMap) -> Result<&'a Session> {
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|cookie| cookie.trim().strip_prefix("deskpulse_session="));
    let session = token.and_then(|token| state.sessions.get(token));
    session
        .filter(|session| state.open && session.deadline > Instant::now())
        .ok_or_else(denied)
}

fn approved(state: &State, headers: &HeaderMap) -> Result<String> {
    let session = session_from(state, headers)?;
    if !session.device.approved {
        return Err(denied());
    }
    Ok(session.device.id.clone())
}

#[derive(Serialize)]
struct SessionView {
    approved: bool,
    offers: Vec<Transfer>,
}

async fn session(
    Extract(share): Extract<Arc<Share>>,
    headers: HeaderMap,
) -> Result<Json<SessionView>> {
    let state = locked(share.state.lock())?;
    let session = session_from(&state, &headers)?;
    let offers = if session.device.approved {
        state
            .tasks
            .iter()
            .filter(|task| {
                task.transfer.direction == Direction::Download
                    && task.device_id == session.device.id
                    && task.transfer.status != TransferStatus::Cancelled
            })
            .map(|task| task.transfer.clone())
            .collect()
    } else {
        Vec::new()
    };
    Ok(Json(SessionView {
        approved: session.device.approved,
        offers,
    }))
}

#[derive(Deserialize)]
struct UploadRequest {
    name: String,
    size: u64,
}

async fn create_upload(
    Extract(share): Extract<Arc<Share>>,
    headers: HeaderMap,
    Json(form): Json<UploadRequest>,
) -> Result<Json<Transfer>> {
    if form.size > MAX_FILE {
        return Err(invalid("单个文件不能超过 10 GiB"));
    }
    let name = safe_name(&form.name)?;
    let mut state = locked(share.state.lock())?;
    let device_id = approved(&state, &headers)?;
    let allocation: u64 = state
        .tasks
        .iter()
        .filter(|task| {
            task.transfer.direction == Direction::Upload
                && matches!(
                    task.transfer.status,
                    TransferStatus::Waiting | TransferStatus::Running
                )
        })
        .map(|task| task.transfer.total_bytes)
        .sum();
    if state
        .committed_bytes
        .saturating_add(allocation)
        .saturating_add(form.size)
        > MAX_UPLOAD_ALLOCATION
    {
        return Err(TransferError(
            StatusCode::INSUFFICIENT_STORAGE,
            "超过本次共享的接收配额",
        ));
    }
    state.make_room(1)?;
    let temp = Builder::new()
        .suffix(".part")
        .tempfile_in(share.pending.path())?;
    let transfer = Transfer {
        id: random_id()?,
        name,
        total_bytes: form.size,
        transferred_bytes: 0,
        direction: Direction::Upload,
        status: TransferStatus::Waiting,
    };
    state.tasks.push_back(Task {
        device_id,
        transfer: transfer.clone(),
        data: FileData::Upload(Arc::new(AsyncMutex::new(Upload {
            temp: Some(temp),
            hasher: Sha256::new(),
        }))),
    });
    Ok(Json(transfer))
}

fn upload_entry<'a>(state: &'a mut State, headers: &HeaderMap, id: &str) -> Result<&'a mut Task> {
    let device = approved(state, headers)?;
    state
        .tasks
        .iter_mut()
        .find(|task| {
            task.transfer.id == id
                && task.device_id == device
                && task.transfer.direction == Direction::Upload
                && matches!(
                    task.transfer.status,
                    TransferStatus::Waiting | TransferStatus::Running
                )
        })
        .ok_or_else(missing)
}

fn upload_state(share: &Share, headers: &HeaderMap, id: &str) -> Result<Arc<AsyncMutex<Upload>>> {
    let mut state = locked(share.state.lock())?;
    let task = upload_entry(&mut state, headers, id)?;
    match &task.data {
        FileData::Upload(upload) => Ok(upload.clone()),
        _ => Err(missing()),
    }
}

async fn upload_status(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
) -> Result<Json<Transfer>> {
    let mut state = locked(share.state.lock())?;
    Ok(Json(
        upload_entry(&mut state, &headers, &id)?.transfer.clone(),
    ))
}

async fn upload_chunk(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response> {
    let inflight = upload_state(&share, &headers, &id)?;
    let offset = headers
        .get("upload-offset")
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| invalid("上传偏移无效"))?;
    let _permit = share.transfers.try_acquire().map_err(|_| limit())?;
    let bytes = tokio::time::timeout(Duration::from_secs(30), to_bytes(body, CHUNK))
        .await
        .map_err(|_| TransferError(StatusCode::REQUEST_TIMEOUT, "提交分片超时"))?
        .map_err(|_| TransferError(StatusCode::PAYLOAD_TOO_LARGE, "分片超过 4 MiB"))?;
    let mut upload = inflight.lock().await;
    {
        let mut state = locked(share.state.lock())?;
        let transfer = &upload_entry(&mut state, &headers, &id)?.transfer;
        if offset != transfer.transferred_bytes {
            return Ok((StatusCode::CONFLICT, Json(transfer.clone())).into_response());
        }
        if bytes.is_empty() || offset.saturating_add(bytes.len() as u64) > transfer.total_bytes {
            return Err(invalid("分片超出文件声明长度"));
        }
    }
    let mut file = tokio::fs::File::from_std(upload.temp.as_ref().ok_or_else(missing)?.reopen()?);
    // A failed earlier write may have left an unacknowledged tail.
    file.set_len(offset).await?;
    file.seek(io::SeekFrom::Start(offset)).await?;
    file.write_all(&bytes).await?;
    file.flush().await?;
    let mut state = locked(share.state.lock())?;
    let transfer = &mut upload_entry(&mut state, &headers, &id)?.transfer;
    upload.hasher.update(&bytes);
    transfer.transferred_bytes += bytes.len() as u64;
    transfer.status = TransferStatus::Running;
    Ok(Json(transfer.clone()).into_response())
}

async fn finish_upload(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
) -> Result<Json<Transfer>> {
    let inflight = upload_state(&share, &headers, &id)?;
    let mut upload = inflight.lock().await;
    {
        let mut state = locked(share.state.lock())?;
        let transfer = &upload_entry(&mut state, &headers, &id)?.transfer;
        if transfer.status == TransferStatus::Complete {
            return Ok(Json(transfer.clone()));
        }
        if transfer.transferred_bytes != transfer.total_bytes {
            return Err(TransferError(StatusCode::CONFLICT, "还有分片未上传"));
        }
    }
    let temp = upload.temp.as_ref().ok_or_else(missing)?;
    let expected = upload.hasher.clone().finalize();
    let mut file = tokio::fs::File::from_std(temp.reopen()?);
    let mut observed = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        observed.update(&buffer[..read]);
        let mut state = locked(share.state.lock())?;
        upload_entry(&mut state, &headers, &id)?;
    }
    if expected != observed.finalize() {
        return Err(TransferError(
            StatusCode::CONFLICT,
            "接收文件校验失败，请重新发送",
        ));
    }
    file.sync_all().await?;
    drop(file);
    let mut state = locked(share.state.lock())?;
    let transfer = &mut upload_entry(&mut state, &headers, &id)?.transfer;
    let mut temp = upload.temp.take().ok_or_else(missing)?;
    for index in 0..1000 {
        let filename = if index == 0 {
            transfer.name.clone()
        } else {
            format!("{index}-{}", transfer.name)
        };
        match temp.persist_noclobber(share.receive_directory.join(&filename)) {
            Ok(_) => {
                transfer.name = filename;
                transfer.status = TransferStatus::Complete;
                let transfer = transfer.clone();
                state.committed_bytes += transfer.total_bytes;
                return Ok(Json(transfer));
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => temp = error.file,
            Err(error) => {
                upload.temp = Some(error.file);
                return Err(error.error.into());
            }
        }
    }
    upload.temp = Some(temp);
    Err(TransferError(
        StatusCode::CONFLICT,
        "找不到可用的同名文件编号",
    ))
}

fn range(header: Option<&HeaderValue>, size: u64) -> Option<(u64, u64)> {
    let Some(header) = header else {
        return Some((0, size));
    };
    if size == 0 {
        return None;
    }
    let (start, end) = header
        .to_str()
        .ok()?
        .strip_prefix("bytes=")?
        .split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        return (suffix != 0).then(|| (size.saturating_sub(suffix), size));
    }
    let start = start.parse::<u64>().ok()?;
    let stop = if end.is_empty() {
        size
    } else {
        end.parse::<u64>().ok()?.saturating_add(1).min(size)
    };
    (start < stop).then_some((start, stop))
}

async fn download(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
) -> Result<Response> {
    let (device, name, size, path, expected) = {
        let state = locked(share.state.lock())?;
        let device = approved(&state, &headers)?;
        let task = state
            .tasks
            .iter()
            .find(|task| {
                task.transfer.id == id
                    && task.device_id == device
                    && task.transfer.status != TransferStatus::Cancelled
            })
            .ok_or_else(missing)?;
        let FileData::Download { path, fingerprint } = &task.data else {
            return Err(missing());
        };
        (
            device,
            task.transfer.name.clone(),
            task.transfer.total_bytes,
            path.clone(),
            fingerprint.clone(),
        )
    };
    let _permit = share
        .transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| limit())?;
    let mut file = tokio::fs::File::open(path).await?;
    if Fingerprint::new(&file.metadata().await?) != expected {
        return Err(TransferError(
            StatusCode::CONFLICT,
            "电脑上的源文件已改变，请重新分享",
        ));
    }
    let etag = format!("\"{id}\"");
    let requested_range = headers.get(header::RANGE).filter(|_| {
        headers
            .get(header::IF_RANGE)
            .is_none_or(|validator| *validator == etag.as_str())
    });
    let Some((start, stop)) = range(requested_range, size) else {
        return Ok((
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{size}"))],
        )
            .into_response());
    };
    file.seek(io::SeekFrom::Start(start)).await?;
    let mut progress = start;
    let stream = ReaderStream::new(file.take(stop - start)).map(move |chunk| {
        let _keep_permit = &_permit;
        let bytes = chunk?;
        let mut state = share
            .state
            .lock()
            .map_err(|_| io::Error::other("state unavailable"))?;
        if !state.open
            || !state
                .sessions
                .values()
                .any(|session| session.device.id == device && session.deadline > Instant::now())
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "session closed",
            ));
        }
        let task = state
            .tasks
            .iter_mut()
            .find(|task| {
                task.transfer.id == id && task.transfer.status != TransferStatus::Cancelled
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "download cancelled"))?;
        let previous = progress;
        progress += bytes.len() as u64;
        if previous <= task.transfer.transferred_bytes {
            task.transfer.transferred_bytes = task.transfer.transferred_bytes.max(progress);
            task.transfer.status = if task.transfer.transferred_bytes == size {
                TransferStatus::Complete
            } else {
                TransferStatus::Running
            };
        }
        Ok(bytes)
    });
    let encoded_name = utf8_percent_encode(&name, NON_ALPHANUMERIC);
    let mut response = Response::builder()
        .header(header::ETAG, etag)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename*=UTF-8''{encoded_name}"),
        )
        .header(header::CONTENT_LENGTH, stop - start);
    if requested_range.is_some() {
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", stop - 1),
        );
    }
    response
        .body(Body::from_stream(stream))
        .map_err(|_| TransferError(StatusCode::INTERNAL_SERVER_ERROR, "无法生成下载响应"))
}

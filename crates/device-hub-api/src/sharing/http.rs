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
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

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
        .route("/api/uploads/resume", post(resume_upload))
        .route("/api/uploads/{id}", get(upload_status))
        .route("/api/uploads/{id}/chunk", put(upload_chunk))
        .route("/api/uploads/{id}/complete", post(finish_upload))
        .route("/api/downloads/{id}", get(download::serve))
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

pub(super) fn approved(state: &State, headers: &HeaderMap) -> Result<String> {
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
    signature: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResumeRequest {
    resume_code: String,
    signature: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadTicket {
    #[serde(flatten)]
    transfer: Transfer,
    resume_code: String,
}

fn hash_signature(value: &str) -> Result<Vec<u8>> {
    if value.is_empty()
        || value.len() > 4200
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b':'))
    {
        return Err(invalid("上传文件标识无效"));
    }
    Ok(Sha256::digest(value.as_bytes()).to_vec())
}

async fn create_upload(
    Extract(share): Extract<Arc<Share>>,
    headers: HeaderMap,
    Json(form): Json<UploadRequest>,
) -> Result<Json<UploadTicket>> {
    if form.size > MAX_FILE {
        return Err(invalid("单个文件不能超过 10 GiB"));
    }
    let name = safe_name(&form.name)?;
    let signature_hash = hash_signature(&form.signature)?;
    let mut state = locked(share.state.lock())?;
    let device_id = approved(&state, &headers)?;
    state.reserve_upload(form.size, None)?;
    state.make_room(1)?;
    let secret = random_id()?;
    let transfer = Transfer {
        id: random_id()?,
        name,
        total_bytes: form.size,
        transferred_bytes: 0,
        direction: Direction::Upload,
        status: TransferStatus::Waiting,
    };
    share.store.create(&Record::new(
        transfer.clone(),
        share.receive_directory.clone(),
        Sha256::digest(secret.as_bytes()).to_vec(),
        signature_hash,
    ))?;
    state.tasks.push_back(Task {
        device_id,
        transfer: transfer.clone(),
        data: FileData::Upload,
    });
    let resume_code = format!("{}.{secret}", transfer.id);
    Ok(Json(UploadTicket {
        transfer,
        resume_code,
    }))
}

async fn resume_upload(
    Extract(share): Extract<Arc<Share>>,
    headers: HeaderMap,
    Json(form): Json<ResumeRequest>,
) -> Result<Json<Transfer>> {
    {
        let state = locked(share.state.lock())?;
        approved(&state, &headers)?;
    }
    let (id, secret) = form
        .resume_code
        .trim()
        .split_once('.')
        .ok_or_else(|| invalid("续传码格式不正确"))?;
    if !valid_key(id) || !valid_key(secret) {
        return Err(invalid("续传码格式不正确"));
    }
    let signature = hash_signature(&form.signature)?;
    let lock = share.store.job_lock(id)?;
    let _guard = lock.lock().await;
    let record = share.store.get(id)?;
    let provided = Sha256::digest(secret.as_bytes());
    let same_secret = provided.len() == record.secret_hash.len()
        && provided
            .iter()
            .zip(&record.secret_hash)
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0;
    if !same_secret {
        return Err(missing());
    }
    if record.signature_hash != signature {
        return Err(invalid("请重新选择原来的文件"));
    }
    if record.directory != share.receive_directory {
        return Err(invalid("请开启原来的接收目录后再续传"));
    }
    if !matches!(
        record.transfer.status,
        TransferStatus::Waiting | TransferStatus::Running
    ) || record.is_publishing()
    {
        return Err(invalid("这个任务已结束或正在提交"));
    }
    let mut state = locked(share.state.lock())?;
    let device_id = approved(&state, &headers)?;
    let other_device = state
        .tasks
        .iter()
        .find(|task| task.transfer.id == id)
        .map(|task| task.device_id.as_str());
    if other_device.is_some_and(|other| {
        other != device_id
            && state
                .sessions
                .values()
                .any(|session| session.device.id == other && session.deadline > Instant::now())
    }) {
        return Err(TransferError(
            StatusCode::CONFLICT,
            "该任务仍在另一台设备上，请先在电脑断开旧设备",
        ));
    }
    state.reserve_upload(record.transfer.total_bytes, Some(id))?;
    record.open_pending()?;
    if other_device.is_none() {
        state.make_room(1)?;
    }
    state.tasks.retain(|task| task.transfer.id != id);
    let transfer = record.transfer;
    state.tasks.push_back(Task {
        device_id,
        transfer: transfer.clone(),
        data: FileData::Upload,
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
                && matches!(task.data, FileData::Upload)
                && task.transfer.status != TransferStatus::Cancelled
        })
        .ok_or_else(missing)
}

fn authorized_upload(share: &Share, headers: &HeaderMap, id: &str) -> Result<Transfer> {
    let mut state = locked(share.state.lock())?;
    Ok(upload_entry(&mut state, headers, id)?.transfer.clone())
}

async fn upload_status(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
) -> Result<Json<Transfer>> {
    Ok(Json(authorized_upload(&share, &headers, &id)?))
}

async fn upload_chunk(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response> {
    authorized_upload(&share, &headers, &id)?;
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
    let lock = share.store.job_lock(&id)?;
    let _guard = lock.lock().await;
    let transfer = authorized_upload(&share, &headers, &id)?;
    if offset != transfer.transferred_bytes {
        return Ok((StatusCode::CONFLICT, Json(transfer)).into_response());
    }
    let expected_size = transfer
        .total_bytes
        .saturating_sub(offset)
        .min(CHUNK as u64);
    if expected_size == 0 || bytes.len() as u64 != expected_size {
        return Err(invalid("分片长度与当前偏移不符"));
    }
    let record = share.store.get(&id)?;
    if record.is_publishing() {
        return Err(invalid("文件正在提交"));
    }
    let mut file = tokio::fs::File::from_std(record.open_pending()?);
    // Discard bytes that were written but never acknowledged in SQLite.
    file.set_len(offset).await?;
    file.seek(io::SeekFrom::Start(offset)).await?;
    file.write_all(&bytes).await?;
    file.flush().await?;
    file.sync_data().await?;
    let mut state = locked(share.state.lock())?;
    let transfer = &mut upload_entry(&mut state, &headers, &id)?.transfer;
    share.store.commit_chunk(&id, offset, &bytes)?;
    transfer.transferred_bytes += bytes.len() as u64;
    transfer.status = TransferStatus::Running;
    Ok(Json(transfer.clone()).into_response())
}

async fn finish_upload(
    Extract(share): Extract<Arc<Share>>,
    RoutePath(id): RoutePath<String>,
    headers: HeaderMap,
) -> Result<Json<Transfer>> {
    authorized_upload(&share, &headers, &id)?;
    let _permit = share.transfers.try_acquire().map_err(|_| limit())?;
    let lock = share.store.job_lock(&id)?;
    let _guard = lock.lock().await;
    let transfer = authorized_upload(&share, &headers, &id)?;
    if transfer.status == TransferStatus::Complete {
        return Ok(Json(transfer));
    }
    if transfer.transferred_bytes != transfer.total_bytes {
        return Err(TransferError(StatusCode::CONFLICT, "还有分片未上传"));
    }
    let record = share.store.get(&id)?;
    if record.is_publishing() {
        return Err(invalid("文件正在提交"));
    }
    let mut file = tokio::fs::File::from_std(record.open_pending()?);
    if file.metadata().await?.len() != transfer.total_bytes {
        return Err(invalid("接收文件长度校验失败"));
    }
    let mut buffer = Vec::new();
    let mut checked = 0;
    for chunk in share.store.chunks(&id)? {
        if chunk.length == 0 || chunk.length > CHUNK {
            return Err(invalid("分片记录无效"));
        }
        buffer.resize(chunk.length, 0);
        file.read_exact(&mut buffer).await?;
        if Sha256::digest(&buffer).as_slice() != chunk.digest {
            return Err(TransferError(
                StatusCode::CONFLICT,
                "接收文件校验失败，请重新发送",
            ));
        }
        checked += chunk.length as u64;
        authorized_upload(&share, &headers, &id)?;
    }
    if checked != transfer.total_bytes {
        return Err(invalid("接收文件分片记录不完整"));
    }
    drop(file);
    let mut state = locked(share.state.lock())?;
    let task = upload_entry(&mut state, &headers, &id)?;
    let published = share.store.publish(&record)?;
    task.transfer = published.clone();
    state.committed_bytes += published.total_bytes;
    Ok(Json(published))
}

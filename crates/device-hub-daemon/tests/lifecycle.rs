use device_hub_api::request;
use device_hub_protocol::{Action, HubSnapshot, Reply, ServiceState};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Service(Child);

impl Service {
    fn spawn(runtime: &Path) -> Self {
        Self(
            Command::new(env!("CARGO_BIN_EXE_device-hub-daemon"))
                .arg("--serve")
                .arg(runtime)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn wait_for_service(runtime: &Path) {
    for _ in 0..100 {
        if let Some(Reply::Snapshot { snapshot }) =
            request(runtime, Action::Snapshot).await.unwrap()
        {
            if snapshot.service == ServiceState::Idle {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("service did not start");
}

#[test]
fn reconnect_reject_duplicate_and_stop() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("hub");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        assert_eq!(request(&runtime, Action::Snapshot).await.unwrap(), None);
        let mut service = Service::spawn(&runtime);
        wait_for_service(&runtime).await;

        let mut duplicate = Service::spawn(&runtime);
        assert!(!duplicate.0.wait().unwrap().success());
        wait_for_service(&runtime).await;

        assert_eq!(
            request(&runtime, Action::Stop).await.unwrap(),
            Some(Reply::Stopped)
        );
        assert!(service.0.wait().unwrap().success());
        assert_eq!(request(&runtime, Action::Snapshot).await.unwrap(), None);

        let mut restarted = Service::spawn(&runtime);
        wait_for_service(&runtime).await;
        restarted.0.kill().unwrap();
        restarted.0.wait().unwrap();
        let mut recovered = Service::spawn(&runtime);
        wait_for_service(&runtime).await;
        assert_eq!(
            request(&runtime, Action::Stop).await.unwrap(),
            Some(Reply::Stopped)
        );
        assert!(recovered.0.wait().unwrap().success());
    });
}

struct Http {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Http {
    fn header(&self, key: &str) -> &str {
        self.headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case(key).then_some(value.trim())
            })
            .unwrap()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

async fn http(
    address: &str,
    method: &str,
    path: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> Http {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut message = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nX-DeskPulse: 1\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in extra {
        message.push_str(&format!("{name}: {value}\r\n"));
    }
    message.push_str("\r\n");
    stream.write_all(message.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let split = response
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .unwrap();
    let headers = String::from_utf8(response[..split].to_vec()).unwrap();
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    Http {
        status,
        headers,
        body: response.split_off(split + 4),
    }
}

async fn snapshot(runtime: &Path, action: Action) -> HubSnapshot {
    match request(runtime, action).await.unwrap() {
        Some(Reply::Snapshot { snapshot }) => snapshot,
        other => panic!("unexpected reply: {other:?}"),
    }
}

#[test]
fn qr_pairing_and_two_way_file_transfer() {
    use std::{fs, net::Ipv4Addr};
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("hub");
    let receiving = temp.path().join("receiving");
    fs::create_dir(&receiving).unwrap();
    fs::write(receiving.join("from-phone.txt"), b"keep this").unwrap();
    let outgoing = temp.path().join("from-desktop.txt");
    fs::write(&outgoing, b"desktop file").unwrap();

    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        let mut service = Service::spawn(&runtime);
        wait_for_service(&runtime).await;
        let sharing = snapshot(
            &runtime,
            Action::OpenShare {
                address: Ipv4Addr::LOCALHOST,
                receive_directory: receiving.clone(),
            },
        )
        .await
        .sharing
        .unwrap();
        assert!(!sharing.page_opened);
        let url = sharing.url.unwrap();
        let (address, code) = url
            .strip_prefix("http://")
            .unwrap()
            .split_once("/#")
            .unwrap();
        assert_eq!(sharing.origin, format!("http://{address}"));
        assert_eq!(http(address, "HEAD", "/", &[], b"").await.status, 200);
        assert!(
            !snapshot(&runtime, Action::Snapshot)
                .await
                .sharing
                .unwrap()
                .page_opened
        );
        assert_eq!(
            http(
                address,
                "GET",
                "/",
                &[("Sec-Fetch-Site", "cross-site")],
                b""
            )
            .await
            .status,
            200
        );
        assert!(
            snapshot(&runtime, Action::Snapshot)
                .await
                .sharing
                .unwrap()
                .page_opened
        );
        assert_eq!(
            http(address, "GET", "/api/session", &[], b"").await.status,
            401
        );
        assert_eq!(
            http(
                address,
                "GET",
                "/api/session",
                &[("Origin", "http://other.example")],
                b""
            )
            .await
            .status,
            403
        );

        let pair = serde_json::json!({"code": code, "name": "测试手机"}).to_string();
        let json = [("Content-Type", "application/json")];
        let pending = http(address, "POST", "/api/pair", &json, pair.as_bytes()).await;
        assert_eq!(pending.status, 202);
        assert_eq!(
            http(address, "POST", "/api/pair", &json, pair.as_bytes())
                .await
                .status,
            400
        );
        let cookie = pending.header("set-cookie").split(';').next().unwrap();
        let authenticated = [("Cookie", cookie)];
        let authenticated_json = [("Cookie", cookie), json[0]];
        let first = &vec![b'A'; 4 * 1024 * 1024];
        let last = b"tail!";
        let total = first.len() + last.len();
        let incoming = serde_json::json!({
            "name": "from-phone.txt", "size": total, "signature": "fixture:QTE="
        })
        .to_string();
        let incoming = incoming.as_bytes();
        assert_eq!(
            http(
                address,
                "POST",
                "/api/uploads",
                &authenticated_json,
                incoming
            )
            .await
            .status,
            401
        );
        let device = snapshot(&runtime, Action::Snapshot)
            .await
            .sharing
            .unwrap()
            .devices
            .pop()
            .unwrap();
        assert!(!device.approved);
        snapshot(
            &runtime,
            Action::DecidePairing {
                device_id: device.id.clone(),
                allow: true,
            },
        )
        .await;
        assert_eq!(
            http(address, "GET", "/api/session", &authenticated, b"")
                .await
                .json()["approved"],
            true
        );

        let created = http(
            address,
            "POST",
            "/api/uploads",
            &authenticated_json,
            incoming,
        )
        .await;
        assert_eq!(created.status, 200);
        let transfer = created.json();
        let id = transfer["id"].as_str().unwrap();
        let chunk = format!("/api/uploads/{id}/chunk");
        let first_headers = [("Cookie", cookie), ("Upload-Offset", "0")];
        let offset = first.len().to_string();
        let second_headers = [("Cookie", cookie), ("Upload-Offset", offset.as_str())];
        assert_eq!(
            http(address, "PUT", &chunk, &first_headers, first)
                .await
                .json()["transferredBytes"],
            first.len()
        );
        let retry = http(address, "PUT", &chunk, &first_headers, first).await;
        assert_eq!(retry.status, 409);
        assert_eq!(retry.json()["transferredBytes"], first.len());
        assert_eq!(
            http(address, "PUT", &chunk, &second_headers, last)
                .await
                .json()["transferredBytes"],
            total
        );
        let complete = http(
            address,
            "POST",
            &format!("/api/uploads/{id}/complete"),
            &authenticated,
            b"",
        )
        .await;
        assert_eq!(complete.json()["status"], "complete");
        assert_eq!(
            fs::read(receiving.join("from-phone.txt")).unwrap(),
            b"keep this"
        );
        assert_eq!(
            fs::read(receiving.join("1-from-phone.txt")).unwrap(),
            [first.as_slice(), last].concat()
        );

        let offers = snapshot(
            &runtime,
            Action::OfferFiles {
                device_id: device.id.clone(),
                paths: vec![outgoing],
            },
        )
        .await
        .sharing
        .unwrap();
        let id = &offers
            .transfers
            .iter()
            .find(|entry| entry.direction == device_hub_protocol::Direction::Download)
            .unwrap()
            .id;
        let download = format!("/api/downloads/{id}");
        assert_eq!(http(address, "GET", &download, &[], b"").await.status, 401);
        let head = http(
            address,
            "HEAD",
            &download,
            &[("Cookie", cookie), ("Range", "bytes=8-")],
            b"",
        )
        .await;
        assert_eq!(head.status, 200);
        assert_eq!(head.header("content-length"), "12");
        assert_eq!(head.header("accept-ranges"), "bytes");
        assert!(head.body.is_empty());
        assert_eq!(
            snapshot(&runtime, Action::Snapshot)
                .await
                .sharing
                .unwrap()
                .transfers
                .into_iter()
                .find(|task| task.id == *id)
                .unwrap()
                .status,
            device_hub_protocol::TransferStatus::Waiting
        );
        let etag = head.header("etag");
        let part = http(
            address,
            "GET",
            &download,
            &[
                ("Cookie", cookie),
                ("Range", "bytes=8-"),
                ("If-Range", etag),
            ],
            b"",
        )
        .await;
        assert_eq!(part.status, 206);
        assert_eq!(part.header("content-range"), "bytes 8-11/12");
        assert_eq!(part.body, b"file");
        let first = http(
            address,
            "GET",
            &download,
            &[
                ("Cookie", cookie),
                ("Range", "bytes=0-7"),
                ("If-Range", etag),
            ],
            b"",
        )
        .await;
        assert_eq!(first.status, 206);
        assert_eq!(first.header("content-range"), "bytes 0-7/12");
        assert_eq!([first.body, part.body].concat(), b"desktop file");
        let offers = http(address, "GET", "/api/session", &authenticated, b"")
            .await
            .json();
        assert_eq!(offers["offers"][0]["status"], "complete");
        assert_eq!(offers["offers"][0]["transferredBytes"], 12);
        let unsatisfiable = http(
            address,
            "GET",
            &download,
            &[("Cookie", cookie), ("Range", "bytes=12-")],
            b"",
        )
        .await;
        assert_eq!(unsatisfiable.status, 416);
        assert_eq!(unsatisfiable.header("content-range"), "bytes */12");
        let stale = http(
            address,
            "GET",
            &download,
            &[
                ("Cookie", cookie),
                ("Range", "bytes=8-"),
                ("If-Range", "\"stale\""),
            ],
            b"",
        )
        .await;
        assert_eq!(stale.status, 200);
        assert_eq!(stale.body, b"desktop file");

        let full = http(address, "GET", &download, &authenticated, b"").await;
        assert_eq!(full.status, 200);
        assert_eq!(full.body, b"desktop file");
        snapshot(
            &runtime,
            Action::Disconnect {
                device_id: device.id,
            },
        )
        .await;
        assert_eq!(
            http(address, "GET", &download, &authenticated, b"")
                .await
                .status,
            401
        );

        let refreshed = snapshot(&runtime, Action::RefreshCode)
            .await
            .sharing
            .unwrap();
        assert!(!refreshed.page_opened);
        assert_ne!(refreshed.url.as_deref(), Some(url.as_str()));
        let stopped = snapshot(&runtime, Action::CloseShare).await;
        assert!(stopped.sharing.is_none());
        assert_eq!(
            request(&runtime, Action::Stop).await.unwrap(),
            Some(Reply::Stopped)
        );
        assert!(service.0.wait().unwrap().success());
    });
}

async fn paired_browser(runtime: &Path, receiving: &Path) -> (String, String) {
    let sharing = snapshot(
        runtime,
        Action::OpenShare {
            address: std::net::Ipv4Addr::LOCALHOST,
            receive_directory: receiving.to_path_buf(),
        },
    )
    .await
    .sharing
    .unwrap();
    let url = sharing.url.unwrap();
    let (address, code) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once("/#")
        .unwrap();
    let payload = serde_json::json!({ "code": code, "name": "test phone" }).to_string();
    let pair = http(
        address,
        "POST",
        "/api/pair",
        &[("Content-Type", "application/json")],
        payload.as_bytes(),
    )
    .await;
    assert_eq!(pair.status, 202);
    let cookie = pair
        .header("set-cookie")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let pending = snapshot(runtime, Action::Snapshot)
        .await
        .sharing
        .unwrap()
        .devices
        .pop()
        .unwrap();
    snapshot(
        runtime,
        Action::DecidePairing {
            device_id: pending.id,
            allow: true,
        },
    )
    .await;
    (address.to_owned(), cookie)
}

#[test]
fn download_handles_empty_files_and_rejects_replaced_sources() {
    use std::fs::{self, File, FileTimes};

    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("hub");
    let receiving = temp.path().join("receiving");
    let source = temp.path().join("source.txt");
    let empty = temp.path().join("empty.txt");
    fs::write(&source, b"first").unwrap();
    fs::write(&empty, b"").unwrap();
    let initial_time = fs::metadata(&source).unwrap().modified().unwrap();

    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        let _service = Service::spawn(&runtime);
        wait_for_service(&runtime).await;
        let (address, cookie) = paired_browser(&runtime, &receiving).await;
        let headers = [("Cookie", cookie.as_str())];
        let device = snapshot(&runtime, Action::Snapshot)
            .await
            .sharing
            .unwrap()
            .devices
            .pop()
            .unwrap();
        let state = snapshot(
            &runtime,
            Action::OfferFiles {
                device_id: device.id,
                paths: vec![source.clone(), empty],
            },
        )
        .await
        .sharing
        .unwrap();
        let path = |name| {
            format!(
                "/api/downloads/{}",
                state
                    .transfers
                    .iter()
                    .find(|task| task.name == name)
                    .unwrap()
                    .id
            )
        };
        let empty_result = http(&address, "GET", &path("empty.txt"), &headers, b"").await;
        assert_eq!(empty_result.status, 200);
        assert_eq!(empty_result.header("content-length"), "0");
        assert!(empty_result.body.is_empty());
        let offers = http(&address, "GET", "/api/session", &headers, b"")
            .await
            .json();
        assert_eq!(offers["offers"][1]["status"], "complete");

        let replacement = temp.path().join("replacement.txt");
        fs::write(&replacement, b"other").unwrap();
        File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_times(FileTimes::new().set_modified(initial_time))
            .unwrap();
        fs::rename(&source, temp.path().join("original.txt")).unwrap();
        fs::rename(replacement, &source).unwrap();
        let changed = http(&address, "GET", &path("source.txt"), &headers, b"").await;
        assert_eq!(changed.status, 409);
        assert_ne!(changed.body, b"other");
    });
}

#[test]
fn interrupted_upload_recovers_after_daemon_restart() {
    use std::{fs, io::Write};

    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("hub");
    let receiving = temp.path().join("receiving");
    const CHUNK: usize = 4 * 1024 * 1024;
    let first = vec![b'Z'; CHUNK];
    let last = b"finish";
    let signature = "source:Wg==";
    let upload = serde_json::json!({
        "name": "resume.bin", "size": CHUNK + last.len(), "signature": signature
    })
    .to_string();

    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        let mut service = Service::spawn(&runtime);
        wait_for_service(&runtime).await;
        let (address, old_cookie) = paired_browser(&runtime, &receiving).await;
        let json = ("Content-Type", "application/json");
        let created = http(
            &address,
            "POST",
            "/api/uploads",
            &[("Cookie", &old_cookie), json],
            upload.as_bytes(),
        )
        .await;
        assert_eq!(created.status, 200);
        let ticket = created.json();
        let resume_code = ticket["resumeCode"].as_str().unwrap();
        let id = ticket["id"].as_str().unwrap();
        let chunk_path = format!("/api/uploads/{id}/chunk");
        let upload_headers = [("Cookie", old_cookie.as_str()), ("Upload-Offset", "0")];
        let accepted = http(&address, "PUT", &chunk_path, &upload_headers, &first).await;
        assert_eq!(accepted.json()["transferredBytes"], CHUNK);
        service.0.kill().unwrap();
        service.0.wait().unwrap();

        let pending = receiving
            .join(".deskpulse-incoming")
            .join(format!("{id}.part"));
        assert_eq!(fs::metadata(&pending).unwrap().len(), CHUNK as u64);
        fs::OpenOptions::new()
            .append(true)
            .open(&pending)
            .unwrap()
            .write_all(b"uncommitted")
            .unwrap();

        let mut restarted = Service::spawn(&runtime);
        wait_for_service(&runtime).await;
        let running = snapshot(&runtime, Action::Snapshot).await;
        assert_eq!(running.upload_history[0].transferred_bytes, CHUNK as u64);
        assert!(running.sharing.is_none());
        let (address, cookie) = paired_browser(&runtime, &receiving).await;
        let resume =
            serde_json::json!({"resumeCode": resume_code, "signature": signature}).to_string();
        assert_eq!(
            http(
                &address,
                "POST",
                "/api/uploads/resume",
                &[("Cookie", &old_cookie), json],
                resume.as_bytes()
            )
            .await
            .status,
            401
        );
        let wrong =
            serde_json::json!({"resumeCode": resume_code, "signature": "other"}).to_string();
        assert_eq!(
            http(
                &address,
                "POST",
                "/api/uploads/resume",
                &[("Cookie", &cookie), json],
                wrong.as_bytes()
            )
            .await
            .status,
            400
        );
        let resumed = http(
            &address,
            "POST",
            "/api/uploads/resume",
            &[("Cookie", &cookie), json],
            resume.as_bytes(),
        )
        .await;
        assert_eq!(resumed.status, 200);
        assert_eq!(resumed.json()["transferredBytes"], CHUNK);
        let offset = CHUNK.to_string();
        let remainder = http(
            &address,
            "PUT",
            &chunk_path,
            &[("Cookie", &cookie), ("Upload-Offset", &offset)],
            last,
        )
        .await;
        assert_eq!(remainder.status, 200);
        let complete = format!("/api/uploads/{id}/complete");
        for _ in 0..2 {
            let result = http(&address, "POST", &complete, &[("Cookie", &cookie)], b"").await;
            assert_eq!(result.json()["status"], "complete");
        }
        assert_eq!(
            fs::read(receiving.join("resume.bin")).unwrap(),
            [first.as_slice(), last].concat()
        );
        assert!(!pending.exists());
        assert_eq!(
            request(&runtime, Action::Stop).await.unwrap(),
            Some(Reply::Stopped)
        );
        assert!(restarted.0.wait().unwrap().success());
    });
}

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
    let snapshot = HubSnapshot::new(ServiceState::Idle);
    for _ in 0..100 {
        if request(runtime, Action::Snapshot).await.unwrap()
            == Some(Reply::Snapshot {
                snapshot: snapshot.clone(),
            })
        {
            return;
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
        let incoming = br#"{"name":"from-phone.txt","size":10}"#;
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
        let second_headers = [("Cookie", cookie), ("Upload-Offset", "5")];
        assert_eq!(
            http(address, "PUT", &chunk, &first_headers, b"phone")
                .await
                .json()["transferredBytes"],
            5
        );
        let retry = http(address, "PUT", &chunk, &first_headers, b"phone").await;
        assert_eq!(retry.status, 409);
        assert_eq!(retry.json()["transferredBytes"], 5);
        assert_eq!(
            http(address, "PUT", &chunk, &second_headers, b" file")
                .await
                .json()["transferredBytes"],
            10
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
            b"phone file"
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
        let part = http(
            address,
            "GET",
            &download,
            &[("Cookie", cookie), ("Range", "bytes=8-")],
            b"",
        )
        .await;
        assert_eq!(part.status, 206);
        assert_eq!(part.header("content-range"), "bytes 8-11/12");
        assert_eq!(part.body, b"file");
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

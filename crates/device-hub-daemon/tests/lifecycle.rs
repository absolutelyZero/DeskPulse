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
        if request(runtime, Action::Snapshot).await.unwrap() == Some(Reply::Snapshot { snapshot }) {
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

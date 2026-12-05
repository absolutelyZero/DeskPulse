use serde::{Deserialize, Serialize};
use std::{net::Ipv4Addr, path::PathBuf};

pub const PROTOCOL_VERSION: u16 = 5;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    NotConnected,
    Idle,
    UpgradeRequired,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSnapshot {
    pub protocol_version: u16,
    pub service: ServiceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<ShareSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upload_history: Vec<Transfer>,
}

impl HubSnapshot {
    pub const fn new(service: ServiceState) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            service,
            sharing: None,
            upload_history: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareSnapshot {
    pub origin: String,
    pub page_opened: bool,
    pub url: Option<String>,
    pub expires_in_seconds: u64,
    pub receive_directory: PathBuf,
    pub devices: Vec<Device>,
    pub transfers: Vec<Transfer>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub approved: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub name: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub direction: Direction,
    pub status: TransferStatus,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Waiting,
    Running,
    Complete,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    Snapshot,
    Stop,
    OpenShare {
        address: Ipv4Addr,
        receive_directory: PathBuf,
    },
    CloseShare,
    RefreshCode,
    DecidePairing {
        device_id: String,
        allow: bool,
    },
    Disconnect {
        device_id: String,
    },
    OfferFiles {
        device_id: String,
        paths: Vec<PathBuf>,
    },
    CancelTransfer {
        transfer_id: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub protocol_version: u16,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Snapshot { snapshot: HubSnapshot },
    Stopped,
    Incompatible { supported: u16 },
    Rejected { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_and_legacy_control_messages_keep_the_wire_shape() {
        let snapshot = HubSnapshot::new(ServiceState::NotConnected);
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"protocolVersion": 5, "service": "not_connected"})
        );
        assert_eq!(
            serde_json::from_value::<HubSnapshot>(json).unwrap(),
            snapshot
        );
        let request = Request {
            protocol_version: 1,
            action: Action::Stop,
        };
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({"protocolVersion": 1, "action": "stop"})
        );
    }
}

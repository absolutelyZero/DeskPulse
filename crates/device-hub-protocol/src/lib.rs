use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    NotConnected,
    Idle,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSnapshot {
    pub protocol_version: u16,
    pub service: ServiceState,
}

impl HubSnapshot {
    pub const fn new(service: ServiceState) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            service,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Snapshot,
    Stop,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub protocol_version: u16,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Snapshot { snapshot: HubSnapshot },
    Stopped,
    Incompatible { supported: u16 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_snapshot_serializes_with_the_frontend_contract() {
        let snapshot = HubSnapshot::new(ServiceState::NotConnected);
        let json = serde_json::to_value(snapshot).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"protocolVersion": 1, "service": "not_connected"})
        );
        assert_eq!(
            serde_json::from_value::<HubSnapshot>(json).unwrap(),
            snapshot
        );
    }
}

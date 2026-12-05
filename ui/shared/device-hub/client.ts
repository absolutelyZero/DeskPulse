import { invoke } from '../tauri';

export interface HubSnapshot {
  protocolVersion: number;
  service: 'not_connected' | 'idle';
}

async function readSnapshot(command: string): Promise<HubSnapshot> {
  const snapshot = await invoke<HubSnapshot>(command);
  if (snapshot.protocolVersion !== 1) {
    throw new Error('互传服务版本不兼容');
  }
  return snapshot;
}

export const getHubSnapshot = () => readSnapshot('hub_get_snapshot');
export const startHubService = () => readSnapshot('hub_start_service');
export const stopHubService = () => readSnapshot('hub_stop_service');

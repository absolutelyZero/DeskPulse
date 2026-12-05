import { invoke } from '../tauri';

export interface Transfer {
  id: string;
  name: string;
  totalBytes: number;
  transferredBytes: number;
  direction: 'upload' | 'download';
  status: 'waiting' | 'running' | 'complete' | 'cancelled';
}

export interface HubSnapshot {
  protocolVersion: number;
  service: 'not_connected' | 'idle' | 'upgrade_required';
  uploadHistory?: Transfer[];
  sharing?: {
    origin: string;
    pageOpened: boolean;
    url: string | null;
    expiresInSeconds: number;
    receiveDirectory: string;
    devices: { id: string; name: string; approved: boolean }[];
    transfers: Transfer[];
  };
}

export interface Network {
  address: string;
  name: string;
}

export type ShareControl =
  | { action: 'close_share' | 'refresh_code' }
  | { action: 'decide_pairing'; deviceId: string; allow: boolean }
  | { action: 'disconnect'; deviceId: string }
  | { action: 'cancel_transfer'; transferId: string };

function verify(snapshot: HubSnapshot): HubSnapshot {
  if (snapshot.protocolVersion !== 4) throw new Error('互传服务版本不兼容');
  return snapshot;
}

export const getHubSnapshot = async () => verify(await invoke<HubSnapshot>('hub_get_snapshot'));
export const startHubService = async () => verify(await invoke<HubSnapshot>('hub_start_service'));
export const stopHubService = async () => verify(await invoke<HubSnapshot>('hub_stop_service'));
export const getNetworks = () => invoke<Network[]>('hub_networks');

export async function openShare(address: string, chooseFolder: boolean): Promise<HubSnapshot | null> {
  const snapshot = await invoke<HubSnapshot | null>('hub_open_share', { address, chooseFolder });
  return snapshot && verify(snapshot);
}

export async function controlShare(control: ShareControl): Promise<HubSnapshot> {
  return verify(await invoke<HubSnapshot>('hub_share_control', { control }));
}

export async function offerFiles(deviceId: string): Promise<HubSnapshot | null> {
  const snapshot = await invoke<HubSnapshot | null>('hub_offer_files', { deviceId });
  return snapshot && verify(snapshot);
}

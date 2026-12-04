export interface ProcessSample {
  pid: number;
  name: string;
  memory: number;
  cpu: number;
}

export interface StatusSample {
  cpu: number | null;
  cores: number;
  physical_cores: number | null;
  cpu_name: string;
  model: string;
  cpu_temperature: number | null;
  load: [number, number, number];
  thermal: number;
  gpu: number | null;
  gpu_temperature: number | null;
  gpu_count: number;
  memory_used: number;
  memory_total: number;
  memory_pressure: number | null;
  swap_used: number;
  swap_total: number;
  disk: [number, number] | null;
  disk_rates: [number, number] | null;
  network: [number, number] | null;
  network_interface: string;
  network_totals: [number, number];
  battery: { percent: number; source: string; charging: boolean } | null;
  battery_health: number | null;
  battery_cycles: number | null;
  adapter_watts: number | null;
  fan_count: number | null;
  fans: [number, number][];
  uptime: number;
  os: string;
  os_name?: string;
  processes: ProcessSample[];
}

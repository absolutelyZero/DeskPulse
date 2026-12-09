export interface CacheApp { name: string; candidates: number }

export interface Entry {
  title: string;
  path: string;
  bytes: string;
  skipped: number;
  directory: boolean;
  app?: string;
  cleanup?: 'recommended' | 'review' | 'running';
}

export interface ScanReport {
  path: string;
  rows: Entry[];
  skipped: number;
  cache_apps?: CacheApp[];
}

export interface ScanProgress {
  token: number;
  directories: number;
  files: number;
  bytes: number;
  current: string;
  elapsed_ms: number;
}

export interface ScanFinished {
  token: number;
  outcome: 'completed' | 'cancelled' | 'failed';
  message?: string;
}

export interface BatchCleanupResult {
  moved: string[];
  skipped: { path: string; reason: string }[];
}

export const totalOf = (rows: Entry[]) => rows.reduce((sum, row) => sum + BigInt(row.bytes), 0n);

export function cacheBlockReason(row: Entry): string {
  if (row.skipped) return '扫描不完整';
  return row.cleanup === 'running' ? '应用正在运行' : '';
}

interface Tile {
  title: string;
  bytes: string | bigint;
  index: number;
  weight: number;
  aggregate?: boolean;
}

interface Bounds { x: number; y: number; width: number; height: number }
type Placed = Bounds & { item: Tile };

function place(items: Tile[], rect: Bounds, output: Placed[]): void {
  if (items.length === 1) {
    output.push({ ...rect, item: items[0] });
    return;
  }
  const total = items.reduce((sum, item) => sum + item.weight, 0);
  let cut = 1;
  let weight = items[0].weight;
  while (cut < items.length - 1 && Math.abs(weight + items[cut].weight - total / 2) < Math.abs(weight - total / 2)) {
    weight += items[cut++].weight;
  }
  const { x, y, width, height } = rect;
  if (width >= height) {
    const first = width * weight / total;
    place(items.slice(0, cut), { x, y, width: first, height }, output);
    place(items.slice(cut), { x: x + first, y, width: width - first, height }, output);
  } else {
    const first = height * weight / total;
    place(items.slice(0, cut), { x, y, width, height: first }, output);
    place(items.slice(cut), { x, y: y + first, width, height: height - first }, output);
  }
}

export function buildTreemap(rows: Entry[], filter: string, width: number, height: number): Placed[] {
  if (rows.length === 0 || width <= 10 || height <= 10) return [];
  const sorted = rows.map((row, index) => ({ row, index }))
    .sort((a, b) => Number(BigInt(b.row.bytes) - BigInt(a.row.bytes)));
  const count = sorted.length > 12 ? 11 : sorted.length;
  const minimum = Math.max(1, Number(totalOf(rows)) * 0.006);
  const tiles: Tile[] = sorted.slice(0, count).map(({ row, index }) => ({
    title: row.app && !filter ? row.app + ' · ' + row.title : row.title,
    bytes: row.bytes,
    index,
    weight: Math.max(minimum, Number(row.bytes))
  }));
  if (sorted.length > count) {
    const rest = sorted.slice(count);
    const bytes = totalOf(rest.map(item => item.row));
    tiles.push({
      title: '其余 ' + rest.length + ' 项', bytes, index: rest[0].index,
      weight: Math.max(minimum, Number(bytes)), aggregate: true
    });
  }
  const output: Placed[] = [];
  place(tiles, { x: 5, y: 5, width: width - 10, height: height - 10 }, output);
  return output;
}

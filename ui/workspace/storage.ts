export interface CacheApp { name: string; candidates: number }

/** 节点完整性：合并时后端取更严重的一档。 */
export type Completeness = 'complete' | 'depth_truncated' | 'permission_denied' | 'read_error';

/** 风险等级由规则定义，不由扫描推断。 */
export type RiskLevel = 'safe' | 'needs_rebuild' | 'may_lose_data';

export interface CleanupEligibility {
  risk: RiskLevel;
  /** 清理后如何恢复，或说明内容会被自动重建。 */
  recovery: string;
  /** 非空表示这一项当前不可清理。 */
  blocked: string | null;
  /** 上次清理过、这次又长回来了。 */
  reappeared: boolean;
  last_size: number | null;
}

export interface Entry {
  title: string;
  path: string;
  bytes: string;
  skipped: number;
  directory: boolean;
  completeness: Completeness;
  app?: string;
  group?: string;
  cleanup?: CleanupEligibility;
}

export interface ScanReport {
  path: string;
  rows: Entry[];
  skipped: number;
  cache_apps?: CacheApp[];
}

export type ScanPhase = 'walking' | 'aggregating';
export type ScanKind = 'disk' | 'caches';

export interface ScanProgress {
  token: number;
  directories: number;
  files: number;
  bytes: number;
  current: string;
  elapsed_ms: number;
  phase: ScanPhase;
  /** 进度快照带扫描类型，前端据此决定圆点挂在哪个导航项上。 */
  kind: ScanKind;
}

export interface ScanFinished {
  token: number;
  kind: ScanKind;
  outcome: 'completed' | 'cancelled' | 'failed';
  message?: string;
}

/** 索引中一层目录的视图，下钻与返回都读它，不重新遍历。 */
export interface ScanView {
  path: string;
  size: number;
  rows: Entry[];
  skipped: number;
  completeness: Completeness;
  /** 该层明细是否已在索引中；false 表示需要一次子扫描补全。 */
  expanded: boolean;
  nodes: number;
}

export interface LargeFile { path: string; size: number; parent: string }

export interface LargeFileList {
  threshold: number;
  items: LargeFile[];
  total: number;
  /** 超过条数上限而未列出的数量。 */
  omitted: number;
}

export interface TypeShare { category: string; bytes: number; share: number }

export interface ScanOptions {
  thresholds: number[];
  default_threshold: number;
  categories: string[];
}

export interface CatalogGroup { key: string; label: string }

export interface CatalogRule {
  id: string;
  name: string;
  group: string;
  risk: RiskLevel;
  risk_label: string;
  recovery: string;
  default_checked: boolean;
}

export interface Catalog {
  groups: CatalogGroup[];
  rules: CatalogRule[];
  protected: string[];
}

export interface BatchCleanupResult {
  moved: string[];
  skipped: { path: string; reason: string }[];
}

export interface PlanItem {
  path: string;
  title: string;
  size: number;
  risk: RiskLevel;
  recovery: string;
  blocked: string | null;
  custom: boolean;
}

export interface CleanupPlan {
  items: PlanItem[];
  blocked: PlanItem[];
  total: number;
}

export interface CleanupProgress {
  token: number;
  /** 任务类型：目录清理（caches）或大文件删除（large）。 */
  kind: 'caches' | 'large';
  index: number;
  total: number;
  current: string;
  moved: number;
  failed: number;
}

export interface CleanupOutcome {
  token: number;
  kind: 'caches' | 'large';
  outcome: 'completed' | 'partial' | 'failed';
  moved: number;
  failed: number;
  freed_bytes: number;
  message?: string;
}

export interface CleanupRecordItem { path: string; size: number; risk: string; ok: boolean; reason?: string }

export interface CleanupRecord {
  finished_at: number;
  items: CleanupRecordItem[];
  succeeded: number;
  failed: number;
  skipped: number;
  freed_bytes: number;
}

/** 分组固定顺序与中文名；后端目录也会给出同一套键。 */
export const GROUP_LABELS: Record<string, string> = {
  system_junk: '系统垃圾',
  app_cache: '应用缓存',
  browser_cache: '浏览器缓存',
  update_leftover: '更新残留',
  dev_tools: '开发工具',
  ai_tools: 'AI 工具与本地模型',
  containers: '容器与虚拟机',
  needs_review: '需要确认',
  custom: '自定义目录',
};

export const GROUP_ORDER = Object.keys(GROUP_LABELS);

export const RISK_LABELS: Record<RiskLevel, string> = {
  safe: '安全',
  needs_rebuild: '需重登或重建',
  may_lose_data: '可能丢失用户数据',
};

export const totalOf = (rows: Entry[]) => rows.reduce((sum, row) => sum + BigInt(row.bytes), 0n);

/** 只要带 bytes 的条目都能求和：扫描行、索引子项、面积图输入。 */
export const bytesOf = (rows: { bytes: string }[]) => rows.reduce((sum, row) => sum + BigInt(row.bytes), 0n);

/** 扫描不完整：读取失败或超出深度预算，大小只能当作近似值。 */
export function incomplete(row: Entry): boolean {
  return row.skipped > 0 || row.completeness !== 'complete';
}

export function completenessNote(row: Entry): string {
  if (row.skipped > 0) return '跳过 ' + row.skipped + ' 项';
  if (row.completeness === 'permission_denied') return '部分内容无权限读取';
  if (row.completeness === 'read_error') return '部分内容读取失败';
  if (row.completeness === 'depth_truncated') return '明细未展开';
  return '';
}

export function cacheBlockReason(row: Entry): string {
  if (incomplete(row)) return '扫描不完整，请重新扫描';
  return row.cleanup?.blocked ?? '';
}

/** 可清理且默认勾选：安全等级、未被阻断、扫描完整。 */
export function defaultChecked(row: Entry): boolean {
  return !!row.cleanup && row.cleanup.risk === 'safe' && !cacheBlockReason(row);
}

/**
 * 按目标空间自动勾选：只挑安全项，按大小降序累加到不少于目标。
 * 安全项不足时全部选中，并返回差额（0 表示已达标）。
 */
export function autoSelect(rows: Entry[], target: number): { paths: string[]; gap: number } {
  const safe = rows
    .filter(row => defaultChecked(row))
    .sort((left, right) => Number(BigInt(right.bytes) - BigInt(left.bytes)));
  const paths: string[] = [];
  let sum = 0;
  for (const row of safe) {
    if (sum >= target) break;
    paths.push(row.path);
    sum += Number(row.bytes);
  }
  return { paths, gap: Math.max(0, target - sum) };
}

/** 面积图只依赖索引节点的这几项，扫描结果行与索引子项都能直接喂进来。 */
export interface TreemapRow {
  title: string;
  bytes: string;
  app?: string;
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

export function buildTreemap(rows: TreemapRow[], filter: string, width: number, height: number): Placed[] {
  if (rows.length === 0 || width <= 10 || height <= 10) return [];
  const sorted = rows.map((row, index) => ({ row, index }))
    .sort((a, b) => Number(BigInt(b.row.bytes) - BigInt(a.row.bytes)));
  const count = sorted.length > 12 ? 11 : sorted.length;
  const minimum = Math.max(1, Number(bytesOf(rows)) * 0.006);
  const tiles: Tile[] = sorted.slice(0, count).map(({ row, index }) => ({
    title: row.app && !filter ? row.app + ' · ' + row.title : row.title,
    bytes: row.bytes,
    index,
    weight: Math.max(minimum, Number(row.bytes))
  }));
  if (sorted.length > count) {
    const rest = sorted.slice(count);
    const bytes = bytesOf(rest.map(item => item.row));
    tiles.push({
      title: '其余 ' + rest.length + ' 项', bytes, index: rest[0].index,
      weight: Math.max(minimum, Number(bytes)), aggregate: true
    });
  }
  const output: Placed[] = [];
  place(tiles, { x: 5, y: 5, width: width - 10, height: height - 10 }, output);
  return output;
}
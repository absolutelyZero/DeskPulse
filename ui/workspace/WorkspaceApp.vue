<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import DashboardPage from './DashboardPage.vue';
import CleanupDialog from './CleanupDialog.vue';
import ThemeDialog from './ThemeDialog.vue';
import UpdateDialog from './UpdateDialog.vue';
import TransferPage from './transfer/TransferPage.vue';
import BrandMark from '../shared/BrandMark.vue';
import { number, size } from '../shared/format';
import { readTheme, syncNativeTheme } from '../shared/theme';
import { errorText, invoke, listen, type UnlistenFn } from '../shared/tauri';
import { buildTreemap, cacheBlockReason, totalOf, type BatchCleanupResult, type CacheApp, type Entry,
  type ScanFinished, type ScanProgress, type ScanReport } from './storage';

type Page = 'disk' | 'caches' | 'dashboard' | 'transfer';
const page = ref<Page>('disk');
/** 只表示本地清理操作；扫描状态单独维护，长任务不再锁住导航。 */
const operation = ref<'trash' | null>(null);
const busy = computed(() => operation.value !== null);
const cancelling = ref(false);
const scanning = ref(false);
const scanToken = ref(0);
const scanDirectories = ref(0);
const scanFiles = ref(0);
const scanBytes = ref(0);
const scanCurrent = ref('');
const scanElapsed = ref(0);
const scanOutcome = ref<ScanFinished['outcome'] | null>(null);
const finishedToken = ref(0);
const relatedBusy = ref(false);
/** 当前运行的扫描是否就是本页展示的那一类；磁盘页不显示缓存扫描的进度，反之亦然。 */
const scanMatchesPage = computed(() => scanWasCache.value === cached.value);
/** 运行指示挂在所属页面的导航项上：磁盘扫描点亮「磁盘分析」，缓存扫描点亮「应用清理」。 */
const scanNav = computed<Page | null>(() => scanning.value ? (scanWasCache.value ? 'caches' : 'disk') : null);
/** 磁盘页控件是否禁用：清理、相关缓存预览或扫描正在进行。 */
const diskBusy = computed(() => busy.value || relatedBusy.value || scanning.value);
const hasScan = ref(false);
const location = ref<string | null>(null);
const status = ref('可双击文件夹进入下一层');
const error = ref('');
const allRows = ref<Entry[]>([]);
const apps = ref<CacheApp[]>([]);
const filter = ref('');
const history: string[] = [];
const stackDepth = ref(0);
const selected = ref(-1);
const aggregateSelected = ref(false);
const cached = computed(() => page.value === 'caches');
const diskVisible = computed(() => page.value === 'disk' || page.value === 'caches');
const scanWasCache = ref(false);
const rows = computed(() => {
  // 磁盘扫描的目录结果不在应用清理页展示，否则会被当成可清理的缓存。
  if (cached.value && !scanWasCache.value) return [];
  return scanWasCache.value && filter.value
    ? allRows.value.filter(row => row.app === filter.value) : allRows.value;
});
const filters = computed(() => [
  { name: '', candidates: scanWasCache.value ? allRows.value.length : 0 }, ...apps.value,
]);
const total = computed(() => totalOf(rows.value));
const active = computed(() => rows.value[selected.value]);
const relatedDirectory = computed(() => page.value === 'disk' && !aggregateSelected.value && active.value?.directory
  ? active.value : undefined);
const relatedScope = ref<Entry>();
const activeCacheBlock = computed(() => active.value ? cacheBlockReason(active.value) : '');
const cachePage = ref(0);
const pageSize = ref(1);
const pageCount = computed(() => Math.max(1, Math.ceil(rows.value.length / pageSize.value)));
const entries = ref<HTMLElement>();
const map = ref<HTMLElement>();
const confirmation = ref<HTMLDialogElement>();
const confirmed = ref<Entry>();
const cleanupDialog = ref<InstanceType<typeof CleanupDialog>>();
const mapWidth = ref(0);
const mapHeight = ref(0);
const tiles = computed(() => buildTreemap(rows.value, filter.value, mapWidth.value, mapHeight.value));
const displayed = computed(() => {
  const start = cached.value ? cachePage.value * pageSize.value : 0;
  const end = cached.value ? start + pageSize.value : rows.value.length;
  return rows.value.slice(start, end).map((row, offset) => ({ row, index: start + offset }));
});
const emptyText = computed(() => {
  if (error.value) return error.value;
  // 应用清理页在本次启动还没扫过缓存时，给出显式的开始方式而不是「未发现缓存」。
  if (cached.value && !scanWasCache.value) {
    return scanning.value ? '磁盘扫描进行中，结束后点「重新扫描」开始扫描应用缓存' : '点「重新扫描」开始扫描应用缓存';
  }
  if (scanning.value) return '正在扫描…';
  if (!hasScan.value) return '选择文件夹以生成面积图';
  if (cached.value) return (filter.value ? filter.value + ' · ' : '') + '未发现可预览的缓存';
  return '没有可显示的项目';
});
const scanCounts = computed(() => number(scanDirectories.value) + ' 个目录 · ' +
  number(scanFiles.value) + ' 个文件 · ' + size(scanBytes.value, 2));
const scanElapsedText = computed(() => '已用时 ' + Math.round(scanElapsed.value / 1000) + ' 秒');

function resetScanProgress(): void {
  scanDirectories.value = 0;
  scanFiles.value = 0;
  scanBytes.value = 0;
  scanCurrent.value = '';
  scanElapsed.value = 0;
}

/** 应用一次进度快照。计数由后端节流推送，前端不做额外轮询。 */
function applyProgress(payload: ScanProgress): void {
  const starting = !scanning.value;
  scanning.value = true;
  hasScan.value = true;
  scanToken.value = payload.token;
  scanDirectories.value = payload.directories;
  scanFiles.value = payload.files;
  scanBytes.value = payload.bytes;
  scanCurrent.value = payload.current;
  scanElapsed.value = payload.elapsed_ms;
  if (starting) status.value = '正在扫描…';
}

/** 应用终态。同一个 token 只生效一次，避免重复推送把界面状态来回覆盖。 */
function applyFinished(payload: ScanFinished): void {
  if (payload.token < finishedToken.value) return;
  if (payload.token === finishedToken.value && finishedToken.value !== 0) return;
  finishedToken.value = payload.token;
  scanToken.value = payload.token;
  scanOutcome.value = payload.outcome;
  scanning.value = false;
  if (payload.outcome === 'cancelled') {
    error.value = '';
    status.value = '扫描已取消';
    return;
  }
  if (payload.outcome === 'failed') {
    error.value = payload.message || '扫描失败';
    status.value = error.value;
    return;
  }
  if (!allRows.value.length) status.value = '扫描已完成 · 重新扫描可查看结果';
}

/** 读取后端快照。有扫描在跑时返回 true 并转入观察态，由事件负责收尾。 */
async function reconcileScan(): Promise<boolean> {
  try {
    const snapshot = await invoke<ScanProgress | null>('scan_progress');
    if (!snapshot) {
      scanning.value = false;
      return false;
    }
    applyProgress(snapshot);
    return true;
  } catch (reason) {
    status.value = errorText(reason);
    return false;
  }
}

/**
 * 先订阅再取快照：订阅在前，快照与事件之间不会漏掉终态。
 * 返回值表示是否已有一个扫描在跑，调用方据此决定要不要发起启动扫描。
 */
async function subscribeScan(): Promise<boolean> {
  try {
    const [progress, finished] = await Promise.all([
      listen<ScanProgress>('scan-progress', applyProgress),
      listen<ScanFinished>('scan-finished', applyFinished),
    ]);
    if (unmounted) {
      progress();
      finished();
      return false;
    }
    unlisteners.push(progress, finished);
    return await reconcileScan();
  } catch (reason) {
    status.value = errorText(reason);
    return false;
  }
}

function cacheStatus(prefix = ''): void {
  const incomplete = rows.value.filter(row => row.skipped > 0).length;
  status.value = prefix + rows.value.length + ' 个候选缓存 · ' +
    (filter.value || apps.value.length + ' 类应用及工具') +
    (incomplete ? ' · ' + incomplete + ' 项扫描不完整' : '');
}

async function scan(path: string | null, caches: boolean, prefix = ''): Promise<void> {
  // 已有一轮扫描在跑时转为观察，不重复发起；本地状态若已陈旧则继续发起新扫描。
  if (scanning.value && (await reconcileScan())) return;
  cancelling.value = false;
  hasScan.value = true;
  scanWasCache.value = caches;
  location.value = path;
  error.value = '';
  allRows.value = [];
  apps.value = [];
  selected.value = -1;
  aggregateSelected.value = false;
  cachePage.value = 0;
  status.value = prefix + '正在扫描…';
  resetScanProgress();
  scanOutcome.value = null;
  scanning.value = true;
  try {
    const report = await invoke<ScanReport>('scan_folder', { path, caches });
    if (cancelling.value) throw new Error('扫描已取消');
    location.value = report.path;
    allRows.value = report.rows;
    apps.value = report.cache_apps || [];
    if (caches) cacheStatus(prefix);
    else {
      const skipped = report.skipped + report.rows.reduce((sum, row) => sum + row.skipped, 0);
      status.value = prefix + report.rows.length + ' 项' + (skipped ? ' · 跳过 ' + skipped + ' 项' : '');
    }
  } catch (reason) {
    if (errorText(reason) === 'scan-in-progress') {
      // 后端已有扫描在运行：转为观察者，由 scan-finished 收尾。
      status.value = prefix + '正在扫描…';
      await reconcileScan();
      return;
    }
    error.value = cancelling.value ? '扫描已取消' : errorText(reason);
    status.value = prefix + error.value;
    scanning.value = false;
  } finally {
    cancelling.value = false;
  }
}

function resetDiskHistory(): void {
  history.length = 0;
  stackDepth.value = 0;
  filter.value = '';
}

function switchPage(mode: Page): void {
  if (mode === page.value) return;
  page.value = mode;
  // 页面切换只改变展示位置，任何情况下都不发起扫描；
  // 有扫描在后台运行时只补齐可能漏掉的进度。
  if ((mode === 'disk' || mode === 'caches') && scanning.value) void reconcileScan();
}

function updateFilter(name: string): void {
  filter.value = name;
  selected.value = -1;
  cachePage.value = 0;
  cacheStatus();
}

function changePage(delta: number): void {
  cachePage.value += delta;
  selected.value = -1;
}

async function select(index: number, aggregate = false): Promise<void> {
  selected.value = index;
  aggregateSelected.value = aggregate;
  if (cached.value) {
    cachePage.value = Math.floor(index / pageSize.value);
  } else {
    await nextTick();
    entries.value?.querySelector(`[data-row="${index}"]`)?.scrollIntoView({ block: 'nearest' });
  }
}

async function previewRelated(directory: Entry): Promise<void> {
  if (diskBusy.value || page.value !== 'disk') return;
  const previousStatus = status.value;
  relatedBusy.value = true;
  cancelling.value = false;
  status.value = '正在查找相关缓存…';
  try {
    const report = await invoke<ScanReport>('scan_related_caches', { path: directory.path });
    if (cancelling.value) throw new Error('扫描已取消');
    status.value = previousStatus;
    if (page.value === 'disk') {
      relatedScope.value = directory;
      cleanupDialog.value?.open(report.rows, directory.title, directory.path);
    }
  } catch (reason) {
    status.value = cancelling.value ? '扫描已取消' : errorText(reason);
  } finally {
    relatedBusy.value = false;
    cancelling.value = false;
  }
}

function openCacheCleanup(): void {
  relatedScope.value = undefined;
  cleanupDialog.value?.open(rows.value, filter.value);
}

function rescanCleanup(moved: boolean): void {
  if (!relatedScope.value) void scan(null, true);
  else if (moved) void scan(location.value, false);
  else void previewRelated(relatedScope.value);
}

async function command(name: string, args?: Record<string, unknown>): Promise<void> {
  try { await invoke(name, args); }
  catch (reason) { status.value = errorText(reason); }
}

async function choose(): Promise<void> {
  try {
    const path = await invoke<string | null>('plugin:dialog|open', { options: { directory: true, multiple: false } });
    if (!path) return;
    resetDiskHistory();
    page.value = 'disk';
    await scan(path, false);
  } catch (reason) { status.value = errorText(reason); }
}

function enter(index: number): void {
  const row = rows.value[index];
  if (!row || diskBusy.value) return;
  if (!cached.value && row.directory) {
    if (location.value) history.push(location.value);
    stackDepth.value = history.length;
    void scan(row.path, false);
  } else void command('reveal', { path: row.path });
}

function back(): void {
  const path = history.pop();
  stackDepth.value = history.length;
  if (path) void scan(path, false);
}

function askTrash(): void {
  if (!active.value || activeCacheBlock.value || diskBusy.value || !confirmation.value) return;
  confirmed.value = active.value;
  confirmation.value.returnValue = 'cancel';
  confirmation.value.showModal();
}

async function finishTrash(): Promise<void> {
  const row = confirmed.value;
  confirmed.value = undefined;
  if (confirmation.value?.returnValue !== 'trash' || !row || busy.value) return;
  operation.value = 'trash';
  status.value = '正在移到废纸篓…';
  try {
    await invoke('trash_cache', { path: row.path });
    operation.value = null;
    await scan(null, true, row.title + ' 已移到废纸篓 · ');
  } catch (reason) {
    operation.value = null;
    status.value = errorText(reason);
  }
}

async function applyCleanup(paths: string[]): Promise<BatchCleanupResult> {
  const related = page.value === 'disk' && !!relatedScope.value;
  if (diskBusy.value || (!cached.value && !related)) throw new Error('请先完成应用缓存扫描');
  operation.value = 'trash';
  status.value = '正在移到废纸篓…';
  try {
    const result = await invoke<BatchCleanupResult>('trash_caches', { paths });
    if (related) {
      status.value = result.moved.length
        ? '已移到废纸篓 ' + result.moved.length + ' 项 · 重新扫描可更新磁盘图'
        : '未移动任何项目';
      return result;
    }
    const moved = new Set(result.moved);
    const removedByApp = new Map<string, number>();
    allRows.value = allRows.value.filter(row => {
      if (!moved.has(row.path)) return true;
      if (row.app) removedByApp.set(row.app, (removedByApp.get(row.app) ?? 0) + 1);
      return false;
    });
    apps.value = apps.value.map(app => ({ ...app, candidates: app.candidates - (removedByApp.get(app.name) ?? 0) }));
    selected.value = -1;
    cachePage.value = 0;
    cacheStatus('已移到废纸篓 ' + result.moved.length + ' 项 · ');
    return result;
  } catch (reason) {
    status.value = errorText(reason);
    throw reason;
  } finally {
    operation.value = null;
  }
}

const nativeTools = ref(false);
const captureTools = ref(false);
const themeDialog = ref<InstanceType<typeof ThemeDialog>>();

const openDashboard = () => switchPage('dashboard');
let observer: ResizeObserver;
let unmounted = false;
const unlisteners: UnlistenFn[] = [];
onMounted(() => {
  syncNativeTheme(readTheme());
  void invoke<boolean>('has_native_tools').then(value => { nativeTools.value = value; }).catch(() => {});
  void invoke<boolean>('has_capture_tools').then(value => { captureTools.value = value; }).catch(() => {});
  window.addEventListener('disklens-open-status', openDashboard);
  // 启动即扫描个人目录；已有扫描在跑时只接管观察，不重复发起。
  void subscribeScan().then(running => {
    if (!running && !unmounted) void scan(null, false);
  });
  observer = new ResizeObserver(() => {
    mapWidth.value = map.value?.clientWidth || 0;
    mapHeight.value = map.value?.clientHeight || 0;
    if (!cached.value || !entries.value?.clientHeight) return;
    const rowHeight = parseFloat(getComputedStyle(entries.value).getPropertyValue('--cache-row-height')) || 41;
    const next = Math.max(1, Math.floor(entries.value.clientHeight / rowHeight));
    if (next === pageSize.value) return;
    pageSize.value = next;
    cachePage.value = selected.value >= 0
      ? Math.floor(selected.value / next) : Math.min(cachePage.value, pageCount.value - 1);
  });
  if (map.value) observer.observe(map.value);
  if (entries.value) observer.observe(entries.value);
});
onBeforeUnmount(() => {
  unmounted = true;
  unlisteners.splice(0).forEach(unlisten => unlisten());
  window.removeEventListener('disklens-open-status', openDashboard);
  observer?.disconnect();
  document.body.classList.remove('cache-mode');
});
watch(cached, value => document.body.classList.toggle('cache-mode', value), { immediate: true });
</script>

<template>
  <header class="top">
    <div class="brand"><BrandMark class="mark" />桌面脉搏</div>
    <nav aria-label="工作区">
      <button id="analyze" :aria-pressed="page === 'disk'" :data-scanning="scanNav === 'disk' || undefined"
        :aria-busy="scanNav === 'disk' || undefined" :title="scanNav === 'disk' ? (scanCurrent || '正在扫描') : undefined"
        @click="switchPage('disk')">磁盘分析</button>
      <button v-if="nativeTools" id="caches" :aria-pressed="cached" :data-scanning="scanNav === 'caches' || undefined"
        :aria-busy="scanNav === 'caches' || undefined" :title="scanNav === 'caches' ? (scanCurrent || '正在扫描') : undefined"
        @click="switchPage('caches')">应用清理</button>
      <button id="dashboard-tab" :aria-pressed="page === 'dashboard'" @click="switchPage('dashboard')">状态</button>
      <button id="transfer-tab" :aria-pressed="page === 'transfer'" @click="switchPage('transfer')">互传</button>
    </nav>
    <div class="main-header-actions">
      <UpdateDialog :disabled="busy" />
      <button id="theme-open" type="button" aria-haspopup="dialog" @click="themeDialog?.open()">主题</button>
      <button v-if="captureTools" id="capture-open"
        :title="nativeTools ? '框选当前画面 · ⌘⇧X' : '框选当前画面'"
        @click="command('start_capture_overlay', { delayed: false })">截图</button>
      <button v-show="diskVisible" id="choose" class="primary" :disabled="diskBusy" @click="choose">选择文件夹…</button>
    </div>
  </header>
  <ThemeDialog ref="themeDialog" />
  <div v-show="cached && apps.length" id="cache-app" class="cache-apps" role="group" aria-label="筛选应用">
    <button v-for="app in filters" :key="app.name" type="button" :disabled="busy" :data-app="app.name"
      :data-empty="app.candidates === 0" :aria-pressed="app.name === filter"
      :aria-label="`${app.name || '全部应用'}，${app.candidates} 个候选缓存`"
      :title="`${app.name || '全部应用'}，${app.candidates} 个候选缓存`" @click="updateFilter(app.name)">
      <span>{{ app.name || '全部应用' }}</span><small>{{ app.candidates }}</small>
    </button>
  </div>
  <main v-show="diskVisible" id="disk-main">
    <aside aria-label="目录列表">
      <div class="summary">
        <span>{{ cached ? '应用缓存' : '当前目录' }}</span>
        <strong id="total">{{ rows.length ? size(total, 2) : '—' }}</strong>
        <span id="count">{{ rows.length ? rows.length + ' 项 · 逻辑大小' : '逻辑大小' }}</span>
      </div>
      <div id="entries" ref="entries" class="entries">
        <button v-for="{ row, index } in displayed" :key="row.path" class="entry" :data-row="index"
          :aria-pressed="selected === index" :title="row.path" @click="select(index)"
          @dblclick="enter(index)" @keydown.enter.prevent="enter(index)">
          <span>{{ row.title }}</span>
          <small>{{ (row.app && !filter ? row.app + ' · ' : '') + size(row.bytes, 2) +
            (row.skipped ? ' · 跳过 ' + row.skipped + ' 项' : '') }}</small>
        </button>
      </div>
      <div v-show="cached" id="entry-pages" class="entry-pages" aria-label="缓存列表分页">
        <button id="previous-page" :disabled="busy || cachePage === 0" aria-label="上一页" @click="changePage(-1)">‹</button>
        <span id="entry-page" aria-live="polite">{{ rows.length ? (cachePage + 1) + ' / ' + pageCount : '—' }}</span>
        <button id="next-page" :disabled="busy || cachePage + 1 >= pageCount" aria-label="下一页" @click="changePage(1)">›</button>
      </div>
    </aside>
    <section class="main-panel" aria-label="磁盘面积图">
      <div class="toolbar">
        <button v-show="!cached" id="back" :disabled="diskBusy || !stackDepth" aria-label="返回上一级" @click="back">‹ 返回</button>
        <div id="location" class="path" :title="location || undefined">{{ cached ? '应用缓存预览' : location || (hasScan ? '个人目录' : '选择一个文件夹') }}</div>
        <!-- 应用清理页在尚未扫过缓存时也要能发起扫描，空状态提示指向的就是这个按钮。 -->
        <button id="refresh" :disabled="diskBusy || (!hasScan && !cached)" @click="scan(location, cached)">重新扫描</button>
        <button v-if="cached" type="button" class="primary" aria-haspopup="dialog"
          :disabled="diskBusy || !!error || !rows.length" @click="openCacheCleanup">一键清理</button>
        <button v-show="scanning && scanMatchesPage" id="cancel" :disabled="cancelling"
          @click="cancelling = true; status = '正在取消扫描…'; command('cancel_scan')">取消扫描</button>
      </div>
      <div id="map" ref="map" class="map">
        <div v-if="scanning && scanMatchesPage" id="scan-progress" class="scan-strip" role="status" aria-live="polite">
          <span class="scan-counts">{{ scanCounts }}</span>
          <span class="scan-current" :title="scanCurrent || undefined">{{ scanCurrent || '正在准备…' }}</span>
          <span class="scan-elapsed">{{ scanElapsedText }}</span>
        </div>
        <p v-if="!rows.length && !(scanning && scanMatchesPage)" class="empty">{{ emptyText }}</p>
        <button v-for="({ item, x, y, width, height }, index) in tiles" :key="item.title + item.index"
          class="tile" :data-row="item.index" :aria-pressed="selected === item.index"
          :title="item.aggregate ? item.title + ' · ' + size(item.bytes, 2) : rows[item.index].path"
          :style="{ left: x + 3 + 'px', top: y + 3 + 'px', width: Math.max(0, width - 6) + 'px',
            height: Math.max(0, height - 6) + 'px', background: `var(--tile-${index % 5 + 1})` }"
          @click="select(item.index, item.aggregate)" @dblclick="!item.aggregate && enter(item.index)"
          @keydown.enter.prevent="item.aggregate ? select(item.index, true) : enter(item.index)">
          <span v-show="height >= 35 && width >= 40">{{ item.title }}</span>
          <small v-show="height >= 55 && width >= 52">{{ size(item.bytes, 2) }}</small>
        </button>
      </div>
      <footer>
        <div id="status" role="status">{{ status }}</div>
        <button v-if="nativeTools && relatedDirectory" type="button" class="primary" :disabled="diskBusy"
          aria-haspopup="dialog" @click="previewRelated(relatedDirectory)">查看相关缓存</button>
        <button id="reveal" :disabled="diskBusy || !active" @click="command('reveal', { path: active.path })">在{{ nativeTools ? ' Finder ' : '文件资源管理器' }}中显示</button>
        <button v-show="cached" id="trash" class="danger" :title="activeCacheBlock || undefined"
          :disabled="diskBusy || !active || !!activeCacheBlock" @click="askTrash">移到废纸篓…</button>
      </footer>
    </section>
  </main>
  <DashboardPage :active="page === 'dashboard'" />
  <TransferPage :active="page === 'transfer'" />
  <CleanupDialog ref="cleanupDialog" :apply="applyCleanup" @rescan="rescanCleanup" />
  <dialog id="confirmation" ref="confirmation" @close="finishTrash">
    <form method="dialog">
      <h2>移到废纸篓？</h2>
      <p v-if="confirmed" id="candidate">{{ confirmed.path }} · {{ size(confirmed.bytes, 2) }}。建议先退出 {{ confirmed.app || '相关应用' }}。</p>
      <menu><button value="cancel" autofocus>取消</button><button value="trash" class="danger">移到废纸篓</button></menu>
    </form>
  </dialog>
</template>

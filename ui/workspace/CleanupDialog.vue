<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue';
import { errorText, invoke } from '../shared/tauri';
import { size } from '../shared/format';
import { autoSelect, cacheBlockReason, defaultChecked, GROUP_LABELS, GROUP_ORDER, RISK_LABELS,
  totalOf, type BatchCleanupResult, type Catalog, type CleanupPlan, type CleanupRecord, type Entry,
  type PlanItem } from './storage';

const props = defineProps<{ apply: (paths: string[]) => Promise<BatchCleanupResult> }>();
const emit = defineEmits<{ rescan: [moved: boolean] }>();
type Tab = 'select' | 'plan' | 'history';
const dialog = ref<HTMLDialogElement>();
const dismiss = ref<HTMLButtonElement>();
const tab = ref<Tab>('select');
const candidates = ref<Entry[]>([]);
const scope = ref('');
const scopePath = ref('');
const selected = ref(new Set<string>());
const submitting = ref(false);
const plan = ref<CleanupPlan>();
const result = ref<BatchCleanupResult>();
const error = ref('');
const target = ref('');
const gap = ref(0);
const catalog = ref<Catalog>();
const history = ref<CleanupRecord[]>([]);
const customDirs = ref<string[]>([]);
const historyOpen = ref(-1);
const adding = ref(false);

const blocked = computed(() => candidates.value.filter(row => cacheBlockReason(row)));
const groups = computed(() => {
  const buckets = new Map<string, Entry[]>();
  for (const row of candidates.value) {
    if (cacheBlockReason(row)) continue;
    const key = row.group ?? 'app_cache';
    const list = buckets.get(key) ?? [];
    list.push(row);
    buckets.set(key, list);
  }
  return GROUP_ORDER.filter(key => buckets.has(key))
    .map(key => ({ key, label: GROUP_LABELS[key] ?? key, rows: buckets.get(key) ?? [] }));
});
const selectedRows = computed(() => candidates.value.filter(row => selected.value.has(row.path)));
const selectedBytes = computed(() => selectedRows.value.reduce((sum, row) => sum + Number(row.bytes), 0));
const byPath = computed(() => new Map(candidates.value.map(row => [row.path, row])));
const movedRows = computed(() => {
  const paths = new Set(result.value?.moved);
  return candidates.value.filter(row => paths.has(row.path));
});
const planBytes = computed(() => plan.value?.total ?? 0);
const lastCleanup = computed(() => history.value[0]);
const riskLabel = (risk: string) => RISK_LABELS[risk as keyof typeof RISK_LABELS] ?? risk;

function entryName(row: Entry): string {
  return (row.app ? row.app + ' · ' : '') + row.title;
}

function nameForPath(path: string): string {
  const entry = byPath.value.get(path);
  return entry ? entryName(entry) : path;
}

function restoreDefaults(): void {
  selected.value = new Set(candidates.value.filter(row => defaultChecked(row)).map(row => row.path));
  gap.value = 0;
  target.value = '';
}

async function loadCatalog(): Promise<void> {
  try { catalog.value = await invoke<Catalog>('cleanup_catalog'); }
  catch { catalog.value = undefined; }
}

async function loadHistory(): Promise<void> {
  try { history.value = await invoke<CleanupRecord[]>('cleanup_history'); }
  catch { history.value = []; }
}

async function loadCustomDirs(): Promise<void> {
  try { customDirs.value = await invoke<string[]>('custom_dirs'); }
  catch { customDirs.value = []; }
}

function open(rows: Entry[], label: string, directory = ''): void {
  if (!dialog.value || dialog.value.open) return;
  candidates.value = rows.filter(row => row.cleanup && (row.bytes !== '0' || row.skipped))
    .sort((left, right) => {
      const difference = BigInt(right.bytes) - BigInt(left.bytes);
      return difference > 0n ? 1 : difference < 0n ? -1 : 0;
    });
  scope.value = label || '全部应用';
  scopePath.value = directory;
  restoreDefaults();
  result.value = undefined;
  plan.value = undefined;
  tab.value = 'select';
  error.value = '';
  dialog.value.showModal();
  void loadCatalog();
  void loadHistory();
  void loadCustomDirs();
}

/** 按目标空间自动勾选：只挑安全项，按大小降序累加；不足时报差额。 */
function autoPick(): void {
  const wanted = Number(target.value);
  if (!Number.isFinite(wanted) || wanted <= 0) {
    error.value = '请输入目标释放空间（GB）';
    return;
  }
  const bytes = wanted * 1024 * 1024 * 1024;
  const picked = autoSelect(candidates.value, bytes);
  selected.value = new Set(picked.paths);
  gap.value = picked.gap;
  error.value = '';
}

/** 生成执行计划：只读，确认后按这份计划执行。 */
async function previewPlan(): Promise<void> {
  if (submitting.value || !selectedRows.value.length) return;
  submitting.value = true;
  error.value = '';
  try {
    plan.value = await invoke<CleanupPlan>('plan_cleanup',
      { paths: selectedRows.value.map(row => row.path) });
    tab.value = 'plan';
  } catch (reason) {
    error.value = errorText(reason);
  } finally {
    submitting.value = false;
  }
}

async function apply(): Promise<void> {
  if (submitting.value || !plan.value) return;
  submitting.value = true;
  error.value = '';
  try {
    result.value = await props.apply(plan.value.items.map(item => item.path));
    await loadHistory();
  } catch (reason) {
    error.value = errorText(reason);
  } finally {
    submitting.value = false;
  }
  if (result.value) {
    await nextTick();
    dismiss.value?.focus();
  }
}

async function openTrash(): Promise<void> {
  error.value = '';
  try { await invoke('open_trash'); }
  catch (reason) { error.value = errorText(reason); }
}

async function addCustomDir(): Promise<void> {
  if (adding.value) return;
  adding.value = true;
  error.value = '';
  try {
    const path = await invoke<string | null>('plugin:dialog|open', { options: { directory: true, multiple: false } });
    if (!path) return;
    customDirs.value = await invoke<string[]>('add_custom_dir', { path });
  } catch (reason) {
    error.value = errorText(reason);
  } finally {
    adding.value = false;
  }
}

async function removeCustomDir(path: string): Promise<void> {
  error.value = '';
  try { customDirs.value = await invoke<string[]>('remove_custom_dir', { path }); }
  catch (reason) { error.value = errorText(reason); }
}

function rescan(): void {
  dialog.value?.close();
  emit('rescan', !!result.value?.moved.length);
}

function planName(item: PlanItem): string {
  return nameForPath(item.path) || item.title;
}

onMounted(() => {
  void loadCatalog();
  void loadHistory();
  void loadCustomDirs();
});

defineExpose({ open });
</script>

<template>
  <dialog ref="dialog" class="cleanup-dialog" aria-labelledby="cleanup-title" @cancel="submitting && $event.preventDefault()">
    <div class="cleanup-content">
      <header>
        <h2 id="cleanup-title">{{ result ? '清理结果' : tab === 'plan' ? '确认清理计划' : tab === 'history' ? '清理历史' : '清理预览' }}</h2>
        <p class="cleanup-scope">范围 · {{ scope }}</p>
        <p v-if="scopePath" class="cleanup-scope scope-path" :title="scopePath">{{ scopePath }}</p>
        <p v-if="result" class="cleanup-summary" role="status">
          已移到废纸篓 {{ result.moved.length }} 项<template v-if="result.moved.length"> · {{ size(totalOf(movedRows), 2) }} 逻辑大小</template><template v-if="result.skipped.length"> · 跳过 {{ result.skipped.length }} 项</template>
        </p>
        <p v-else-if="tab === 'plan' && plan" class="cleanup-summary" aria-live="polite">
          计划清理 {{ plan.items.length }} 项 · {{ size(planBytes, 2) }}<template v-if="plan.blocked.length"> · 另有 {{ plan.blocked.length }} 项不可清理</template>
        </p>
        <p v-else-if="tab === 'history'" class="cleanup-summary">
          <template v-if="lastCleanup">上次清理 {{ new Date(lastCleanup.finished_at).toLocaleString('zh-CN') }} · 释放 {{ size(lastCleanup.freed_bytes, 2) }}</template>
          <template v-else>从未清理</template>
        </p>
        <p v-else-if="groups.length" class="cleanup-summary" aria-live="polite">
          已选 {{ selectedRows.length }} 项 · {{ size(selectedBytes, 2) }} 逻辑大小
        </p>
        <p v-else-if="blocked.length">当前没有可以移到废纸篓的项目。</p>
        <p v-else>{{ scopePath ? '该目录内没有找到匹配现有规则的缓存。' : '本次扫描没有发现可清理的缓存。' }}</p>
      </header>

      <div class="cleanup-tabs" role="tablist" aria-label="清理视图">
        <button type="button" role="tab" :aria-selected="tab === 'select'" :disabled="!!result" @click="tab = 'select'">选择</button>
        <button type="button" role="tab" :aria-selected="tab === 'plan'" :disabled="!!result || !plan" @click="tab = 'plan'">计划</button>
        <button type="button" role="tab" :aria-selected="tab === 'history'" :disabled="!!result" @click="tab = 'history'">历史</button>
      </div>

      <div v-if="result" class="cleanup-list">
        <section v-if="result.skipped.length" aria-label="本次跳过">
          <h3>本次跳过 · {{ result.skipped.length }} 项</h3>
          <ul>
            <li v-for="item in result.skipped" :key="item.path" class="cleanup-file">
              <strong>{{ nameForPath(item.path) }}</strong>
              <span>{{ item.reason }}</span>
              <small :title="item.path">{{ item.path }}</small>
            </li>
          </ul>
        </section>
        <section v-if="movedRows.length" aria-label="已移到废纸篓">
          <h3>已移到废纸篓 · {{ movedRows.length }} 项</h3>
          <ul>
            <li v-for="row in movedRows" :key="row.path" class="cleanup-row">
              <div class="cleanup-file"><strong>{{ entryName(row) }}</strong><small :title="row.path">{{ row.path }}</small></div>
              <span class="cleanup-size">{{ size(row.bytes, 2) }}</span>
            </li>
          </ul>
        </section>
      </div>

      <div v-else-if="tab === 'history'" class="cleanup-list">
        <p v-if="!history.length" class="cleanup-note">还没有清理记录。</p>
        <details v-for="(record, index) in history" :key="record.finished_at + '-' + index" :open="historyOpen === index">
          <summary @click.prevent="historyOpen = historyOpen === index ? -1 : index">
            {{ new Date(record.finished_at).toLocaleString('zh-CN') }} · 成功 {{ record.succeeded }} · 失败 {{ record.failed }} · 释放 {{ size(record.freed_bytes, 2) }}
          </summary>
          <ul>
            <li v-for="item in record.items" :key="item.path" class="cleanup-row">
              <div class="cleanup-file">
                <strong>{{ item.ok ? '已清理' : '未清理' }} · {{ riskLabel(item.risk) }}</strong>
                <small :title="item.path">{{ item.path }}</small>
                <small v-if="item.reason">{{ item.reason }}</small>
              </div>
              <span class="cleanup-size">{{ size(item.size, 2) }}</span>
            </li>
          </ul>
        </details>
      </div>

      <div v-else-if="tab === 'plan' && plan" class="cleanup-list">
        <section aria-label="计划清理">
          <h3>将清理 · {{ plan.items.length }} 项 · {{ size(planBytes, 2) }}</h3>
          <ul>
            <li v-for="item in plan.items" :key="item.path" class="cleanup-row">
              <div class="cleanup-file">
                <strong>{{ planName(item) }} · {{ riskLabel(item.risk) }}<template v-if="item.custom"> · 自定义</template></strong>
                <small :title="item.path">{{ item.path }}</small>
                <small class="recovery">{{ item.recovery }}</small>
              </div>
              <span class="cleanup-size">{{ size(item.size, 2) }}</span>
            </li>
          </ul>
        </section>
        <details v-if="plan.blocked.length">
          <summary>不可清理 · {{ plan.blocked.length }} 项</summary>
          <ul>
            <li v-for="item in plan.blocked" :key="item.path" class="cleanup-row">
              <div class="cleanup-file"><strong>{{ planName(item) }}</strong><small :title="item.path">{{ item.path }}</small></div>
              <span class="cleanup-size">{{ item.blocked }}</span>
            </li>
          </ul>
        </details>
      </div>

      <template v-else-if="candidates.length">
        <div class="cleanup-options">
          <label class="target">目标释放
            <input v-model="target" type="number" min="0" step="1" inputmode="decimal" placeholder="GB" :disabled="submitting">
            GB
          </label>
          <button type="button" :disabled="submitting" @click="autoPick">自动勾选</button>
          <button type="button" :disabled="submitting || !selectedRows.length" @click="selected = new Set()">清空选择</button>
          <button type="button" :disabled="submitting" @click="restoreDefaults">恢复默认</button>
        </div>
        <p v-if="gap > 0" class="cleanup-note" role="status">
          安全项不足以达到目标，仍差 {{ size(gap, 2) }}；如需更多空间请手动勾选高风险项。
        </p>
        <div class="cleanup-list">
          <section v-for="group in groups" :key="group.key">
            <h3>{{ group.label }} · {{ group.rows.length }} 项</h3>
            <ul>
              <li v-for="row in group.rows" :key="row.path">
                <label class="cleanup-row">
                  <input v-model="selected" type="checkbox" :value="row.path" :aria-label="entryName(row)" :disabled="submitting">
                  <span class="cleanup-file">
                    <strong>{{ entryName(row) }} · {{ riskLabel(row.cleanup?.risk ?? 'safe') }}
                      <em v-if="row.cleanup?.reappeared" class="badge">已回涨</em>
                    </strong>
                    <small :title="row.path">{{ row.path }}</small>
                    <small class="recovery">{{ row.cleanup?.recovery }}</small>
                  </span>
                  <span class="cleanup-size">{{ size(row.bytes, 2) }}</span>
                </label>
              </li>
            </ul>
          </section>
          <section v-if="customDirs.length || catalog">
            <h3>自定义目录 · {{ customDirs.length }} 项</h3>
            <ul>
              <li v-for="dir in customDirs" :key="dir" class="cleanup-row">
                <div class="cleanup-file"><strong>{{ dir.split('/').pop() }} · 可能丢失用户数据</strong><small :title="dir">{{ dir }}</small></div>
                <button type="button" :disabled="submitting" @click="removeCustomDir(dir)">移除</button>
              </li>
              <li class="cleanup-row">
                <button type="button" :disabled="submitting || adding" @click="addCustomDir">添加目录…</button>
              </li>
            </ul>
          </section>
          <details v-if="blocked.length" :open="groups.length ? undefined : true">
            <summary>暂不可清理 · {{ blocked.length }} 项</summary>
            <ul>
              <li v-for="row in blocked" :key="row.path" class="cleanup-row">
                <div class="cleanup-file"><strong>{{ entryName(row) }}</strong><small :title="row.path">{{ row.path }}</small></div>
                <span class="cleanup-size">{{ cacheBlockReason(row) }}</span>
              </li>
            </ul>
          </details>
        </div>
        <details v-if="catalog?.protected.length" class="protected">
          <summary>受保护路径 · {{ catalog.protected.length }} 处，永远不会被清理</summary>
          <ul><li v-for="item in catalog.protected" :key="item">{{ item }}</li></ul>
        </details>
      </template>

      <p v-if="result?.moved.length" class="cleanup-note">
        大小来自扫描时的统计。废纸篓中的项目仍占用空间，可在 Finder 中选择「放回原处」恢复。
      </p>
      <p v-else-if="!result && blocked.length && !groups.length" class="cleanup-note">退出相关应用或处理扫描问题后，可以重新扫描。</p>
      <p v-if="error" class="cleanup-error" role="alert">{{ error }}</p>
      <menu>
        <button v-if="result?.moved.length" type="button" @click="openTrash">打开废纸篓</button>
        <button v-if="(scopePath && result?.moved.length) || result?.skipped.length || (!result && blocked.length && !groups.length)"
          type="button" @click="rescan">{{ scopePath && result?.moved.length ? '刷新磁盘图' : '重新扫描' }}</button>
        <button ref="dismiss" type="button" autofocus :disabled="submitting" @click="dialog?.close()">{{ result || !groups.length ? '完成' : '取消' }}</button>
        <button v-if="!result && tab === 'select' && groups.length" type="button" class="primary"
          :disabled="submitting || !selectedRows.length" @click="previewPlan">
          {{ submitting ? '正在生成计划…' : '预览清理计划' }}
        </button>
        <button v-if="!result && tab === 'plan' && plan" type="button" class="danger"
          :disabled="submitting || !plan.items.length" @click="apply">
          {{ submitting ? '正在清理…' : '确认清理 ' + plan.items.length + ' 项' }}
        </button>
      </menu>
    </div>
  </dialog>
</template>

<style scoped>
.cleanup-dialog { width: min(680px, calc(100vw - 32px)); padding: 0; }
.cleanup-content { display: flex; flex-direction: column; max-height: calc(100vh - 40px); padding: 18px 20px; gap: 12px; }
header h2, header p, menu, .cleanup-note, .cleanup-error { margin: 0; }
header h2 { margin-bottom: 4px; }
.cleanup-scope, .cleanup-note { color: var(--muted); font-size: 12px; }
.scope-path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cleanup-summary { margin-top: 7px; font-weight: 650; }
.cleanup-tabs { display: flex; gap: 4px; }
.cleanup-tabs button { padding: 4px 10px; font-size: 12px; }
.cleanup-tabs button[aria-selected="true"] { color: var(--accent); background: var(--selected); border-color: var(--accent-line); }
.cleanup-options { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
.cleanup-options .target { margin-inline-end: auto; display: flex; align-items: center; gap: 5px; font-size: 12px; color: var(--muted); }
.cleanup-options .target input { width: 68px; }
.cleanup-options button { padding: 4px 8px; font-size: 11px; }
.cleanup-list { overflow: auto; min-height: 0; border: 1px solid var(--line); border-radius: 8px; background: var(--input); }
.cleanup-list h3, .cleanup-list summary { margin: 0; padding: 8px 10px; font-size: 12px; color: var(--muted); background: var(--sidebar); }
.cleanup-list summary { cursor: pointer; }
.cleanup-list ul { margin: 0; padding: 0 10px; list-style: none; }
.cleanup-list li { padding: 7px 0; }
.cleanup-list li + li { border-top: 1px solid var(--line); }
.cleanup-row { display: flex; align-items: center; gap: 9px; }
.cleanup-row input { accent-color: var(--accent); flex: none; }
.cleanup-file { display: grid; gap: 3px; flex: 1; min-width: 0; font-size: 12px; }
.cleanup-file small, .cleanup-file strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cleanup-file small, .cleanup-size { color: var(--muted); }
.cleanup-file .recovery { color: var(--text); opacity: .72; }
.cleanup-size { font-size: 12px; white-space: nowrap; }
.badge { margin-inline-start: 5px; padding: 1px 5px; border-radius: 999px; font-size: 10px; font-style: normal; color: var(--accent); background: var(--selected); }
.protected ul { margin: 0; padding: 8px 10px 8px 26px; font-size: 12px; color: var(--muted); }
.cleanup-error { color: var(--danger-text); }
</style>

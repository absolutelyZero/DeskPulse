<script setup lang="ts">
import { computed, nextTick, ref } from 'vue';
import { errorText, invoke } from '../shared/tauri';
import { size } from '../shared/format';
import { cacheBlockReason, totalOf, type BatchCleanupResult, type Entry } from './storage';

const props = defineProps<{ apply: (paths: string[]) => Promise<BatchCleanupResult> }>();
const emit = defineEmits<{ rescan: [moved: boolean] }>();
const dialog = ref<HTMLDialogElement>();
const dismiss = ref<HTMLButtonElement>();
const candidates = ref<Entry[]>([]);
const scope = ref('');
const scopePath = ref('');
const selected = ref(new Set<string>());
const submitting = ref(false);
const result = ref<BatchCleanupResult>();
const error = ref('');

const blocked = computed(() => candidates.value.filter(row => cacheBlockReason(row)));
const groups = computed(() => [
  { label: '推荐清理', rows: candidates.value.filter(row => !cacheBlockReason(row) && row.cleanup === 'recommended') },
  { label: '手动选择', rows: candidates.value.filter(row => !cacheBlockReason(row) && row.cleanup === 'review') },
].filter(group => group.rows.length));
const recommended = computed(() => groups.value.find(group => group.label === '推荐清理')?.rows ?? []);
const selectedRows = computed(() => candidates.value.filter(row => selected.value.has(row.path)));
const byPath = computed(() => new Map(candidates.value.map(row => [row.path, row])));
const movedRows = computed(() => {
  const paths = new Set(result.value?.moved);
  return candidates.value.filter(row => paths.has(row.path));
});

function entryName(row: Entry): string {
  return (row.app ? row.app + ' · ' : '') + row.title;
}

function nameForPath(path: string): string {
  const entry = byPath.value.get(path);
  return entry ? entryName(entry) : path;
}

function restoreRecommended(): void {
  selected.value = new Set(recommended.value.map(row => row.path));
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
  restoreRecommended();
  result.value = undefined;
  error.value = '';
  dialog.value.showModal();
}

async function apply(): Promise<void> {
  if (submitting.value || !selectedRows.value.length) return;
  submitting.value = true;
  error.value = '';
  try {
    result.value = await props.apply(selectedRows.value.map(row => row.path));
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

function rescan(): void {
  dialog.value?.close();
  emit('rescan', !!result.value?.moved.length);
}

defineExpose({ open });
</script>

<template>
  <dialog ref="dialog" class="cleanup-dialog" aria-labelledby="cleanup-title" @cancel="submitting && $event.preventDefault()">
    <div class="cleanup-content">
      <header>
        <h2 id="cleanup-title">{{ result ? '清理结果' : '一键清理' }}</h2>
        <p class="cleanup-scope">范围 · {{ scope }}</p>
        <p v-if="scopePath" class="cleanup-scope scope-path" :title="scopePath">{{ scopePath }}</p>
        <p v-if="result" class="cleanup-summary" role="status">
          已移到废纸篓 {{ result.moved.length }} 项<template v-if="result.moved.length"> · {{ size(totalOf(movedRows), 2) }} 逻辑大小</template><template v-if="result.skipped.length"> · 跳过 {{ result.skipped.length }} 项</template>
        </p>
        <p v-else-if="groups.length" class="cleanup-summary" aria-live="polite">
          已选 {{ selectedRows.length }} 项 · {{ size(totalOf(selectedRows), 2) }} 逻辑大小
        </p>
        <p v-else-if="blocked.length">当前没有可以移到废纸篓的项目。</p>
        <p v-else>{{ scopePath ? '该目录内没有找到匹配现有规则的缓存。' : '本次扫描没有发现可清理的缓存。' }}</p>
      </header>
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
      <template v-else-if="candidates.length">
        <div v-if="groups.length" class="cleanup-options">
          <p class="cleanup-note">选中的缓存会移到废纸篓。</p>
          <button v-if="recommended.length" type="button" :disabled="submitting" @click="restoreRecommended">恢复推荐</button>
          <button type="button" :disabled="submitting || !selectedRows.length" @click="selected = new Set()">清空选择</button>
        </div>
        <div class="cleanup-list">
          <section v-for="group in groups" :key="group.label">
            <h3>{{ group.label }} · {{ group.rows.length }} 项</h3>
            <ul>
              <li v-for="row in group.rows" :key="row.path">
                <label class="cleanup-row">
                  <input v-model="selected" type="checkbox" :value="row.path" :aria-label="entryName(row)" :disabled="submitting">
                  <span class="cleanup-file"><strong>{{ entryName(row) }}</strong><small :title="row.path">{{ row.path }}</small></span>
                  <span class="cleanup-size">{{ size(row.bytes, 2) }}</span>
                </label>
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
        <button v-if="!result && groups.length" type="button" class="danger" :disabled="submitting || !selectedRows.length" @click="apply">
          {{ submitting ? '正在移到废纸篓…' : '移到废纸篓' }}
        </button>
      </menu>
    </div>
  </dialog>
</template>

<style scoped>
.cleanup-dialog { width: min(620px, calc(100vw - 32px)); padding: 0; }
.cleanup-content { display: flex; flex-direction: column; max-height: calc(100vh - 40px); padding: 18px 20px; gap: 12px; }
header h2, header p, menu, .cleanup-note, .cleanup-error { margin: 0; }
header h2 { margin-bottom: 4px; }
.cleanup-scope, .cleanup-note { color: var(--muted); font-size: 12px; }
.scope-path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cleanup-summary { margin-top: 7px; font-weight: 650; }
.cleanup-options { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
.cleanup-options p { margin-inline-end: auto; }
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
.cleanup-size { font-size: 12px; white-space: nowrap; }
.cleanup-error { color: var(--danger-text); }
</style>

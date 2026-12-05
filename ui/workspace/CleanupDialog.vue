<script setup lang="ts">
import { computed, ref } from 'vue';
import { errorText } from '../shared/tauri';
import { size } from '../shared/format';
import { totalOf, type BatchCleanupResult, type Entry } from './storage';

const props = defineProps<{ apply: (paths: string[]) => Promise<BatchCleanupResult> }>();
const dialog = ref<HTMLDialogElement>();
const candidates = ref<Entry[]>([]);
const selected = ref(new Set<string>());
const submitting = ref(false);
const result = ref<BatchCleanupResult>();
const error = ref('');
const selectedRows = computed(() => candidates.value.filter(row => selected.value.has(row.path)));
const movedRows = computed(() => {
  const paths = new Set(result.value?.moved);
  return candidates.value.filter(row => paths.has(row.path));
});

function unavailable(row: Entry): string {
  if (row.skipped) return '扫描不完整';
  return row.cleanup === 'running' ? '应用正在运行' : '';
}

const groups = computed(() => [
  { label: '推荐清理', rows: candidates.value.filter(row => !unavailable(row) && row.cleanup === 'recommended') },
  { label: '手动选择', rows: candidates.value.filter(row => !unavailable(row) && row.cleanup === 'review') },
  { label: '暂不可清理', rows: candidates.value.filter(row => unavailable(row)) },
].filter(group => group.rows.length));

function open(rows: Entry[]): void {
  if (!dialog.value || dialog.value.open) return;
  candidates.value = rows.filter(row => row.cleanup && (row.bytes !== '0' || row.skipped));
  selected.value = new Set(candidates.value
    .filter(row => !unavailable(row) && row.cleanup === 'recommended')
    .map(row => row.path));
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
}

defineExpose({ open });
</script>

<template>
  <dialog ref="dialog" class="cleanup-dialog" aria-labelledby="cleanup-title" @cancel="submitting && $event.preventDefault()">
    <div class="cleanup-content">
      <header>
        <h2 id="cleanup-title">{{ result ? '清理结果' : '一键清理' }}</h2>
        <p v-if="result" role="status">已移到废纸篓 {{ result.moved.length }} 项 · {{ size(totalOf(movedRows), 2) }}<template v-if="result.skipped.length"> · 跳过 {{ result.skipped.length }} 项</template></p>
        <p v-else-if="candidates.length">已选 {{ selectedRows.length }} 项 · {{ size(totalOf(selectedRows), 2) }} 逻辑大小</p>
        <p v-else>本次扫描没有发现可清理的缓存。</p>
      </header>
      <div v-if="result?.skipped.length" class="cleanup-list">
        <h3>跳过的项目</h3>
        <ul>
          <li v-for="item in result.skipped" :key="item.path">
            <div class="cleanup-file"><strong>{{ item.reason }}</strong><small>{{ item.path }}</small></div>
          </li>
        </ul>
      </div>
      <div v-else-if="!result && groups.length" class="cleanup-list">
        <section v-for="group in groups" :key="group.label">
          <h3>{{ group.label }} <small>{{ group.rows.length }}</small></h3>
          <ul>
            <li v-for="row in group.rows" :key="row.path">
              <label class="cleanup-row">
                <input v-model="selected" type="checkbox" :value="row.path" :disabled="submitting || !!unavailable(row)">
                <span class="cleanup-file">
                  <strong>{{ row.app }} · {{ row.title }}</strong>
                  <small :title="row.path">{{ row.path }}</small>
                </span>
                <span class="cleanup-size">{{ unavailable(row) || size(row.bytes, 2) }}</span>
              </label>
            </li>
          </ul>
        </section>
      </div>
      <p v-if="result?.moved.length" class="cleanup-note">需要找回文件时，可在 Finder 的废纸篓中选择「放回原处」。</p>
      <p v-if="error" class="cleanup-error" role="alert">{{ error }}</p>
      <menu>
        <button type="button" autofocus :disabled="submitting" @click="dialog?.close()">{{ result || !candidates.length ? '完成' : '取消' }}</button>
        <button v-if="!result && candidates.length" type="button" class="danger" :disabled="submitting || !selectedRows.length" @click="apply">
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
header h2 { margin-bottom: 5px; }
.cleanup-list { overflow: auto; min-height: 0; border: 1px solid var(--line); border-radius: 8px; background: var(--input); }
.cleanup-list h3 { margin: 0; padding: 8px 10px; font-size: 12px; color: var(--muted); background: var(--sidebar); }
.cleanup-list h3 small { margin-left: 4px; }
.cleanup-list ul { margin: 0; padding: 0 10px; list-style: none; }
.cleanup-list li { padding: 7px 0; }
.cleanup-list li + li { border-top: 1px solid var(--line); }
.cleanup-row { display: flex; align-items: center; gap: 9px; }
.cleanup-row input { accent-color: var(--accent); flex: none; }
.cleanup-file { display: grid; gap: 3px; flex: 1; min-width: 0; font-size: 12px; }
.cleanup-file small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); }
.cleanup-size, .cleanup-note { color: var(--muted); font-size: 12px; white-space: nowrap; }
.cleanup-note { white-space: normal; }
.cleanup-error { color: var(--danger-text); }
</style>

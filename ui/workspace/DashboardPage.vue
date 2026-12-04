<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import StatusCards from '../shared/StatusCards.vue';
import { size, percent } from '../shared/format';
import { useStatus } from '../shared/useStatus';
import './dashboard.css';

const props = defineProps<{ active: boolean }>();
const { sample, pending, paused, lastSample, error, refresh, togglePause } = useStatus(() => props.active);
type SortField = 'name' | 'memory' | 'cpu' | 'pid';
const headers: [SortField, string][] = [['name', '名称'], ['memory', '内存'], ['cpu', 'CPU'], ['pid', 'PID']];
const sort = ref<SortField>('memory');
const ascending = ref(false);
const search = ref('');
const page = ref(0);
const pageSize = ref(1);
const tableArea = ref<HTMLElement>();
const filtered = computed(() => {
  const filter = search.value.trim().toLocaleLowerCase();
  return (sample.value?.processes || []).filter(process => !filter ||
    process.name.toLocaleLowerCase().includes(filter) || String(process.pid).includes(filter))
    .sort((left, right) => {
      const field = sort.value;
      const order = field === 'name' ? left.name.localeCompare(right.name) : left[field] - right[field];
      return (ascending.value ? order : -order) || left.pid - right.pid;
    });
});
const pages = computed(() => Math.max(1, Math.ceil(filtered.value.length / pageSize.value)));
const visible = computed(() => filtered.value.slice(page.value * pageSize.value, (page.value + 1) * pageSize.value));
const live = computed(() => {
  if (error.value) return error.value;
  const label = paused.value ? '已暂停' : lastSample.value ? '实时采样' : '等待采样';
  return lastSample.value ? label + ' · ' + new Date(lastSample.value).toLocaleTimeString('zh-CN', { hour12: false }) : label;
});
function sortBy(field: SortField): void {
  ascending.value = sort.value === field ? !ascending.value : field === 'name' || field === 'pid';
  sort.value = field;
  page.value = 0;
}
watch(search, () => { page.value = 0; });
watch(pages, value => { page.value = Math.min(page.value, value - 1); });

let observer: ResizeObserver;
onMounted(() => {
  observer = new ResizeObserver(() => {
    const area = tableArea.value;
    if (!area?.clientHeight) return;
    const rowHeight = parseFloat(getComputedStyle(area).getPropertyValue('--process-row-height')) || 24;
    const head = area.querySelector('thead')?.offsetHeight || rowHeight;
    const next = Math.max(1, Math.floor((area.clientHeight - head) / rowHeight));
    if (next !== pageSize.value) {
      page.value = Math.floor(page.value * pageSize.value / next);
      pageSize.value = next;
    }
  });
  if (tableArea.value) observer.observe(tableArea.value);
});
onBeforeUnmount(() => observer?.disconnect());
</script>

<template>
  <section v-show="active" id="dashboard" class="dashboard" aria-label="系统状态">
    <header class="dashboard-header">
      <div><h1>系统状态</h1><p id="dashboard-device">{{ [sample?.cpu_name, sample?.model].filter(Boolean).join(' · ') }}</p></div>
      <div class="dashboard-live-row">
        <span id="dashboard-live" class="dashboard-live" role="status" :data-live="!!lastSample && !paused && !error">{{ live }}</span>
        <button id="dashboard-pause" :aria-pressed="paused" @click="togglePause">{{ paused ? '继续采样' : '暂停' }}</button>
        <button id="dashboard-refresh" :disabled="pending" @click="refresh()">刷新</button>
      </div>
    </header>
    <StatusCards id="dashboard-metrics" :sample="sample" />
    <section class="dashboard-processes" aria-label="进程监控">
      <header class="process-header">
        <div><h2>高占用进程</h2><span id="process-count">{{ search.trim() ? filtered.length + ' / ' : '' }}{{ sample?.processes.length ?? 0 }} 个</span></div>
        <input id="process-search" v-model="search" type="search" placeholder="搜索名称或 PID" aria-label="搜索进程">
      </header>
      <div id="process-table-area" ref="tableArea" class="process-table-area">
        <table>
          <thead><tr><th v-for="[field, label] in headers" :key="field" scope="col" :data-sort-column="field"
            :aria-sort="sort === field ? (ascending ? 'ascending' : 'descending') : undefined">
            <button :data-sort="field" @click="sortBy(field)">{{ label }}</button>
          </th></tr></thead>
          <tbody id="dashboard-processes">
            <tr v-for="process in visible" :key="process.pid">
              <td :title="process.name">{{ process.name }}</td>
              <td>{{ size(process.memory) }}</td>
              <td><div class="process-cpu"><span class="metric-meter" aria-hidden="true"><i :style="{ width: Math.min(100, Math.max(0, process.cpu)) + '%' }"></i></span>{{ percent(process.cpu) }}</div></td>
              <td>{{ process.pid ?? '—' }}</td>
            </tr>
            <tr v-if="!visible.length"><td colspan="4">{{ sample ? '没有匹配的进程' : '等待采样' }}</td></tr>
          </tbody>
        </table>
      </div>
      <footer class="process-pages">
        <button id="process-prev" :disabled="page === 0" aria-label="上一页" @click="page--">‹</button>
        <span id="process-page" aria-live="polite">{{ page + 1 }} / {{ pages }}</span>
        <button id="process-next" :disabled="page + 1 >= pages" aria-label="下一页" @click="page++">›</button>
      </footer>
    </section>
  </section>
</template>

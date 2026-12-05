<script setup lang="ts">
import { ref } from 'vue';
import StatusCards from '../shared/StatusCards.vue';
import { brandIcon } from '../shared/brand';
import { size, percent } from '../shared/format';
import { errorText, invoke } from '../shared/tauri';
import { useStatus } from '../shared/useStatus';
import WeatherPanel from './WeatherPanel.vue';

const tab = ref<'system' | 'weather'>('system');
const { sample, lastSample, error, refresh } = useStatus(() => tab.value === 'system');
const actionError = ref('');
async function run(command: string, args?: Record<string, unknown>): Promise<void> {
  actionError.value = '';
  try { await invoke(command, args); }
  catch (reason) { actionError.value = errorText(reason); }
}
</script>

<template>
  <header class="monitor-header">
    <div>
      <div class="eyebrow"><img :src="brandIcon" alt=""> 桌面脉搏</div>
      <h1>系统状态</h1>
      <p v-show="tab === 'system'" id="details">{{ sample ? [sample.cpu_name, sample.os && (sample.os_name || 'macOS') + ' ' + sample.os].filter(Boolean).join(' · ') : '正在读取系统信息…' }}</p>
    </div>
    <div class="monitor-actions">
      <button id="open" @click="run('open_dashboard')">详细状态</button>
      <button id="open-capture" title="直接框选 · ⌘⇧X" @click="run('start_capture_overlay', { delayed: false })">截图</button>
    </div>
  </header>
  <nav class="monitor-tabs" aria-label="菜单栏面板">
    <button id="system-tab" :aria-pressed="tab === 'system'" @click="tab = 'system'; refresh()">系统</button>
    <button id="weather-tab" :aria-pressed="tab === 'weather'" @click="tab = 'weather'">天气</button>
  </nav>
  <div v-show="tab === 'system'" id="system-panel">
    <StatusCards id="popup-metrics" :sample="sample" compact />
    <section class="panel processes" aria-label="高占用进程">
      <table>
        <thead><tr><th scope="col">高占用进程</th><th scope="col">内存</th><th scope="col">CPU</th></tr></thead>
        <tbody id="processes">
          <tr v-for="process in sample?.processes.slice(0, 5)" :key="process.pid">
            <td :title="`${process.name} · PID ${process.pid}`">{{ process.name }}</td>
            <td>{{ size(process.memory) }}</td><td>{{ percent(process.cpu) }}</td>
          </tr>
        </tbody>
      </table>
    </section>
    <footer id="sample-state" class="monitor-footer" role="status">{{ actionError || error || (lastSample ? '实时采样 · 每 2 秒更新' : '等待采样') }}</footer>
  </div>
  <WeatherPanel :active="tab === 'weather'" />
</template>

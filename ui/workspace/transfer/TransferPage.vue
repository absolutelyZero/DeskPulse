<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { getHubSnapshot, startHubService, stopHubService, type HubSnapshot } from '../../shared/device-hub/client';
import { errorText } from '../../shared/tauri';

const props = defineProps<{ active: boolean }>();
const snapshot = ref<HubSnapshot>();
const checking = ref(false);
const operation = ref<'start' | 'stop'>();
const error = ref('');
const running = computed(() => snapshot.value?.service === 'idle');
let revision = 0;

const status = computed(() => {
  if (operation.value === 'start') return '正在启动后台服务…';
  if (operation.value === 'stop') return '正在停止后台服务…';
  if (error.value) return error.value;
  if (!snapshot.value && checking.value) return '正在检查互传服务…';
  return running.value ? '后台服务已运行' : '后台服务未启动';
});

async function refresh(): Promise<void> {
  if (checking.value || operation.value) return;
  const current = ++revision;
  checking.value = true;
  try {
    const next = await getHubSnapshot();
    if (current === revision) {
      snapshot.value = next;
      error.value = '';
    }
  } catch (reason) {
    if (current === revision) error.value = errorText(reason);
  } finally {
    checking.value = false;
  }
}

async function toggleService(): Promise<void> {
  if (operation.value) return;
  operation.value = running.value ? 'stop' : 'start';
  revision++;
  error.value = '';
  try {
    snapshot.value = await (operation.value === 'stop' ? stopHubService() : startHubService());
  } catch (reason) {
    error.value = errorText(reason);
  } finally {
    operation.value = undefined;
  }
}

watch(() => props.active, (active, _, onCleanup) => {
  if (!active) return;
  void refresh();
  const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, 3000);
  onCleanup(() => window.clearInterval(timer));
}, { immediate: true });
</script>

<template>
  <section v-show="active" id="transfer-panel" class="transfer-page" aria-labelledby="transfer-title">
    <header class="transfer-heading">
      <div>
        <h1 id="transfer-title">互传</h1>
        <p>在电脑和手机之间传文件</p>
      </div>
      <button type="button" :class="{ primary: !running }" :disabled="!!operation || checking && !snapshot"
        @click="toggleService">{{ running ? '停止后台服务' : '启动后台服务' }}</button>
    </header>
    <section class="transfer-panel" aria-labelledby="transfer-service">
      <h2 id="transfer-service">连接状态</h2>
      <p role="status">{{ status }}</p>
      <p v-if="running && !error" class="transfer-hint">手机扫码与文件传输待接入。</p>
    </section>
  </section>
</template>

<style scoped>
.transfer-page {
  grid-row: 3;
  min-height: 0;
  overflow: auto;
  padding: 15px 17px 18px;
  background: linear-gradient(150deg, var(--lift), var(--page) 75%);
}
.transfer-heading { display: flex; align-items: center; justify-content: space-between; gap: 10px; margin-bottom: 11px; }
.transfer-heading h1 { margin: 0 0 4px; font-size: 23px; }
.transfer-heading p, .transfer-panel p { margin: 0; color: var(--muted); font-size: 12px; }
.transfer-panel {
  padding: 13px 14px;
  border: 1px solid var(--line);
  border-radius: 10px;
  background: var(--panel);
}
.transfer-panel .transfer-hint { margin-top: 6px; }
.transfer-panel h2 { margin: 0 0 6px; font-size: 14px; }
</style>

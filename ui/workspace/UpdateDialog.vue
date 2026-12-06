<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core';
import { relaunch } from '@tauri-apps/plugin-process';
import { check, type DownloadEvent, type Update } from '@tauri-apps/plugin-updater';
import { computed, onBeforeUnmount, onMounted, ref, shallowRef } from 'vue';
import { version } from '../../package.json';
import { getHubSnapshot, stopHubService } from '../shared/device-hub/client';
import { errorText } from '../shared/tauri';

defineProps<{ disabled: boolean }>();

const native = isTauri();
const dialog = ref<HTMLDialogElement>();
const update = shallowRef<Update | null>(null);
const checking = ref(false);
const checked = ref(false);
const phase = ref<'download' | 'install' | 'restart'>();
const installed = ref(false);
const error = ref('');
const received = ref(0);
const total = ref<number>();
const progress = computed(() => total.value ? Math.min(100, Math.floor(received.value / total.value * 100)) : undefined);
let startupCheck: number;
let disposed = false;

function releaseUpdate(value?: Update | null) {
  void value?.close().catch(() => {});
}

async function checkForUpdate() {
  if (checking.value || phase.value || installed.value) return;
  checking.value = true;
  checked.value = false;
  error.value = '';
  try {
    const result = await check({ timeout: 12_000 });
    if (disposed) {
      releaseUpdate(result);
      return;
    }
    releaseUpdate(update.value);
    update.value = result;
    checked.value = true;
  } catch (reason) {
    error.value = `无法检查更新：${errorText(reason)}`;
  } finally {
    checking.value = false;
  }
}

function open() {
  if (dialog.value?.open) return;
  dialog.value?.showModal();
  if (!update.value && !installed.value) void checkForUpdate();
}

async function ensureSharingClosed() {
  const hub = await getHubSnapshot();
  if (hub.sharing || hub.service === 'upgrade_required') {
    throw new Error('请先在「互传」中关闭局域网互传及后台服务。');
  }
  return hub;
}

function onDownload(event: DownloadEvent) {
  if (event.event === 'Started') total.value = event.data.contentLength;
  if (event.event === 'Progress') received.value += event.data.chunkLength;
}

async function restart() {
  phase.value = 'restart';
  try {
    await relaunch();
  } catch (reason) {
    error.value = `无法自动重启，请退出后重新打开 DeskPulse：${errorText(reason)}`;
    phase.value = undefined;
  }
}

async function installUpdate() {
  if (!update.value || phase.value || checking.value) return;
  const candidate = update.value;
  error.value = '';
  total.value = undefined;
  received.value = 0;
  phase.value = 'download';
  try {
    await ensureSharingClosed();
    await candidate.download(onDownload, { timeout: 300_000 });
    phase.value = 'install';
    const hub = await ensureSharingClosed();
    if (hub.service === 'idle') await stopHubService();
    await candidate.install();
    installed.value = true;
    update.value = null;
    releaseUpdate(candidate);
    await restart();
  } catch (reason) {
    error.value = `更新未安装：${errorText(reason)}`;
    phase.value = undefined;
    // A new check releases any package bytes retained by a failed installation.
    releaseUpdate(candidate);
    update.value = null;
  }
}

function cancel(event: Event) {
  if (phase.value) event.preventDefault();
}

onMounted(() => {
  if (native) startupCheck = window.setTimeout(() => {
    if (!checked.value && !error.value) void checkForUpdate();
  }, 1800);
});
onBeforeUnmount(() => {
  disposed = true;
  window.clearTimeout(startupCheck);
  releaseUpdate(update.value);
});
</script>

<template>
  <button v-if="native" type="button" aria-haspopup="dialog" :disabled="disabled"
    :aria-label="update ? '有新版本，查看更新' : '检查更新'"
    :title="update ? `可更新至 v${update.version}` : '检查更新'"
    :class="{ 'has-update': update }" @click="open">
    更新<span v-if="update" class="update-dot" aria-hidden="true"></span>
  </button>
  <dialog ref="dialog" class="update-dialog" aria-labelledby="update-title" @cancel="cancel">
    <h2 id="update-title">软件更新</h2>
    <p>当前版本 v{{ version }}</p>
    <div aria-live="polite">
      <p v-if="phase === 'restart'">更新已安装，正在重启…</p>
      <p v-else-if="phase === 'install'">正在安装已验证的更新…</p>
      <template v-else-if="phase === 'download'">
        <p>正在下载并验证更新<span v-if="progress !== undefined"> {{ progress }}%</span>…</p>
        <progress aria-label="下载进度" :value="progress" max="100"></progress>
      </template>
      <p v-else-if="checking">正在检查更新…</p>
      <p v-else-if="installed">更新已安装，重启后生效。</p>
      <p v-else-if="update">发现新版本 <strong>v{{ update.version }}</strong>，安装后将重启 DeskPulse。</p>
      <p v-else-if="checked && !error">已是最新版本。</p>
      <p v-if="error" class="update-error">{{ error }}</p>
    </div>
    <p v-if="update?.body && !phase" class="update-notes">{{ update.body }}</p>
    <menu>
      <button type="button" autofocus :disabled="!!phase" @click="dialog?.close()">关闭</button>
      <button v-if="installed" type="button" class="primary" :disabled="!!phase" @click="restart">重新启动</button>
      <button v-else-if="update" type="button" class="primary" :disabled="checking || !!phase"
        @click="installUpdate">下载并安装</button>
      <button v-else type="button" class="primary" :disabled="checking || !!phase" @click="checkForUpdate">检查更新</button>
    </menu>
  </dialog>
</template>

<style scoped>
.has-update { color: var(--accent); border-color: var(--accent-line); }
.update-dot { display: inline-block; vertical-align: top; width: 5px; height: 5px; margin-left: 3px; border-radius: 50%; background: currentColor; }
.update-dialog progress { width: 100%; accent-color: var(--accent); }
.update-notes { white-space: pre-wrap; overflow: auto; max-height: min(180px, 36vh); padding: 10px; border: 1px solid var(--line); border-radius: 8px; background: var(--input); }
.update-error { color: var(--danger-text); }
</style>

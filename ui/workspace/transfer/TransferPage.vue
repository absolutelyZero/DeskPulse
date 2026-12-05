<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import qrcode from 'qrcode-generator';
import {
  controlShare, getHubSnapshot, getNetworks, offerFiles, openShare, startHubService, stopHubService,
  type HubSnapshot, type Network, type Transfer,
} from '../../shared/device-hub/client';
import { errorText } from '../../shared/tauri';
import { size } from '../../shared/format';

const props = defineProps<{ active: boolean }>();
const snapshot = ref<HubSnapshot>();
const interfaces = ref<Network[]>([]);
const address = ref('');
const useOtherFolder = ref(false);
const trustedNetwork = ref(false);
const checking = ref(false);
const operating = ref(false);
const error = ref('');
const actionError = ref('');
const share = computed(() => snapshot.value?.sharing);
const uploadHistory = computed(() => {
  const active = new Set(share.value?.transfers.map(transfer => transfer.id));
  return (snapshot.value?.uploadHistory || []).filter(transfer => !active.has(transfer.id));
});
const qr = computed(() => {
  if (!share.value?.url) return;
  const code = qrcode(0, 'M');
  code.addData(share.value.url);
  code.make();
  return code.createDataURL(4, 16);
});
const status = computed(() => {
  if (operating.value) return '正在处理…';
  if (error.value) return error.value;
  if (!snapshot.value && checking.value) return '正在检查互传服务…';
  if (share.value) return '局域网互传已开启';
  if (snapshot.value?.service === 'upgrade_required') return '开启互传时将更新后台服务';
  return '等待开启局域网互传';
});
let revision = 0;

async function refresh(): Promise<void> {
  if (checking.value || operating.value) return;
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

async function updateNetworks(): Promise<void> {
  try {
    const next = await getNetworks();
    interfaces.value = next;
    if (!next.some(network => network.address === address.value)) address.value = next[0]?.address || '';
  } catch (reason) {
    actionError.value = errorText(reason);
  }
}

async function run(fn: () => Promise<HubSnapshot | null>): Promise<void> {
  if (operating.value) return;
  operating.value = true;
  revision++;
  actionError.value = '';
  try {
    const next = await fn();
    if (next) snapshot.value = next;
  } catch (reason) {
    actionError.value = errorText(reason);
  } finally {
    operating.value = false;
  }
}

function enable(): void {
  if (!trustedNetwork.value || !address.value) return;
  void run(async () => {
    snapshot.value = await startHubService();
    return openShare(address.value, useOtherFolder.value);
  });
}

function transferStatus(transfer: Transfer): string {
  if (transfer.status === 'complete') return transfer.direction === 'upload' ? '已保存' : '已发送到浏览器';
  if (transfer.status === 'cancelled') return '已取消';
  if (transfer.status === 'running') return '传输中';
  return transfer.direction === 'upload' ? '等待上传' : '等待下载';
}

watch(() => props.active, (active, _, onCleanup) => {
  if (!active) return;
  void refresh();
  void updateNetworks();
  const timer = window.setInterval(() => { if (!document.hidden) void refresh(); }, 1400);
  onCleanup(() => window.clearInterval(timer));
}, { immediate: true });
</script>

<template>
  <section v-show="active" id="transfer-panel" class="transfer-page" aria-labelledby="transfer-title">
    <header class="transfer-heading">
      <div>
        <h1 id="transfer-title">互传</h1>
        <p role="status">{{ status }}</p>
      </div>
      <button v-if="share" type="button" :disabled="operating" @click="run(() => controlShare({ action: 'close_share' }))">关闭互传</button>
      <button v-else-if="snapshot?.service === 'not_connected'" type="button" :disabled="operating" @click="run(startHubService)">读取上传记录</button>
      <button v-else-if="snapshot?.service === 'idle'" type="button" :disabled="operating" @click="run(stopHubService)">停止后台服务</button>
    </header>
    <p v-if="actionError" class="transfer-error" role="alert">{{ actionError }}</p>
    <section v-if="!share" class="transfer-card transfer-setup" aria-labelledby="transfer-setup">
      <h2 id="transfer-setup">开启局域网互传</h2>
      <label for="transfer-network">电脑的局域网地址</label>
      <div class="transfer-actions">
        <select id="transfer-network" v-model="address" :disabled="operating">
          <option v-if="!interfaces.length" value="">未发现可用网卡</option>
          <option v-for="network in interfaces" :key="network.address" :value="network.address">{{ network.address }} · {{ network.name }}</option>
        </select>
        <button type="button" :disabled="operating" @click="updateNetworks">刷新网卡</button>
      </div>
      <label><input v-model="useOtherFolder" type="checkbox"> 启动时选择接收目录</label>
      <label><input v-model="trustedNetwork" type="checkbox"> 我在可信局域网内，同意使用未加密的 HTTP</label>
      <button type="button" class="primary" :disabled="operating || !address || !trustedNetwork" @click="enable">开启互传</button>
    </section>
    <template v-else>
      <div class="transfer-overview">
        <section class="transfer-card pairing-card" aria-labelledby="pair-title">
          <div class="card-title">
            <h2 id="pair-title">手机扫码配对</h2>
            <button type="button" :disabled="operating" @click="run(() => controlShare({ action: 'refresh_code' }))">刷新二维码</button>
          </div>
          <div class="pair-body">
            <img v-if="qr" :src="qr" alt="手机互传二维码" width="124" height="124">
            <div>
              <p>{{ share.url ? '用手机相机扫码，然后在电脑上确认。' : '二维码已使用或过期。刷新后可添加设备。' }}</p>
              <input class="pair-url" :value="share.url || share.origin" readonly aria-label="手机访问地址" @focus="($event.target as HTMLInputElement).select()">
              <p>{{ share.pageOpened ? '电脑已收到网页访问。' : '等待网页访问。扫码失败时可将上方完整地址粘贴到手机浏览器，保留 http://。' }}</p>
              <p class="directory" :title="share.receiveDirectory">{{ share.receiveDirectory }}</p>
            </div>
          </div>
        </section>
        <section class="transfer-card devices-card" aria-labelledby="devices-title">
          <h2 id="devices-title">设备</h2>
          <p v-if="!share.devices.length">暂无连接设备</p>
          <ul v-else>
            <li v-for="device in share.devices" :key="device.id">
              <div class="transfer-name"><strong>{{ device.name }}</strong><small>{{ device.approved ? '已配对' : '等待确认' }}</small></div>
              <div class="transfer-actions">
                <template v-if="device.approved">
                  <button type="button" class="primary" :disabled="operating" @click="run(() => offerFiles(device.id))">发送文件…</button>
                  <button type="button" :disabled="operating" @click="run(() => controlShare({ action: 'disconnect', deviceId: device.id }))">断开</button>
                </template>
                <template v-else>
                  <button type="button" class="primary" :disabled="operating" @click="run(() => controlShare({ action: 'decide_pairing', deviceId: device.id, allow: true }))">确认</button>
                  <button type="button" :disabled="operating" @click="run(() => controlShare({ action: 'decide_pairing', deviceId: device.id, allow: false }))">拒绝</button>
                </template>
              </div>
            </li>
          </ul>
        </section>
      </div>
      <section class="transfer-card jobs-card" aria-labelledby="jobs-title">
        <h2 id="jobs-title">传输任务</h2>
        <p v-if="!share.transfers.length">暂无传输</p>
        <ul v-else>
          <li v-for="transfer in share.transfers" :key="transfer.id">
            <div class="transfer-name">
              <strong :title="transfer.name">{{ transfer.name }}</strong>
              <small>{{ transfer.direction === 'upload' ? '接收' : '发送' }} · {{ size(transfer.transferredBytes) }} / {{ size(transfer.totalBytes) }}</small>
            </div>
            <progress :value="transfer.transferredBytes" :max="Math.max(1, transfer.totalBytes)" :aria-label="transfer.name"></progress>
            <span>{{ transferStatus(transfer) }}</span>
            <button v-if="transfer.status === 'waiting' || transfer.status === 'running'" type="button" :disabled="operating"
              @click="run(() => controlShare({ action: 'cancel_transfer', transferId: transfer.id }))">取消</button>
          </li>
        </ul>
      </section>
    </template>
    <section v-if="uploadHistory.length" class="transfer-card jobs-card" aria-labelledby="upload-history-title">
      <h2 id="upload-history-title">上传记录</h2>
      <ul>
        <li v-for="transfer in uploadHistory" :key="transfer.id">
          <div class="transfer-name">
            <strong :title="transfer.name">{{ transfer.name }}</strong>
            <small>{{ size(transfer.transferredBytes) }} / {{ size(transfer.totalBytes) }}</small>
          </div>
          <span>{{ transfer.status === 'waiting' || transfer.status === 'running' ? '可续传' : transferStatus(transfer) }}</span>
          <button v-if="transfer.status === 'waiting' || transfer.status === 'running'" type="button" :disabled="operating"
            @click="run(() => controlShare({ action: 'cancel_transfer', transferId: transfer.id }))">取消续传</button>
        </li>
      </ul>
    </section>
  </section>
</template>

<style scoped>
.transfer-page { grid-row: 3; min-height: 0; overflow: auto; padding: 15px 17px 18px; background: linear-gradient(150deg, var(--lift), var(--page) 75%); }
.transfer-heading, .card-title, .transfer-actions, .pair-body { display: flex; align-items: center; gap: 8px; }
.transfer-heading, .card-title { justify-content: space-between; }
.transfer-heading { margin-bottom: 11px; }
.transfer-heading h1 { margin: 0 0 4px; font-size: 23px; }
.transfer-page p, .transfer-name small { margin: 0; color: var(--muted); font-size: 12px; }
.transfer-card { padding: 13px 14px; border: 1px solid var(--line); border-radius: 10px; background: var(--panel); min-width: 0; }
.transfer-card h2 { margin: 0 0 6px; font-size: 14px; }
.transfer-setup { display: grid; justify-items: start; gap: 9px; }
.transfer-setup label { color: var(--heading); font-size: 12px; }
.transfer-overview { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
.transfer-overview button, .jobs-card button { padding: 5px 8px; font-size: 11px; }
.pair-body { min-height: 124px; }
.pair-body img { flex: none; border-radius: 6px; }
.pair-body > div { min-width: 0; }
.transfer-page input:not([type="checkbox"]), .transfer-page select { min-width: 0; max-width: 100%; border: 1px solid var(--line); border-radius: 7px; color: inherit; background: var(--input); padding: 5px 8px; }
.pair-url { width: 100%; margin: 6px 0; }
.directory, .transfer-name strong { white-space: nowrap; text-overflow: ellipsis; overflow: hidden; display: block; }
.devices-card ul, .jobs-card ul { list-style: none; margin: 0; padding: 0; overflow: auto; }
.devices-card ul { max-height: 126px; }
.devices-card li, .jobs-card li { display: flex; align-items: center; gap: 8px; padding: 6px 0; border-top: 1px solid var(--line); min-width: 0; }
.transfer-name { flex: 1; min-width: 0; }
.transfer-name strong { font-size: 12px; }
.jobs-card { margin-top: 10px; }
.jobs-card ul { max-height: min(230px, 36vh); }
.jobs-card li > span { font-size: 11px; color: var(--heading); white-space: nowrap; }
.jobs-card progress { width: clamp(55px, 14vw, 150px); accent-color: var(--accent); }
.transfer-page .transfer-error { color: var(--danger-text); margin-bottom: 7px; }
</style>

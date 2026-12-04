<script setup lang="ts">
import { computed, shallowRef, watch } from 'vue';
import { number, percent, size } from './format';
import type { StatusSample } from './telemetry';
import './monitor-metrics.css';

const props = defineProps<{ sample?: StatusSample; compact?: boolean }>();
  const specs = [
    ['system', '系统概况', '◈'], ['cpu', 'CPU', '▤'], ['gpu', 'GPU', '▧'], ['memory', '内存', '▥'],
    ['battery', '电池', '▰'], ['disk', '启动卷', '▱'], ['network', '网络', '⇄'], ['fans', '散热', '✳']
  ];
  const colors = { cpu: 'mint', gpu: 'amber', memory: 'lilac', disk: 'blue', network: 'mint', battery: 'mint', fans: 'amber' };
  const ratio = (value, total) => total ? value / total * 100 : null;
  const rate = value => Number.isFinite(value) ? size(value) + '/s' : '—';
  const degrees = value => Number.isFinite(value) ? number(value, 1) + ' °C' : '';
  const uptime = value => {
    const hours = Math.floor(value / 3600);
    const minutes = Math.floor(value / 60) % 60;
    const days = Math.floor(hours / 24);
    return days ? days + ' 天 ' + hours % 24 + ' 小时'
      : hours ? hours + ' 小时 ' + minutes + ' 分' : minutes + ' 分钟';
  };

interface Reading {
  value: string;
  tag?: string;
  primary?: string;
  secondary?: string;
  meter?: number;
  bars?: number[];
}
const readings = shallowRef<Record<string, Reading>>({});
const series = new Map<string, number[]>();
let last = 0;
watch(() => props.sample, data => {
  if (!data) return;
  if (Date.now() - last > 10000) series.clear();
  last = Date.now();
  const next: Record<string, Reading> = {};
  function put(key: string, value: string, tag?: string, primary?: string, secondary?: string): void {
    next[key] = { value, tag, primary, secondary };
  }
  function withSeries(key: string, value: number | null, cap?: number): void {
    if (!Number.isFinite(value)) return;
    const points = series.get(key) || [];
    points.push(value);
    if (points.length > 26) points.shift();
    series.set(key, points);
    const max = cap || Math.max(1, ...points);
    next[key].bars = points.map(point => Math.min(100, Math.max(4, point / max * 100)));
  }
  function withMeter(key: string, level: number | null): void {
    if (Number.isFinite(level)) next[key].meter = Math.max(0, Math.min(level, 100));
  }
  const thermal = ['正常', '轻度升温', '温度较高', '温度过高'][data.thermal];
  const pressure = ({ 1: '正常', 2: '较高', 4: '紧张' })[data.memory_pressure];
  put('system', thermal || '—', data.os ? (data.os_name || 'macOS') + ' ' + data.os : '',
    [data.model, size(data.memory_total)].filter(Boolean).join(' · '), '已运行 ' + uptime(data.uptime));
  const load = data.load?.map(value => number(value, 2)).join(' / ');
  put('cpu', percent(data.cpu), degrees(data.cpu_temperature),
    [data.physical_cores && data.physical_cores + ' 物理核心', data.cores && data.cores + ' 逻辑核心'].filter(Boolean).join(' · '),
    load ? '负载 1/5/15 分钟 · ' + load : (data.cpu_name || ''));
  withSeries('cpu', data.cpu, 100);

  put('gpu', percent(data.gpu), degrees(data.gpu_temperature),
    data.gpu_count ? '已识别 ' + data.gpu_count + ' 个加速器' : 'GPU 数据未开放',
    data.gpu_count > 1 && data.gpu != null ? '显示最繁忙的加速器' : '');
  withSeries('gpu', data.gpu, 100);

  const memory = ratio(data.memory_used, data.memory_total);
  put('memory', percent(memory), pressure ? '压力 ' + pressure : '', size(data.memory_used) + ' / ' + size(data.memory_total),
    Number.isFinite(data.swap_used) ? '交换空间 ' + size(data.swap_used) + ' / ' + size(data.swap_total) : '');
  withSeries('memory', memory, 100);

  put('battery', percent(data.battery?.percent), Number.isFinite(data.battery_health) ? '容量 ' + percent(data.battery_health) : '',
    data.battery ? data.battery.source + (data.battery.charging ? ' · 充电中' : '') : '未读取到内置电池',
    [Number.isFinite(data.battery_cycles) && number(data.battery_cycles) + ' 次循环',
     Number.isFinite(data.adapter_watts) && number(data.adapter_watts) + ' W 适配器'].filter(Boolean).join(' · '));
  withMeter('battery', data.battery?.percent);

  const [free, total] = data.disk || [];
  const used = total ? Math.max(0, total - free) : null;
  const usedPercent = ratio(used, total);
  put('disk', size(free), total ? percent(usedPercent) + ' 已用' : '',
    total ? '已用 ' + size(used) + ' / ' + size(total) : '未读取到启动卷',
    data.disk_rates ? '读 ' + rate(data.disk_rates[0]) + ' · 写 ' + rate(data.disk_rates[1]) : '');
  withMeter('disk', usedPercent);

  const traffic = data.network ? data.network[0] + data.network[1] : null;
  put('network', rate(traffic), data.network_interface || '',
    data.network ? '↓ ' + rate(data.network[0]) + ' · ↑ ' + rate(data.network[1]) : '等待流量采样',
    data.network_totals ? '累计 ↓ ' + size(data.network_totals[0]) + ' · ↑ ' + size(data.network_totals[1]) : '');
  withSeries('network', traffic);

  const fans = data.fans || [];
  const topFan = fans.length ? Math.max(...fans.map(([, rpm]) => rpm)) : null;
  put('fans', topFan == null ? (data.fan_count === 0 ? '无风扇' : '—') : number(topFan) + ' RPM',
    data.fan_count > 0 ? data.fan_count + ' 个风扇' : '',
    fans.length ? fans.map(([index, rpm]) => index + ' 号 ' + number(rpm) + ' RPM').join(' · ')
      : data.fan_count === 0 ? '被动散热' : '未读取到转速',
    thermal ? '热状态 ' + thermal : '');
  readings.value = next;
}, { immediate: true });

const cards = computed(() => specs.map(([key, title, icon]) => ({
  key, title, icon, color: colors[key], ...readings.value[key]
})));
</script>

<template>
  <section class="metric-grid" :class="{ 'metric-grid-compact': compact }" aria-label="实时用量">
    <article v-for="card in cards" :key="card.key" class="metric-card" :class="'metric-' + card.key" :data-color="card.color">
      <div class="metric-heading">
        <h2 class="metric-title"><span class="metric-icon" aria-hidden="true">{{ card.icon }}</span>{{ card.title }}</h2>
        <span v-if="card.tag" class="metric-tag">{{ card.tag }}</span>
      </div>
      <strong class="metric-value" :id="compact ? card.key : undefined">{{ card.value ?? '—' }}</strong>
      <div class="metric-chart" aria-hidden="true">
        <div v-if="card.meter != null" class="metric-meter"><i :style="{ width: card.meter + '%' }"></i></div>
        <i v-for="(point, index) in card.bars" :key="index" class="metric-sample" :style="{height: point + '%'}"></i>
      </div>
      <div class="metric-detail">{{ card.primary }}</div>
      <div class="metric-detail">{{ card.secondary }}</div>
    </article>
  </section>
</template>

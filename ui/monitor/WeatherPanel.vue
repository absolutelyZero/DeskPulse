<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import { errorText, invoke } from '../shared/tauri';
import { normalizeForecast } from './weather-provider';
import type { AlternateForecast, City, Forecast } from './forecast-types';

const props = defineProps<{ active: boolean }>();
const cacheKey = 'disklens-weather';
const ttl = 10 * 60 * 1000;
const fallbackTtl = 6 * 60 * 60 * 1000;
interface WeatherEntry { city: City; data?: Forecast; saved: number }
interface CachedWeather { city?: City; data?: Forecast; saved?: number; entries?: WeatherEntry[]; selected?: string }
let stored: CachedWeather = {};
try { stored = JSON.parse(localStorage.getItem(cacheKey) || '{}') || {}; }
catch { /* Session starts with an empty cache. */ }
const cityKey = (city: City) => `${city.latitude},${city.longitude}`;
const validForecast = (data?: Forecast) => data?.current?.time && data?.hourly?.time && data?.daily?.time ? data : undefined;
const initialEntries = Array.isArray(stored.entries) ? stored.entries : stored.city ? [{ city: stored.city, data: stored.data, saved: stored.saved || 0 }] : [];
const entries = shallowRef<WeatherEntry[]>(initialEntries.filter(entry => entry?.city && Number.isFinite(entry.city.latitude) && Number.isFinite(entry.city.longitude))
  .map(entry => ({ city: entry.city, data: validForecast(entry.data), saved: entry.saved || 0 })));
const selected = ref(entries.value.some(entry => cityKey(entry.city) === stored.selected) ? stored.selected! : entries.value[0] ? cityKey(entries.value[0].city) : '');
const currentEntry = computed(() => entries.value.find(entry => cityKey(entry.city) === selected.value));
const city = computed(() => currentEntry.value?.city);
const forecast = computed(() => currentEntry.value?.data);
const saved = computed(() => currentEntry.value?.saved || 0);
const query = ref('');
const adding = ref(entries.value.length === 0);
const cities = shallowRef<City[]>([]);
const resultsMessage = ref('');
const loading = ref(false);
const interval = () => forecast.value?.provider === 'MET Norway' ? fallbackTtl : ttl;
function timeLabel(data: Forecast): string { return '城市当地时间 ' + data.current.time.replace('T', ' '); }
function entryMessage(): string {
  return forecast.value ? timeLabel(forecast.value) +
    (Date.now() - saved.value >= interval() ? ' · 上次预报' : '') : city.value ? '正在获取天气…' : '搜索城市以查看天气预报';
}
const message = ref(entryMessage());
let requestId = 0;
let searchId = 0;
let timer = 0;

function store(): void {
  try { localStorage.setItem(cacheKey, JSON.stringify({ entries: entries.value, selected: selected.value })); }
  catch { /* An unavailable cache does not prevent a live request. */ }
}
const number = (value: number, suffix = '', precision = 0) => Number.isFinite(value)
  ? value.toLocaleString('zh-CN', { maximumFractionDigits: precision }) + suffix : '—';

function condition(code: number, day = true): [string, string] {
  if (code === 0) return [day ? '☀' : '☾', '晴'];
  if (code === 1 || code === 2) return [day ? '⛅' : '☁', '局部多云'];
  if (code === 3) return ['☁', '阴'];
  if ([45, 48].includes(code)) return ['≋', '雾'];
  if ([51, 53, 55].includes(code)) return ['☂', '毛毛雨'];
  if ([56, 57, 66, 67].includes(code)) return ['❄', '冻雨'];
  if ([61, 63, 65, 80, 81, 82].includes(code)) return ['☂', '降雨'];
  if ([71, 73, 75, 77, 85, 86].includes(code)) return ['❄', '降雪'];
  if ([95, 96, 99].includes(code)) return ['ϟ', '雷暴'];
  return ['—', '天气未知'];
}

const view = computed(() => {
  if (!forecast.value) return;
  const { current, daily, hourly } = forecast.value;
  const hour = hourly.time.findIndex(time => time >= current.time.slice(0, 13) + ':00');
  const wind = Number.isFinite(current.wind_direction_10m)
    ? ['北', '东北', '东', '东南', '南', '西南', '西', '西北'][Math.round(current.wind_direction_10m / 45) % 8] : '';
  const start = Math.max(0, hour);
  const weekdays = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'];
  return {
    symbol: condition(current.weather_code, current.is_day === 1),
    temp: number(current.temperature_2m, '°', 1),
    facts: [
      ['体感温度', number(current.apparent_temperature, '°', 1)],
      ['湿度', number(current.relative_humidity_2m, '%')],
      ['风', (wind ? wind + ' ' : '') + number(current.wind_speed_10m, ' km/h')],
      ['阵风', number(current.wind_gusts_10m, ' km/h')],
      [Number.isFinite(current.surface_pressure) ? '气压' : '海平面气压', number(current.surface_pressure ?? current.pressure_msl, ' hPa')],
      ['降水', number(current.precipitation, ' mm', 1)],
      ['露点', number(hourly.dew_point_2m?.[hour], '°', 1)],
      ['紫外线', number(hourly.uv_index?.[hour], '', 1)],
      ['能见度', number(Number.isFinite(hourly.visibility?.[hour]) ? hourly.visibility[hour] / 1000 : null, ' km', 1)]
    ],
    hours: hourly.time.slice(start, start + 7).map((time, offset) => {
      const index = start + offset;
      return { time, label: offset === 0 && hour >= 0 ? '现在' : time.slice(11),
        symbol: condition(hourly.weather_code[index], hourly.is_day[index] === 1),
        temp: number(hourly.temperature_2m[index], '°'), probability: number(hourly.precipitation_probability[index], '%') };
    }),
    days: daily.time.map((date, index) => ({
      date, label: index === 0 ? '今天' : weekdays[new Date(date + 'T00:00:00Z').getUTCDay()],
      symbol: condition(daily.weather_code[index]), probability: number(daily.precipitation_probability_max[index], '%'),
      min: number(daily.temperature_2m_min[index], '°'), max: number(daily.temperature_2m_max[index], '°')
    })),
    sunrise: daily.sunrise?.[0]?.slice(11), sunset: daily.sunset?.[0]?.slice(11)
  };
});

async function refresh(force = false): Promise<void> {
  if (!city.value || !props.active || (loading.value && !force)) return;
  if (forecast.value && !force && Date.now() - saved.value < interval()) return;
  const version = ++requestId;
  const key = selected.value;
  loading.value = true;
  message.value = forecast.value ? '正在更新天气…' : '正在获取天气…';
  try {
    const { latitude, longitude, timezone } = city.value;
    const fallbackKey = cacheKey + '-fallback-' + latitude.toFixed(4) + ',' + longitude.toFixed(4);
    let fallbackAt = 0;
    try { fallbackAt = Number(localStorage.getItem(fallbackKey)); } catch {}
    const payload = await invoke<Forecast | AlternateForecast>('weather_forecast', {
      latitude, longitude, allowFallback: Date.now() - fallbackAt >= fallbackTtl
    });
    if (payload.provider === 'MET Norway') {
      try { localStorage.setItem(fallbackKey, String(Date.now())); } catch {}
    }
    const data = normalizeForecast(payload, timezone);
    if (version !== requestId) return;
    entries.value = entries.value.map(entry => cityKey(entry.city) === key ? { ...entry, data, saved: Date.now() } : entry);
    message.value = timeLabel(data);
    store();
  } catch (reason) {
    if (version === requestId) message.value = errorText(reason) + (forecast.value ? ' · 显示上次预报' : '');
  } finally {
    if (version === requestId) loading.value = false;
  }
}

function select(next: City): void {
  searchId++;
  const key = cityKey(next);
  if (!entries.value.some(entry => cityKey(entry.city) === key)) entries.value = [...entries.value, { city: next, saved: 0 }];
  choose(key);
  adding.value = false;
  query.value = '';
  cities.value = [];
  resultsMessage.value = '';
}

function choose(key: string): void {
  if (selected.value !== key) {
    requestId++;
    loading.value = false;
    selected.value = key;
  }
  message.value = entryMessage();
  store();
  void refresh();
}

function remove(key: string): void {
  requestId++;
  loading.value = false;
  entries.value = entries.value.filter(entry => cityKey(entry.city) !== key);
  if (selected.value === key) selected.value = entries.value[0] ? cityKey(entries.value[0].city) : '';
  if (!entries.value.length) adding.value = true;
  message.value = entryMessage();
  store();
  void refresh();
}

async function search(): Promise<void> {
  const term = query.value.trim();
  const version = ++searchId;
  cities.value = [];
  if ([...term].length < 2) { resultsMessage.value = '请输入至少两个字符'; return; }
  resultsMessage.value = '正在搜索…';
  try {
    const found = await invoke<City[]>('search_weather_cities', { query: term });
    if (version !== searchId) return;
    cities.value = found;
    resultsMessage.value = found.length ? '' : '没有找到城市，请试试其他名称';
  } catch (reason) {
    if (version === searchId) resultsMessage.value = errorText(reason);
  }
}

const refreshFocused = () => { if (!document.hidden && document.hasFocus()) void refresh(); };
watch(() => props.active, visible => { if (visible) void refresh(); });
onMounted(() => {
  window.addEventListener('focus', refreshFocused);
  timer = window.setInterval(refreshFocused, ttl);
  if (props.active) void refresh();
});
onBeforeUnmount(() => {
  requestId++;
  searchId++;
  window.removeEventListener('focus', refreshFocused);
  window.clearInterval(timer);
});
</script>

<template>
  <div v-show="active" id="weather-panel">
    <div v-if="entries.length" class="weather-list" aria-label="已添加城市">
      <div v-for="entry in entries" :key="cityKey(entry.city)" class="weather-list-item">
        <button type="button" class="weather-list-select" :aria-pressed="selected === cityKey(entry.city)" @click="choose(cityKey(entry.city))">
          <span>{{ entry.city.name }}</span><small>{{ entry.data ? number(entry.data.current.temperature_2m, '°', 1) : '—' }}</small>
        </button>
        <button type="button" class="weather-list-remove" :aria-label="`删除${entry.city.name}`" :title="`删除${entry.city.name}`" @click="remove(cityKey(entry.city))">×</button>
      </div>
      <button type="button" class="weather-add" :aria-expanded="adding" @click="adding = !adding">{{ adding ? '收起' : '+ 添加城市' }}</button>
    </div>
    <form v-if="adding" id="city-form" class="city-form" @submit.prevent="search">
      <input id="city-query" v-model="query" type="search" maxlength="80" placeholder="搜索城市，如上海" aria-label="城市名称" required>
      <button id="city-search" type="submit">搜索</button>
    </form>
    <div v-if="adding" id="cities" aria-label="搜索结果">
      <p v-if="resultsMessage">{{ resultsMessage }}</p>
      <button v-for="item in cities" :key="item.latitude + ',' + item.longitude" type="button" @click="select(item)">{{ [...new Set([item.name, item.region, item.country].filter(Boolean))].join(' · ') }}</button>
    </div>
    <div v-if="city" class="weather-status"><p id="weather-message" class="monitor-footer" role="status">{{ message }}</p>
      <button id="weather-refresh" type="button" :disabled="loading" aria-label="刷新天气" title="刷新天气" @click="refresh(true)">↻</button></div>
    <p v-else id="weather-message" class="monitor-footer" role="status">{{ message }}</p>
    <div v-if="view" id="forecast">
      <article class="weather-hero">
        <div class="weather-heading"><div><h2>{{ city?.name }}</h2><p>{{ view.symbol[1] }}</p></div>
          <span class="weather-symbol" role="img" :aria-label="view.symbol[1]">{{ view.symbol[0] }}</span>
        </div>
        <strong class="weather-temperature">{{ view.temp }}</strong>
        <dl class="weather-facts"><div v-for="[label, value] in view.facts" :key="label"><dt>{{ label }}</dt><dd>{{ value }}</dd></div></dl>
      </article>
      <article class="weather-card"><h2>逐小时</h2><div class="weather-hours">
        <div v-for="hour in view.hours" :key="hour.time">
          <time>{{ hour.label }}</time><span class="weather-symbol" role="img" :aria-label="hour.symbol[1]">{{ hour.symbol[0] }}</span>
          <strong>{{ hour.temp }}</strong><small>{{ hour.probability }}</small>
        </div>
      </div></article>
      <article class="weather-card weather-days"><h2>五日预报</h2>
        <div v-for="day in view.days" :key="day.date" class="weather-day">
          <span>{{ day.label }}</span><span class="weather-symbol" role="img" :aria-label="day.symbol[1]">{{ day.symbol[0] }}</span>
          <small>{{ day.probability }}</small><span class="weather-low">{{ day.min }}</span><strong>{{ day.max }}</strong>
        </div>
      </article>
      <div v-if="view.sunrise && view.sunset" class="weather-sun"><span>日出 {{ view.sunrise }}</span><span>日落 {{ view.sunset }}</span></div>
    </div>
    <div v-if="forecast" id="weather-credit" class="weather-credit" title="https://creativecommons.org/licenses/by/4.0/">{{ forecast.provider === 'MET Norway' ? 'MET Norway · CC BY 4.0 · 已按城市时区整理' : 'Open-Meteo · CC BY 4.0' }}</div>
  </div>
</template>

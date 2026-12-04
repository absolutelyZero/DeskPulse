import type { AlternateForecast, Forecast } from './forecast-types';

export function normalizeForecast(payload: Forecast | AlternateForecast, timezone: string, now = new Date()): Forecast {
  if (!('timeseries' in payload)) return payload;
  if (!payload.timeseries.length) throw new Error('天气数据不完整');
  let format;
  const options: Intl.DateTimeFormatOptions = { year: 'numeric', month: '2-digit', day: '2-digit',
    hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };
  try { format = new Intl.DateTimeFormat('en-GB', { ...options, timeZone: timezone || 'UTC' }); }
  catch { format = new Intl.DateTimeFormat('en-GB', { ...options, timeZone: 'UTC' }); }
  function local(instant: string): string {
    const date = Object.fromEntries(format.formatToParts(new Date(instant)).map(part => [part.type, part.value]));
    return date.year + '-' + date.month + '-' + date.day + 'T' + date.hour + ':' + date.minute;
  }
  function code(symbol = '') {
    if (symbol.includes('thunder')) return 95;
    if (symbol.includes('snow')) return 71;
    if (symbol.includes('sleet')) return 66;
    if (symbol.includes('rain')) return 61;
    if (symbol.startsWith('fog')) return 45;
    if (symbol.startsWith('partlycloudy') || symbol.startsWith('fair')) return 2;
    if (symbol.startsWith('cloudy')) return 3;
    if (symbol.startsWith('clearsky')) return 0;
    return null;
  }
  const entries = payload.timeseries.map(({ time, data }) => {
    const values = data.instant.details;
    const interval = data.next_1_hours || data.next_6_hours || data.next_12_hours;
    const symbol = interval?.summary?.symbol_code || '';
    return { instant: Date.parse(time), time: local(time), symbol: code(symbol),
      isDay: symbol.includes('_night') ? 0 : 1, values, interval: interval?.details || {} };
  });
  const nowTime = now.getTime();
  const index = entries.findIndex(entry => entry.instant > nowTime);
  const current = entries[index === -1 ? entries.length - 1 : Math.max(index - 1, 0)];
  const toSpeed = (input: number) => Number.isFinite(input) ? input * 3.6 : null;
  const hourly = {
    time: entries.map(entry => entry.time),
    temperature_2m: entries.map(entry => entry.values.air_temperature),
    weather_code: entries.map(entry => entry.symbol),
    is_day: entries.map(entry => entry.isDay),
    precipitation_probability: entries.map(entry => entry.interval.probability_of_precipitation),
    dew_point_2m: entries.map(entry => entry.values.dew_point_temperature),
    uv_index: entries.map(entry => entry.values.ultraviolet_index_clear_sky)
  };
  const days = new Map<string, typeof entries>();
  for (const entry of entries) {
    const day = entry.time.slice(0, 10);
    if (day < current.time.slice(0, 10)) continue;
    if (!days.has(day)) days.set(day, []);
    days.get(day).push(entry);
  }
  const daily: Forecast["daily"] = { time: [], weather_code: [], temperature_2m_min: [], temperature_2m_max: [],
    precipitation_probability_max: [] };
  for (const [day, rows] of [...days].slice(0, 5)) {
    const temperatures = rows.map(row => row.values.air_temperature).filter(Number.isFinite);
    const probabilities = rows.map(row => row.interval.probability_of_precipitation).filter(Number.isFinite);
    const noon = rows.find(row => row.time.slice(11) >= '12:00') || rows[0];
    daily.time.push(day);
    daily.weather_code.push(rows.find(row => row.symbol >= 51)?.symbol ?? noon.symbol);
    daily.temperature_2m_min.push(temperatures.length ? Math.min(...temperatures) : null);
    daily.temperature_2m_max.push(temperatures.length ? Math.max(...temperatures) : null);
    daily.precipitation_probability_max.push(probabilities.length ? Math.max(...probabilities) : null);
  }
  return { provider: payload.provider, hourly, daily, current: {
    time: current.time, weather_code: current.symbol, is_day: current.isDay,
    temperature_2m: current.values.air_temperature, apparent_temperature: current.values.apparent_air_temperature,
    relative_humidity_2m: current.values.relative_humidity, pressure_msl: current.values.air_pressure_at_sea_level, wind_direction_10m: current.values.wind_from_direction,
    wind_speed_10m: toSpeed(current.values.wind_speed), wind_gusts_10m: toSpeed(current.values.wind_speed_of_gust),
    precipitation: current.interval.precipitation_amount
  }};
}

export interface City {
  name: string;
  region: string;
  country: string;
  latitude: number;
  longitude: number;
  timezone: string;
}
type Measurement = number | null;
export interface Forecast {
  provider?: 'MET Norway';
  current: {
    time: string;
    weather_code: Measurement;
    is_day: number;
    temperature_2m: Measurement;
    apparent_temperature?: Measurement;
    relative_humidity_2m?: Measurement;
    wind_direction_10m?: Measurement;
    wind_speed_10m?: Measurement;
    wind_gusts_10m?: Measurement;
    surface_pressure?: Measurement;
    pressure_msl?: Measurement;
    precipitation?: Measurement;
  };
  hourly: {
    time: string[];
    temperature_2m: Measurement[];
    weather_code: Measurement[];
    is_day: number[];
    precipitation_probability: Measurement[];
    dew_point_2m?: Measurement[];
    uv_index?: Measurement[];
    visibility?: Measurement[];
  };
  daily: {
    time: string[];
    weather_code: Measurement[];
    temperature_2m_min: Measurement[];
    temperature_2m_max: Measurement[];
    precipitation_probability_max: Measurement[];
    sunrise?: string[];
    sunset?: string[];
  };
}
interface MetInterval {
  summary?: { symbol_code?: string };
  details?: Record<string, number>;
}
export interface AlternateForecast {
  provider: 'MET Norway';
  timeseries: {
    time: string;
    data: {
      instant: { details: Record<string, number> };
      next_1_hours?: MetInterval;
      next_6_hours?: MetInterval;
      next_12_hours?: MetInterval;
    };
  }[];
}

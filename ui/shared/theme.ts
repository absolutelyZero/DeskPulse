import { applyBrandTheme } from './brand';
import { invoke } from './tauri';

export type ThemePreference = 'system' | 'light' | 'dark';

export const palettes = [
  { id: 'silver-violet', label: '雾银紫' },
  { id: 'copper', label: '玄岩铜' },
  { id: 'indigo', label: '靛夜蓝' },
  { id: 'pine', label: '深松绿' },
] as const;
export type Palette = typeof palettes[number]['id'];

const themeKey = 'disklens.theme';
const paletteKey = 'disklens.palette';
const systemTheme = window.matchMedia('(prefers-color-scheme: dark)');

export function readTheme(): ThemePreference {
  const value = localStorage.getItem(themeKey);
  return value === 'light' || value === 'dark' ? value : 'system';
}

export function readPalette(): Palette {
  const value = localStorage.getItem(paletteKey);
  return palettes.find(palette => palette.id === value)?.id ?? palettes[0].id;
}

function effectiveTheme(preference: ThemePreference): 'light' | 'dark' {
  return preference === 'system'
    ? (systemTheme.matches ? 'dark' : 'light')
    : preference;
}

function applyTheme(): void {
  const theme = effectiveTheme(readTheme());
  document.documentElement.dataset.theme = theme;
  document.documentElement.dataset.palette = readPalette();
  applyBrandTheme(theme);
}

export function initializeTheme(syncNative = false): void {
  applyTheme();
  systemTheme.addEventListener('change', () => {
    applyTheme();
    if (syncNative && readTheme() === 'system') syncNativeTheme('system');
  });
  window.addEventListener('storage', event => {
    if (event.key === themeKey || event.key === paletteKey || event.key === null) applyTheme();
  });
  window.addEventListener('focus', applyTheme);
}

export function syncNativeTheme(preference: ThemePreference): void {
  if (window.__TAURI__) {
    void invoke('set_app_theme', { preference, dark: effectiveTheme(preference) === 'dark' }).catch(console.warn);
  }
}

export function changeTheme(preference: ThemePreference): void {
  localStorage.setItem(themeKey, preference);
  applyTheme();
  syncNativeTheme(preference);
}

export function changePalette(palette: Palette): void {
  localStorage.setItem(paletteKey, palette);
  applyTheme();
}

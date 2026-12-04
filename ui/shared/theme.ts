import { applyBrandTheme } from './brand';
import { invoke } from './tauri';

export type ThemePreference = 'system' | 'light' | 'dark';

const themeKey = 'disklens.theme';
const systemTheme = window.matchMedia('(prefers-color-scheme: dark)');

export function readTheme(): ThemePreference {
  const value = localStorage.getItem(themeKey);
  return value === 'light' || value === 'dark' ? value : 'system';
}

function effectiveTheme(preference: ThemePreference): 'light' | 'dark' {
  return preference === 'system'
    ? (systemTheme.matches ? 'dark' : 'light')
    : preference;
}

function applyTheme(): void {
  const theme = effectiveTheme(readTheme());
  document.documentElement.dataset.theme = theme;
  applyBrandTheme(theme);
}

export function initializeTheme(syncNative = false): void {
  applyTheme();
  systemTheme.addEventListener('change', () => {
    applyTheme();
    if (syncNative && readTheme() === 'system') syncNativeTheme('system');
  });
  window.addEventListener('storage', event => {
    if (event.key === themeKey || event.key === null) applyTheme();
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

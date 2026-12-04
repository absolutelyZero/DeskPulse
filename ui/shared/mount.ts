import { createApp, watchEffect, type Component } from 'vue';
import './style.css';
import { brandIcon } from './brand';
import { initializeTheme } from './theme';

export function mount(component: Component, bodyClass?: string, syncNativeTheme = false): void {
  initializeTheme(bodyClass === 'main-window');
  const favicon = document.createElement('link');
  favicon.rel = 'icon';
  watchEffect(() => { favicon.href = brandIcon.value; });
  document.head.append(favicon);
  if (bodyClass) document.body.classList.add(bodyClass);
  createApp(component).mount('#app');
}

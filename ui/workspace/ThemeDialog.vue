<script setup lang="ts">
import { ref } from 'vue';
import {
  changePalette, changeTheme, palettes, readPalette, readTheme, type Palette, type ThemePreference,
} from '../shared/theme';

const dialog = ref<HTMLDialogElement>();
const palette = ref(readPalette());
const theme = ref(readTheme());
const appearances = [
  { value: 'system', label: '跟随系统' },
  { value: 'light', label: '浅色' },
  { value: 'dark', label: '深色' },
] as const;

function open(): void {
  palette.value = readPalette();
  theme.value = readTheme();
  dialog.value?.showModal();
}

function selectPalette(value: Palette): void {
  changePalette(value);
  palette.value = value;
}

function selectTheme(value: ThemePreference): void {
  changeTheme(value);
  theme.value = value;
}

defineExpose({ open });
</script>

<template>
  <dialog ref="dialog" class="theme-dialog" aria-labelledby="theme-title">
    <form method="dialog">
      <h2 id="theme-title">主题</h2>
      <div class="theme-section">
        <h3 id="palette-label">配色</h3>
        <div class="palette-options" role="group" aria-labelledby="palette-label">
          <button v-for="option in palettes" :key="option.id" type="button"
            :aria-pressed="palette === option.id" @click="selectPalette(option.id)">
            <span class="palette-sample" :data-palette="option.id" aria-hidden="true"><i></i><i></i><i></i></span>
            <span>{{ option.label }}</span>
          </button>
        </div>
      </div>
      <div class="theme-section">
        <h3 id="appearance-label">外观</h3>
        <div class="appearance-options" role="group" aria-labelledby="appearance-label">
          <button v-for="option in appearances" :key="option.value" type="button"
            :aria-pressed="theme === option.value" @click="selectTheme(option.value)">{{ option.label }}</button>
        </div>
      </div>
      <menu><button class="primary">完成</button></menu>
    </form>
  </dialog>
</template>

<style scoped>
.theme-dialog { max-height: calc(100vh - 32px); padding: 20px; }
.theme-dialog h2 { margin-bottom: 14px; }
.theme-section + .theme-section { margin-top: 14px; }
.theme-section h3 { margin: 0 0 7px; color: var(--muted); font-size: 12px; }
.palette-options, .appearance-options { display: grid; gap: 8px; }
.palette-options { grid-template-columns: repeat(2, minmax(0, 1fr)); }
.appearance-options { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.palette-options button { display: flex; align-items: center; gap: 8px; }
.theme-section button[aria-pressed="true"] { color: var(--accent); border-color: var(--accent-line); background: var(--selected); }
.palette-sample { display: grid; grid-template-columns: repeat(3, 1fr); width: 36px; height: 16px; overflow: hidden; flex: none; border: 1px solid var(--line); border-radius: 4px; }
.palette-sample i:nth-child(1) { background: var(--page); }
.palette-sample i:nth-child(2) { background: var(--tile-1); }
.palette-sample i:nth-child(3) { background: var(--accent); }
</style>

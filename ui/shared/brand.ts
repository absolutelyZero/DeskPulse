import { shallowRef } from 'vue';
import macDark from './assets/deskpulse-mac.png';
import macLight from './assets/deskpulse-mac-light.png';
import windowsDark from './assets/deskpulse-windows.png';
import windowsLight from './assets/deskpulse-windows-light.png';

const icons = /Windows/i.test(navigator.userAgent)
  ? { dark: windowsDark, light: windowsLight }
  : { dark: macDark, light: macLight };

export const brandIcon = shallowRef(icons.dark);

export function applyBrandTheme(theme: 'light' | 'dark'): void {
  brandIcon.value = icons[theme];
}

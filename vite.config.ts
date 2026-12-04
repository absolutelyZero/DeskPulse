import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';

const path = (relative: string) => fileURLToPath(new URL(relative, import.meta.url));

export default defineConfig({
  root: path('./ui'),
  plugins: [vue()],
  server: { host: '127.0.0.1', port: 1420, strictPort: true },
  build: {
    target: 'safari15.4',
    outDir: path('./ui-dist'),
    emptyOutDir: true,
    rollupOptions: {
      input: {
        workspace: path('./ui/index.html'),
        monitor: path('./ui/monitor/status.html'),
        capture: path('./ui/screenshots/capture.html'),
        overlay: path('./ui/screenshots/overlay.html'),
        pin: path('./ui/screenshots/pin.html'),
      },
    },
  },
});

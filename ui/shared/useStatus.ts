import { onBeforeUnmount, onMounted, ref, shallowRef, toValue, watch, type MaybeRefOrGetter } from 'vue';
import { errorText, invoke } from './tauri';
import type { StatusSample } from './telemetry';

export function useStatus(active: MaybeRefOrGetter<boolean>) {
  const sample = shallowRef<StatusSample>();
  const lastSample = ref(0);
  const pending = ref(false);
  const paused = ref(false);
  const error = ref('');
  let timer = 0;
  let disposed = false;

  async function refresh(force = true): Promise<void> {
    if (pending.value || !toValue(active) ||
        (!force && (paused.value || document.hidden || !document.hasFocus()))) return;
    pending.value = true;
    try {
      const next = await invoke<StatusSample>('system_status');
      if (disposed) return;
      sample.value = next;
      lastSample.value = Date.now();
      error.value = '';
    } catch (reason) {
      if (!disposed) error.value = errorText(reason);
    } finally {
      pending.value = false;
    }
  }

  const refreshVisible = () => { void refresh(false); };
  watch(() => toValue(active), visible => {
    if (visible && !paused.value) void refresh();
  });
  onMounted(() => {
    window.addEventListener('focus', refreshVisible);
    document.addEventListener('visibilitychange', refreshVisible);
    timer = window.setInterval(refreshVisible, 2000);
    if (toValue(active)) refreshVisible();
  });
  onBeforeUnmount(() => {
    disposed = true;
    window.removeEventListener('focus', refreshVisible);
    document.removeEventListener('visibilitychange', refreshVisible);
    window.clearInterval(timer);
  });

  function togglePause(): void {
    paused.value = !paused.value;
    if (!paused.value) void refresh();
  }

  return { sample, pending, paused, lastSample, error, refresh, togglePause };
}

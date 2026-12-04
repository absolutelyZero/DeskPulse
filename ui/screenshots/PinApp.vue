<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { errorText, invoke } from '../shared/tauri';

const message = ref('正在加载截图…');
const imageUrl = ref('');
let disposed = false;

function release(): void {
  if (imageUrl.value) URL.revokeObjectURL(imageUrl.value);
  imageUrl.value = '';
}

onMounted(async () => {
  try {
    const bytes = await invoke<ArrayBuffer>('take_pin');
    if (!disposed) imageUrl.value = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }));
  } catch (reason) { message.value = errorText(reason); }
});
onBeforeUnmount(() => { disposed = true; release(); });
function failed(): void {
  release();
  message.value = '无法读取贴图';
}
</script>

<template>
  <img v-if="imageUrl" :src="imageUrl" alt="置顶截图" @error="failed">
  <p v-else id="pin-message">{{ message }}</p>
</template>

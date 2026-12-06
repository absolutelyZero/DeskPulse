<script setup lang="ts">
import mark from '../../docs/_includes/deskpulse-mark.svg?raw';
</script>

<template>
  <span class="brand-mark" aria-hidden="true" v-html="mark"></span>
</template>

<style scoped>
.brand-mark { display: inline-flex; flex: none; --brand-accent: var(--accent); color: var(--text); }
.brand-mark :deep(svg) { display: block; width: 100%; height: 100%; }
</style>

<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { mountWorkbench } from './capture-controller';
import './capture.css';

const surface = ref<HTMLElement>();
const windows = navigator.userAgent.includes('Windows');
let dispose: (() => void) | undefined;
onMounted(() => {
  if (surface.value) dispose = mountWorkbench(surface.value);
});
onBeforeUnmount(() => dispose?.());
</script>

<template>
  <div ref="surface" class="canvas-page">
    <header class="capture-header">
        <div><h1>截图工作台</h1><p id="shortcut"></p></div>
        <div class="capture-actions">
          <button class="primary" data-capture="area">区域</button>
          <button v-if="!windows" data-capture="system-area">系统框选</button>
          <button data-capture="window">窗口</button>
          <button data-capture="display">主屏幕</button>
          <button id="import">导入图片…</button>
          <input id="file" type="file" accept="image/png,image/jpeg,image/webp" multiple hidden>
        </div>
      </header>
      <div class="capture-toolbar">
        <div class="tools" role="group" aria-label="标注工具">
          <button data-tool="rect" aria-pressed="true">方框</button>
          <button data-tool="ellipse" aria-pressed="false">椭圆</button>
          <button data-tool="arrow" aria-pressed="false">箭头</button>
          <button data-tool="pen" aria-pressed="false">画笔</button>
          <button data-tool="text" aria-pressed="false">文字</button>
          <button data-tool="pixel" aria-pressed="false">像素化</button>
          <button data-tool="step" aria-pressed="false">步骤</button>
          <button data-tool="spotlight" aria-pressed="false">高亮</button>
          <button data-tool="crop" aria-pressed="false">裁剪</button>
        </div>
        <label>颜色 <input id="ink" type="color" value="#fb735e"></label>
        <label>线宽 <input id="weight" type="range" min="2" max="16" value="5"></label>
        <button id="undo" disabled>撤销</button>
        <button id="redo" disabled>重做</button>
      </div>
      <div class="assembly">
        <label>截图方式
          <select id="combine">
            <option value="replace">替换画布</option>
            <option value="stack">追加窗口</option>
            <option value="scroll">拼接滚动片段</option>
          </select>
        </label>
        <label class="delay"><input id="delay" type="checkbox"> 延时 3 秒</label>
        <label id="overlap-control" hidden>重叠像素
          <input id="overlap" type="number" min="0" step="1" placeholder="自动">
        </label>
        <button id="apply-overlap" hidden>应用重叠</button>
        <button id="set-region" hidden>框选固定范围</button>
        <button id="next-frame" hidden>截取下一段</button>
        <button id="cancel-region" hidden>取消框选</button>
        <p id="assembly-tip" hidden></p>
      </div>
      <div class="capture-view" id="view">
        <p id="empty-capture">截取屏幕或导入图片，开始编辑</p>
        <canvas id="canvas" hidden aria-label="截图标注画布"></canvas>
      </div>
      <footer class="capture-footer">
        <p id="capture-status" role="status">选择一种截图方式</p>
        <button id="ocr" :hidden="windows" disabled>识别文字</button>
        <button id="pin" disabled>置顶贴图</button>
        <button id="copy" :title="windows ? '复制图片 Ctrl+C' : '复制图片 ⌘C'" disabled>复制图片</button>
        <button id="save" :title="windows ? '保存 PNG Ctrl+S' : '保存 PNG ⌘S'" class="primary" disabled>保存 PNG…</button>
      </footer>
      <dialog id="text-dialog">
        <form method="dialog">
          <h2>添加文字</h2>
          <textarea id="annotation-text" rows="3" maxlength="1000" aria-label="标注文字" autofocus></textarea>
          <menu><button value="cancel">取消</button><button value="accept" class="primary">添加</button></menu>
        </form>
      </dialog>
      <dialog id="ocr-dialog">
        <form method="dialog">
          <h2>识别结果</h2>
          <textarea id="ocr-output" rows="10" aria-label="识别结果"></textarea>
          <menu><button value="close">关闭</button><button type="button" class="primary" id="copy-text">复制文字</button></menu>
        </form>
      </dialog>
  </div>
</template>

<style scoped>
.canvas-page { display: contents; }
</style>

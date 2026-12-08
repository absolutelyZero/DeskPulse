<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { mountOverlay } from './overlay-controller';
import './overlay.css';

const surface = ref<HTMLElement>();
const windows = navigator.userAgent.includes('Windows');
let dispose: (() => void) | undefined;
onMounted(() => {
  if (surface.value) dispose = mountOverlay(surface.value);
});
onBeforeUnmount(() => dispose?.());
</script>

<template>
  <div ref="surface" class="canvas-page">
    <canvas id="desktop" aria-label="桌面截图"></canvas>
      <div id="surface" aria-label="拖动框选截图范围">
        <div id="frame" hidden>
          <span data-edge="nw"></span><span data-edge="n"></span><span data-edge="ne"></span><span data-edge="e"></span>
          <span data-edge="se"></span><span data-edge="s"></span><span data-edge="sw"></span><span data-edge="w"></span>
        </div>
      </div>
      <div id="hint" role="status">正在抓取屏幕…</div>
      <div id="start-actions" role="group" aria-label="截图入口" hidden>
        <button id="last-area" type="button" title="恢复上次选区 L" hidden>上次选区</button>
        <button id="open-workbench" type="button">截图工作台</button>
        <button id="cancel-start" type="button">取消</button>
      </div>
      <div id="loupe" hidden aria-hidden="true">
        <div class="loupe-sample"><canvas id="loupe-canvas" width="104" height="104"></canvas></div>
        <output id="loupe-position"></output>
      </div>
      <output id="dimensions" hidden></output>
      <div id="tools" hidden>
        <div class="tools-row" role="group" aria-label="标注">
          <button aria-label="移动选区" title="移动选区 V" data-tool="select">↖</button>
          <button aria-label="方框" title="方框 R" data-tool="rect">□</button>
          <button aria-label="椭圆" title="椭圆 O" data-tool="ellipse">◯</button>
          <button aria-label="箭头" title="箭头 A" data-tool="arrow">➚</button>
          <button aria-label="画笔" title="画笔 P" data-tool="pen">✎</button>
          <button aria-label="文字" title="文字 T" data-tool="text">T</button>
          <button aria-label="像素化" title="像素化 M" data-tool="pixel">▦</button>
          <button aria-label="步骤编号" title="步骤编号 S" data-tool="step">①</button>
          <button aria-label="高亮区域" title="高亮区域 H" data-tool="spotlight">◩</button>
          <label title="标注颜色"><input id="color" type="color" value="#ff6559" aria-label="标注颜色"></label>
          <button id="undo" title="撤销 ⌘Z" aria-label="撤销">↶</button>
          <button id="redo" title="重做 ⇧⌘Z" aria-label="重做">↷</button>
        </div>
        <div class="tools-row outputs" role="group" aria-label="截图输出">
          <button id="dismiss" title="取消 Esc">取消</button>
          <button id="ocr" :hidden="windows">识别</button>
          <button id="edit">继续编辑</button>
          <button id="scroll">长图</button>
          <button id="pin">贴图</button>
          <button id="save" :title="windows ? '保存 PNG Ctrl+S' : '保存 PNG ⌘S'">保存</button>
          <button id="copy" class="primary" :title="windows ? '复制 Enter、Ctrl+C 或双击' : '复制 Enter、⌘C 或双击'">复制</button>
        </div>
      </div>
      <dialog id="annotation">
        <form method="dialog">
          <h2>添加文字</h2>
          <textarea id="annotation-value" aria-label="标注文字" rows="3" maxlength="1000" autofocus></textarea>
          <menu><button value="cancel">取消</button><button class="primary" value="accept">添加</button></menu>
        </form>
      </dialog>
      <dialog id="recognition">
        <form method="dialog">
          <h2>识别结果</h2>
          <textarea id="recognition-value" aria-label="识别结果" rows="8"></textarea>
          <menu><button value="cancel">关闭</button><button id="copy-text" class="primary" type="button">复制文字</button></menu>
        </form>
      </dialog>
  </div>
</template>

<style scoped>
.canvas-page { display: contents; }
</style>

import { invoke as call, type Region } from '../shared/tauri';
import { box, dim, paint, type Mark } from './annotation';
import { findOverlapRows } from './stitch';

interface Controls {
  'import': HTMLButtonElement;
  'file': HTMLInputElement;
  'ink': HTMLInputElement;
  'weight': HTMLInputElement;
  'undo': HTMLButtonElement;
  'redo': HTMLButtonElement;
  'combine': HTMLSelectElement;
  'delay': HTMLInputElement;
  'overlap': HTMLInputElement;
  'set-region': HTMLButtonElement;
  'next-frame': HTMLButtonElement;
  'cancel-region': HTMLButtonElement;
  'canvas': HTMLCanvasElement;
  'ocr': HTMLButtonElement;
  'pin': HTMLButtonElement;
  'copy': HTMLButtonElement;
  'save': HTMLButtonElement;
  'text-dialog': HTMLDialogElement;
  'annotation-text': HTMLTextAreaElement;
  'ocr-dialog': HTMLDialogElement;
  'ocr-output': HTMLTextAreaElement;
  'copy-text': HTMLButtonElement;
}

export function mountWorkbench(root: HTMLElement): () => void {
  const node = <Key extends string>(id: Key) =>
    root.querySelector('#' + id) as Key extends keyof Controls ? Controls[Key] : HTMLElement;
  const listeners = new AbortController();
  const canvas = node('canvas');
  const ink = node('ink');
  const maxPixels = 40_000_000;
  const drawing = canvas.getContext('2d');
  let base: HTMLCanvasElement, preview: Mark, tool = 'rect';
  let actions: Mark[] = [], undone: Mark[] = [];
  let busy = false, queued = false, pendingExternal = false;
  let region: Region;
  let regionReference: { screen: Region; image: HTMLImageElement; previous: {
    base: HTMLCanvasElement; actions: Mark[]; undone: Mark[]; region: Region
  }};

  function status(message) { node('capture-status').textContent = message; }

  function controls() {
    canvas.hidden = !base;
    node('empty-capture').hidden = !!base;
    node('undo').disabled = busy || !actions.length;
    node('redo').disabled = busy || !undone.length;
    for (const id of ['ocr', 'pin', 'copy', 'save'] as const) node(id).disabled = busy || !base;
    const scroll = node('combine').value === 'scroll';
    node('set-region').hidden = !scroll || !!regionReference;
    node('next-frame').hidden = !scroll || !region || !!regionReference;
    node('cancel-region').hidden = !regionReference;
    for (const id of ['set-region', 'next-frame', 'cancel-region'] as const) node(id).disabled = busy;
    node('combine').disabled = busy || !!regionReference;
    for (const button of root.querySelectorAll<HTMLButtonElement>('[data-capture], #import')) button.disabled = busy || !!regionReference;
    if (regionReference) {
      for (const id of ['ocr', 'pin', 'copy', 'save', 'undo', 'redo'] as const) node(id).disabled = true;
    }
  }

  function sizeAllowed(width, height) {
    return width > 0 && height > 0 && width * height <= maxPixels && width <= 16000 && height <= 16000;
  }


  function currentCrop() {
    const last = [...actions].reverse().find(mark => mark.type === 'crop');
    return last ? box(last) : { x: 0, y: 0, w: base.width, h: base.height };
  }

  function render(guides = true) {
    if (!base) return;
    drawing.clearRect(0, 0, canvas.width, canvas.height);
    drawing.drawImage(base, 0, 0);
    for (const mark of actions) paint(drawing, mark);
    if (!guides) return;
    if (preview) paint(drawing, preview);
    const crop = preview?.type === 'crop' ? box(preview) : currentCrop();
    if (crop.w !== base.width || crop.h !== base.height) {
      drawing.save();
      dim(drawing, crop, '#0008');
      drawing.strokeStyle = getComputedStyle(root).getPropertyValue('--capture-guide').trim();
      drawing.lineWidth = Math.max(2, base.width / 560);
      drawing.setLineDash([9, 5]);
      drawing.strokeRect(crop.x, crop.y, crop.w, crop.h);
      drawing.restore();
    }
  }

  function addMark(mark) {
    actions.push(mark);
    undone = [];
    render();
    controls();
  }

  function coordinate(event) {
    const rect = canvas.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(canvas.width, (event.clientX - rect.left) * canvas.width / rect.width)),
      y: Math.max(0, Math.min(canvas.height, (event.clientY - rect.top) * canvas.height / rect.height))
    };
  }

  root.querySelectorAll<HTMLButtonElement>('[data-tool]').forEach(button => {
    button.onclick = () => {
      tool = button.dataset.tool;
      for (const other of root.querySelectorAll<HTMLButtonElement>('[data-tool]')) {
        other.setAttribute('aria-pressed', String(other === button));
      }
    };
  });

  canvas.onpointerdown = event => {
    if (busy || !base || event.button !== 0) return;
    const start = coordinate(event);
    const mark: Mark = { type: regionReference ? 'crop' : tool, start, end: start, color: ink.value, width: Number(node('weight').value), points: [start] };
    if (mark.type === 'step') {
      mark.number = 1 + actions.filter(item => item.type === 'step').length;
      addMark(mark);
      return;
    }
    if (mark.type === 'text') {
      const dialog = node('text-dialog');
      node('annotation-text').value = '';
      dialog.returnValue = 'cancel';
      dialog.onclose = () => {
        const text = node('annotation-text').value.trim();
        if (dialog.returnValue === 'accept' && text) addMark({ ...mark, text });
      };
      dialog.showModal();
      return;
    }
    preview = mark;
    canvas.setPointerCapture(event.pointerId);
  };

  canvas.onpointermove = event => {
    if (!preview) return;
    preview.end = coordinate(event);
    if (preview.type === 'pen') preview.points.push(preview.end);
    if (!queued) {
      queued = true;
      requestAnimationFrame(() => { queued = false; render(); });
    }
  };

  canvas.onpointerup = event => {
    if (!preview) return;
    const mark = preview;
    preview = null;
    mark.end = coordinate(event);
    const { w, h } = box(mark);
    if (regionReference) {
      if (Math.min(w, h) >= 8) commitRegion(box(mark));
      else render();
      return;
    }
    const line = mark.type === 'arrow' || mark.type === 'pen';
    if (line ? Math.max(w, h) >= 2 || mark.points.length > 1 : Math.min(w, h) >= 4) addMark(mark);
    else render();
  };
  canvas.onpointercancel = () => { preview = null; render(); };

  node('undo').onclick = () => {
    if (!actions.length || busy) return;
    undone.push(actions.pop());
    render();
    controls();
  };
  node('redo').onclick = () => {
    if (!undone.length || busy) return;
    actions.push(undone.pop());
    render();
    controls();
  };
  document.addEventListener('keydown', event => {
    if (event.key === 'Escape' && regionReference) { restoreBeforeRegion(); return; }
    if (!event.metaKey || event.key.toLowerCase() !== 'z' || root.querySelector('dialog[open]')) return;
    event.preventDefault();
    (event.shiftKey ? node('redo') : node('undo')).click();
  }, { signal: listeners.signal });

  async function decode(blob: Blob): Promise<HTMLImageElement> {
    const url = URL.createObjectURL(blob);
    try {
      const image = new Image();
      await new Promise((resolve, reject) => {
        image.onload = resolve;
        image.onerror = () => reject(new Error('无法读取截图图片'));
        image.src = url;
      });
      if (!sizeAllowed(image.naturalWidth, image.naturalHeight)) throw new Error('图片尺寸超过工作台上限');
      return image;
    } finally {
      URL.revokeObjectURL(url);
    }
  }

  function bitmap(source: HTMLImageElement | HTMLCanvasElement) {
    const image = document.createElement('canvas');
    image.width = source.width;
    image.height = source.height;
    image.getContext('2d').drawImage(source, 0, 0);
    return image;
  }

  function findOverlap(before, after) {
    const stride = Math.max(1, Math.ceil(after.height / 630));
    const width = Math.min(104, after.width);
    const height = Math.min(before.height, after.height);
    const rows = Math.max(1, Math.floor(height / stride));
    const inputs = [before, after].map((source, index) => {
      const sample = document.createElement('canvas');
      sample.width = width;
      sample.height = rows;
      const context = sample.getContext('2d', { willReadFrequently: true });
      context.drawImage(source, 0, index === 0 ? source.height - rows * stride : 0,
        source.width, rows * stride, 0, 0, width, rows);
      return context.getImageData(0, 0, width, rows);
    });
    const overlap = findOverlapRows(inputs[0], inputs[1], stride);
    return overlap === null ? null : overlap * stride;
  }

  function restoreBeforeRegion() {
    ({ base, actions, undone, region } = regionReference.previous);
    regionReference = null;
    preview = null;
    if (base) {
      canvas.width = base.width;
      canvas.height = base.height;
      render();
    }
    controls();
    status('已取消框选');
    if (pendingExternal) takePending();
  }

  function commitRegion(rect) {
    const { screen, image } = regionReference;
    const sx = image.width / screen.width;
    const sy = image.height / screen.height;
    const x = Math.round(rect.x / sx);
    const y = Math.round(rect.y / sy);
    const width = Math.min(screen.width - x, Math.round(rect.w / sx));
    const height = Math.min(screen.height - y, Math.round(rect.h / sy));
    if (width < 2 || height < 2) { status('请选择更大的区域'); return; }
    const selected = document.createElement('canvas');
    selected.width = Math.round(width * sx);
    selected.height = Math.round(height * sy);
    selected.getContext('2d').drawImage(image, Math.round(x * sx), Math.round(y * sy),
      selected.width, selected.height, 0, 0, selected.width, selected.height);
    regionReference = null;
    assemble(selected, 'replace');
    region = { x, y, width, height };
    controls();
    status('固定范围已选中。截取下一段后，三秒内滚动一点并停下');
    if (pendingExternal) takePending();
  }

  function assemble(image: HTMLImageElement | HTMLCanvasElement, mode: string) {
    if (!base || mode === 'replace') {
      base = bitmap(image);
      actions = [];
      region = null;
    } else {
      let overlap = 0;
      if (mode === 'scroll') {
        if (base.width !== image.width) throw new Error('滚动片段宽度不同，请以相同宽度重新框选');
        const override = node('overlap').value;
        overlap = override === '' ? findOverlap(base, image) : Number(override);
        if (overlap === null || !Number.isInteger(overlap) || overlap < 0 || overlap >= Math.min(base.height, image.height)) {
          throw new Error('无法确定重叠区。请多留一些重复内容，或输入正确的重叠像素');
        }
      }
      const width = Math.max(base.width, image.width);
      const height = base.height + image.height - overlap;
      if (!sizeAllowed(width, height)) throw new Error('拼接结果超过画布尺寸上限');
      const next = document.createElement('canvas');
      next.width = width;
      next.height = height;
      const context = next.getContext('2d');
      context.drawImage(base, 0, 0);
      context.drawImage(image, 0, overlap, image.width, image.height - overlap,
        0, base.height, image.width, image.height - overlap);
      base = next;
      actions = actions.filter(mark => mark.type !== 'crop');
    }
    undone = [];
    canvas.width = base.width;
    canvas.height = base.height;
    render();
    status(base.width + ' × ' + base.height + ' 像素');
    controls();
  }

  async function run(operation) {
    if (busy) return;
    busy = true;
    controls();
    try { await operation(); }
    catch (error) { status(String(error.message || error)); }
    finally {
      busy = false; controls();
      if (pendingExternal && !regionReference) takePending();
    }
  }

  async function acceptBytes(bytes: ArrayBuffer, mode: string) {
    const image = await decode(new Blob([bytes], { type: 'image/png' }));
    assemble(image, mode);
  }

  root.querySelectorAll<HTMLButtonElement>('[data-capture]').forEach(button => {
    button.onclick = () => run(async () => {
      const mode = button.dataset.capture;
      const delayed = node('delay').checked;
      if (mode === 'area' && node('combine').value === 'replace') {
        status(delayed ? '三秒后抓屏，请现在展开要截取的菜单' : '正在打开屏幕选区…');
        await call('start_capture_overlay', { delayed });
        status('可继续编辑或开始新截图');
        return;
      }
      status('正在截图…');
      const bytes = await call<ArrayBuffer>('capture_screen', { mode: mode === 'system-area' ? 'area' : mode, delayed });
      await acceptBytes(bytes, node('combine').value);
    });
  });

  node('combine').onchange = () => {
    const mode = node('combine').value;
    const tip = node('assembly-tip');
    node('overlap-control').hidden = mode !== 'scroll';
    tip.hidden = mode === 'replace';
    tip.textContent = mode === 'scroll'
      ? '先截取第一段，滚动一点后重新框选相同宽度，保留一段重复内容以便拼接。'
      : '选「窗口」逐个截图，按截取顺序纵向合成，保留各窗口阴影。';
    if (mode === 'scroll') tip.textContent = '可重新框选相同宽度，或固定主屏幕范围后逐段滚动。请保留一段重复内容。';
    controls();
  };

  node('set-region').onclick = () => run(async () => {
    const screen = await call<Region>('capture_display_size');
    if (!screen.width || !screen.height) throw new Error('无法读取主屏幕尺寸');
    status('正在截取主屏幕供框选…');
    const bytes = await call<ArrayBuffer>('capture_screen', { mode: 'display', delayed: false });
    const image = await decode(new Blob([bytes], { type: 'image/png' }));
    regionReference = { screen, image, previous: { base, actions, undone, region } };
    base = bitmap(image);
    actions = [];
    undone = [];
    canvas.width = base.width;
    canvas.height = base.height;
    render();
    status('在截图上拖出固定范围，按 Esc 取消');
  });
  node('cancel-region').onclick = restoreBeforeRegion;
  node('next-frame').onclick = () => run(async () => {
    status('三秒后抓取固定范围，请先滚动一点并停下');
    const bytes = await call<ArrayBuffer>('capture_screen', { mode: 'fixed', delayed: true, region });
    await acceptBytes(bytes, 'scroll');
  });
  node('import').onclick = () => node('file').click();
  node('file').onchange = () => {
    const files = Array.from(node('file').files);
    node('file').value = '';
    run(async () => {
      for (const [index, file] of files.entries()) {
        if (file.size > 75 * 1024 * 1024) throw new Error('导入文件超过 75 MB');
        const mode = node('combine').value;
        assemble(await decode(file), index > 0 && mode === 'replace' ? 'stack' : mode);
      }
    });
  };

  async function png() {
    render(false);
    const crop = currentCrop();
    const image = document.createElement('canvas');
    image.width = crop.w;
    image.height = crop.h;
    image.getContext('2d').drawImage(canvas, crop.x, crop.y, crop.w, crop.h, 0, 0, crop.w, crop.h);
    render();
    const blob = await new Promise<Blob | null>(resolve => image.toBlob(resolve, 'image/png'));
    if (!blob) throw new Error('无法编码截图');
    return new Uint8Array(await blob.arrayBuffer());
  }

  node('copy').onclick = () => run(async () => {
    await call('copy_capture', await png());
    status('图片已复制');
  });
  node('save').onclick = () => run(async () => {
    status(await call<boolean>('save_capture', await png()) ? 'PNG 已保存' : '已取消保存');
  });
  node('pin').onclick = () => run(async () => {
    await call('pin_capture', await png());
    status('已创建置顶贴图');
  });
  node('ocr').onclick = () => run(async () => {
    status('正在本机识别文字…');
    const text = await call<string>('recognize_capture', await png());
    node('ocr-output').value = text;
    if (text) node('ocr-dialog').showModal();
    status(text ? '识别完成' : '没有识别到文字');
  });
  node('copy-text').onclick = () => run(async () => {
    await call('copy_recognized_text', { text: node('ocr-output').value });
    status('文字已复制');
    node('ocr-dialog').close();
  });

  const takePending = () => {
    if (busy || regionReference) { pendingExternal = true; return; }
    pendingExternal = false;
    run(async () => {
      const bytes = await call<ArrayBuffer>('take_capture');
      if (!bytes.byteLength) return;
      const scrollRegion = await call<Region | null>('take_capture_scroll_region');
      if (scrollRegion) {
        await acceptBytes(bytes, 'replace');
        region = scrollRegion;
        node('combine').value = 'scroll';
        node('combine').dispatchEvent(new Event('change'));
        status('长图范围已设定，可滚动后截取下一段');
      } else {
        await acceptBytes(bytes, node('combine').value);
      }
    });
  };
  window.addEventListener('disklens-capture-ready', takePending, { signal: listeners.signal });
  takePending();
  call<boolean>('capture_shortcut').then(available => {
    node('shortcut').textContent = available ? '⌘⇧X 快速区域截图' : '快捷键不可用，可从菜单栏进入截图';
  }).catch(error => status(String(error)));
  controls();
  return () => listeners.abort();
}

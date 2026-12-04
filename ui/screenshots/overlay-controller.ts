import { invoke, type Region } from '../shared/tauri';
import { paint, type Mark, type Point, type Rect } from './annotation';

interface Controls {
  'desktop': HTMLCanvasElement;
  'dimensions': HTMLOutputElement;
  'color': HTMLInputElement;
  'undo': HTMLButtonElement;
  'dismiss': HTMLButtonElement;
  'ocr': HTMLButtonElement;
  'edit': HTMLButtonElement;
  'scroll': HTMLButtonElement;
  'pin': HTMLButtonElement;
  'save': HTMLButtonElement;
  'copy': HTMLButtonElement;
  'annotation': HTMLDialogElement;
  'annotation-value': HTMLTextAreaElement;
  'recognition': HTMLDialogElement;
  'recognition-value': HTMLTextAreaElement;
  'copy-text': HTMLButtonElement;
}

export function mountOverlay(root: HTMLElement): () => void {
  const element = <Key extends string>(id: Key) =>
    root.querySelector('#' + id) as Key extends keyof Controls ? Controls[Key] : HTMLElement;
  const listeners = new AbortController();
  const surface = element('surface');
  const desktop = element('desktop');
  const context = desktop.getContext('2d');
  const frame = element('frame');
  const tools = element('tools');
  const dimensions = element('dimensions');
  const toolKeys = { v: 'select', r: 'rect', o: 'ellipse', a: 'arrow', p: 'pen', t: 'text', m: 'pixel', s: 'step', h: 'spotlight' };
  let image: HTMLImageElement, selection: Rect, preview: Mark;
  let gesture: { type: 'resize' | 'move' | 'new' | 'mark'; edge?: string; start: Point; initial?: Rect };
  let marks: Mark[] = [], undone: Mark[] = [], mode = 'select';
  let busy = false, loading = false, queued = false;

  function announce(message) {
    const hint = element('hint');
    hint.textContent = message;
    hint.hidden = !message;
  }

  function choose(tool) {
    mode = tool;
    surface.dataset.tool = tool;
    for (const button of tools.querySelectorAll<HTMLButtonElement>('[data-tool]')) {
      button.setAttribute('aria-pressed', String(button.dataset.tool === tool));
    }
  }

  function bounds(a, b) {
    return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) };
  }

  function clamp(value, low, high) { return Math.max(low, Math.min(value, high)); }

  function point(event) {
    return {
      x: clamp(event.clientX * desktop.width / innerWidth, 0, desktop.width),
      y: clamp(event.clientY * desktop.height / innerHeight, 0, desktop.height)
    };
  }

  function move(rect, dx, dy) {
    return {...rect, x: clamp(rect.x + dx, 0, desktop.width - rect.w), y: clamp(rect.y + dy, 0, desktop.height - rect.h)};
  }

  function resize(rect, edge, dx, dy) {
    let left = rect.x, top = rect.y, right = rect.x + rect.w, bottom = rect.y + rect.h;
    if (edge.includes('w')) left = clamp(left + dx, 0, right - 4);
    if (edge.includes('e')) right = clamp(right + dx, left + 4, desktop.width);
    if (edge.includes('n')) top = clamp(top + dy, 0, bottom - 4);
    if (edge.includes('s')) bottom = clamp(bottom + dy, top + 4, desktop.height);
    return { x: left, y: top, w: right - left, h: bottom - top };
  }

  function updateOutline() {
    frame.hidden = !selection;
    dimensions.hidden = !selection;
    tools.hidden = !selection || !!gesture;
    element('undo').disabled = busy || !marks.length;
    if (!selection) return;
    const sx = innerWidth / desktop.width;
    const sy = innerHeight / desktop.height;
    const x = selection.x * sx, y = selection.y * sy, width = selection.w * sx, height = selection.h * sy;
    Object.assign(frame.style, {left: x + 'px', top: y + 'px', width: width + 'px', height: height + 'px'});
    dimensions.textContent = Math.round(selection.w) + ' × ' + Math.round(selection.h);
    dimensions.style.left = clamp(x, 6, innerWidth - dimensions.offsetWidth - 6) + 'px';
    dimensions.style.top = Math.max(6, y - dimensions.offsetHeight - 6) + 'px';
    if (!tools.hidden) {
      const below = y + height + 9;
      const preferred = below + tools.offsetHeight <= innerHeight - 6 ? below : y - tools.offsetHeight - 8;
      tools.style.top = clamp(preferred, 6, Math.max(6, innerHeight - tools.offsetHeight - 6)) + 'px';
      tools.style.left = clamp(x + width - tools.offsetWidth, 6, innerWidth - tools.offsetWidth - 6) + 'px';
    }
  }

  function render() {
    queued = false;
    if (!image) return;
    context.clearRect(0, 0, desktop.width, desktop.height);
    context.drawImage(image, 0, 0);
    if (selection) {
      context.save();
      context.beginPath();
      context.rect(selection.x, selection.y, selection.w, selection.h);
      context.clip();
      for (const mark of marks) paint(context, mark);
      if (preview) paint(context, preview);
      context.restore();
    }
    updateOutline();
  }

  function nextRender() {
    if (!queued) {
      queued = true;
      requestAnimationFrame(render);
    }
  }

  function addMark(mark) {
    marks.push(mark);
    undone = [];
    render();
  }

  function markPoint(p) {
    return { x: clamp(p.x, selection.x, selection.x + selection.w), y: clamp(p.y, selection.y, selection.y + selection.h) };
  }

  surface.onpointerdown = event => {
    if (!image || busy || event.button !== 0) return;
    const start = point(event);
    const edge = (event.target as HTMLElement).dataset.edge;
    const inside = selection && start.x >= selection.x && start.y >= selection.y
      && start.x <= selection.x + selection.w && start.y <= selection.y + selection.h;

    announce('');
    if (selection && edge) {
      gesture = { type: 'resize', edge, start, initial: { ...selection } };
    } else if (inside && mode === 'select') {
      gesture = { type: 'move', start, initial: { ...selection } };
    } else if (!inside) {
      gesture = { type: 'new', start };
      selection = { x: start.x, y: start.y, w: 0, h: 0 };
      marks = [];
      undone = [];
      choose('select');
    } else {
      const color = element('color').value;
      const width = clamp(3 * desktop.width / innerWidth, 2, 12);
      const mark: Mark = { type: mode, start, end: start, color, width, points: [start] };
      if (mode === 'step') {
        mark.number = 1 + marks.filter(item => item.type === 'step').length;
        addMark(mark);
        return;
      }
      if (mode === 'text') {
        const dialog = element('annotation');
        const input = element('annotation-value');
        input.value = '';
        dialog.returnValue = 'cancel';
        dialog.onclose = () => {
          const text = input.value.trim();
          if (dialog.returnValue === 'accept' && text) addMark({ ...mark, text });
        };
        dialog.showModal();
        return;
      }
      gesture = { type: 'mark', start };
      preview = mark;
    }
    surface.setPointerCapture(event.pointerId);
    render();
  };

  function updateGesture(event) {
    const p = point(event);
    const dx = p.x - gesture.start.x, dy = p.y - gesture.start.y;
    switch (gesture.type) {
      case 'new': selection = bounds(gesture.start, p); break;
      case 'move': selection = move(gesture.initial, dx, dy); break;
      case 'resize': selection = resize(gesture.initial, gesture.edge, dx, dy); break;
      case 'mark':
        preview.end = markPoint(p);
        if (preview.type === 'pen') preview.points.push(preview.end);
        break;
    }
  }

  surface.onpointermove = event => {
    if (!gesture) return;
    updateGesture(event);
    nextRender();
  };
  surface.onpointerup = event => {
    if (!gesture) return;
    updateGesture(event);
    gesture = null;
    if (preview) {
      const mark = preview;
      preview = null;
      const rect = bounds(mark.start, mark.end);
      const line = mark.type === 'pen' || mark.type === 'arrow';
      if (line ? Math.max(rect.w, rect.h) > 2 || mark.points.length > 2 : Math.min(rect.w, rect.h) > 2) addMark(mark);
    }
    if (selection && (selection.w < 4 || selection.h < 4)) selection = null;
    if (!selection) announce('拖动框选 · Esc 取消');
    render();
  };
  surface.onpointercancel = () => {
    if (gesture?.initial) selection = gesture.initial;
    else if (gesture?.type === 'new') selection = null;
    gesture = preview = null;
    render();
  };
  surface.ondblclick = () => { if (mode === 'select' && selection) element('copy').click(); };

  function undo(redo = false) {
    const from = redo ? undone : marks;
    const to = redo ? marks : undone;
    if (busy || !from.length) return;
    to.push(from.pop());
    render();
  }

  async function png(rect = selection) {
    render();
    const { x, y, w, h } = rect;
    const pixelX = Math.round(x), pixelY = Math.round(y);
    const output = document.createElement('canvas');
    output.width = Math.round(x + w) - pixelX;
    output.height = Math.round(y + h) - pixelY;
    output.getContext('2d').drawImage(desktop, pixelX, pixelY, output.width, output.height, 0, 0, output.width, output.height);
    const blob = await new Promise<Blob | null>(resolve => output.toBlob(resolve, 'image/png'));
    if (!blob) throw new Error('无法编码截图');
    return new Uint8Array(await blob.arrayBuffer());
  }

  async function run(task) {
    if (busy) return;
    busy = true;
    try { await task(); }
    catch (error) { announce(String(error.message || error)); }
    finally { busy = false; if (image) updateOutline(); }
  }

  function clear() {
    image = selection = gesture = preview = null;
    marks = [];
    undone = [];
    desktop.width = desktop.height = 1;
    updateOutline();
  }

  async function dismiss() {
    await invoke('close_capture_overlay');
    clear();
  }

  function output(command, shouldDismiss = true) {
    return () => run(async () => {
      if (!selection) return;
      const result = await invoke(command, await png());
      if (!shouldDismiss && result === false) return;
      if (command === 'edit_capture_overlay') clear();
      else await dismiss();
    });
  }

  element('copy').onclick = output('copy_capture');
  element('save').onclick = output('save_capture', false);
  element('edit').onclick = output('edit_capture_overlay');
  element('scroll').onclick = () => run(async () => {
    if (!selection) return;
    const screen = await invoke<Region>('capture_display_size');
    if (!screen.width || !screen.height) throw new Error('无法读取主屏幕尺寸');
    const sx = desktop.width / screen.width;
    const sy = desktop.height / screen.height;
    const x = Math.round(selection.x / sx), y = Math.round(selection.y / sy);
    const right = Math.min(screen.width, Math.round((selection.x + selection.w) / sx));
    const bottom = Math.min(screen.height, Math.round((selection.y + selection.h) / sy));
    if (right - x < 2 || bottom - y < 2) throw new Error('请拖出更大的范围');
    const bytes = await png({ x: x * sx, y: y * sy, w: (right - x) * sx, h: (bottom - y) * sy });
    await invoke('set_capture_overlay_region', { region: { x, y, width: right - x, height: bottom - y } });
    await invoke('edit_capture_overlay', bytes);
    clear();
  });
  element('pin').onclick = output('pin_capture');
  element('dismiss').onclick = () => run(dismiss);
  element('undo').onclick = () => undo();
  for (const button of tools.querySelectorAll<HTMLButtonElement>('[data-tool]')) button.onclick = () => choose(button.dataset.tool);
  element('ocr').onclick = () => run(async () => {
    if (!selection) return;
    announce('正在本机识别文字…');
    const text = await invoke<string>('recognize_capture', await png());
    announce(text ? '' : '选区中没有识别到文字');
    if (text) {
      element('recognition-value').value = text;
      element('recognition').showModal();
    }
  });
  element('copy-text').onclick = () => run(async () => {
    await invoke('copy_recognized_text', { text: element('recognition-value').value });
    element('recognition').close();
    await dismiss();
  });

  document.addEventListener('keydown', event => {
    if (root.querySelector('dialog[open]') || event.target instanceof HTMLInputElement || busy) return;
    const key = event.key.toLowerCase();
    if (key === 'escape') { event.preventDefault(); run(dismiss); return; }
    if (!selection) return;
    if (key === 'enter' && !(event.target as HTMLElement).closest('button')) { event.preventDefault(); element('copy').click(); return; }
    if (event.metaKey && key === 'z') { event.preventDefault(); undo(event.shiftKey); return; }
    if (event.metaKey || event.altKey || event.ctrlKey) return;
    if (toolKeys[key]) { event.preventDefault(); choose(toolKeys[key]); return; }
    const directions = { arrowleft: [-1, 0], arrowright: [1, 0], arrowup: [0, -1], arrowdown: [0, 1] };
    if (directions[key]) {
      event.preventDefault();
      const [dx, dy] = directions[key].map(value => value * (event.shiftKey ? 10 : 1));
      selection = move(selection, dx, dy);
      render();
    }
  }, { signal: listeners.signal });

  async function load() {
    if (loading) return;
    loading = true;
    try {
      const bytes = await invoke<ArrayBuffer>('take_capture_overlay');
      if (!bytes.byteLength) return;
      clear();
      const url = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }));
      try {
        const next = new Image();
        await new Promise((resolve, reject) => {
          next.onload = resolve;
          next.onerror = () => reject(new Error('无法读取屏幕截图'));
          next.src = url;
        });
        image = next;
        desktop.width = image.naturalWidth;
        desktop.height = image.naturalHeight;
      } finally {
        URL.revokeObjectURL(url);
      }
      choose('select');
      render();
      announce('拖动框选 · Esc 取消 · Enter 或双击复制');
    } catch (error) {
      announce(String(error.message || error));
    } finally {
      loading = false;
    }
  }

  window.addEventListener('resize', updateOutline, { signal: listeners.signal });
  window.addEventListener('disklens-overlay-ready', load, { signal: listeners.signal });
  window.addEventListener('focus', load, { signal: listeners.signal });
  load();
  return () => listeners.abort();
}

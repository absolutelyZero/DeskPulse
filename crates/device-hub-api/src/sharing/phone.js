const element = id => document.getElementById(id);
let code = location.hash.slice(1);
if (code) history.replaceState(null, '', location.pathname);
let connected = false;
let checking = false;
let sending = false;
let queue = [];
let offset = 0;
let uploadId;
let resumeCode;
const offerRows = new Map();
const sizeFormatter = new Intl.NumberFormat('zh-CN', { maximumFractionDigits: 1 });

async function api(path, options = {}) {
  const { headers, ...request } = options;
  const response = await fetch(path, {
    ...request,
    headers: { 'X-DeskPulse': '1', ...headers },
  });
  if (!response.ok && response.status !== 409) {
    const error = new Error(await response.text() || '连接失败');
    error.status = response.status;
    throw error;
  }
  return response;
}

function fileSize(bytes) {
  const units = ['B', 'KB', 'MB', 'GB'];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit++;
  }
  return sizeFormatter.format(bytes) + ' ' + units[unit];
}

function showOffers(offers) {
  const ids = new Set(offers.map(offer => offer.id));
  for (const [id, { row }] of offerRows) {
    if (ids.has(id)) continue;
    row.remove();
    offerRows.delete(id);
  }
  const list = element('offers');
  element('empty').hidden = offers.length !== 0;
  for (const offer of offers) {
    if (!offerRows.has(offer.id)) {
      const row = document.createElement('li');
      const details = document.createElement('div');
      const filename = document.createElement('span');
      const status = document.createElement('small');
      filename.textContent = offer.name;
      const link = document.createElement('a');
      link.href = '/api/downloads/' + encodeURIComponent(offer.id);
      link.download = offer.name;
      link.textContent = '下载';
      details.append(filename, status);
      row.append(details, link);
      list.append(row);
      offerRows.set(offer.id, { row, status });
    }
    const { status } = offerRows.get(offer.id);
    const size = fileSize(offer.totalBytes);
    const progress = offer.status === 'complete'
      ? size + ' · 电脑已发送'
      : offer.status === 'running'
        ? '电脑已发送 ' + fileSize(offer.transferredBytes) + ' / ' + size
        : size;
    if (status.textContent !== progress) status.textContent = progress;
  }
}

async function refresh() {
  if (checking) return;
  checking = true;
  try {
    const data = await (await api('/api/session')).json();
    connected = data.approved;
    element('connection').textContent = connected ? '已配对，可以收发文件' : '等待电脑确认配对';
    element('pair-form').hidden = true;
    element('connected').hidden = !connected;
    if (connected) showOffers(data.offers);
  } catch (error) {
    connected = false;
    element('connected').hidden = true;
    const form = element('pair-form');
    form.hidden = !code;
    if (!code || form.querySelector('button').disabled === false) {
      element('connection').textContent = code ? '请向电脑申请配对' : '已断开，请重新扫码配对';
    }
  } finally {
    checking = false;
  }
}

element('pair-form').addEventListener('submit', async event => {
  event.preventDefault();
  const button = event.currentTarget.querySelector('button');
  button.disabled = true;
  try {
    await api('/api/pair', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code, name: element('device-name').value }),
    });
    code = '';
    element('pair-form').hidden = true;
    element('connection').textContent = '等待电脑确认配对';
    void refresh();
  } catch (error) {
    element('connection').textContent = error.message;
  } finally {
    button.disabled = false;
  }
});

element('files').addEventListener('change', event => {
  if (sending) return;
  queue = [...event.currentTarget.files];
  uploadId = undefined;
  resumeCode = undefined;
  offset = 0;
  void sendQueue();
});
element('retry').addEventListener('click', () => { void sendQueue(); });

element('current-resume-code').addEventListener('focus', event => event.currentTarget.select());
element('resume-form').addEventListener('submit', event => {
  event.preventDefault();
  const file = element('resume-file').files[0];
  const code = element('saved-resume-code').value.trim();
  if (sending || !file || !code) return;
  queue = [file];
  uploadId = undefined;
  resumeCode = code;
  offset = 0;
  void sendQueue();
});

async function fileSignature(file) {
  const sampleSize = 1024;
  const offsets = [0, Math.max(0, Math.floor((file.size - sampleSize) / 2)), Math.max(0, file.size - sampleSize)];
  const samples = await Promise.all(offsets.map(async offset => {
    const bytes = new Uint8Array(await file.slice(offset, offset + sampleSize).arrayBuffer());
    return btoa(String.fromCharCode(...bytes));
  }));
  return [file.size, ...samples].join(':');
}

function showResumeCode(code) {
  element('current-resume-code').value = code;
  element('resume-ticket').hidden = !code;
}

async function sendQueue() {
  if (sending || !connected || !queue.length) return;
  sending = true;
  element('files').disabled = true;
  element('retry').hidden = true;
  const status = element('upload-status');
  const bar = element('upload-progress');
  element('resume-file').disabled = true;
  element('resume-submit').disabled = true;
  bar.hidden = false;
  try {
    while (queue.length) {
      const file = queue[0];
      status.textContent = '正在发送 ' + file.name;
      bar.max = Math.max(1, file.size);
      bar.value = offset;
      if (!uploadId) {
        const signature = await fileSignature(file);
        const result = await api(resumeCode ? '/api/uploads/resume' : '/api/uploads', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(resumeCode
            ? { resumeCode, signature }
            : { name: file.name, size: file.size, signature }),
        });
        if (!result.ok) throw new Error(await result.text());
        const transfer = await result.json();
        uploadId = transfer.id;
        offset = transfer.transferredBytes;
        resumeCode = transfer.resumeCode || resumeCode;
        showResumeCode(resumeCode);
        bar.value = offset;
      } else {
        const current = await api('/api/uploads/' + uploadId);
        offset = (await current.json()).transferredBytes;
      }
      while (offset < file.size) {
        const sent = await api('/api/uploads/' + uploadId + '/chunk', {
          method: 'PUT',
          headers: { 'Upload-Offset': String(offset) },
          body: file.slice(offset, offset + 4 * 1024 * 1024),
        });
        offset = (await sent.json()).transferredBytes;
        bar.value = offset;
      }
      const finish = await api('/api/uploads/' + uploadId + '/complete', { method: 'POST' });
      if (!finish.ok) throw new Error(await finish.text());
      queue.shift();
      uploadId = undefined;
      resumeCode = undefined;
      showResumeCode('');
      offset = 0;
    }
    status.textContent = '文件发送完成';
    bar.hidden = true;
    element('resume-form').reset();
  } catch (error) {
    status.textContent = error.message + '。保留当前页面可继续上次发送。';
    element('retry').hidden = false;
    if (error.status === 404) { uploadId = undefined; offset = 0; }
  } finally {
    element('files').disabled = false;
    element('resume-file').disabled = false;
    element('resume-submit').disabled = false;
    sending = false;
  }
}

void refresh();
window.setInterval(() => { if (!document.hidden) void refresh(); }, 2200);

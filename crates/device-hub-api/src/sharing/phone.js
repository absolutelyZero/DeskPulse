const element = id => document.getElementById(id);
let code = location.hash.slice(1);
if (code) history.replaceState(null, '', location.pathname);
let connected = false;
let checking = false;
let sending = false;
let queue = [];
let offset = 0;
let uploadId;
let previousOffers = '';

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

function showOffers(offers) {
  const key = JSON.stringify(offers.map(offer => [offer.id, offer.name]));
  if (key === previousOffers) return;
  previousOffers = key;
  element('empty').hidden = offers.length !== 0;
  const items = offers.map(offer => {
    const row = document.createElement('li');
    const filename = document.createElement('span');
    filename.textContent = offer.name;
    const link = document.createElement('a');
    link.href = '/api/downloads/' + encodeURIComponent(offer.id);
    link.download = offer.name;
    link.textContent = '下载';
    row.append(filename, link);
    return row;
  });
  element('offers').replaceChildren(...items);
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
  offset = 0;
  void sendQueue();
});
element('retry').addEventListener('click', () => { void sendQueue(); });

async function sendQueue() {
  if (sending || !connected || !queue.length) return;
  sending = true;
  element('files').disabled = true;
  element('retry').hidden = true;
  const status = element('upload-status');
  const bar = element('upload-progress');
  bar.hidden = false;
  try {
    while (queue.length) {
      const file = queue[0];
      status.textContent = '正在发送 ' + file.name;
      bar.max = Math.max(1, file.size);
      bar.value = offset;
      if (!uploadId) {
        const initial = await api('/api/uploads', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ name: file.name, size: file.size }),
        });
        uploadId = (await initial.json()).id;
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
      offset = 0;
    }
    status.textContent = '文件发送完成';
    bar.hidden = true;
  } catch (error) {
    status.textContent = error.message + '。保留当前页面可继续上次发送。';
    element('retry').hidden = false;
    if (error.status === 404) { uploadId = undefined; offset = 0; }
  } finally {
    element('files').disabled = false;
    sending = false;
  }
}

void refresh();
window.setInterval(() => { if (!document.hidden) void refresh(); }, 2200);

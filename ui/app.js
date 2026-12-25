const app = document.getElementById('app');
const statusPill = document.getElementById('service-status');
const NO_SIGNAL_URL = '/assets/no-signal.svg';

/** Replace a broken camera image with the "no signal" placeholder once. */
function useNoSignal(img) {
  if (img.dataset.noSignal === '1') return;
  img.dataset.noSignal = '1';
  img.classList.add('no-signal');
  img.src = NO_SIGNAL_URL;
  img.alt = 'Нет изображения с камеры';
}

/** Set a camera image source, falling back to the placeholder on error. */
function setCameraImage(img, src) {
  delete img.dataset.noSignal;
  img.classList.remove('no-signal');
  img.onerror = () => useNoSignal(img);
  img.src = src;
}

/** Apply placeholder handling to all camera images in a container. */
function installNoSignal(root = document) {
  for (const img of root.querySelectorAll('img[data-preview], img[data-camera-preview], img.camera-preview, img.birdseye-img, #mask-preview, img.modal-snapshot, img.event-thumb, img.person-cover, .person-photos img, .no-signal-fallback')) {
    if (!img.dataset.noSignalBound) {
      img.dataset.noSignalBound = '1';
      img.addEventListener('error', () => useNoSignal(img));
    }
    if (img.complete && img.naturalWidth === 0) useNoSignal(img);
  }
}

let refreshTimer = null;
let birdseyeTimer = null;
let eventsPage = 0;
const EVENTS_PER_PAGE = 24;
const selectedEvents = new Set();
const selectedMulti = new Set();
const selectedPersons = new Set();
let multiHls = [];
// Rolling history for the System page sparklines (M14.6).
const METRIC_HISTORY = 40;
const metricHistory = { cpu: [], ram: [], disk: [] };

/** Attach an HLS (or native fallback) source to a video element. Returns a
 *  destroy function; onStatus(msg) receives errors/status changes. */
function attachHls(video, url, opts = {}) {
  const onStatus = opts.onStatus || (() => {});
  if (window.Hls && Hls.isSupported()) {
    const player = new Hls(opts.config || { enableWorker: true, lowLatencyMode: !!opts.lowLatency });
    player.loadSource(url);
    player.attachMedia(video);
    player.on(Hls.Events.ERROR, (_event, data) => {
      if (data.fatal) {
        onStatus(`ошибка HLS: ${data.type}/${data.details}`);
        player.stopLoad();
      }
    });
    return () => { player.destroy(); };
  }
  video.src = url;
  video.onerror = () => onStatus('ошибка воспроизведения');
  return () => { video.removeAttribute('src'); video.load(); };
}

function destroyMultiHls() {
  for (const destroy of multiHls) { try { destroy(); } catch (e) { /* ignore */ } }
  multiHls = [];
}

let csrfToken = '';
function apiHeaders(options) {
  const headers = { Accept: 'application/json', ...(options?.headers || {}) };
  const method = (options?.method || 'GET').toUpperCase();
  if (csrfToken && !['GET', 'HEAD', 'OPTIONS'].includes(method)) {
    headers['X-CSRF-Token'] = csrfToken;
  }
  return headers;
}

async function api(path, options) {
  const response = await fetch(path, {
    ...options,
    headers: apiHeaders(options),
  });
  if (response.status === 401 && authRequired) {
    authenticated = false;
    showLoginScreen(true);
  }
  if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
  return response.json();
}

// Config editor helpers (M13.6): /api/config is YAML, not JSON.
async function loadConfigYaml() {
  const response = await fetch('/api/config', { headers: { Accept: 'text/yaml' } });
  if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
  return response.text();
}

async function saveConfigYaml(text) {
  const response = await fetch('/api/config', {
    method: 'PUT',
    headers: { 'Content-Type': 'text/yaml; charset=utf-8', Accept: 'application/json', ...(csrfToken ? { 'X-CSRF-Token': csrfToken } : {}) },
    body: text,
  });
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body.message || `${response.status} ${response.statusText}`);
  return body;
}

// Theme toggle (M14.4) — persisted in localStorage, defaults to dark.
function applyTheme(theme) {
  const root = document.documentElement;
  if (theme === 'light') root.setAttribute('data-theme', 'light');
  else root.removeAttribute('data-theme');
  const toggle = document.getElementById('theme-toggle');
  if (toggle) toggle.textContent = theme === 'light' ? '☀️' : '🌙';
}

function initTheme() {
  let saved = null;
  try { saved = localStorage.getItem('strazh-theme'); } catch { /* storage may be blocked */ }
  applyTheme(saved === 'light' ? 'light' : 'dark');
  document.getElementById('theme-toggle')?.addEventListener('click', () => {
    const next = document.documentElement.getAttribute('data-theme') === 'light' ? 'dark' : 'light';
    applyTheme(next);
    try { localStorage.setItem('strazh-theme', next); } catch { /* ignore */ }
  });
}

// Camera display order (M14.8).
async function getCameraOrder() {
  const data = await api('/api/settings/camera-order');
  return { cameras: data.cameras || [], all: data.all || data.cameras || [] };
}

async function saveCameraOrder(order) {
  return api('/api/settings/camera-order', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ cameras: order }),
  });
}

async function getCameraNames() {
  const data = await api('/api/settings/camera-names');
  return data.all || data.names || {};
}

async function saveCameraNames(names) {
  return api('/api/settings/camera-names', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ names }),
  });
}

// Camera groups (named sections on the Cameras page).
async function getCameraGroups() {
  const data = await api('/api/settings/camera-groups');
  return { groups: data.groups || [], camera_groups: data.camera_groups || {} };
}

async function saveCameraGroups(groups, camera_groups) {
  return api('/api/settings/camera-groups', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ groups, camera_groups }),
  });
}

async function getCameraState() {
  const data = await api('/api/settings/camera-state');
  return {
    disabled: new Set(data.disabled || []),
    deleted: new Set(data.deleted || []),
    record_disabled: data.record_disabled || [],
    detect_enabled: data.detect_enabled || [],
    detect_disabled: data.detect_disabled || [],
  };
}

async function saveCameraState(state) {
  return api('/api/settings/camera-state', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      disabled: [...state.disabled],
      deleted: [...state.deleted],
      record_disabled: state.record_disabled || [],
      detect_enabled: state.detect_enabled || [],
      detect_disabled: state.detect_disabled || [],
    }),
  });
}

// Update one camera in the persisted state (used on the single-camera page).
async function setCameraEnabled(cameraName, enabled) {
  const state = await getCameraState();
  if (enabled) state.disabled.delete(cameraName);
  else state.disabled.add(cameraName);
  state.deleted.delete(cameraName);
  await saveCameraState(state);
}

async function deleteCamera(cameraName) {
  const state = await getCameraState();
  state.deleted.add(cameraName);
  state.disabled.delete(cameraName);
  await saveCameraState(state);
}

async function setCameraRecording(cameraName, enabled) {
  const state = await getCameraState();
  state.record_disabled = state.record_disabled || [];
  if (enabled) {
    state.record_disabled = state.record_disabled.filter((c) => c !== cameraName);
    // Enable recording in the allow-list too (empty list means all cameras).
    const rec = await api('/api/settings/record-cameras');
    if (rec.cameras.length && !rec.cameras.includes(cameraName)) {
      await api('/api/settings/record-cameras', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ cameras: rec.cameras.concat([cameraName]) }),
      });
    }
  } else if (!state.record_disabled.includes(cameraName)) {
    state.record_disabled.push(cameraName);
  }
  await saveCameraState(state);
}

async function setCameraDetection(cameraName, enabled) {
  const state = await getCameraState();
  state.detect_enabled = state.detect_enabled || [];
  state.detect_disabled = state.detect_disabled || [];
  if (enabled) {
    state.detect_disabled = state.detect_disabled.filter((c) => c !== cameraName);
    if (!state.detect_enabled.includes(cameraName)) state.detect_enabled.push(cameraName);
  } else {
    state.detect_enabled = state.detect_enabled.filter((c) => c !== cameraName);
    if (!state.detect_disabled.includes(cameraName)) state.detect_disabled.push(cameraName);
  }
  await saveCameraState(state);
}

async function renameCamera(cameraName, newName) {
  const names = await getCameraNames();
  names[cameraName] = newName;
  await saveCameraNames(names);
}

async function refreshStatus() {
  try {
    const version = await api('/api/version');
    statusPill.textContent = `v${version.version}`;
  } catch {
    statusPill.textContent = 'offline';
  }
}

function escapeHtml(value) {
  return String(value ?? '').replace(/[&<>"']/g, (ch) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[ch]));
}

// Unified loading skeleton and error card (M14.1).
function loadingHtml(label = 'Загрузка…') {
  return `<div class="skeleton" role="status" aria-live="polite">
    <div class="skeleton-line wide"></div>
    <div class="skeleton-line mid"></div>
    <div class="skeleton-line"></div>
    <div class="skeleton-line short"></div>
    <span class="muted small">${escapeHtml(label)}</span>
  </div>`;
}

function errorHtml(message, retryLabel = null) {
  const retry = retryLabel
    ? `<div style="margin-top:.8rem"><button type="button" onclick="location.reload()">${escapeHtml(retryLabel)}</button></div>`
    : '';
  return `<div class="error-state" role="alert">
    <strong>Не удалось загрузить данные</strong>
    <div class="small">${escapeHtml(message)}</div>
    ${retry}
  </div>`;
}

function formatTime(seconds) {
  if (!seconds) return '—';
  return new Date(seconds * 1000).toLocaleString();
}

function cameraCard(camera, counters, editing = false, groups = [], currentGroup = '') {
  const stats = counters?.[camera.name] || {};
  const online = camera.enabled;
  const fps = stats.capture_fps ? stats.capture_fps.toFixed(1) : '0.0';
  const detections = stats.detections || 0;
  const events = stats.events || 0;
  const zones = camera.zones?.length ? camera.zones.join(', ') : '—';

  const badges = [
    camera.detect_enabled ? '<span class="badge on">detect</span>' : '<span class="badge">motion</span>',
    camera.record_enabled ? '<span class="badge on">record</span>' : '<span class="badge">no record</span>',
    online ? '' : '<span class="badge off">disabled</span>',
    online && camera.stale ? '<span class="badge off" title="Нет свежего кадра">&nbsp;нет кадра</span>' : '',
  ].join('');

  return `
    <article class="card ${online ? 'is-online' : ''}" data-camera="${escapeHtml(camera.name)}">
      <a class="thumb-link" href="#/camera/${encodeURIComponent(camera.name)}">
        ${online
          ? `<img class="thumb" data-preview="${escapeHtml(camera.name)}" alt="${escapeHtml(camera.friendly_name)}">`
          : `<div class="thumb thumb-off" data-offline-thumb="${escapeHtml(camera.name)}">disabled</div>`}
      </a>
      <div class="card-head">
        ${editing
          ? `<input class="camera-name-input" data-name-camera="${escapeHtml(camera.name)}" value="${escapeHtml(camera.friendly_name || camera.name)}" aria-label="Название камеры" maxlength="128">`
          : `<h3>${escapeHtml(camera.friendly_name || camera.name)}</h3>`}
        <span class="meta">${escapeHtml(camera.width)}×${escapeHtml(camera.height)} · ${escapeHtml(camera.fps)} fps</span>
      </div>
      <div class="card-body">
        <div class="badges">${badges}</div>
        <div class="metrics">
          <span>${fps} fps</span>
          <span>${detections} детекций</span>
          <span>${events} событий</span>
        </div>
        <div class="muted small">Зоны: ${escapeHtml(zones)}</div>
        ${editing ? `
        <div class="row" style="margin-top:.5rem">
          <label class="muted small" for="group-${escapeHtml(camera.name)}">Группа:</label>
          <select class="camera-group-select" id="group-${escapeHtml(camera.name)}" data-group-camera="${escapeHtml(camera.name)}">
            <option value=""${currentGroup ? '' : ' selected'}>— Без группы —</option>
            ${groups.map((g) => `<option value="${escapeHtml(g)}"${currentGroup === g ? ' selected' : ''}>${escapeHtml(g)}</option>`).join('')}
          </select>
        </div>` : ''}
        ${online ? '' : `<div class="row" style="margin-top:.4rem"><button type="button" class="camera-frame-btn" data-frame-camera="${escapeHtml(camera.name)}">Получить кадр</button></div>`}
        ${editing ? `
        <div class="row" style="margin-top:.5rem">
          <button type="button" class="camera-toggle" data-camera-action="${online ? 'disable' : 'enable'}" data-camera-id="${escapeHtml(camera.name)}">${online ? 'Выключить' : 'Включить'}</button>
          <button type="button" class="danger camera-delete" data-camera-action="delete" data-camera-id="${escapeHtml(camera.name)}">Удалить</button>
        </div>` : ''}
      </div>
    </article>`;
}

async function renderDashboard() {
  app.innerHTML = loadingHtml('Загрузка камер…');

  let cameras = [];
  let stats = { cameras: {} };
  let birdseyeInfo = null;
  let cameraOrder = { cameras: [], all: [] };
  let nameOverrides = {};
  let groupSettings = { groups: [], camera_groups: {} };
  try {
    [cameras, stats, cameraOrder, nameOverrides, groupSettings] = await Promise.all([
      api('/api/cameras'), api('/api/stats'), getCameraOrder(), getCameraNames(), getCameraGroups(),
    ]);
    try { birdseyeInfo = await api('/api/birdseye/info'); } catch (error) { /* not enabled */ }
  } catch (error) {
    app.innerHTML = `<div class="empty">Не удалось загрузить камеры: ${escapeHtml(error.message)}</div>`;
    return;
  }

  // M14.8: apply saved display order (unknown cameras keep config order at end).
  if (cameraOrder.cameras.length) {
    const positions = new Map(cameraOrder.cameras.map((name, index) => [name, index]));
    cameras = cameras.slice().sort((a, b) => {
      const pa = positions.has(a.name) ? positions.get(a.name) : Number.MAX_SAFE_INTEGER;
      const pb = positions.has(b.name) ? positions.get(b.name) : Number.MAX_SAFE_INTEGER;
      return pa - pb;
    });
  }
  const visible = cameras.filter((camera) => camera.enabled);
  const disabledCameras = cameras.filter((camera) => !camera.enabled);
  const counters = stats.cameras || {};
  const totalEvents = Object.values(counters).reduce((sum, item) => sum + (item.events || 0), 0);

  // Group definitions: keep saved order, then any groups from camera mappings.
  const initialGroups = groupSettings.groups.slice();
  const initialCameraGroups = Object.assign({}, groupSettings.camera_groups);
  for (const name of Object.values(initialCameraGroups)) {
    if (name && !initialGroups.includes(name)) initialGroups.push(name);
  }
  const groupOf = (camera) => initialCameraGroups[camera.name] || '';
  const groupSections = (groups, cameraGroups) => {
    const sections = groups.map((name) => {
      const items = visible.filter((camera) => (cameraGroups[camera.name] || '') === name);
      return `<section class="camera-group" data-group="${escapeHtml(name)}">
        <h3 class="section-title group-title">${escapeHtml(name)} <span class="muted small">(${items.length})</span></h3>
        <section class="grid camera-list" data-group-grid="${escapeHtml(name)}">${items.map((c) => cameraCard(c, counters, false, groups, name)).join('')}</section>
      </section>`;
    }).join('');
    const ungrouped = visible.filter((camera) => !cameraGroups[camera.name]);
    const ungroupedHtml = `<section class="camera-group" data-group="" id="camera-group-ungrouped">
      ${groups.length ? '<h3 class="section-title group-title">Без группы <span class="muted small">(' + ungrouped.length + ')</span></h3>' : ''}
      <section class="grid camera-list" id="cameras-grid">${ungrouped.map((c) => cameraCard(c, counters, false, groups, '')).join('')}</section>
    </section>`;
    return `<div id="camera-groups-sections">${ungroupedHtml}${sections}</div>`;
  };

  app.innerHTML = `
    <section class="summary">
      <div><strong>${visible.length}</strong><span>камер онлайн</span></div>
      <div><strong>${totalEvents}</strong><span>событий</span></div>
      <div><strong>${Object.values(counters).reduce((sum, item) => sum + (item.detections || 0), 0)}</strong><span>детекций</span></div>
      <div><strong>${stats.uptime_seconds ? Math.floor(stats.uptime_seconds / 3600) : 0} ч</strong><span>uptime</span></div>
    </section>
    ${birdseyeInfo ? `
    <section class="panel" style="margin-bottom:1rem">
      <div class="row" style="justify-content:space-between;align-items:center">
        <h3 class="section-title" style="margin:0">Birdseye · ${birdseyeInfo.cameras.length} камер</h3>
        <button id="birdseye-toggle">Показать</button>
      </div>
      <div id="birdseye-wrap" style="display:none;margin-top:.8rem">
        <img id="birdseye-img" class="birdseye-img" alt="Birdseye">
      </div>
    </section>` : ''}
    <section class="panel" style="margin-bottom:1rem">
      <div class="row" style="justify-content:space-between;align-items:center">
        <div>
          <h3 class="section-title" style="margin:0">Порядок и группы камер</h3>
          <span class="muted small" id="camera-order-status">Порядок на странице «Камеры»</span>
        </div>
        <div class="row" id="camera-order-controls">
          <button id="camera-order-edit">Редактировать камеры</button>
        </div>
      </div>
      <div id="camera-groups-panel" style="display:none"></div>
    </section>
    ${groupSections(initialGroups, initialCameraGroups)}
    ${disabledCameras.length ? `
    <h3 class="section-title" style="margin-top:1.5rem">Выключенные камеры (${disabledCameras.length})</h3>
    <section class="grid camera-list" id="disabled-cameras-grid">${disabledCameras.map((camera) => cameraCard(camera, counters, false, initialGroups, groupOf(camera))).join('')}</section>` : ''}
  `;

  // M14.8/M14.9: drag-and-drop reordering, rename, disable/enable and delete.
  const grid = document.getElementById('cameras-grid');
  let disabledGrid = document.getElementById('disabled-cameras-grid');
  let groups = initialGroups.slice();
  let cameraGroups = Object.assign({}, initialCameraGroups);

  function allCameraLists() {
    return Array.from(document.querySelectorAll('.camera-list'));
  }

  function ensureDisabledGrid() {
    if (disabledGrid) return disabledGrid;
    const h3 = document.createElement('h3');
    h3.className = 'section-title';
    h3.style.marginTop = '1.5rem';
    h3.textContent = 'Выключенные камеры (0)';
    const section = document.createElement('section');
    section.className = 'grid camera-list';
    section.id = 'disabled-cameras-grid';
    app.appendChild(h3);
    app.appendChild(section);
    disabledGrid = section;
    return disabledGrid;
  }

  function renderGroupSelect(card, on) {
    const body = card.querySelector('.card-body');
    if (!body) return;
    const existing = body.querySelector('.camera-group-editor');
    if (!on) {
      existing?.remove();
      return;
    }
    if (existing) {
      existing.querySelector('select').innerHTML = groupOptions(cameraGroups[card.dataset.camera] || '');
      return;
    }
    const row = document.createElement('div');
    row.className = 'row camera-group-editor';
    row.style.marginTop = '.5rem';
    const label = document.createElement('label');
    label.className = 'muted small';
    label.textContent = 'Группа:';
    const select = document.createElement('select');
    select.className = 'camera-group-select';
    select.dataset.groupCamera = card.dataset.camera;
    select.innerHTML = groupOptions(cameraGroups[card.dataset.camera] || '');
    row.append(label, select);
    body.appendChild(row);
  }

  function groupOptions(selected) {
    return `<option value=""${selected ? '' : ' selected'}>— Без группы —</option>` +
      groups.map((g) => `<option value="${escapeHtml(g)}"${selected === g ? ' selected' : ''}>${escapeHtml(g)}</option>`).join('');
  }

  const orderedGroupNames = () => groups.slice();

  function renderGroupSections() {
    const wrap = document.getElementById('camera-groups-sections');
    if (!wrap) return;
    wrap.innerHTML = groupSections(groups, cameraGroups).replace(/^<div id="camera-groups-sections">|<\/div>$/g, '');
    for (const g of allCameraLists()) {
      for (const card of g.querySelectorAll('.card[data-camera]')) {
        const select = card.querySelector('.camera-group-select');
        if (select) select.innerHTML = groupOptions(cameraGroups[card.dataset.camera] || '');
      }
    }
  }

  let groupListInitialized = false;
  function renderGroupControls() {
    const box = document.getElementById('camera-groups-panel');
    if (!box) return;
    if (!groupListInitialized) {
      box.innerHTML = `
        <div class="row" style="margin-top:.6rem;align-items:center">
          <input id="camera-group-new" class="camera-name-input" placeholder="Новая группа" maxlength="128" aria-label="Название новой группы">
          <button type="button" id="camera-group-add">Добавить группу</button>
        </div>
        <div class="muted small" style="margin-top:.45rem">Перетащите группы для изменения порядка отображения:</div>
        <div class="group-order-list" id="camera-group-list"></div>`;
      const list = document.getElementById('camera-group-list');
      let draggedGroup = null;
      list.addEventListener('dragstart', (event) => {
        if (!reordering) return;
        draggedGroup = event.target.closest('.group-order-item');
        if (draggedGroup) event.dataTransfer.effectAllowed = 'move';
      });
      list.addEventListener('dragover', (event) => {
        if (!reordering || !draggedGroup) return;
        event.preventDefault();
        const target = event.target.closest('.group-order-item');
        if (target && target !== draggedGroup) {
          const rect = target.getBoundingClientRect();
          const after = event.clientX > rect.left + rect.width / 2;
          list.insertBefore(draggedGroup, after ? target.nextSibling : target);
          groups = Array.from(list.querySelectorAll('.group-order-item')).map((el) => el.dataset.groupName);
          renderGroupSections();
          orderStatus.textContent = 'Порядок групп изменён (нажмите «Сохранить»)';
        }
      });
      list.addEventListener('drop', (event) => {
        if (!reordering) return;
        event.preventDefault();
        draggedGroup = null;
      });
      list.addEventListener('dragend', () => { draggedGroup = null; });
      list.addEventListener('click', (event) => {
        const btn = event.target.closest('[data-group-remove]');
        if (!btn) return;
        const name = btn.dataset.groupRemove;
        if (!confirm(`Удалить группу «${name}»? Камеры останутся без группы.`)) return;
        groups = groups.filter((g) => g !== name);
        for (const camera of Object.keys(cameraGroups)) {
          if (cameraGroups[camera] === name) delete cameraGroups[camera];
        }
        renderGroupControls();
        renderGroupSections();
        for (const g of allCameraLists()) {
          for (const card of g.querySelectorAll('.card[data-camera]')) toggleEditCard(card, true);
        }
        orderStatus.textContent = `Группа «${name}» удалена (нажмите «Сохранить»)`;
      });
      document.getElementById('camera-group-add').addEventListener('click', () => {
        const input = document.getElementById('camera-group-new');
        const name = input.value.trim();
        if (!name || name.length > 128) {
          orderStatus.textContent = 'Название группы должно быть 1..128 символов';
          return;
        }
        if (groups.includes(name)) {
          orderStatus.textContent = `Группа «${name}» уже существует`;
          return;
        }
        groups.push(name);
        renderGroupControls();
        renderGroupSections();
        for (const g of allCameraLists()) {
          for (const card of g.querySelectorAll('.card[data-camera]')) toggleEditCard(card, true);
        }
        orderStatus.textContent = `Группа «${name}» добавлена (нажмите «Сохранить»)`;
      });
      groupListInitialized = true;
    }
    document.getElementById('camera-group-list').innerHTML = groups
      .map((g) => `<span class="pill group-order-item" draggable="true" data-group-name="${escapeHtml(g)}">${escapeHtml(g)} <button type="button" class="icon-btn" data-group-remove="${escapeHtml(g)}" title="Удалить группу">×</button></span>`)
      .join('');
  }

  const editBtn = document.getElementById('camera-order-edit');
  const orderStatus = document.getElementById('camera-order-status');
  const controls = document.getElementById('camera-order-controls');
  let reordering = false;
  let dragged = null;
  let camState = { disabled: new Set(), deleted: new Set() };
  try { camState = await getCameraState(); } catch (error) { /* use defaults */ }

  const allGrids = () => allCameraLists();
  // API requires the order to contain every configured camera exactly once,
  // including disabled/deleted ones that are not rendered in the DOM.
  const allCameraNames = cameraOrder.all;
  const orderedNames = () => {
    const dom = [];
    for (const list of allCameraLists()) {
      for (const card of list.querySelectorAll('.card[data-camera]')) dom.push(card.dataset.camera);
    }
    const inDom = new Set(dom);
    return dom.concat(allCameraNames.filter((name) => !inDom.has(name)));
  };

  // Apply state overrides (disable / enable / delete) immediately on Save.
  async function applyCameraState() {
    await saveCameraState(camState);
  }

  function toggleEditCard(card, on) {
    card.draggable = on;
    const head = card.querySelector('.card-head');
    if (!head) return;
    const name = card.querySelector('h3, .camera-name-input');
    if (on && name?.tagName === 'H3') {
      const input = document.createElement('input');
      input.className = 'camera-name-input';
      input.dataset.nameCamera = card.dataset.camera;
      input.value = name.textContent;
      input.maxLength = 128;
      input.setAttribute('aria-label', 'Название камеры');
      head.replaceChild(input, name);
    } else if (!on && name?.classList.contains('camera-name-input')) {
      const h3 = document.createElement('h3');
      h3.textContent = name.value;
      head.replaceChild(h3, name);
    }
    const body = card.querySelector('.card-body');
    if (!body) return;
    const actions = body.querySelector('.camera-edit-actions');
    if (on && !actions) {
      const row = document.createElement('div');
      row.className = 'row camera-edit-actions';
      row.style.marginTop = '.5rem';
      const isDisabled = camState.disabled.has(card.dataset.camera) || !card.classList.contains('is-online');
      const toggle = document.createElement('button');
      toggle.type = 'button';
      toggle.className = 'camera-toggle';
      toggle.dataset.cameraAction = isDisabled ? 'enable' : 'disable';
      toggle.dataset.cameraId = card.dataset.camera;
      toggle.textContent = isDisabled ? 'Включить' : 'Выключить';
      const del = document.createElement('button');
      del.type = 'button';
      del.className = 'danger camera-delete';
      del.dataset.cameraAction = 'delete';
      del.dataset.cameraId = card.dataset.camera;
      del.textContent = 'Удалить';
      row.append(toggle, del);
      body.appendChild(row);
    } else if (!on && actions) {
      actions.remove();
    }
    renderGroupSelect(card, on);
  }

  editBtn.addEventListener('click', () => {
    reordering = !reordering;
    for (const g of allGrids()) {
      g.classList.toggle('reordering', reordering);
      for (const card of g.querySelectorAll('.card[data-camera]')) toggleEditCard(card, reordering);
    }
    const panel = document.getElementById('camera-groups-panel');
    if (panel) panel.style.display = reordering ? 'block' : 'none';
    const sectionsWrap = document.getElementById('camera-groups-sections');
    if (sectionsWrap) sectionsWrap.classList.toggle('group-reordering', reordering);
    if (reordering) {
      controls.innerHTML = '<button id="camera-order-save">Сохранить</button><button id="camera-order-cancel">Отмена</button>';
      orderStatus.textContent = 'Перетащите камеры или группы, измените названия, выключите или удалите, затем «Сохранить»';
      renderGroupControls();
      document.getElementById('camera-order-save').addEventListener('click', async () => {
        const order = orderedNames();
        const names = {};
        const groupMap = {};
        for (const g of allGrids()) {
          for (const input of g.querySelectorAll('.camera-name-input')) {
            const value = input.value.trim();
            if (!value || value.length > 128) {
              orderStatus.textContent = 'Название должно быть 1..128 символов';
              return;
            }
            names[input.dataset.nameCamera] = value;
          }
          for (const select of g.querySelectorAll('.camera-group-select')) {
            const camera = select.dataset.groupCamera;
            if (select.value) groupMap[camera] = select.value;
            else delete cameraGroups[camera];
          }
        }
        try {
          await saveCameraOrder(order);
          await saveCameraNames(names);
          await saveCameraGroups(orderedGroupNames(), groupMap);
          await applyCameraState();
          orderStatus.textContent = 'Изменения сохранены. Перезапустите Strazh для применения выключенных/удаленных камер.';
          location.reload();
        } catch (error) {
          orderStatus.textContent = `Ошибка сохранения: ${error.message}`;
        }
      });
      document.getElementById('camera-order-cancel').addEventListener('click', () => location.reload());
    } else {
      controls.innerHTML = '<button id="camera-order-edit">Редактировать камеры</button>';
      orderStatus.textContent = 'Порядок на странице «Камеры»';
    }
  });

  // Reflect group selection changes on the card immediately (until Save).
  for (const g of allGrids()) {
    g.addEventListener('change', (event) => {
      const select = event.target.closest('.camera-group-select');
      if (!select) return;
      const camera = select.dataset.groupCamera;
      if (select.value) cameraGroups[camera] = select.value;
      else delete cameraGroups[camera];
      orderStatus.textContent = `Группа для ${camera}: ${select.value || 'без группы'} (нажмите «Сохранить»)`;
    });
  }

  // On-demand frame for disabled cameras on the dashboard.
  for (const g of allGrids()) {
    g.addEventListener('click', (event) => {
      const btn = event.target.closest('[data-frame-camera]');
      if (!btn) return;
      const id = btn.dataset.frameCamera;
      const thumb = document.querySelector(`[data-offline-thumb="${CSS.escape(id)}"]`);
      if (!thumb) return;
      thumb.textContent = 'загрузка…';
      const img = document.createElement('img');
      img.className = 'thumb';
      img.alt = id;
      img.onload = () => thumb.replaceWith(img);
      img.onerror = () => {
        useNoSignal(img);
        thumb.replaceWith(img);
      };
      img.src = `/api/cameras/${encodeURIComponent(id)}/frame?t=${Date.now()}`;
    });
  }

  // Delegate disable/enable/delete clicks from edit mode.
  for (const g of allGrids()) {
    g.addEventListener('click', (event) => {
      const btn = event.target.closest('[data-camera-action]');
      if (!btn) return;
      const id = btn.dataset.cameraId;
      const action = btn.dataset.cameraAction;
      if (action === 'disable') {
        camState.disabled.add(id);
        camState.deleted.delete(id);
      } else if (action === 'enable') {
        camState.disabled.delete(id);
      } else if (action === 'delete') {
        if (!confirm('Удалить камеру из системы?')) return;
        camState.deleted.add(id);
        camState.disabled.delete(id);
      }
      // Move card between grids visually until Save.
      const card = btn.closest('.card[data-camera]');
      if (card) {
        if (action === 'disable') {
          ensureDisabledGrid().appendChild(card);
          toggleEditCard(card, true);
          const h = document.getElementById('disabled-cameras-grid')?.previousElementSibling;
          if (h) h.textContent = `Выключенные камеры (${document.querySelectorAll('#disabled-cameras-grid .card').length})`;
        } else if (action === 'enable') {
          grid.appendChild(card);
          toggleEditCard(card, true);
          ensureDisabledGrid(); // keep the section available for future disables
        } else if (action === 'delete') {
          card.remove();
        }
      }
      orderStatus.textContent = `Изменения для ${id}: ${action} (нажмите «Сохранить»)`;
    });
  }

  // Drag-and-drop reordering of group sections themselves (like camera cards).
  const groupSectionsWrap = document.getElementById('camera-groups-sections');
  let draggedSection = null;
  groupSectionsWrap?.addEventListener('dragstart', (event) => {
    if (!reordering) return;
    const title = event.target.closest('.camera-group .group-title');
    if (!title) return;
    draggedSection = title.closest('.camera-group[data-group]:not([data-group=""])');
    if (draggedSection) event.dataTransfer.effectAllowed = 'move';
  });
  groupSectionsWrap?.addEventListener('dragover', (event) => {
    if (!reordering || !draggedSection) return;
    const targetTitle = event.target.closest('.camera-group .group-title');
    const target = targetTitle?.closest('.camera-group[data-group]:not([data-group=""])');
    if (!target || target === draggedSection) return;
    event.preventDefault();
    const rect = targetTitle.getBoundingClientRect();
    const after = event.clientY > rect.top + rect.height / 2;
    for (const el of groupSectionsWrap.querySelectorAll('.drop-target')) el.classList.remove('drop-target');
    target.classList.add('drop-target');
    const sections = Array.from(groupSectionsWrap.querySelectorAll('.camera-group[data-group]:not([data-group=""])'));
    const idx = sections.indexOf(draggedSection);
    if (idx < 0) return;
    sections.splice(idx, 1);
    const targetIdx = sections.indexOf(target);
    sections.splice(after ? targetIdx + 1 : targetIdx, 0, draggedSection);
    const ungrouped = groupSectionsWrap.querySelector('#camera-group-ungrouped');
    for (const section of sections) groupSectionsWrap.appendChild(section);
    if (ungrouped) groupSectionsWrap.insertBefore(ungrouped, groupSectionsWrap.firstChild);
    groups = sections.map((el) => el.dataset.group);
    renderGroupControls();
    orderStatus.textContent = 'Порядок групп изменён (нажмите «Сохранить»)';
  });
  groupSectionsWrap?.addEventListener('drop', (event) => {
    if (!reordering) return;
    event.preventDefault();
    draggedSection = null;
    for (const el of groupSectionsWrap.querySelectorAll('.drop-target')) el.classList.remove('drop-target');
  });
  groupSectionsWrap?.addEventListener('dragend', () => {
    draggedSection = null;
    for (const el of groupSectionsWrap.querySelectorAll('.drop-target')) el.classList.remove('drop-target');
  });

  for (const g of allGrids()) {
    g.addEventListener('dragstart', (event) => {
      if (!reordering) return;
      if (event.target.closest('.camera-group .group-title')) { event.stopPropagation(); return; }
      dragged = event.target.closest('.card[data-camera]');
      if (dragged) event.dataTransfer.effectAllowed = 'move';
    });
    g.addEventListener('dragover', (event) => {
      if (!reordering || !dragged) return;
      event.preventDefault();
      const target = event.target.closest('.card[data-camera]');
      if (target && target !== dragged && target.closest('.camera-list') === g) {
        const rect = target.getBoundingClientRect();
        const after = event.clientX > rect.left + rect.width / 2;
        g.insertBefore(dragged, after ? target.nextSibling : target);
      }
    });
    g.addEventListener('drop', (event) => {
      if (!reordering) return;
      event.preventDefault();
      dragged = null;
    });
    g.addEventListener('dragend', () => { dragged = null; });
  }

  if (birdseyeInfo) {
    const wrap = document.getElementById('birdseye-wrap');
    const img = document.getElementById('birdseye-img');
    const toggle = document.getElementById('birdseye-toggle');
    const refreshBirdseye = () => { setCameraImage(img, `/api/birdseye/latest.jpg?t=${Date.now()}`); };
    toggle.addEventListener('click', () => {
      const show = wrap.style.display === 'none';
      wrap.style.display = show ? 'block' : 'none';
      toggle.textContent = show ? 'Скрыть' : 'Показать';
      if (show) refreshBirdseye();
    });
    birdseyeTimer = setInterval(() => {
      if (wrap.style.display !== 'none') refreshBirdseye();
    }, 2000);
  }

  updatePreviews();
  refreshTimer = setInterval(updatePreviews, 2000);
}

function updatePreviews() {
  for (const image of document.querySelectorAll('img[data-preview]')) {
    setCameraImage(image, `/api/${encodeURIComponent(image.dataset.preview)}/latest.jpg?t=${Date.now()}`);
  }
  installNoSignal(app);
}

function eventCard(event, variant = 'grid') {
  const isAudio = event.data?.type === 'audio';
  const thumbnail = event.has_snapshot
    ? `<img class="event-thumb" src="/api/events/${encodeURIComponent(event.id)}/thumbnail.jpg" alt="">`
    : `<div class="event-thumb thumb-off">${isAudio ? '🔊 аудио' : 'нет фото'}</div>`;
  const flags = [
    isAudio ? '<span class="badge audio">аудио</span>' : '',
    event.score != null ? `<span class="badge score">${Number(event.score).toFixed(2)}</span>` : '',
    event.sub_label ? `<span class="badge">${escapeHtml(event.sub_label)}</span>` : '',
    event.recognized_license_plate ? `<span class="badge plate">${escapeHtml(event.recognized_license_plate)}</span>` : '',
    event.false_positive ? '<span class="badge off">ложное</span>' : '',
  ].join('');

  return `
    <article class="event-card ${variant === 'tall' ? 'event-card-tall' : ''}" data-event="${escapeHtml(event.id)}">
      <label class="event-select" onclick="event.stopPropagation()">
        <input type="checkbox" data-select="${escapeHtml(event.id)}" ${selectedEvents.has(event.id) ? 'checked' : ''}>
      </label>
      ${thumbnail}
      <div class="event-body">
        <div class="event-title">${escapeHtml(event.label)} <span class="muted">· ${escapeHtml(event.camera)}</span></div>
        <div class="muted small">${escapeHtml(formatTime(event.start_time))}</div>
        <div class="badges">${flags}</div>
        ${event.data?.transcript ? `<div class="event-transcript" title="Распознанная речь">«${escapeHtml(event.data.transcript)}»</div>` : ''}
        <div class="row event-review" style="margin-top:.4rem">
          <button class="review-alert" title="Alert">!</button>
          <button class="review-detection" title="Detection">?</button>
          <button class="review-dismissed" title="Dismissed">×</button>
        </div>
      </div>
    </article>`;
}

function periodParams() {
  const params = new URLSearchParams();
  const camera = document.getElementById('filter-camera')?.value;
  const label = document.getElementById('filter-label')?.value.trim();
  const plate = document.getElementById('filter-plate')?.value.trim();
  const range = document.getElementById('filter-range')?.value;

  if (camera) params.set('camera', camera);
  if (label) params.set('label', label);
  if (plate) params.set('plate', plate);

  if (range === 'custom') {
    const from = document.getElementById('filter-from')?.value;
    const to = document.getElementById('filter-to')?.value;
    if (from) params.set('after', String(new Date(from).getTime() / 1000));
    if (to) params.set('before', String(new Date(to).getTime() / 1000));
  } else if (range && range !== 'all') {
    const seconds = { '24h': 86_400, '7d': 7 * 86_400, '30d': 30 * 86_400 }[range] || 86_400;
    params.set('after', String(Date.now() / 1000 - seconds));
  }

  return params;
}

async function renderEvents() {
  app.innerHTML = `
    <section class="row">
      <select id="filter-camera"><option value="">Все камеры</option></select>
      <input id="filter-label" placeholder="label (person, car…)" list="label-list">
      <input id="filter-plate" placeholder="Госномер" aria-label="Фильтр по госномеру">
      <datalist id="label-list">
        <option value="person"></option><option value="car"></option>
        <option value="dog"></option><option value="cat"></option>
      </datalist>
      <select id="filter-range">
        <option value="24h">24 часа</option>
        <option value="7d">7 дней</option>
        <option value="30d">30 дней</option>
        <option value="custom">Свой период…</option>
        <option value="all">Всё время</option>
      </select>
      <span id="custom-period" style="display:none">
        <input type="datetime-local" id="filter-from" title="С">
        <span class="muted">—</span>
        <input type="datetime-local" id="filter-to" title="По">
      </span>
      <button id="filter-apply">Показать</button>
      <button id="filter-summary">Сводка</button>
      <button id="filter-today" type="button">Сегодня</button>
      <button id="filter-week" type="button">7 дней</button>
      <button id="events-csv" type="button">Экспорт CSV</button>
      <span id="events-count" class="muted"></span>
    </section>
    <section class="row" style="margin-bottom:.6rem">
      <input id="semantic-query" placeholder="Семантический поиск: опишите событие…" aria-label="Семантический поиск" style="flex:1">
      <button id="semantic-search">Найти</button>
      <button id="semantic-clear">Сбросить поиск</button>
    </section>
    <section id="events-summary" class="summary" style="display:none"></section>
    <section id="events-list" class="events-grid"><div class="empty">Загрузка…</div></section>
    <section class="row" style="margin-top:1rem">
      <button id="events-prev">← Назад</button>
      <span id="events-page" class="muted"></span>
      <button id="events-next">Вперёд →</button>
    </section>
    <div id="bulk-bar" class="bulk-bar" style="display:none">
      <span id="bulk-count"></span>
      <button id="bulk-false">Отметить ложными</button>
      <button id="bulk-delete" class="danger">Удалить выбранные</button>
      <button id="bulk-clear">Сбросить</button>
    </div>
  `;

  document.getElementById('filter-today')?.addEventListener('click', () => {
    document.getElementById('filter-range').value = 'custom';
    const now = new Date();
    const start = new Date(now.getFullYear(), now.getMonth(), now.getDate());
    const fmt = (d) => new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    document.getElementById('custom-period').style.display = 'inline';
    document.getElementById('filter-from').value = fmt(start);
    document.getElementById('filter-to').value = fmt(now);
    document.getElementById('filter-apply').click();
  });
  document.getElementById('filter-week')?.addEventListener('click', () => {
    document.getElementById('filter-range').value = '7d';
    document.getElementById('custom-period').style.display = 'none';
    document.getElementById('filter-apply').click();
  });
  document.getElementById('events-csv')?.addEventListener('click', async () => {
    try {
      const params = periodParams();
      params.set('limit', '5000');
      const entries = await api(`/api/log?${params}`);
      const esc = (v) => `"${String(v ?? '').replace(/"/g, '""')}"`;
      const lines = ['time,camera,label,person,event_id'];
      for (const e of entries) {
        lines.push([new Date(e.time * 1000).toISOString(), e.camera, e.label, e.person || '', e.event_id].map(esc).join(','));
      }
      const blob = new Blob([lines.join('\n')], { type: 'text/csv;charset=utf-8' });
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `strazh-events-${new Date().toISOString().slice(0, 10)}.csv`;
      a.click();
      URL.revokeObjectURL(a.href);
    } catch (e) { alert(`Ошибка экспорта: ${e.message}`); }
  });

  try {
    const cameras = await api('/api/cameras');
    const select = document.getElementById('filter-camera');
    const purgeSelect = document.getElementById('rec-purge-camera');
    for (const camera of cameras) {
      const label = camera.friendly_name || camera.name;
      const option = document.createElement('option');
      option.value = camera.name;
      option.textContent = label;
      select.appendChild(option);
      const purgeOption = document.createElement('option');
      purgeOption.value = camera.name;
      purgeOption.textContent = label;
      purgeSelect.appendChild(purgeOption);
    }
  } catch {
    /* фильтр по камерам не критичен */
  }

  const rangeSelect = document.getElementById('filter-range');
  rangeSelect.addEventListener('change', () => {
    document.getElementById('custom-period').style.display =
      rangeSelect.value === 'custom' ? 'inline-flex' : 'none';
  });
  document.getElementById('filter-apply').addEventListener('click', () => { eventsPage = 0; loadEvents(); });
  document.getElementById('filter-summary').addEventListener('click', loadEventSummary);
  document.getElementById('semantic-search').addEventListener('click', runSemanticSearch);
  document.getElementById('semantic-query').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') runSemanticSearch();
  });
  document.getElementById('semantic-clear').addEventListener('click', () => {
    const input = document.getElementById('semantic-query');
    if (input) input.value = '';
    eventsPage = 0;
    loadEvents();
  });
  document.getElementById('events-prev').addEventListener('click', () => { if (eventsPage > 0) { eventsPage -= 1; loadEvents(); } });
  document.getElementById('events-next').addEventListener('click', () => { eventsPage += 1; loadEvents(); });
  document.getElementById('bulk-false').addEventListener('click', () => bulkAction('false_positive'));
  document.getElementById('bulk-delete').addEventListener('click', () => bulkAction('delete'));
  document.getElementById('bulk-clear').addEventListener('click', () => { selectedEvents.clear(); loadEvents(); });
  document.getElementById('filter-label').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') loadEvents();
  });
  loadEvents();
}

async function loadEventSummary() {
  const section = document.getElementById('events-summary');
  section.style.display = 'block';
  section.innerHTML = loadingHtml('Загрузка сводки…');

  const params = periodParams();

  try {
    const data = await api(`/api/events/summary?${params}`);
    section.innerHTML = `
      <div><strong>${data.days.reduce((sum, day) => sum + day.count, 0)}</strong><span>всего за период</span></div>
      <div><strong>${data.days.length}</strong><span>дней с событиями</span></div>
      <div><strong>${data.labels.length}</strong><span>типов объектов</span></div>
      <div><strong>${data.labels.map((item) => item.label).join(', ') || '—'}</strong><span>лейблы</span></div>
    `;
  } catch (error) {
    section.innerHTML = `<div class="empty">Ошибка: ${escapeHtml(error.message)}</div>`;
  }
}

function updateBulkBar() {
  const bar = document.getElementById('bulk-bar');
  if (!bar) return;
  bar.style.display = selectedEvents.size ? 'flex' : 'none';
  document.getElementById('bulk-count').textContent = `Выбрано: ${selectedEvents.size}`;
}

async function bulkAction(kind) {
  if (!selectedEvents.size) return;
  const ids = Array.from(selectedEvents);
  if (kind === 'delete' && !confirm(`Удалить ${ids.length} событий? Действие необратимо.`)) return;

  try {
    if (kind === 'delete') {
      await api('/api/events/bulk/delete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids }),
      });
    } else {
      await api('/api/events/bulk/false_positive', {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids, false_positive: true }),
      });
    }
    selectedEvents.clear();
    if (document.getElementById('events-list')) loadEvents();
    else route();
  } catch (error) {
    alert(`Не удалось выполнить: ${error.message}`);
  }
}

async function runSemanticSearch() {
  const input = document.getElementById('semantic-query');
  const list = document.getElementById('events-list');
  const count = document.getElementById('events-count');
  if (!input || !list) return;
  const query = input.value.trim();
  if (!query) return;
  list.innerHTML = '<div class="empty">Поиск…</div>';
  try {
    const hits = await api(`/api/events/search?q=${encodeURIComponent(query)}&limit=30`);
    if (!hits.length) {
      list.innerHTML = '<div class="empty">Ничего не найдено</div>';
      if (count) count.textContent = '0 совпадений';
      return;
    }
    list.innerHTML = hits.map((hit) => eventCard(hit)).join('');
    if (count) count.textContent = `${hits.length} совпадений`;
    for (const card of list.querySelectorAll('[data-event]')) {
      card.addEventListener('click', (event) => {
        if (event.target.closest('[data-select]')) return;
        openEvent(card.dataset.event);
      });
    }
  } catch (error) {
    list.innerHTML = `<div class="empty">Поиск недоступен: ${escapeHtml(error.message)}</div>`;
  }
}

async function loadEvents() {
  const list = document.getElementById('events-list');
  const count = document.getElementById('events-count');
  list.innerHTML = loadingHtml();

  const params = periodParams();
  params.set('limit', String(EVENTS_PER_PAGE));
  params.set('offset', String(eventsPage * EVENTS_PER_PAGE));

  try {
    const events = await api(`/api/events?${params}`);
    count.textContent = `${events.length} событий на странице ${eventsPage + 1}`;
    document.getElementById('events-page').textContent = `Страница ${eventsPage + 1}`;
    document.getElementById('events-prev').disabled = eventsPage === 0;
    document.getElementById('events-next').disabled = events.length < EVENTS_PER_PAGE;

    list.innerHTML = events.length
      ? events.map(eventCard).join('')
      : '<div class="empty">Событий нет</div>';
    for (const card of list.querySelectorAll('[data-event]')) {
      card.addEventListener('click', () => openEvent(card.dataset.event));
    }
    for (const card of list.querySelectorAll('[data-event]')) {
      for (const [selector, status] of [['.review-alert', 'alert'], ['.review-detection', 'detection'], ['.review-dismissed', 'dismissed']]) {
        const button = card.querySelector(selector);
        if (!button) continue;
        button.addEventListener('click', async (clickEvent) => {
          clickEvent.stopPropagation();
          try {
            await api(`/api/events/${encodeURIComponent(card.dataset.event)}/review`, {
              method: 'PATCH',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ status }),
            });
          } catch (error) { alert(`Не удалось отметить: ${error.message}`); }
        });
      }
    }
    for (const checkbox of list.querySelectorAll('[data-select]')) {
      checkbox.addEventListener('change', () => {
        if (checkbox.checked) selectedEvents.add(checkbox.dataset.select);
        else selectedEvents.delete(checkbox.dataset.select);
        updateBulkBar();
      });
    }
    updateBulkBar();
  } catch (error) {
    list.innerHTML = `<div class="empty">Ошибка: ${escapeHtml(error.message)}</div>`;
  }
}

/** Open a single photo in a closable modal (no new tab). */
function openPhotoModal(url, caption = 'Фото персоны') {
  const overlay = document.createElement('div');
  overlay.className = 'modal-backdrop photo-modal-backdrop';
  overlay.innerHTML = `
    <div class="modal photo-modal" role="dialog" aria-modal="true" aria-label="${escapeHtml(caption)}">
      <div class="modal-head">
        <h3>${escapeHtml(caption)}</h3>
        <button class="modal-close" aria-label="Закрыть">×</button>
      </div>
      <div class="photo-modal-body">
        <img class="no-signal-fallback" src="${escapeAttr(url)}" alt="${escapeHtml(caption)}">
      </div>
      <div class="modal-foot">
        <a class="photo-open-link" href="${escapeAttr(url)}" target="_blank" rel="noopener">Открыть в новой вкладке</a>
      </div>
    </div>`;
  installNoSignal(overlay);

  const close = () => {
    overlay.remove();
    document.removeEventListener('keydown', onKey);
  };
  const onKey = (event) => { if (event.key === 'Escape') close(); };

  overlay.addEventListener('click', (event) => { if (event.target === overlay) close(); });
  overlay.querySelector('.modal-close').addEventListener('click', close);
  document.addEventListener('keydown', onKey);
  document.body.appendChild(overlay);
}

async function openEvent(id) {
  let event;
  try {
    event = await api(`/api/events/${encodeURIComponent(id)}`);
  } catch (error) {
    alert(`Не удалось открыть событие: ${error.message}`);
    return;
  }

  const overlay = document.createElement('div');
  overlay.className = 'modal-backdrop';
  overlay.innerHTML = `
    <div class="modal">
      <div class="modal-head">
        <h3>${escapeHtml(event.label)} · ${escapeHtml(event.camera)}</h3>
        <button class="modal-close" aria-label="Закрыть">×</button>
      </div>
      <div class="modal-body">
        <div class="modal-media">
          ${event.has_snapshot ? `<img class="modal-snapshot" src="/api/events/${encodeURIComponent(event.id)}/snapshot.jpg" alt="">` : '<div class="empty">Нет снапшота</div>'}
          ${event.has_clip ? `<video class="modal-video" controls preload="none" poster="${NO_SIGNAL_URL}" src="/api/events/${encodeURIComponent(event.id)}/clip.mp4"></video>` : ''}
        </div>
        <dl class="details">
          <dt>Начало</dt><dd>${escapeHtml(formatTime(event.start_time))}</dd>
          <dt>Конец</dt><dd>${escapeHtml(formatTime(event.end_time))}</dd>
          <dt>sub_label</dt><dd>${escapeHtml(event.sub_label || '—')}</dd>
          <dt>Госномер</dt><dd>${escapeHtml(event.recognized_license_plate || '—')}</dd>
          <dt>Зоны</dt><dd>${escapeHtml((event.zones || []).join(', ') || '—')}</dd>
          <dt>Score</dt><dd>${escapeHtml(event.data?.score ?? '—')}</dd>
          ${event.data?.type === 'audio' ? `<dt>RMS / dBFS</dt><dd>${Math.round(event.data?.rms ?? 0)} / ${escapeHtml((event.data?.dbfs ?? 0).toFixed?.(1) ?? '—')}</dd>` : ''}
          ${event.data?.transcript ? `<dt>Распознанная речь</dt><dd class="transcript-text">«${escapeHtml(event.data.transcript)}»</dd>` : ''}
          <dt>False positive</dt><dd>${event.false_positive ? 'да' : 'нет'}</dd>
          <dt>Классификация</dt><dd>${escapeHtml(JSON.stringify(event.data?.classification || {}))}</dd>
        </dl>
      </div>
      <div class="modal-foot">
        <button id="toggle-false-positive">${event.false_positive ? 'Снять отметку «ложное»' : 'Отметить как ложное'}</button>
        <span class="field-wrap">
          <input id="classification-input" placeholder="model:value" aria-label="Классификация">
          <button type="button" class="field-help" id="classification-help" aria-label="Что такое model:value"
                  data-tip="Формат: модель:значение.&#10;• модель — имя классификатора или категории (произвольное слово), например face, car_color, weather.&#10;• значение — распознанный класс; если опустить, сохраняется true.&#10;Примеры: face:Иван · car_color:red · alarm:true.&#10;Метка пишется в атрибуты события (data) и видна в API и MQTT.">?</button>
          <span class="help-popover" id="classification-help-popover" hidden>
            <b>Формат: модель:значение</b>
            • <b>модель</b> — имя классификатора или категории (произвольное слово): face, car_color, weather.
            • <b>значение</b> — распознанный класс; если опустить, сохраняется <code>true</code>.
            Примеры: <code>face:Иван</code> · <code>car_color:red</code> · <code>alarm:true</code>.
            Метка пишется в атрибуты события (<code>data</code>) и видна в API и MQTT.
          </span>
        </span>
        <button id="set-classification">Сохранить метку</button>
        <input id="plate-input" placeholder="Госномер" value="${escapeHtml(event.recognized_license_plate || '')}" aria-label="Госномер">
        <button id="set-plate">Сохранить номер</button>
        <button id="delete-event" class="danger">Удалить событие</button>
      </div>
    </div>`;

  const close = () => overlay.remove();
  overlay.addEventListener('click', (e) => { if (e.target === overlay) close(); });
  overlay.querySelector('.modal-close').addEventListener('click', close);
  overlay.querySelector('#delete-event').addEventListener('click', async () => {
    if (!confirm('Удалить событие? Действие необратимо.')) return;
    try {
      await api(`/api/events/${encodeURIComponent(event.id)}`, { method: 'DELETE' });
      selectedEvents.delete(event.id);
      close();
      loadEvents();
    } catch (error) {
      alert(`Не удалось удалить: ${error.message}`);
    }
  });

  const helpButton = overlay.querySelector('#classification-help');
  const helpPopover = overlay.querySelector('#classification-help-popover');
  helpButton.addEventListener('click', (event) => {
    event.stopPropagation();
    helpPopover.hidden = !helpPopover.hidden;
  });
  overlay.addEventListener('click', (event) => {
    if (!helpPopover.contains(event.target) && event.target !== helpButton) {
      helpPopover.hidden = true;
    }
  });

  overlay.querySelector('#set-classification').addEventListener('click', async () => {
    const raw = overlay.querySelector('#classification-input').value.trim();
    if (!raw) return;
    const [model, ...rest] = raw.split(':');
    const value = rest.join(':') || 'true';
    try {
      const updated = await api(`/api/events/${encodeURIComponent(event.id)}/attributes`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ [model]: value }),
      });
      close();
      if (document.getElementById('events-list')) loadEvents();
      else if (window.location.hash.startsWith('#/timeline')) renderTimeline();
      else route();
      return updated;
    } catch (error) { alert(`Не удалось сохранить метку: ${error.message}`); }
  });

  overlay.querySelector('#set-plate').addEventListener('click', async () => {
    const plate = overlay.querySelector('#plate-input').value.trim();
    try {
      await api(`/api/events/${encodeURIComponent(event.id)}/plate`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ plate: plate || null }),
      });
      close();
      if (document.getElementById('events-list')) loadEvents();
      else if (window.location.hash.startsWith('#/timeline')) renderTimeline();
      else route();
    } catch (error) { alert(`Не удалось сохранить номер: ${error.message}`); }
  });

  overlay.querySelector('#toggle-false-positive').addEventListener('click', async () => {
    try {
      await api(`/api/events/${encodeURIComponent(event.id)}/false_positive`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ false_positive: !event.false_positive }),
      });
      close();
      loadEvents();
    } catch (error) {
      alert(`Не удалось обновить: ${error.message}`);
    }
  });

  installNoSignal(overlay);
  document.body.appendChild(overlay);
}

/** Multi-camera simultaneous view: select up to 9 cameras, watch live or a
 *  shared archive period, and download a ZIP of clips for the period. */
async function renderMultiView() {
  destroyMultiHls();
  app.innerHTML = loadingHtml();

  let cameras = [];
  try {
    cameras = await api('/api/cameras');
  } catch (error) {
    app.innerHTML = errorHtml(error.message, 'Повторить');
    return;
  }

  app.innerHTML = `
    <section class="panel">
      <div class="row" style="justify-content:space-between;align-items:center">
        <h2 style="margin:0">Мультивью <span class="muted small" id="multi-count">0 / 9</span></h2>
        <div class="row">
          <button id="multi-select-all">Выбрать все</button>
          <button id="multi-clear">Снять все</button>
        </div>
      </div>
      <div id="multi-cameras" class="multi-cameras">
        ${cameras.map((camera) => `
          <label class="multi-cam">
            <input type="checkbox" data-multi-cam="${escapeAttr(camera.name)}">
            <span>${escapeHtml(camera.friendly_name || camera.name)}</span>
            ${camera.live_url ? '' : '<span class="badge off">нет live</span>'}
          </label>`).join('')}
      </div>
      <div class="row" style="margin-top:.8rem;align-items:flex-end;flex-wrap:wrap">
        <label class="multi-mode"><input type="radio" name="multi-mode" value="live" checked> Live</label>
        <label class="multi-mode"><input type="radio" name="multi-mode" value="archive"> Архив</label>
        <span id="multi-period" style="display:none" class="row">
          <label>С <input type="datetime-local" id="multi-from"></label>
          <label>По <input type="datetime-local" id="multi-to"></label>
        </span>
        <button id="multi-load">Показать</button>
        <button id="multi-play">▶ Все</button>
        <button id="multi-pause">⏸ Все</button>
        <button id="multi-reset">↺ К началу</button>
        <button id="multi-download" class="danger">Скачать ZIP</button>
      </div>
      <div id="multi-status" class="muted small" style="margin-top:.5rem"></div>
    </section>
    <section id="multi-grid" class="multi-grid"><div class="empty">Выберите камеры и нажмите «Показать»</div></section>
  `;

  const countEl = document.getElementById('multi-count');
  const statusEl = document.getElementById('multi-status');
  const grid = document.getElementById('multi-grid');
  const periodEl = document.getElementById('multi-period');

  function updateCount() {
    countEl.textContent = `${selectedMulti.size} / 9`;
    countEl.style.color = selectedMulti.size > 9 ? 'var(--err)' : '';
  }
  updateCount();

  document.getElementById('multi-cameras').addEventListener('change', (event) => {
    const input = event.target.closest('[data-multi-cam]');
    if (!input) return;
    if (input.checked) selectedMulti.add(input.dataset.multiCam);
    else selectedMulti.delete(input.dataset.multiCam);
    if (selectedMulti.size > 9) {
      statusEl.textContent = 'Можно выбрать не более 9 камер (3×3)';
      statusEl.style.color = 'var(--err)';
    } else {
      statusEl.textContent = '';
    }
    updateCount();
  });
  document.getElementById('multi-select-all').addEventListener('click', () => {
    for (const input of document.querySelectorAll('[data-multi-cam]')) {
      input.checked = true;
      selectedMulti.add(input.dataset.multiCam);
    }
    updateCount();
  });
  document.getElementById('multi-clear').addEventListener('click', () => {
    selectedMulti.clear();
    for (const input of document.querySelectorAll('[data-multi-cam]')) input.checked = false;
    destroyMultiHls();
    grid.innerHTML = '<div class="empty">Выберите камеры и нажмите «Показать»</div>';
    updateCount();
  });

  document.querySelectorAll('input[name="multi-mode"]').forEach((input) => {
    input.addEventListener('change', () => {
      periodEl.style.display = input.value === 'archive' && input.checked ? 'inline-flex' : 'none';
    });
  });

  function selectedCameras() {
    const list = [...selectedMulti];
    if (list.length > 9) {
      alert('Можно выбрать не более 9 камер (3×3)');
      return null;
    }
    if (!list.length) {
      statusEl.textContent = 'Выберите хотя бы одну камеру';
      return null;
    }
    return list;
  }

  function periodRange() {
    const from = document.getElementById('multi-from')?.value;
    const to = document.getElementById('multi-to')?.value;
    if (!from || !to) {
      statusEl.textContent = 'Укажите период (С / По)';
      return null;
    }
    const start = new Date(from).getTime() / 1000;
    const end = new Date(to).getTime() / 1000;
    if (!(end > start)) {
      statusEl.textContent = 'Конец периода должен быть позже начала';
      return null;
    }
    return { start, end };
  }

  document.getElementById('multi-load').addEventListener('click', () => {
    const list = selectedCameras();
    if (!list) return;
    const archive = document.querySelector('input[name="multi-mode"]:checked').value === 'archive';
    const range = archive ? periodRange() : null;
    if (archive && !range) return;

    destroyMultiHls();
    grid.innerHTML = '';
    statusEl.textContent = '';
    statusEl.style.color = '';

    for (const name of list) {
      const camera = cameras.find((item) => item.name === name);
      const tile = document.createElement('div');
      tile.className = 'multi-tile';
      tile.innerHTML = `
        <video playsinline muted poster="${NO_SIGNAL_URL}"></video>
        <div class="multi-tile-label">${escapeHtml(camera?.friendly_name || name)}</div>
        <div class="multi-tile-status muted small">загрузка…</div>`;
      grid.appendChild(tile);

      const video = tile.querySelector('video');
      const tileStatus = tile.querySelector('.multi-tile-status');
      let url;
      if (archive) {
        url = `/api/vod/${encodeURIComponent(name)}/start/${range.start}/end/${range.end}/master.m3u8`;
      } else if (camera?.live_url) {
        url = camera.live_url;
      } else {
        tileStatus.textContent = 'live недоступен (нужен --live-url)';
        continue;
      }
      const destroy = attachHls(video, url, {
        lowLatency: !archive,
        config: { manifestLoadingTimeOut: 60000, manifestLoadingMaxRetry: 2 },
        onStatus: (msg) => { tileStatus.textContent = msg; },
      });
      multiHls.push(destroy);
      tileStatus.textContent = archive ? 'архив' : 'live';
    }
  });

  document.getElementById('multi-play').addEventListener('click', () => {
    for (const video of grid.querySelectorAll('video')) video.play().catch(() => {});
  });
  document.getElementById('multi-pause').addEventListener('click', () => {
    for (const video of grid.querySelectorAll('video')) video.pause();
  });
  document.getElementById('multi-reset').addEventListener('click', () => {
    for (const video of grid.querySelectorAll('video')) {
      try { video.currentTime = 0; } catch (e) { /* live stream */ }
    }
  });
  document.getElementById('multi-download').addEventListener('click', async () => {
    const list = selectedCameras();
    if (!list) return;
    const range = periodRange();
    if (!range) return;
    statusEl.textContent = 'Готовим ZIP…';
    try {
      const response = await fetch(`/api/vod/download?cameras=${encodeURIComponent(list.join(','))}&start=${range.start}&end=${range.end}`);
      if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `strazh_${Math.floor(range.start)}_${Math.floor(range.end)}.zip`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
      statusEl.textContent = `Архив скачан (${(blob.size / 1024 / 1024).toFixed(1)} МБ)`;
    } catch (error) {
      statusEl.textContent = `Ошибка скачивания: ${error.message}`;
      statusEl.style.color = 'var(--err)';
    }
  });
}

let hlsPlayer = null;

async function renderRecordings() {
  app.innerHTML = `
    <section class="row">
      <select id="rec-camera"></select>
      <button id="rec-refresh">Обновить</button>
      <span id="rec-status" class="muted"></span>
    </section>
    <section class="panel" id="rec-purge-panel" style="margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">Очистить записи за период</h3>
      <div class="row" style="flex-wrap:wrap;align-items:center;gap:.5rem">
        <label>камера <select id="rec-purge-camera"><option value="">Все камеры</option></select></label>
        <label>с <input id="rec-purge-after" type="date" value="${new Date(Date.now() - 7 * 86400000).toISOString().slice(0, 10)}"></label>
        <label>по <input id="rec-purge-before" type="date" value="${new Date(Date.now() + 86400000).toISOString().slice(0, 10)}"></label>
        <button id="rec-purge-count" type="button">Показать объём</button>
        <button id="rec-purge" class="danger" type="button">Удалить записи за период</button>
        <span id="rec-purge-status" class="muted small"></span>
      </div>
      <div class="muted small" style="margin-top:.4rem">Удаляются файлы сегментов и строки индекса; события лога не затрагиваются.</div>
    </section>
    <section id="recordings-list"><div class="empty">Загрузка…</div></section>
    <section class="player">
      <h3 id="player-title">Выберите час</h3>
      <video id="rec-player" controls playsinline poster="${NO_SIGNAL_URL}"></video>
      <div class="row" style="margin-top:.5rem">
        <button id="rec-preview-export" type="button" style="display:none">Скачать превью MP4</button>
        <span id="player-status" class="muted"></span>
      </div>
    </section>
  `;

  try {
    const cameras = await api('/api/cameras');
    const select = document.getElementById('rec-camera');
    for (const camera of cameras) {
      const option = document.createElement('option');
      option.value = camera.name;
      option.textContent = camera.friendly_name || camera.name;
      select.appendChild(option);
    }
  } catch (error) {
    document.getElementById('recordings-list').innerHTML =
      `<div class="empty">Ошибка: ${escapeHtml(error.message)}</div>`;
    return;
  }

  // Manual recordings purge (M20.16).
  // Ensure the purge camera dropdown mirrors #rec-camera even if this page was
  // rendered before authentication completed.
  const purgeSelect = document.getElementById('rec-purge-camera');
  if (purgeSelect && purgeSelect.options.length <= 1) {
    for (const option of document.getElementById('rec-camera').options) {
      const copy = document.createElement('option');
      copy.value = option.value;
      copy.textContent = option.textContent;
      purgeSelect.appendChild(copy);
    }
  }
  const purgeRange = () => {
    const after = document.getElementById('rec-purge-after').value;
    const before = document.getElementById('rec-purge-before').value;
    const camera = document.getElementById('rec-purge-camera').value || null;
    return { after, before, camera };
  };
  const purgeUrl = (base, p) => {
    const q = new URLSearchParams({ after: p.after, before: p.before });
    if (p.camera) q.set('camera', p.camera);
    return `${base}?${q}`;
  };
  const purgeStatus = document.getElementById('rec-purge-status');
  document.getElementById('rec-purge-count')?.addEventListener('click', async () => {
    try {
      const r = await api(purgeUrl('/api/recordings/count', purgeRange()));
      purgeStatus.textContent = `Найдено: ${r.recordings} сегм. · ${(r.bytes / 1024 / 1024 / 1024).toFixed(2)} ГБ`;
    } catch (e) { purgeStatus.textContent = `Ошибка: ${e.message}`; }
  });
  document.getElementById('rec-purge')?.addEventListener('click', async () => {
    const p = purgeRange();
    const camText = p.camera || 'все камеры';
    if (!confirm(`Удалить записи с ${p.after} по ${p.before} для «${camText}»? Это нельзя отменить.`)) return;
    try {
      const r = await api('/api/recordings/purge', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(p),
      });
      purgeStatus.textContent = `Удалено: ${r.recordings} сегм. · ${(r.bytes / 1024 / 1024 / 1024).toFixed(2)} ГБ`;
      loadRecordings();
    } catch (e) { purgeStatus.textContent = `Ошибка: ${e.message}`; }
  });

  document.getElementById('rec-refresh').addEventListener('click', loadRecordings);
  document.getElementById('rec-camera').addEventListener('change', loadRecordings);
  loadRecordings();
}

async function loadRecordings() {
  const list = document.getElementById('recordings-list');
  const status = document.getElementById('rec-status');
  const camera = document.getElementById('rec-camera').value;
  list.innerHTML = loadingHtml();

  try {
    const days = await api(`/api/${encodeURIComponent(camera)}/recordings/summary`);
    status.textContent = days.length ? '' : 'Записей нет';
    list.innerHTML = days.length
      ? days.map((day) => `
        <div class="day">
          <h3>${escapeHtml(day.day)}</h3>
          <div class="hours">
            ${day.hours.map((hour) => `
              <button class="hour" data-start="${hour.start_time}" data-duration="${hour.duration}">
                ${escapeHtml(hour.hour)}:00 <span class="muted">${Math.round(hour.duration / 60)} мин</span>
              </button>`).join('')}
          </div>
        </div>`).join('')
      : '<div class="empty">Записей нет</div>';

    for (const button of list.querySelectorAll('.hour')) {
      button.addEventListener('click', () => {
        playHour(camera, Number(button.dataset.start), Number(button.dataset.duration), button.textContent.trim());
      });
    }
  } catch (error) {
    list.innerHTML = `<div class="empty">Ошибка: ${escapeHtml(error.message)}</div>`;
  }
}

function playHour(camera, start, duration, label) {
  const video = document.getElementById('rec-player');
  const status = document.getElementById('player-status');
  document.getElementById('player-title').textContent = `Запись ${label}`;
  status.textContent = 'Готовим HLS…';
  const exportBtn = document.getElementById('rec-preview-export');
  exportBtn.style.display = 'inline-flex';
  exportBtn.onclick = () => {
    const e = start + Math.max(duration, 10);
    window.location.href = `/api/preview/${encodeURIComponent(camera)}/start/${start}/end/${e}/clip.mp4`;
  };
  video.pause();

  if (hlsPlayer) {
    hlsPlayer.destroy();
    hlsPlayer = null;
  }
  video.removeAttribute('src');
  video.load();

  const end = start + Math.max(duration, 10);
  const url = `/api/vod/${encodeURIComponent(camera)}/start/${start}/end/${end}/master.m3u8`;

  if (window.Hls && Hls.isSupported()) {
    hlsPlayer = new Hls({
      manifestLoadingTimeOut: 60000,
      manifestLoadingMaxRetry: 2,
      levelLoadingTimeOut: 60000,
    });
    hlsPlayer.loadSource(url);
    hlsPlayer.attachMedia(video);
    hlsPlayer.on(Hls.Events.MANIFEST_PARSED, () => {
      status.textContent = '';
      video.play().catch(() => {});
    });
    hlsPlayer.on(Hls.Events.ERROR, (_event, data) => {
      if (data.fatal) {
        status.textContent = `Ошибка HLS: ${data.type}`;
      }
    });
  } else {
    video.src = url;
    status.textContent = '';
    video.play().catch(() => {});
  }
}

async function renderCamera(name) {
  app.innerHTML = loadingHtml('Загрузка камеры…');

  let camera;
  let counters = {};
  let events = [];
  try {
    const [cameras, stats, recent] = await Promise.all([
      api('/api/cameras'),
      api('/api/stats'),
      api(`/api/events?camera=${encodeURIComponent(name)}&limit=${EVENTS_PER_PAGE}&offset=${eventsPage * EVENTS_PER_PAGE}`),
    ]);
    camera = cameras.find((item) => item.name === name);
    counters = stats.cameras?.[name] || {};
    events = recent;
  } catch (error) {
    app.innerHTML = errorHtml(error.message, 'Повторить');
    return;
  }

  if (!camera) {
    app.innerHTML = '<div class="empty">Камера не найдена</div>';
    return;
  }

  const badges = [
    camera.detect_enabled ? '<span class="badge on">detect</span>' : '<span class="badge">motion</span>',
    camera.record_enabled ? '<span class="badge on">record</span>' : '<span class="badge">no record</span>',
    camera.enabled ? '<span class="badge on">online</span>' : '<span class="badge off">disabled</span>',
  ].join('');

  app.innerHTML = `
    <section class="camera-head">
      <div>
        <div class="row" style="align-items:center;gap:.4rem">
          <h2 id="camera-title" style="margin:0">${escapeHtml(camera.friendly_name || camera.name)}</h2>
          <button type="button" id="camera-rename" class="icon-btn" title="Переименовать камеру" aria-label="Переименовать камеру">✎</button>
        </div>
        <div class="badges">${badges}</div>
      </div>
      <div class="camera-actions">
        <button type="button" id="camera-frame">Получить кадр</button>
        <button type="button" id="camera-detect">${camera.detect_enabled ? 'Отключить распознавание' : 'Включить распознавание'}</button>
        <button type="button" id="camera-power">${camera.enabled ? 'Выключить' : 'Включить'}</button>
        <button type="button" id="camera-remove" class="danger">Удалить</button>
        <a class="muted" href="#/">← все камеры</a>
      </div>
    </section>
    <section class="panel" id="camera-record-panel" style="margin-bottom:1rem">
      <div class="row" style="justify-content:space-between;align-items:center;flex-wrap:wrap;gap:.4rem">
        <div>
          <h3 class="section-title" style="margin:0">Запись</h3>
          <div class="muted small" id="camera-record-status">—</div>
        </div>
        <div class="row">
          <button type="button" id="camera-record-toggle">${camera.record_enabled ? 'Отключить запись' : 'Включить запись'}</button>
          <a class="button" href="#/recordings">Записи</a>
        </div>
      </div>
    </section>
    <div id="camera-action-status" class="muted small" style="margin-bottom:.8rem"></div>
    <section class="panel" id="camera-frame-panel" style="display:none;margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">Кадр по запросу</h3>
      <img id="camera-frame-img" class="camera-preview" alt="Кадр с камеры">
    </section>
    <section class="camera-layout">
      <div>
        <div class="live-tabs">
          <button data-live="preview" class="active">Preview 1 fps</button>
          ${camera.live_url ? '<button data-live="live">Live (go2rtc)</button>' : ''}
        </div>
        <img class="camera-preview" data-camera-preview="${escapeHtml(camera.name)}" alt="">
        <video class="camera-live" controls playsinline poster="${NO_SIGNAL_URL}" style="display:none"></video>
      </div>
      <aside class="panel">
        <dl class="details">
          <dt>Разрешение</dt><dd>${escapeHtml(camera.width)}×${escapeHtml(camera.height)}</dd>
          <dt>Detect fps</dt><dd>${escapeHtml(camera.fps)}</dd>
          <dt>Capture fps</dt><dd>${(counters.capture_fps || 0).toFixed(1)}</dd>
          <dt>Детекции</dt><dd>${counters.detections || 0}</dd>
          <dt>События</dt><dd>${counters.events || 0}</dd>
          <dt>Зоны</dt><dd>${escapeHtml((camera.zones || []).join(', ') || '—')}</dd>
        </dl>
        <div class="motion-tuner">
          <div class="row" style="justify-content:space-between;align-items:center">
            <b>Motion tuner</b>
            <span id="motion-status" class="muted small"></span>
          </div>
          <label class="tuner-row">Threshold <input type="range" id="motion-threshold" min="1" max="255" value="30"><span id="motion-threshold-val">—</span></label>
          <label class="tuner-row">Contour area <input type="range" id="motion-area" min="1" max="500" value="10"><span id="motion-area-val">—</span></label>
          <label class="tuner-row">Frame height <input type="range" id="motion-height" min="90" max="720" step="30" value="180"><span id="motion-height-val">—</span></label>
          <label class="tuner-row">Frame alpha <input type="range" id="motion-alpha" min="0.01" max="1" step="0.01" value="0.05"><span id="motion-alpha-val">—</span></label>
          <div class="row" style="margin-top:.4rem">
            <button id="motion-save">Сохранить</button>
            <button id="motion-reset">Сбросить на YAML</button>
          </div>
          <div class="muted small" style="margin-top:.5rem">Маски (клик по превью добавляет точку полигона):</div>
          <div class="mask-editor">
            <img id="mask-preview" src="/api/${encodeURIComponent(camera.name)}/latest.jpg" alt="">
            <svg id="mask-overlay" viewBox="0 0 100 100" preserveAspectRatio="none"></svg>
          </div>
          <div class="row" style="margin-top:.3rem">
            <button id="mask-add">Добавить маску</button>
            <button id="mask-undo">Отменить точку</button>
            <button id="mask-clear" class="danger">Удалить все маски</button>
          </div>
        </div>
        <div class="row" style="margin-top:1rem">
          <a class="button" href="#/events">Все события</a>
          <a class="button" href="#/recordings">Записи</a>
          <button class="camera-log" data-camera="${escapeHtml(camera.name)}">Лог камеры</button>
        </div>
      </aside>
    </section>
    <h3 class="section-title">Последние события</h3>
    <section id="camera-events" class="events-grid events-grid-tall">
      ${events.length ? events.map((event) => eventCard(event, 'tall')).join('') : '<div class="empty">Событий нет</div>'}
    </section>
    <section class="row" style="margin-top:1rem">
      <button id="camera-events-prev">← Назад</button>
      <span id="camera-events-page" class="muted"></span>
      <button id="camera-events-next">Вперёд →</button>
    </section>
    <div id="bulk-bar" class="bulk-bar" style="display:none">
      <span id="bulk-count"></span>
      <button id="bulk-false">Отметить ложными</button>
      <button id="bulk-delete" class="danger">Удалить выбранные</button>
      <button id="bulk-clear">Сбросить</button>
    </div>
  `;

  app.querySelector('.camera-log')?.addEventListener('click', () => {
    renderLog(camera.name);
  });

  const actionStatus = document.getElementById('camera-action-status');

  // On-demand frame for a disabled camera.
  document.getElementById('camera-frame')?.addEventListener('click', () => {
    const panel = document.getElementById('camera-frame-panel');
    const img = document.getElementById('camera-frame-img');
    if (!panel || !img) return;
    panel.style.display = 'block';
    actionStatus.textContent = 'Запрашиваем кадр…';
    img.onload = () => { actionStatus.textContent = 'Кадр получен'; };
    img.onerror = () => {
      useNoSignal(img);
      actionStatus.textContent = 'Не удалось получить кадр с камеры';
    };
    img.src = `/api/cameras/${encodeURIComponent(camera.name)}/frame?t=${Date.now()}`;
  });

  // Rename camera inline (pencil next to title).
  document.getElementById('camera-rename')?.addEventListener('click', () => {
    const title = document.getElementById('camera-title');
    if (!title) return;
    const input = document.createElement('input');
    input.className = 'camera-name-input';
    input.value = title.textContent;
    input.maxLength = 128;
    input.setAttribute('aria-label', 'Название камеры');
    title.replaceWith(input);
    input.focus();
    input.select();
    const commit = async () => {
      const value = input.value.trim();
      if (!value || value.length > 128) {
        actionStatus.textContent = 'Название должно быть 1..128 символов';
        return;
      }
      if (value !== (camera.friendly_name || camera.name)) {
        try {
          await renameCamera(camera.name, value);
          actionStatus.textContent = 'Название сохранено';
        } catch (error) {
          actionStatus.textContent = `Ошибка: ${error.message}`;
        }
      }
      renderCamera(name);
    };
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') commit();
      if (event.key === 'Escape') renderCamera(name);
    });
    input.addEventListener('blur', commit, { once: true });
  });

  // Power / record / detect / delete camera from its own page.
  document.getElementById('camera-detect')?.addEventListener('click', async () => {
    const nextDetect = !camera.detect_enabled;
    try {
      await setCameraDetection(camera.name, nextDetect);
      actionStatus.textContent = nextDetect
        ? 'Распознавание включено. Перезапустите Strazh для применения.'
        : 'Распознавание отключено. Перезапустите Strazh для применения.';
      renderCamera(name);
    } catch (error) {
      actionStatus.textContent = `Ошибка: ${error.message}`;
    }
  });
  document.getElementById('camera-record-toggle')?.addEventListener('click', async () => {
    const nextRecord = !camera.record_enabled;
    try {
      await setCameraRecording(camera.name, nextRecord);
      actionStatus.textContent = nextRecord
        ? 'Запись включена. Перезапустите Strazh для применения.'
        : 'Запись отключена. Перезапустите Strazh для применения.';
      renderCamera(name);
    } catch (error) {
      actionStatus.textContent = `Ошибка: ${error.message}`;
    }
  });
  document.getElementById('camera-power')?.addEventListener('click', async () => {
    const nextEnabled = !camera.enabled;
    if (!confirm(nextEnabled
      ? `Включить камеру «${camera.friendly_name || camera.name}»?`
      : `Выключить камеру «${camera.friendly_name || camera.name}»?`)) return;
    try {
      await setCameraEnabled(camera.name, nextEnabled);
      actionStatus.textContent = nextEnabled
        ? 'Камера включена. Перезапустите Strazh для начала захвата; пока показан кадр по запросу.'
        : 'Камера выключена. Перезапустите Strazh для остановки захвата.';
      if (nextEnabled) {
        const panel = document.getElementById('camera-frame-panel');
        const img = document.getElementById('camera-frame-img');
        if (panel && img) {
          panel.style.display = 'block';
          setCameraImage(img, `/api/cameras/${encodeURIComponent(camera.name)}/frame?t=${Date.now()}`);
        }
      } else {
        renderCamera(name);
      }
    } catch (error) {
      actionStatus.textContent = `Ошибка: ${error.message}`;
    }
  });
  document.getElementById('camera-remove')?.addEventListener('click', async () => {
    if (!confirm(`Удалить камеру «${camera.friendly_name || camera.name}» из системы?`)) return;
    try {
      await deleteCamera(camera.name);
      location.hash = '#/';
    } catch (error) {
      actionStatus.textContent = `Ошибка: ${error.message}`;
    }
  });

  for (const card of app.querySelectorAll('[data-event]')) {
    card.addEventListener('click', () => openEvent(card.dataset.event));
  }
  for (const checkbox of app.querySelectorAll('[data-select]')) {
    checkbox.addEventListener('change', () => {
      if (checkbox.checked) selectedEvents.add(checkbox.dataset.select);
      else selectedEvents.delete(checkbox.dataset.select);
      updateBulkBar();
    });
  }
  updateBulkBar();

  document.getElementById('camera-events-prev').disabled = eventsPage === 0;
  document.getElementById('camera-events-next').disabled = events.length < EVENTS_PER_PAGE;
  document.getElementById('camera-events-page').textContent = `Страница ${eventsPage + 1}`;
  document.getElementById('camera-events-prev').addEventListener('click', () => {
    if (eventsPage > 0) { eventsPage -= 1; renderCamera(name); }
  });
  document.getElementById('camera-events-next').addEventListener('click', () => {
    eventsPage += 1; renderCamera(name);
  });
  document.getElementById('bulk-false').addEventListener('click', () => bulkAction('false_positive'));
  document.getElementById('bulk-delete').addEventListener('click', () => bulkAction('delete'));
  document.getElementById('bulk-clear').addEventListener('click', () => { selectedEvents.clear(); renderCamera(name); });

  {
    const el = document.getElementById('camera-record-status');
    if (el) {
      if (!camera.record_enabled) el.textContent = 'Запись на диск отключена';
      else if (camera.last_segment_age_seconds == null) el.textContent = 'Сегментов пока нет (запись включена)';
      else if (camera.last_segment_age_seconds > 120) el.textContent = `Нет новых сегментов уже ${Math.floor(camera.last_segment_age_seconds / 60)} мин — проверьте запись на странице «Система»`;
      else el.textContent = `Сегменты идут · последний ${Math.floor(camera.last_segment_age_seconds)} с назад`;
    }
  }
  setupMotionTuner(name);
  updateCameraPreview();
  refreshTimer = setInterval(updateCameraPreview, 2000);

  for (const button of app.querySelectorAll('[data-live]')) {
    button.addEventListener('click', () => {
      for (const other of app.querySelectorAll('[data-live]')) other.classList.toggle('active', other === button);
      const image = app.querySelector('img[data-camera-preview]');
      const video = app.querySelector('video.camera-live');
      if (button.dataset.live === 'live' && camera.live_url) {
        image.style.display = 'none';
        video.style.display = 'block';
        if (refreshTimer) { clearInterval(refreshTimer); refreshTimer = null; }
        if (window.Hls && Hls.isSupported()) {
          if (hlsPlayer) hlsPlayer.destroy();
          hlsPlayer = new Hls({ lowLatencyMode: true });
          hlsPlayer.loadSource(camera.live_url);
          hlsPlayer.attachMedia(video);
          hlsPlayer.on(Hls.Events.ERROR, (_e, data) => {
            if (data.fatal) {
              statusPill.textContent = 'live error';
              if (hlsPlayer) hlsPlayer.stopLoad();
            }
          });
        } else {
          video.src = camera.live_url;
        }
        video.play().catch(() => {});
      } else {
        if (hlsPlayer) { hlsPlayer.destroy(); hlsPlayer = null; }
        video.pause();
        video.removeAttribute('src');
        video.load();
        video.style.display = 'none';
        image.style.display = 'block';
        updateCameraPreview();
        refreshTimer = setInterval(updateCameraPreview, 2000);
      }
    });
  }
}

/** Interactive motion tuner: scalar sliders + polygon mask editor. */
async function setupMotionTuner(name) {
  const ids = ['motion-threshold', 'motion-area', 'motion-height', 'motion-alpha', 'motion-detect-fps'];
  const controls = Object.fromEntries(ids.map((id) => [id, document.getElementById(id)]));
  if (!controls['motion-threshold']) return;

  let masks = [];
  const overlay = document.getElementById('mask-overlay');

  function renderMasks() {
    overlay.innerHTML = masks.map((points, mi) => {
      const pts = points.map(([x, y]) => `${x},${y}`).join(' ');
      const handles = points.map(([x, y], pi) =>
        `<circle class="mask-handle" data-mask="${mi}" data-point="${pi}" cx="${x}" cy="${y}" r="1.5" fill="#fff" stroke="#f2555a" stroke-width="0.5"/>`
      ).join('');
      return `<polygon points="${pts}" fill="rgba(242,85,90,.25)" stroke="#f2555a" stroke-width="0.5"/>${handles}`;
    }).join('');
  }

  function syncLabels(cfg) {
    document.getElementById('motion-threshold-val').textContent = cfg.threshold;
    document.getElementById('motion-area-val').textContent = cfg.contour_area;
    document.getElementById('motion-height-val').textContent = cfg.frame_height;
    document.getElementById('motion-alpha-val').textContent = Number(cfg.frame_alpha).toFixed(2);
    document.getElementById('motion-detect-fps').value = cfg.detect_fps || 0;
  }

  try {
    const cfg = await api(`/api/cameras/${encodeURIComponent(name)}/motion`);
    controls['motion-threshold'].value = cfg.threshold;
    controls['motion-area'].value = cfg.contour_area;
    controls['motion-height'].value = cfg.frame_height;
    controls['motion-alpha'].value = cfg.frame_alpha;
    syncLabels(cfg);
    masks = (cfg.mask || []).map((entry) => {
      if (Array.isArray(entry)) return entry;
      if (typeof entry === 'string') {
        const nums = entry.split(',').map(Number).filter((n) => Number.isFinite(n));
        const pairs = [];
        for (let i = 0; i + 1 < nums.length; i += 2) pairs.push([nums[i], nums[i + 1]]);
        return pairs;
      }
      return Array.isArray(entry.coords) ? entry.coords : [];
    });
    renderMasks();
    document.getElementById('motion-status').textContent =
      cfg.overridden ? 'свои настройки' : 'из YAML';
  } catch (error) {
    document.getElementById('motion-status').textContent = 'недоступно';
  }

  for (const id of ids) {
    controls[id].addEventListener('input', () => {
      syncLabels({
        threshold: Number(controls['motion-threshold'].value),
        contour_area: Number(controls['motion-area'].value),
        frame_height: Number(controls['motion-height'].value),
        frame_alpha: Number(controls['motion-alpha'].value),
      });
    });
  }

  document.getElementById('motion-save').addEventListener('click', async () => {
    const patch = {
      threshold: Number(controls['motion-threshold'].value),
      contour_area: Number(controls['motion-area'].value),
      frame_height: Number(controls['motion-height'].value),
      frame_alpha: Number(controls['motion-alpha'].value),
      mask: masks.map((points) => points.flat()),
    };
    try {
      await api(`/api/cameras/${encodeURIComponent(name)}/motion`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(patch),
      });
      document.getElementById('motion-status').textContent = 'сохранено (нужен перезапуск камеры)';
    } catch (error) {
      alert(`Не удалось сохранить: ${error.message}`);
    }
  });

  document.getElementById('motion-reset').addEventListener('click', async () => {
    try {
      await api(`/api/cameras/${encodeURIComponent(name)}/motion`, { method: 'DELETE' });
      setupMotionTuner(name);
    } catch (error) {
      alert(`Не удалось сбросить: ${error.message}`);
    }
  });

  document.getElementById('mask-add').addEventListener('click', () => {
    masks.push([]);
    renderMasks();
  });
  document.getElementById('mask-undo').addEventListener('click', () => {
    const last = masks[masks.length - 1];
    if (last && last.length) last.pop();
    else masks.pop();
    renderMasks();
  });
  document.getElementById('mask-clear').addEventListener('click', () => {
    masks = [];
    renderMasks();
  });
  // M19.2: drag mask vertices with pointer events; click on empty area adds a point.
  let dragVertex = null;
  const pointerToPercent = (event) => {
    const rect = overlay.getBoundingClientRect();
    return [
      Math.max(0, Math.min(100, Math.round(((event.clientX - rect.left) / rect.width) * 100))),
      Math.max(0, Math.min(100, Math.round(((event.clientY - rect.top) / rect.height) * 100))),
    ];
  };
  overlay.addEventListener('pointerdown', (event) => {
    const handle = event.target.closest('.mask-handle');
    if (!handle) return;
    event.preventDefault();
    dragVertex = [Number(handle.dataset.mask), Number(handle.dataset.point)];
    overlay.setPointerCapture(event.pointerId);
  });
  overlay.addEventListener('pointermove', (event) => {
    if (!dragVertex) return;
    const [mi, pi] = dragVertex;
    if (!masks[mi]?.[pi]) return;
    masks[mi][pi] = pointerToPercent(event);
    renderMasks();
  });
  const stopDrag = () => { dragVertex = null; };
  overlay.addEventListener('pointerup', stopDrag);
  overlay.addEventListener('pointercancel', stopDrag);
  overlay.addEventListener('click', (event) => {
    if (event.target.closest('.mask-handle')) return;
    const [x, y] = pointerToPercent(event);
    if (!masks.length) masks.push([]);
    masks[masks.length - 1].push([x, y]);
    renderMasks();
  });
}

function updateCameraPreview() {
  const image = document.querySelector('img[data-camera-preview]');
  if (!image) return;
  setCameraImage(image, `/api/${encodeURIComponent(image.dataset.cameraPreview)}/latest.jpg?t=${Date.now()}`);
}

// Push a new value into a rolling metric series.
function pushMetric(key, value) {
  const series = metricHistory[key];
  if (value == null || !Number.isFinite(Number(value))) return;
  series.push(Number(value));
  if (series.length > METRIC_HISTORY) series.shift();
}

// Inline SVG sparkline for a numeric series. Returns '' when too few points.
function sparkline(key, color) {
  const series = metricHistory[key];
  if (!series || series.length < 2) return '';
  const w = 200, h = 36, pad = 2;
  const max = Math.max(...series, 1);
  const min = Math.min(...series, 0);
  const span = max - min || 1;
  const stepX = (w - pad * 2) / (series.length - 1);
  const points = series.map((v, i) => {
    const x = pad + i * stepX;
    const y = pad + (h - pad * 2) * (1 - (v - min) / span);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  }).join(' ');
  const last = series[series.length - 1];
  const lastY = pad + (h - pad * 2) * (1 - (last - min) / span);
  return `<svg class="sparkline" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none" aria-label="graph">
    <polyline points="${points}" fill="none" stroke="${color}" stroke-width="2" stroke-linejoin="round"/>
    <circle cx="${(w - pad).toFixed(1)}" cy="${lastY.toFixed(1)}" r="2.5" fill="${color}"/>
  </svg>`;
}

function hostResourcesHtml(stats) {
  const sys = stats.system || {};
  const fmtPct = (v) => v == null ? '—' : `${Number(v).toFixed(1)}%`;
  const fmtMb = (v) => v == null ? '—' : `${Math.round(v)} МБ`;
  const fmtGb = (v) => v == null ? '—' : `${Number(v).toFixed(1)} ГБ`;
  // Record a sample every time this block renders (initial load + refresh).
  pushMetric('cpu', sys.cpu_percent);
  pushMetric('ram', sys.ram_used_percent);
  pushMetric('disk', sys.disk_used_percent);
  const containers = sys.containers || [];
  const containerRows = containers.length ? containers
    .slice()
    .sort((a, b) => (b.cpu_percent || 0) - (a.cpu_percent || 0))
    .map((c) => {
      const share = sys.ram_total_mb && c.ram_mb
        ? `${((c.ram_mb / sys.ram_total_mb) * 100).toFixed(1)}% от хоста`
        : '';
      const cls = c.name === 'strazh' || c.name === 'frigate' ? ' class="highlight"' : '';
      return `<tr${cls}>
        <td>${escapeHtml(c.name)}</td>
        <td>${fmtPct(c.cpu_percent)}</td>
        <td>${fmtMb(c.ram_mb)}</td>
        <td class="muted small">${share}</td>
      </tr>`;
    }).join('') : '<tr><td colspan="4" class="muted">Нет данных cgroup хоста</td></tr>';
  return `
    <h3 class="section-title">Ресурсы хоста</h3>
    <div class="metrics-grid">
      <div class="metric"><span class="metric-label">CPU</span><strong>${fmtPct(sys.cpu_percent)}</strong>${sparkline('cpu', '#4ea1ff')}<span class="muted small">загрузка процессора</span></div>
      <div class="metric"><span class="metric-label">RAM</span><strong>${fmtPct(sys.ram_used_percent)}</strong>${sparkline('ram', '#7ad880')}<span class="muted small">${fmtMb(sys.ram_total_mb != null && sys.ram_available_mb != null ? sys.ram_total_mb - sys.ram_available_mb : null)} / ${fmtMb(sys.ram_total_mb)}</span></div>
      <div class="metric"><span class="metric-label">Архивы</span><strong>${fmtPct(sys.disk_used_percent)}</strong>${sparkline('disk', '#f0a35e')}<span class="muted small">${fmtGb(sys.disk_free_gb)} свободно из ${fmtGb(sys.disk_total_gb)}</span></div>
      <div class="metric"><span class="metric-label">Диск</span><strong>${escapeHtml(sys.disk_path || '—')}</strong><span class="muted small">раздел с записями</span></div>
    </div>
    ${sys.disk_hours_left != null ? `<div class="muted small" style="margin-top:.5rem;color:${sys.disk_hours_left < 24 ? 'var(--err)' : 'var(--muted)'}">
      Прогноз: при текущей скорости (~${Number(sys.disk_gib_per_day || 0).toFixed(1)} ГБ/день) архив заполнится примерно через ${sys.disk_hours_left < 48 ? `${Math.round(sys.disk_hours_left)} ч` : `${Math.round(sys.disk_hours_left / 24)} дн.`}
    </div>` : ''}
    <h4 class="section-title">Потребление по контейнерам</h4>
    <table class="container-metrics">
      <thead><tr><th>Контейнер</th><th>CPU</th><th>RAM</th><th>Доля RAM</th></tr></thead>
      <tbody>${containerRows}</tbody>
    </table>
    <p class="muted small">CPU указан в процентах от одного ядра; RAM — текущее потребление контейнера.</p>`;
}

async function renderSystem() {
  app.innerHTML = loadingHtml();

  let stats;
  let version;
  let recSettings;
  let retention;
  let retentionCameras;
  let cameraNames = {};
  let camState = { record_disabled: [] };
  try {
    [stats, version, recSettings, retention, retentionCameras, cameraNames, camState] = await Promise.all([
      api('/api/stats'), api('/api/version'), api('/api/settings/record-cameras'),
      api('/api/settings/retention'), api('/api/settings/retention/cameras'),
      getCameraNames(), getCameraState(),
    ]);
  } catch (error) {
    app.innerHTML = errorHtml(error.message, 'Повторить');
    return;
  }

  const friendlyByCode = cameraNames;
  const cameraLabel = (name) => {
    const friendly = friendlyByCode[name];
    return friendly && friendly !== name ? `${friendly} (${name})` : name;
  };
  const cameras = stats.cameras || {};
  const sortColumns = [
    { key: 'name', label: 'Камера' },
    { key: 'capture_fps', label: 'fps' },
    { key: 'frames', label: 'Кадры' },
    { key: 'detections', label: 'Детекции' },
    { key: 'tracks', label: 'Треки' },
    { key: 'events', label: 'События' },
    { key: 'snapshots', label: 'Снапшоты' },
    { key: 'read_wait_ms', label: 'Read wait' },
    { key: 'pool_available', label: 'Пул' },
    { key: 'frame_age', label: 'Кадр' },
    { key: 'skipped', label: 'Skip' },
    { key: 'decode_ms', label: 'Decode' },
    { key: 'queue', label: 'Queue' },
    { key: 'drops', label: 'Drops' },
    { key: 'health', label: 'Здоровье' },
  ];
  let sortKey = 'name';
  let sortAsc = true;
  const cellValue = (name, counters, key) => {
    if (key === 'name') return cameraLabel(name).toLowerCase();
    if (key === 'frame_age') {
      return counters.last_frame_time
        ? Math.max(0, Date.now() / 1000 - counters.last_frame_time)
        : Number.MAX_SAFE_INTEGER;
    }
    return Number(counters[key] || 0);
  };
  const renderTableRows = () => {
    const entries = Object.entries(cameras).sort((a, b) => {
      const av = cellValue(a[0], a[1], sortKey);
      const bv = cellValue(b[0], b[1], sortKey);
      const cmp = typeof av === 'string' ? av.localeCompare(bv) : av - bv;
      return sortAsc ? cmp : -cmp;
    });
    return entries.map(([name, counters]) => `
      <tr>
        <td>${escapeHtml(cameraLabel(name))}</td>
        <td>${(counters.capture_fps || 0).toFixed(1)}</td>
        <td>${counters.frames || 0}</td>
        <td>${counters.detections || 0}</td>
        <td>${counters.tracks || 0}</td>
        <td>${counters.events || 0}</td>
        <td>${counters.snapshots || 0}</td>
        <td>${(counters.read_wait_ms || 0).toFixed(1)} мс</td>
        <td>${counters.pool_available ?? '—'}/${counters.pool_capacity ?? '—'}</td>
        <td>${counters.last_frame_time ? `${Math.max(0, Math.floor(Date.now() / 1000 - counters.last_frame_time))} с` : '—'}</td>
        <td>${counters.skipped || 0}</td>
        <td>${(counters.decode_ms || 0).toFixed(0)} мс</td>
        <td>${counters.queue ?? 0}</td>
        <td>${counters.drops || 0}</td>
        <td>
          ${(() => {
            const age = counters.last_frame_time ? Date.now() / 1000 - counters.last_frame_time : 9999;
            const label = age > 120 ? 'нет кадра' : age > 30 ? 'внимание' : 'ок';
            const cls = age > 120 ? 'off' : age > 30 ? '' : 'on';
            return `<span class="badge ${cls}">${label}</span> <button type="button" class="icon-btn" data-restart-cam="${escapeAttr(name)}" title="Перезапустить камеру">↻</button>`;
          })()}
        </td>
      </tr>`).join('');
  };
  const tableHeaders = () => sortColumns.map((col) => {
    const active = sortKey === col.key;
    const arrow = active ? (sortAsc ? ' ▲' : ' ▼') : '';
    return `<th><button type="button" class="sort-btn" data-sort="${col.key}">${col.label}${arrow}</button></th>`;
  }).join('');
  const recordingActive = (name) =>
    recSettings.cameras.includes(name) && !(camState.record_disabled || []).includes(name);
  const retentionCamerasList = retentionCameras.all.filter(recordingActive);

  app.innerHTML = `
    <section class="summary">
      <div><strong>v${escapeHtml(version.version)}</strong><span>${escapeHtml(version.service)}</span></div>
      <div><strong>${Math.floor((stats.uptime_seconds || 0) / 3600)} ч</strong><span>uptime</span></div>
      <div><strong>${Object.keys(cameras).length}</strong><span>камер в stats</span></div>
      <div><strong><a href="/api/config">config</a></strong><span>YAML (basic auth)</span></div>
    </section>
    ${(!cameraNames || Object.keys(cameraNames).length === 0) ? `
    <section class="panel" id="setup-wizard" data-settings-tab-body="overview">
      <h3 class="section-title">Мастер первоначальной настройки</h3>
      <div class="muted small" id="wizard-status">Шаг 1: добавьте первую камеру (RTSP или HLS URL).</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <input id="wiz-name" placeholder="Код (cam_1)" style="width:8rem">
        <input id="wiz-friendly" placeholder="Название">
        <input id="wiz-input" placeholder="rtsp://… или https://…/index.m3u8" style="flex:1;min-width:16rem">
        <button id="wiz-add" type="button">Добавить камеру</button>
      </div>
      <div id="wiz-frame-row" class="row" style="margin-top:.6rem;display:none;align-items:center">
        <button id="wiz-test-frame" type="button">Проверить кадр</button>
        <img id="wiz-frame-img" class="thumb" style="width:240px;display:none" alt="Кадр с камеры">
        <span id="wiz-frame-status" class="muted small"></span>
      </div>
    </section>` : ''}
    <div class="row settings-tabs" id="system-tabs" style="margin:.8rem 0;gap:.4rem;flex-wrap:wrap">
      <button type="button" class="settings-tab active" data-settings-tab="overview">Обзор</button>
      <button type="button" class="settings-tab" data-settings-tab="recording">Запись</button>
      <button type="button" class="settings-tab" data-settings-tab="retention">Архив</button>
      <button type="button" class="settings-tab" data-settings-tab="users">Пользователи</button>
      <button type="button" class="settings-tab" data-settings-tab="api">API и конфиг</button>
    </div>
    <section class="panel" id="host-resources" data-settings-tab-body="overview">
      ${hostResourcesHtml(stats)}
    </section>
    <section class="panel">
      <h3 class="section-title">Управление сервисом</h3>
      <div class="muted small" id="restart-status">Применить изменения настроек камер, записи и распознавания (перезапуск контейнера).</div>
      <div class="row" style="margin-top:.6rem">
        <button id="strazh-restart" class="danger">Перезапустить Strazh</button>
      </div>
    </section>
    <section class="panel" id="auth-panel" data-settings-tab-body="users" style="display:none">
      <h3 class="section-title">Пользователи и доступ</h3>
      <div class="muted small" id="auth-status">Смена пароля и управление пользователями (роли admin / viewer).</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <input id="pwd-old" type="password" placeholder="Текущий пароль" autocomplete="current-password">
        <input id="pwd-new" type="password" placeholder="Новый пароль (≥ 6 симв.)" autocomplete="new-password">
        <button id="pwd-save" type="button">Сменить пароль</button>
      </div>
      <div id="users-list" style="margin-top:.8rem"></div>
      <div class="row" style="margin-top:.5rem;flex-wrap:wrap;align-items:center">
        <input id="user-new-name" placeholder="Логин">
        <input id="user-new-pass" type="password" placeholder="Пароль (≥ 6 симв.)">
        <select id="user-new-role"><option value="viewer">viewer</option><option value="admin">admin</option></select>
        <button id="user-add" type="button">Добавить пользователя</button>
      </div>
      <div class="muted small" style="margin-top:.6rem">Журнал входа:</div>
      <div id="auth-log" class="muted small" style="margin-top:.3rem"></div>
    </section>
    <section class="panel" data-settings-tab-body="recording">
      <h3 class="section-title">Настройки записи на диск</h3>
      <div class="muted small" id="record-settings-status">
        Источник: ${escapeHtml(recSettings.source)} · выбранных камер: ${recSettings.cameras.length} из ${recSettings.all.length}
      </div>
      <div class="multi-cameras" style="margin-top:.6rem">
        ${recSettings.all.map((name) => {
          const active = recSettings.cameras.includes(name) && !(camState.record_disabled || []).includes(name);
          return `<label class="multi-cam">
            <input type="checkbox" data-record-cam="${escapeAttr(name)}" ${active ? 'checked' : ''}>
            <span title="${escapeAttr(name)}">${escapeHtml(cameraLabel(name))} ${active ? '<span class="badge on">запись</span>' : '<span class="badge off">нет записи</span>'}</span>
          </label>`;
        }).join('')}
      </div>
      <div class="row" style="margin-top:.7rem">
        <button id="record-save">Сохранить выбор</button>
        <button id="record-all">Выбрать все</button>
        <button id="record-none">Снять все</button>
      </div>
      <div class="muted small" style="margin-top:.4rem">
        Пустой выбор = запись всех камер. Изменения применяются при перезапуске камер/сервиса.
      </div>
    </section>
    <section class="panel" data-settings-tab-body="retention">
      <h3 class="section-title">Хранение архивов</h3>
      <div class="row" style="align-items:center;flex-wrap:wrap">
        <label>Хранить дней: <input type="number" id="retention-days" min="1" max="365" value="${retention.days}" style="width:5rem"></label>
        <button id="retention-save">Сохранить</button>
        <span class="muted small" id="retention-status">Источник: ${escapeHtml(retention.source)}</span>
      </div>
      <div class="muted small" style="margin-top:.5rem" id="retention-estimate">
        ${retention.estimated_bytes_per_day != null
          ? `Оценка архива: ~${(retention.estimated_bytes_per_day / 1024 / 1024 / 1024).toFixed(1)} ГБ/день для ${retention.cameras.length || 'всех'} камер; при ${retention.days} днях ~${(retention.estimated_bytes_per_day * retention.days / 1024 / 1024 / 1024).toFixed(1)} ГБ`
          : 'Оценка появится после появления записей'}
      </div>
      <div class="muted small" style="margin-top:.8rem">Индивидуальный срок для камер с включённой записью (пусто = общий):</div>
      <div class="multi-cameras" style="margin-top:.4rem" id="retention-cameras-list">
        ${retentionCamerasList.map((name) => `
          <label class="multi-cam" style="gap:.3rem">
            <span title="${escapeAttr(name)}">${escapeHtml(cameraLabel(name))}</span>
            <input type="number" min="1" max="365" placeholder="${retentionCameras.default_days}" data-ret-cam="${escapeAttr(name)}" value="${retentionCameras.days[name] || ''}" style="width:4rem">
          </label>`).join('') || '<span class="muted small">Нет камер с включённой записью</span>'}
      </div>
      <div class="muted small" style="margin-top:.4rem">
        Для камер, у которых запись будет включена позже, автоматически применяется значение «Хранить дней» выше, пока для них не задан индивидуальный срок.
      </div>
      <div class="row" style="margin-top:.6rem">
        <button id="retention-cam-save">Сохранить сроки камер</button>
      </div>
    </section>
    <section class="panel" id="camera-add-panel" data-settings-tab-body="api" style="display:none">
      <h3 class="section-title">Добавить камеру</h3>
      <div class="muted small" id="camera-add-status">Камера добавляется в канонический конфиг SQLite; после сохранения перезапустите Strazh.</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <input id="cam-new-name" placeholder="Код (cam_1)" style="width:9rem">
        <input id="cam-new-friendly" placeholder="Название">
        <input id="cam-new-input" placeholder="rtsp://… или https://…/index.m3u8" style="flex:1;min-width:16rem">
        <input id="cam-new-fps" type="number" min="1" max="30" value="5" style="width:4rem" title="fps">
        <label class="multi-cam"><input id="cam-new-detect" type="checkbox"> detect</label>
        <label class="multi-cam"><input id="cam-new-record" type="checkbox" checked> record</label>
        <button id="cam-new-add" type="button">Добавить камеру</button>
      </div>
    </section>
    <section class="panel" data-settings-tab-body="api">
      <h3 class="section-title">Экспорт / импорт настроек</h3>
      <div class="muted small" id="settings-io-status">Настройки камер, групп, порядка, записи и хранения в JSON (без секретов).</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <button id="settings-export" type="button">Скачать JSON</button>
        <input id="settings-import-file" type="file" accept="application/json,.json">
        <button id="settings-import" type="button">Импортировать JSON</button>
      </div>
    </section>
    <section class="panel" data-settings-tab-body="api">
      <h3 class="section-title">Редактор конфига (YAML)</h3>
      <div class="muted small" id="config-editor-status">
        Изменения проверяются и сохраняются с бэкапом; применяются после перезапуска Strazh.
      </div>
      <textarea id="config-editor" class="config-editor" spellcheck="false"
                aria-label="Конфиг YAML" placeholder="Нажмите «Загрузить»…"></textarea>
      <div class="row" style="margin-top:.6rem">
        <button id="config-load">Загрузить</button>
        <button id="config-save" class="danger">Сохранить</button>
        <a class="button" href="/api/config" target="_blank" rel="noopener">Открыть YAML</a>
      </div>
    </section>
    <section class="panel" data-settings-tab-body="overview">
      <h3 class="section-title">Камеры</h3>
      <div class="table-scroll">
        <table class="table">
          <thead><tr id="system-cameras-head">${tableHeaders()}</tr></thead>
          <tbody id="system-cameras-body">${renderTableRows() || '<tr><td colspan="15" class="muted">Нет данных</td></tr>'}</tbody>
        </table>
      </div>
    </section>
    <p class="muted small">
      API: <a href="/api/version">version</a> ·
      <a href="/api/stats">stats</a> ·
      <a href="/api/events">events</a> ·
      <a href="/api/cameras">cameras</a>
    </p>
  `;

  document.getElementById('system-cameras-head')?.addEventListener('click', (event) => {
    const btn = event.target.closest('[data-sort]');
    if (!btn) return;
    const key = btn.dataset.sort;
    if (sortKey === key) sortAsc = !sortAsc;
    else { sortKey = key; sortAsc = true; }
    document.getElementById('system-cameras-head').innerHTML = tableHeaders();
    document.getElementById('system-cameras-body').innerHTML =
      renderTableRows() || '<tr><td colspan="10" class="muted">Нет данных</td></tr>';
  });

  // M23.3: first-run setup wizard.
  let wizCamera = null;
  document.getElementById('wiz-add')?.addEventListener('click', async () => {
    const status = document.getElementById('wizard-status');
    try {
      const res = await api('/api/cameras', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          name: document.getElementById('wiz-name').value.trim(),
          friendly_name: document.getElementById('wiz-friendly').value.trim(),
          input: document.getElementById('wiz-input').value.trim(),
          detect_enabled: false,
          record_enabled: true,
        }),
      });
      wizCamera = res.camera;
      status.textContent = `Камера ${wizCamera} добавлена. Шаг 2: проверьте кадр, затем перезапустите Strazh.`;
      document.getElementById('wiz-frame-row').style.display = 'flex';
    } catch (e) { status.textContent = `Ошибка: ${e.message}`; }
  });
  document.getElementById('wiz-test-frame')?.addEventListener('click', () => {
    if (!wizCamera) return;
    const img = document.getElementById('wiz-frame-img');
    const st = document.getElementById('wiz-frame-status');
    st.textContent = 'Запрашиваем кадр…';
    img.style.display = 'none';
    setCameraImage(img, `/api/cameras/${encodeURIComponent(wizCamera)}/frame?t=${Date.now()}`);
    img.onload = () => { img.style.display = 'block'; st.textContent = 'Кадр получен'; };
  });

  // M23.1: unified settings tabs.
  document.getElementById('system-cameras-body')?.addEventListener('click', async (event) => {
    const btn = event.target.closest('[data-restart-cam]');
    if (!btn) return;
    const cam = btn.dataset.restartCam;
    try {
      await api(`/api/cameras/${encodeURIComponent(cam)}/restart`, { method: 'POST' });
      btn.title = 'Запрос отправлен';
      setTimeout(() => renderSystem(), 3000);
    } catch (e) { alert(`Не удалось перезапустить камеру: ${e.message}`); }
  });

  document.getElementById('system-tabs')?.addEventListener('click', (event) => {
    const btn = event.target.closest('[data-settings-tab]');
    if (!btn) return;
    const tab = btn.dataset.settingsTab;
    for (const b of document.querySelectorAll('[data-settings-tab]')) b.classList.toggle('active', b === btn);
    for (const el of document.querySelectorAll('[data-settings-tab-body]')) {
      const show = el.dataset.settingsTabBody === tab;
      el.style.display = show ? '' : 'none';
    }
    const authPanel = document.getElementById('auth-panel');
    if (authPanel && authPanel.style.display !== 'none') {
      // Keep hidden when not an authenticated admin.
      fetch('/api/auth/session').then(r => r.json()).then(info => {
        if (info.role !== 'admin') authPanel.style.display = 'none';
      }).catch(() => { authPanel.style.display = 'none'; });
    }
  });

  // Users, roles and password change (M18.1).
  const authPanel = document.getElementById('auth-panel');
  const authStatus = document.getElementById('auth-status');
  const sessionInfo = await fetch('/api/auth/session').then((r) => r.json()).catch(() => ({}));
  if (sessionInfo.authenticated && sessionInfo.role === 'admin' && authPanel) {
    authPanel.style.display = 'block';
    const renderUsers = async () => {
      try {
        const data = await api('/api/auth/users');
        document.getElementById('users-list').innerHTML = (data.users || []).map((u) => `
          <div class="row" style="gap:.4rem;align-items:center">
            <span>${escapeHtml(u.username)} <span class="badge ${u.role === 'admin' ? 'on' : ''}">${escapeHtml(u.role)}</span></span>
            <button type="button" class="icon-btn danger" data-del-user="${escapeAttr(u.username)}" title="Удалить">×</button>
          </div>`).join('') || '<span class="muted small">Нет пользователей в БД (используется admin из config.yml)</span>';
        const log = await api('/api/auth/log');
        document.getElementById('auth-log').innerHTML = (log.entries || []).slice(0, 10)
          .map((e) => `<div>${formatTime(e.ts)} · ${escapeHtml(e.username)} · ${escapeHtml(e.event)}${e.detail ? ` (${escapeHtml(e.detail)})` : ''}</div>`).join('') || '—';
      } catch (e) { authStatus.textContent = `Ошибка: ${e.message}`; }
    };
    await renderUsers();
    document.getElementById('pwd-save')?.addEventListener('click', async () => {
      try {
        await api('/api/auth/password', {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ old_password: document.getElementById('pwd-old').value, new_password: document.getElementById('pwd-new').value }),
        });
        authStatus.textContent = 'Пароль изменён';
        document.getElementById('pwd-old').value = '';
        document.getElementById('pwd-new').value = '';
      } catch (e) { authStatus.textContent = `Ошибка смены пароля: ${e.message}`; }
    });
    document.getElementById('user-add')?.addEventListener('click', async () => {
      try {
        await api('/api/auth/users', {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            username: document.getElementById('user-new-name').value.trim(),
            password: document.getElementById('user-new-pass').value,
            role: document.getElementById('user-new-role').value,
          }),
        });
        authStatus.textContent = 'Пользователь добавлен';
        document.getElementById('user-new-name').value = '';
        document.getElementById('user-new-pass').value = '';
        await renderUsers();
      } catch (e) { authStatus.textContent = `Ошибка: ${e.message}`; }
    });
    document.getElementById('users-list')?.addEventListener('click', async (event) => {
      const btn = event.target.closest('[data-del-user]');
      if (!btn || !confirm(`Удалить пользователя ${btn.dataset.delUser}?`)) return;
      try {
        await api(`/api/auth/users/${encodeURIComponent(btn.dataset.delUser)}`, { method: 'DELETE' });
        await renderUsers();
      } catch (e) { authStatus.textContent = `Ошибка: ${e.message}`; }
    });
  }

  // Settings export / import (M19.5).
  document.getElementById('settings-export')?.addEventListener('click', async () => {
    const status = document.getElementById('settings-io-status');
    try {
      const data = await api('/api/settings/export');
      const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' });
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `strazh-settings-${new Date().toISOString().slice(0, 10)}.json`;
      a.click();
      URL.revokeObjectURL(a.href);
      status.textContent = 'Настройки выгружены';
    } catch (e) { status.textContent = `Ошибка экспорта: ${e.message}`; }
  });
  document.getElementById('settings-import')?.addEventListener('click', async () => {
    const status = document.getElementById('settings-io-status');
    const file = document.getElementById('settings-import-file')?.files?.[0];
    if (!file) { status.textContent = 'Выберите JSON-файл'; return; }
    if (!confirm('Импортировать настройки? Текущие значения будут перезаписаны.')) return;
    try {
      const data = JSON.parse(await file.text());
      const res = await api('/api/settings/import', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(data),
      });
      status.textContent = `Импортировано разделов: ${res.imported}. Обновите страницу.`;
    } catch (e) { status.textContent = `Ошибка импорта: ${e.message}`; }
  });

  // Add camera into canonical SQLite config (M19.3).
  const canonical = await api('/api/config/canonical').catch(() => ({ version: 0 }));
  if (canonical.version > 0) {
    const panel = document.getElementById('camera-add-panel');
    if (panel) panel.style.display = 'block';
    document.getElementById('cam-new-add')?.addEventListener('click', async () => {
      const status = document.getElementById('camera-add-status');
      try {
        const res = await api('/api/cameras', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            name: document.getElementById('cam-new-name').value.trim(),
            friendly_name: document.getElementById('cam-new-friendly').value.trim(),
            input: document.getElementById('cam-new-input').value.trim(),
            fps: Number(document.getElementById('cam-new-fps').value) || 5,
            detect_enabled: document.getElementById('cam-new-detect').checked,
            record_enabled: document.getElementById('cam-new-record').checked,
          }),
        });
        status.textContent = `Камера ${res.camera} добавлена (конфиг v${res.config_version}). Перезапустите Strazh.`;
        for (const id of ['cam-new-name', 'cam-new-friendly', 'cam-new-input']) document.getElementById(id).value = '';
      } catch (error) { status.textContent = `Ошибка: ${error.message}`; }
    });
  }

  // Self-restart (requires STRAZH_RESTART_SOCK on the server).
  document.getElementById('strazh-restart')?.addEventListener('click', async () => {
    if (!confirm('Перезапустить Strazh? Захват камер прервётся на несколько секунд.')) return;
    const btn = document.getElementById('strazh-restart');
    const status = document.getElementById('restart-status');
    btn.disabled = true;
    status.textContent = 'Отправляем запрос на перезапуск…';
    try {
      await api('/api/system/restart', { method: 'POST' });
      status.textContent = 'Сервис перезапускается…';
      // Poll until the API comes back, then reload the page.
      for (let i = 0; i < 30; i++) {
        await new Promise((r) => setTimeout(r, 2000));
        try {
          await api('/api/version');
          location.reload();
          return;
        } catch { /* still restarting */ }
      }
      status.textContent = 'Перезапуск занимает дольше обычного — обновите страницу вручную.';
      btn.disabled = false;
    } catch (error) {
      status.textContent = `Ошибка перезапуска: ${error.message}`;
      btn.disabled = false;
    }
  });

  // Record-camera settings: pause auto-refresh while the user edits.
  const recordStatus = document.getElementById('record-settings-status');
  const checkedRecords = () => Array.from(document.querySelectorAll('[data-record-cam]:checked'))
    .map((input) => input.dataset.recordCam);
  const setAllRecords = (checked) => {
    for (const input of document.querySelectorAll('[data-record-cam]')) input.checked = checked;
  };

  document.getElementById('record-save').addEventListener('click', async () => {
    try {
      const selected = checkedRecords();
      const result = await api('/api/settings/record-cameras', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ cameras: selected }),
      });
      // Keep per-camera record_disabled in sync with the allow-list.
      const disabled = new Set(camState.record_disabled || []);
      for (const name of result.all) {
        if (selected.includes(name)) disabled.delete(name);
        else if (selected.length > 0) disabled.add(name);
      }
      await saveCameraState(camState);
      recordStatus.textContent = `Сохранено: ${result.cameras.length} из ${result.all.length} (источник: ${result.source})`;
      const recordOn = new Set(selected);
      for (const input of document.querySelectorAll('[data-record-cam]')) {
        const active = recordOn.has(input.dataset.recordCam);
        const badge = input.parentElement.querySelector('.badge');
        if (badge) {
          badge.className = active ? 'badge on' : 'badge off';
          badge.textContent = active ? 'запись' : 'нет записи';
        }
      }
      // Refresh per-camera retention list to match the new recording set.
      const box = document.getElementById('retention-cameras-list');
      if (box) {
        const visible = retentionCameras.all.filter((name) => recordOn.has(name));
        box.innerHTML = visible.map((name) => `
          <label class="multi-cam" style="gap:.3rem">
            <span title="${escapeAttr(name)}">${escapeHtml(cameraLabel(name))}</span>
            <input type="number" min="1" max="365" placeholder="${retentionCameras.default_days}" data-ret-cam="${escapeAttr(name)}" value="${retentionCameras.days[name] || ''}" style="width:4rem">
          </label>`).join('') || '<span class="muted small">Нет камер с включённой записью</span>';
      }
    } catch (error) {
      recordStatus.textContent = `Ошибка сохранения: ${error.message}`;
    }
  });
  document.getElementById('record-all').addEventListener('click', () => setAllRecords(true));
  document.getElementById('record-none').addEventListener('click', () => setAllRecords(false));
  for (const input of document.querySelectorAll('[data-record-cam]')) {
  }

  document.getElementById('retention-save').addEventListener('click', async () => {
    const days = Number(document.getElementById('retention-days').value);
    if (!days || days < 1 || days > 365) { alert('Дней должно быть от 1 до 365'); return; }
    try {
      const result = await api('/api/settings/retention', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ days }),
      });
      document.getElementById('retention-status').textContent = `Сохранено: ${result.days} дней (источник: ${result.source})`;
      const est = retention.estimated_bytes_per_day;
      if (est != null) {
        document.getElementById('retention-estimate').textContent =
          `Оценка архива: ~${(est / 1024 / 1024 / 1024).toFixed(1)} ГБ/день; при ${result.days} днях ~${(est * result.days / 1024 / 1024 / 1024).toFixed(1)} ГБ`;
      }
    } catch (error) {
      document.getElementById('retention-status').textContent = `Ошибка: ${error.message}`;
    }
  });

  document.getElementById('retention-cam-save').addEventListener('click', async () => {
    const days = {};
    for (const input of document.querySelectorAll('[data-ret-cam]')) {
      const value = input.value.trim();
      if (!value) continue;
      const n = Number(value);
      if (!n || n < 1 || n > 365) { alert(`Некорректный срок для ${input.dataset.retCam}`); return; }
      days[input.dataset.retCam] = n;
    }
    try {
      const result = await api('/api/settings/retention/cameras', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ days }),
      });
      document.getElementById('retention-status').textContent =
        `Сроки камер сохранены: ${Object.keys(result.days).length} (общий: ${result.default_days} дн.)`;
    } catch (error) {
      document.getElementById('retention-status').textContent = `Ошибка сохранения сроков: ${error.message}`;
    }
  });
  // Config editor (M13.6): load/save YAML with validation and backup.
  const configEditor = document.getElementById('config-editor');
  const configStatus = document.getElementById('config-editor-status');
  document.getElementById('config-load').addEventListener('click', async () => {
    configStatus.textContent = 'Загрузка конфига…';
    try {
      configEditor.value = await loadConfigYaml();
      configStatus.textContent = 'Конфиг загружен. Внесите изменения и нажмите «Сохранить».';
    } catch (error) {
      configStatus.textContent = `Ошибка загрузки: ${error.message}`;
    }
  });
  document.getElementById('config-save').addEventListener('click', async () => {
    const text = configEditor.value;
    if (!text.trim()) { configStatus.textContent = 'Конфиг пуст — сначала загрузите.'; return; }
    if (!confirm('Сохранить конфиг? Будет создан бэкап; изменения применятся после перезапуска Strazh.')) return;
    configStatus.textContent = 'Проверка и сохранение…';
    try {
      const result = await saveConfigYaml(text);
      configStatus.textContent = `Сохранено. Бэкап: ${result.backup || 'создан'}. Перезапустите Strazh для применения.`;
    } catch (error) {
      configStatus.textContent = `Ошибка сохранения: ${error.message}`;
    }
  });

  // Only the "Ресурсы хоста" block refreshes; settings inputs stay untouched.
  if (refreshTimer) clearInterval(refreshTimer);
  refreshTimer = setInterval(async () => {
    if (!location.hash.startsWith('#/system')) return;
    try {
      const fresh = await api('/api/stats');
      const host = document.getElementById('host-resources');
      if (host) host.innerHTML = hostResourcesHtml(fresh);
    } catch (error) { /* keep the last known values */ }
  }, 5000);
}

function escapeAttr(value) {
  return escapeHtml(value).replace(/`/g, '&#96;');
}

async function renderLog(camera = null, personId = null, personName = null) {
  const params = new URLSearchParams({ limit: '500' });
  if (camera) params.set('camera', camera);
  if (personId) params.set('person_id', personId);

  app.innerHTML = `
    <section class="row">
      <h3 class="section-title" style="margin:0">${personName ? `Персона: ${escapeHtml(personName)}` : camera ? `Камера: ${escapeHtml(camera)}` : 'Лог обнаружений'}</h3>
      ${camera || personId ? '<button id="log-all">Все события</button>' : ''}
    </section>
    ${!camera && !personId ? `
    <section class="panel" id="log-purge-panel" style="margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">Очистить логи за период</h3>
      <div class="row" style="flex-wrap:wrap;align-items:center;gap:.5rem">
        <label>с <input id="log-purge-after" type="date" value="${new Date(Date.now() - 7 * 86400000).toISOString().slice(0, 10)}"></label>
        <label>по <input id="log-purge-before" type="date" value="${new Date(Date.now() + 86400000).toISOString().slice(0, 10)}"></label>
        <button id="log-purge-count" type="button">Показать количество</button>
        <button id="log-purge" class="danger" type="button">Удалить события за период</button>
        <span id="log-purge-status" class="muted small"></span>
      </div>
      <div class="muted small" style="margin-top:.4rem">Удаляются события лога и связанные снапшоты за выбранные дни (записи видео не затрагиваются).</div>
    </section>` : ''}
    <pre id="log-output" class="log-output">Загрузка…</pre>
  `;

  if (camera || personId) {
    document.getElementById('log-all').addEventListener('click', () => renderLog());
  }

  if (!camera && !personId) {
    const range = () => ({
      after: document.getElementById('log-purge-after').value,
      before: document.getElementById('log-purge-before').value,
    });
    const status = document.getElementById('log-purge-status');
    const countEvents = async () => {
      const { after, before } = range();
      const a = Math.floor(new Date(after + 'T00:00:00Z').getTime() / 1000);
      const b = Math.floor(new Date(before + 'T00:00:00Z').getTime() / 1000);
      if (!(b > a)) { status.textContent = 'Дата «по» должна быть позже «с»'; return null; }
      const entries = await api(`/api/log?after=${a}&limit=5000`);
      return entries.filter((e) => e.time >= a && e.time < b);
    };
    document.getElementById('log-purge-count')?.addEventListener('click', async () => {
      try {
        const entries = await countEvents();
        if (entries) status.textContent = `Найдено событий: ${entries.length}`;
      } catch (e) { status.textContent = `Ошибка: ${e.message}`; }
    });
    document.getElementById('log-purge')?.addEventListener('click', async () => {
      const { after, before } = range();
      if (!confirm(`Удалить все события лога с ${after} по ${before}? Это действие нельзя отменить.`)) return;
      try {
        const res = await api('/api/events/purge', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ after, before }),
        });
        status.textContent = `Удалено событий: ${res.deleted}`;
        renderLog();
      } catch (e) { status.textContent = `Ошибка: ${e.message}`; }
    });
  }

  try {
    const entries = await api(`/api/log?${params}`);
    const lines = entries.map((entry) => {
      const time = new Date(entry.time * 1000).toLocaleString('ru-RU', { hour12: false });
      const whoText = entry.person || 'unknown';
      const camText = entry.camera;
      const who = entry.person
        ? `<a class="log-person" data-person-id="${escapeAttr(entry.person_id)}">${escapeHtml(whoText)}</a>`
        : `<span class="muted">${escapeHtml(whoText)}</span>`;
      const cam = `<a class="log-camera" data-camera="${escapeAttr(camText)}">${escapeHtml(camText)}</a>`;
      return `${time}  ${who.padEnd(18 + Math.max(0, who.length - whoText.length))}  ${cam.padEnd(20 + Math.max(0, cam.length - camText.length))}  ${escapeHtml(entry.label)}  #${escapeHtml(entry.event_id)}`;
    });

    const output = document.getElementById('log-output');
    output.innerHTML = lines.length
      ? lines.join('\n')
      : 'Нет событий';

    for (const element of output.querySelectorAll('[data-person-id]')) {
      element.addEventListener('click', () => {
        renderLog(null, element.dataset.personId, element.textContent);
      });
    }
    for (const element of output.querySelectorAll('[data-camera]')) {
      element.addEventListener('click', () => renderLog(element.dataset.camera));
    }
  } catch (error) {
    document.getElementById('log-output').textContent = `Ошибка: ${error.message}`;
  }
}

async function renderTimeline() {
  app.innerHTML = loadingHtml('Загрузка таймлайна…');

  let entries;
  try {
    entries = await api('/api/timeline?limit=200');
  } catch (error) {
    app.innerHTML = errorHtml(error.message, 'Повторить');
    return;
  }

  app.innerHTML = `
    <h3 class="section-title">Таймлайн событий</h3>
    <section class="events-grid">
      ${entries.length ? entries.map((entry) => eventCard(entry)).join('') : '<div class="empty">Событий нет</div>'}
    </section>
  `;

  for (const card of app.querySelectorAll('[data-event]')) {
    card.addEventListener('click', () => openEvent(card.dataset.event));
    for (const [selector, status] of [['.review-alert', 'alert'], ['.review-detection', 'detection'], ['.review-dismissed', 'dismissed']]) {
      const button = card.querySelector(selector);
      if (!button) continue;
      button.addEventListener('click', async (clickEvent) => {
        clickEvent.stopPropagation();
        try {
          await api(`/api/events/${encodeURIComponent(card.dataset.event)}/review`, {
            method: 'PATCH',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ status }),
          });
          renderTimeline();
        } catch (error) { alert(`Не удалось отметить: ${error.message}`); }
      });
    }
  }
}

async function renderPersons() {
  app.innerHTML = loadingHtml('Загрузка персон…');

  let persons;
  try {
    persons = await api('/api/persons');
  } catch (error) {
    app.innerHTML = errorHtml(error.message, 'Повторить');
    return;
  }

  const known = persons.filter((person) => person.known);
  const unknown = persons.filter((person) => !person.known);

  const card = (person) => `
    <article class="card person-card" data-person="${escapeHtml(person.id)}">
      <label class="person-select" onclick="event.stopPropagation()">
        <input type="checkbox" data-select-person="${escapeHtml(person.id)}" ${selectedPersons.has(person.id) ? 'checked' : ''}>
      </label>
      <div class="card-head">
        <h3>${escapeHtml(person.name)}</h3>
        <span class="meta">${person.event_count} событий · ${person.embedding_count} силуэтов</span>
      </div>
      <div class="card-body">
        ${person.snapshots.length
          ? `<img class="person-cover" src="${escapeAttr(person.snapshots[0])}" alt="${escapeHtml(person.name)}" data-person-photo="${escapeAttr(person.snapshots[0])}" data-event-id="${escapeAttr(person.events[0] || '')}" title="Открыть события персоны">`
          : '<div class="person-cover person-cover-empty">нет фото</div>'}
        <div class="badges">
          ${person.known ? '<span class="badge on">known</span>' : '<span class="badge off">unknown</span>'}
          <span class="badge score">${person.embedding_count} силуэтов</span>
        </div>
        <div class="muted small">ID: ${escapeHtml(person.id)} · <a class="person-log" data-person-id="${escapeHtml(person.id)}">лог</a></div>
        <div class="muted small" style="margin:.5rem 0">
          Группа событий с похожим силуэтом. События можно добавить/убрать вручную.
        </div>
        <div class="person-photos">
          ${person.snapshots.length
            ? person.snapshots.map((url, index) => `<img src="${escapeAttr(url)}" alt="Фото персоны ${index + 1}" data-person-photo="${escapeAttr(url)}" data-event-id="${escapeAttr(person.events[index] || '')}" title="Открыть событие">`).join('')
            : '<div class="empty">фото пока нет — событие без снапшота</div>'}
        </div>
        <div class="person-events">
          ${person.events.length
            ? person.events.map((eventId) => `<span class="badge person-event" data-event-id="${escapeHtml(eventId)}">${escapeHtml(eventId)} ✕</span>`).join('')
            : '<span class="muted small">нет событий</span>'}
        </div>
        <div class="row" style="margin-top:.6rem">
          <input class="person-name" value="${escapeHtml(person.name)}" aria-label="Имя персоны">
          <button class="person-save">Сохранить</button>
          <button class="person-confirm">${person.known ? 'Снять подтверждение' : 'Подтвердить'}</button>
        </div>
        <div class="row" style="margin-top:.4rem">
          <input class="person-add-event" placeholder="event id">
          <button class="person-add">+</button>
          <button class="danger person-delete">Удалить</button>
        </div>
      </div>
    </article>`;

  app.innerHTML = `
    <section class="summary">
      <div><strong>${known.length}</strong><span>подтверждено</span></div>
      <div><strong>${unknown.length}</strong><span>неизвестных</span></div>
      <div><strong>${persons.length}</strong><span>всего персон</span></div>
    </section>
    <section class="panel">
      <div class="row" style="gap:.6rem; flex-wrap:wrap; align-items:center">
        <label class="field-wrap">Фильтр:
          <select id="person-filter" aria-label="Фильтр персон">
            <option value="all">Все</option>
            <option value="known">Подтверждённые</option>
            <option value="unknown">Неизвестные</option>
          </select>
        </label>
        <label class="field-wrap">Мин. силуэтов:
          <input id="person-min-emb" type="number" min="0" value="0" style="width:5rem" aria-label="Минимум силуэтов">
        </label>
        <button id="person-select-all">Выбрать все</button>
        <button id="person-clear-all">Снять выбор</button>
        <span class="muted small" id="person-bulk-count">Выбрано: ${selectedPersons.size}</span>
        <button id="person-bulk-confirm" class="danger">Подтвердить выбранных</button>
        <button id="person-bulk-delete" class="danger">Удалить выбранных</button>
      </div>
    </section>
    <h3 class="section-title">Подтверждённые</h3>
    <section class="grid">${known.length ? known.map(card).join('') : '<div class="empty">Нет подтверждённых персон</div>'}</section>
    <h3 class="section-title" style="margin-top:1rem">Неизвестные (найденные силуэты)</h3>
    <section class="grid">${unknown.length ? unknown.map(card).join('') : '<div class="empty">Нет неизвестных персон</div>'}</section>
  `;

  // Gallery filters (M14.7): visibility only, no reflow of other settings.
  const applyPersonFilter = () => {
    const mode = document.getElementById('person-filter')?.value || 'all';
    const minEmb = Number(document.getElementById('person-min-emb')?.value || 0);
    for (const element of app.querySelectorAll('[data-person]')) {
      const person = persons.find((item) => item.id === element.dataset.person);
      const modeOk = mode === 'all' || (mode === 'known' ? person.known : !person.known);
      element.style.display = modeOk && person.embedding_count >= minEmb ? '' : 'none';
    }
  };
  document.getElementById('person-filter')?.addEventListener('change', applyPersonFilter);
  document.getElementById('person-min-emb')?.addEventListener('input', applyPersonFilter);

  const updateBulkCount = () => {
    const el = document.getElementById('person-bulk-count');
    if (el) el.textContent = `Выбрано: ${selectedPersons.size}`;
  };
  const refreshSelection = () => {
    for (const input of app.querySelectorAll('[data-select-person]')) {
      input.checked = selectedPersons.has(input.dataset.selectPerson);
    }
    updateBulkCount();
  };
  document.getElementById('person-select-all')?.addEventListener('click', () => {
    for (const person of persons) selectedPersons.add(person.id);
    refreshSelection();
  });
  document.getElementById('person-clear-all')?.addEventListener('click', () => {
    selectedPersons.clear();
    refreshSelection();
  });
  for (const input of app.querySelectorAll('[data-select-person]')) {
    input.addEventListener('change', () => {
      if (input.checked) selectedPersons.add(input.dataset.selectPerson);
      else selectedPersons.delete(input.dataset.selectPerson);
      updateBulkCount();
    });
  }

  const bulkAction = async (action) => {
    if (!selectedPersons.size) return;
    if (!confirm(`${action === 'delete' ? 'Удалить' : 'Подтвердить'} ${selectedPersons.size} персон?`)) return;
    try {
      for (const id of selectedPersons) {
        if (action === 'delete') {
          await api(`/api/persons/${encodeURIComponent(id)}`, { method: 'DELETE' });
        } else {
          await api(`/api/persons/${encodeURIComponent(id)}`, {
            method: 'PATCH',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ known: true }),
          });
        }
      }
      selectedPersons.clear();
      renderPersons();
    } catch (error) { alert(`Ошибка: ${error.message}`); }
  };
  document.getElementById('person-bulk-confirm')?.addEventListener('click', () => bulkAction('confirm'));
  document.getElementById('person-bulk-delete')?.addEventListener('click', () => bulkAction('delete'));

  for (const element of app.querySelectorAll('[data-person]')) {
    const id = element.dataset.person;
    const person = persons.find((item) => item.id === id);

    for (const photo of element.querySelectorAll('[data-person-photo]')) {
      photo.addEventListener('click', (clickEvent) => {
        clickEvent.preventDefault();
        // Open the same event modal used on the camera/event pages.
        const eventId = photo.dataset.eventId || photo.dataset.personPhoto.match(/\/api\/events\/([^/]+)\//)?.[1];
        if (eventId) openEvent(decodeURIComponent(eventId));
        else openPhotoModal(photo.dataset.personPhoto, `Фото персоны: ${person.name}`);
      });
    }

    element.querySelector('.person-log')?.addEventListener('click', () => {
      renderLog(null, person.id, person.name);
    });

    element.querySelector('.person-delete').addEventListener('click', async () => {
      if (!confirm(`Удалить персону ${person.name}?`)) return;
      try {
        await api(`/api/persons/${encodeURIComponent(id)}`, { method: 'DELETE' });
        renderPersons();
      } catch (error) { alert(`Не удалось удалить: ${error.message}`); }
    });

    element.querySelector('.person-save').addEventListener('click', async () => {
      const name = element.querySelector('.person-name').value;
      try {
        await api(`/api/persons/${encodeURIComponent(id)}`, {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ name, known: person.known }),
        });
        renderPersons();
      } catch (error) { alert(`Не удалось сохранить: ${error.message}`); }
    });

    element.querySelector('.person-confirm').addEventListener('click', async () => {
      try {
        await api(`/api/persons/${encodeURIComponent(id)}`, {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ known: !person.known }),
        });
        renderPersons();
      } catch (error) { alert(`Не удалось изменить: ${error.message}`); }
    });

    element.querySelector('.person-add').addEventListener('click', async () => {
      const eventId = element.querySelector('.person-add-event').value.trim();
      if (!eventId) return;
      try {
        await api(`/api/persons/${encodeURIComponent(id)}/events`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ event_id: eventId }),
        });
        renderPersons();
      } catch (error) { alert(`Не удалось добавить: ${error.message}`); }
    });

    for (const badge of element.querySelectorAll('.person-event')) {
      badge.addEventListener('click', async () => {
        try {
          await api(`/api/persons/${encodeURIComponent(id)}/events/${encodeURIComponent(badge.dataset.eventId)}`, { method: 'DELETE' });
          renderPersons();
        } catch (error) { alert(`Не удалось удалить: ${error.message}`); }
      });
    }
  }
}

const pages = {
  dashboard: renderDashboard,
  events: renderEvents,
  recordings: renderRecordings,
  multiview: renderMultiView,
  persons: renderPersons,
  timeline: renderTimeline,
  log: () => renderLog(),
  system: renderSystem,
};

function route() {
  if (refreshTimer) {
    clearInterval(refreshTimer);
    refreshTimer = null;
  }
  if (birdseyeTimer) {
    clearInterval(birdseyeTimer);
    birdseyeTimer = null;
  }
  if (hlsPlayer) {
    hlsPlayer.destroy();
    hlsPlayer = null;
  }
  destroyMultiHls();
  installNoSignal(app);

  const hash = location.hash.replace(/^#\/?/, '');
  const parts = hash.split('/');
  const page = parts[0] || 'dashboard';
  if (page !== 'events' && page !== 'camera') eventsPage = 0;
  for (const link of document.querySelectorAll('[data-page]')) {
    link.classList.toggle('active', link.dataset.page === page);
  }

  if (page === 'camera') {
    renderCamera(decodeURIComponent(parts[1] || ''));
    return;
  }

  const render = pages[page] || pages.dashboard;
  render();
}

// Web login form with HttpOnly cookie session (replaces the browser Basic popup).
let authRequired = false;
let authenticated = true;

function showLoginScreen(show) {
  const screen = document.getElementById('login-screen');
  const logout = document.getElementById('logout-btn');
  if (screen) screen.style.display = show ? 'flex' : 'none';
  app.style.display = show ? 'none' : '';
  document.querySelector('.topbar nav').style.display = show ? 'none' : '';
  if (logout) logout.style.display = authRequired && !show ? 'inline-flex' : 'none';
  if (show) {
    document.getElementById('login-password')?.focus();
  }
}

async function checkAuthSession() {
  try {
    const r = await fetch('/api/auth/session', { credentials: 'same-origin' });
    const data = await r.json();
    authRequired = !!data.auth_required;
    authenticated = !!data.authenticated;
    csrfToken = data.csrf_token || '';
  } catch {
    authRequired = false;
    authenticated = true;
  }
  showLoginScreen(authRequired && !authenticated);
  return authRequired && !authenticated;
}

function initLoginForm() {
  const form = document.getElementById('login-form');
  const error = document.getElementById('login-error');
  const submit = document.getElementById('login-submit');
  form?.addEventListener('submit', async (event) => {
    event.preventDefault();
    error.textContent = '';
    submit.disabled = true;
    submit.textContent = t('login.in_progress');
    try {
      const r = await fetch('/api/auth/login', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          user: document.getElementById('login-user').value.trim(),
          password: document.getElementById('login-password').value,
        }),
      });
      const data = await r.json().catch(() => ({}));
      if (!r.ok || !data.success) {
        error.textContent = data.message || t('login.error');
        return;
      }
      authenticated = true;
      csrfToken = data.csrf_token || '';
      document.getElementById('login-password').value = '';
      showLoginScreen(false);
      route();
    } catch (e) {
      error.textContent = `Ошибка входа: ${e.message}`;
    } finally {
      submit.disabled = false;
      submit.textContent = t('login.submit');
    }
  });
  document.getElementById('logout-btn')?.addEventListener('click', async () => {
    await fetch('/api/auth/logout', {
      method: 'POST', credentials: 'same-origin',
      headers: csrfToken ? { 'X-CSRF-Token': csrfToken } : {},
    }).catch(() => {});
    authenticated = false;
    csrfToken = '';
    showLoginScreen(true);
  });
}

window.addEventListener('hashchange', () => {
  if (!authenticated) return;
  route();
});
// Register the PWA service worker (M14.3); failures are non-fatal.
if ('serviceWorker' in navigator) {
  window.addEventListener('load', () => {
    navigator.serviceWorker.register('/sw.js').catch(() => { /* offline shell is optional */ });
  });
}
initTheme();
applyI18n();
document.getElementById("lang-toggle")?.addEventListener("click", () => setLang(currentLang === "ru" ? "en" : "ru"));
initLoginForm();
(async () => {
  await checkAuthSession();
  if (authenticated) {
    refreshStatus();
    setInterval(refreshStatus, 30000);
    route();
  }
})();

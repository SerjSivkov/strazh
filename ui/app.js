const app = document.getElementById('app');
let renderGeneration = 0;
// M26.14: centralized registries so route changes never leak timers or fetches.
const uiTimers = new Set();
const uiAbortControllers = new Set();

function registerTimer(id, kind = 'interval') {
  uiTimers.add({ id, kind });
  return id;
}
function registerTimeout(fn, ms) {
  const id = setTimeout(() => {
    uiTimers.delete(entry);
    fn();
  }, ms);
  const entry = { id, kind: 'timeout' };
  uiTimers.add(entry);
  return id;
}
function registerInterval(fn, ms) {
  return registerTimer(setInterval(fn, ms), 'interval');
}
function clearUiTimers() {
  for (const { id, kind } of uiTimers) {
    if (kind === 'interval') clearInterval(id);
    else clearTimeout(id);
  }
  uiTimers.clear();
}
function newAbortController() {
  const controller = new AbortController();
  uiAbortControllers.add(controller);
  controller.signal.addEventListener('abort', () => uiAbortControllers.delete(controller), { once: true });
  return controller;
}
function abortUiRequests() {
  for (const controller of uiAbortControllers) controller.abort();
  uiAbortControllers.clear();
}
const statusPill = document.getElementById('service-status');
const NO_SIGNAL_URL = '/assets/no-signal.svg';

/** Replace a broken camera image with the "no signal" placeholder once. */
function useNoSignal(img) {
  if (img.dataset.noSignal === '1') return;
  img.dataset.noSignal = '1';
  img.classList.add('no-signal');
  img.src = NO_SIGNAL_URL;
  img.alt = tt("str.101");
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
        onStatus(t("str.201", { p0: data.type, p1: data.details }));
        player.stopLoad();
      }
    });
    return () => { player.destroy(); };
  }
  video.src = url;
  video.onerror = () => onStatus(tt("str.202"));
  return () => { video.removeAttribute('src'); video.load(); };
}

function destroyMultiHls() {
  for (const destroy of multiHls) { try { destroy(); } catch (e) { /* ignore */ } }
  multiHls = [];
}

let csrfToken = '';
let userRole = 'admin';  // M25.20: 'admin' | 'viewer'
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
function loadingHtml(label = tt("str.042")) {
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
    ? `<div style="margin-top:.8rem"><button type="button" data-reload="1">${escapeHtml(retryLabel)}</button></div>`
    : '';
  return `<div class="error-state" role="alert">
    <strong>${tt("str.117")}</strong>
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
    online && camera.stale ? `<span class="badge off" title="${tt("str.103")}">&nbsp;${tt("str.103")}</span>` : '',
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
          ? `<input class="camera-name-input" data-name-camera="${escapeHtml(camera.name)}" value="${escapeHtml(camera.friendly_name || camera.name)}" aria-label="${tt("str.081")}" maxlength="128">`
          : `<h3>${escapeHtml(camera.friendly_name || camera.name)}</h3>`}
        <span class="meta">${escapeHtml(camera.width)}×${escapeHtml(camera.height)} · ${escapeHtml(camera.fps)} fps</span>
      </div>
      <div class="card-body">
        <div class="badges">${badges}</div>
        <div class="metrics">
          <span>${fps} fps</span>
          <span>${detections} ${tt("str.034")}</span>
          <span>${events} ${tt("str.158")}</span>
        </div>
        <div class="muted small">${tt("str.157")}: ${escapeHtml(zones)}</div>
        ${editing ? `
        <div class="row" style="margin-top:.5rem">
          <label class="muted small" for="group-${escapeHtml(camera.name)}">${tt("str.032")}</label>
          <select class="camera-group-select" id="group-${escapeHtml(camera.name)}" data-group-camera="${escapeHtml(camera.name)}">
            <option value=""${currentGroup ? '' : ' selected'}>— ${tt("str.300")} —</option>
            ${groups.map((g) => `<option value="${escapeHtml(g)}"${currentGroup === g ? ' selected' : ''}>${escapeHtml(g)}</option>`).join('')}
          </select>
        </div>` : ''}
        ${online ? '' : `<div class="row" style="margin-top:.4rem"><button type="button" class="camera-frame-btn" data-frame-camera="${escapeHtml(camera.name)}">${tt("str.334")}</button></div>`}
        ${editing ? `
        <div class="row" style="margin-top:.5rem">
          <button type="button" class="camera-toggle" data-camera-action="${online ? 'disable' : 'enable'}" data-camera-id="${escapeHtml(camera.name)}">${online ? tt("str.024") : tt("str.015")}</button>
          <button type="button" class="danger camera-delete" data-camera-action="delete" data-camera-id="${escapeHtml(camera.name)}">${tt("str.168")}</button>
        </div>` : ''}
      </div>
    </article>`;
}

async function renderDashboard() {
  const generation = renderGeneration;
  app.innerHTML = loadingHtml(tt("str.037"));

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
    if (!isCurrentRender(generation)) return;
    app.innerHTML = `<div class="empty">${tt("str.384")} ${escapeHtml(error.message)}</div>`;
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
      ${groups.length ? `<h3 class="section-title group-title">${tt("str.300")} <span class="muted small">(${ungrouped.length})</span></h3>` : ''}
      <section class="grid camera-list" id="cameras-grid">${ungrouped.map((c) => cameraCard(c, counters, false, groups, '')).join('')}</section>
    </section>`;
    return `<div id="camera-groups-sections">${ungroupedHtml}${sections}</div>`;
  };

  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="summary">
      <div><strong>${visible.length}</strong><span>${tt("str.308")}</span></div>
      <div><strong>${totalEvents}</strong><span>${tt("str.158")}</span></div>
      <div><strong>${Object.values(counters).reduce((sum, item) => sum + (item.detections || 0), 0)}</strong><span>${tt("str.034")}</span></div>
      <div><strong>${stats.uptime_seconds ? Math.floor(stats.uptime_seconds / 3600) : 0} ${tt("str.405")}</strong><span>uptime</span></div>
    </section>
    ${birdseyeInfo ? `
    <section class="panel" style="margin-bottom:1rem">
      <div class="row" style="justify-content:space-between;align-items:center">
        <h3 class="section-title" style="margin:0">Birdseye · ${birdseyeInfo.cameras.length} ${tt("str.308b")}</h3>
        <button id="birdseye-toggle">${tt("str.100")}</button>
      </div>
      <div id="birdseye-wrap" style="display:none;margin-top:.8rem">
        <img id="birdseye-img" class="birdseye-img" alt="Birdseye">
      </div>
    </section>` : ''}
    <section class="panel" style="margin-bottom:1rem">
      <div class="row" style="justify-content:space-between;align-items:center">
        <div>
          <h3 class="section-title" style="margin:0">${tt("str.329")}</h3>
          <span class="muted small" id="camera-order-status">${tt("str.141")}</span>
        </div>
        <div class="row" id="camera-order-controls">
          <button id="camera-order-edit">${tt("str.330")}</button>
        </div>
      </div>
      <div id="camera-groups-panel" style="display:none"></div>
    </section>
    ${groupSections(initialGroups, initialCameraGroups)}
    ${disabledCameras.length ? `
    <h3 class="section-title" style="margin-top:1.5rem">${t("str.406", { p0: disabledCameras.length })}</h3>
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
    h3.textContent = tt("str.023");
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
    label.textContent = tt("str.032");
    const select = document.createElement('select');
    select.className = 'camera-group-select';
    select.dataset.groupCamera = card.dataset.camera;
    select.innerHTML = groupOptions(cameraGroups[card.dataset.camera] || '');
    row.append(label, select);
    body.appendChild(row);
  }

  function groupOptions(selected) {
    return `<option value=""${selected ? '' : ' selected'}>— ${tt("str.300")} —</option>` +
      groups.map((g) => `<option value="${escapeHtml(g)}"${selected === g ? ' selected' : ''}>${escapeHtml(g)}</option>`).join('');
  }

  const orderedGroupNames = () => groups.slice();

  function renderGroupSections() {
    const wrap = document.getElementById('camera-groups-sections');
    if (!wrap) return;
    wrap.innerHTML = groupSections(groups, cameraGroups).replace(/^<div id="camera-groups-sections">|<\/div>$/g, '');
    bindCameraListHandlers();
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
          <input id="camera-group-new" class="camera-name-input" placeholder="${tt("str.105")}" maxlength="128" aria-label="${tt("str.082")}">
          <button type="button" id="camera-group-add">${tt("str.310")}</button>
        </div>
        <div class="muted small" style="margin-top:.45rem">${tt("str.133")}</div>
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
          orderStatus.textContent = tt("str.140");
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
        if (!confirm(t("str.172", { p0: name }))) return;
        groups = groups.filter((g) => g !== name);
        for (const camera of Object.keys(cameraGroups)) {
          if (cameraGroups[camera] === name) delete cameraGroups[camera];
        }
        renderGroupControls();
        renderGroupSections();
        for (const g of allCameraLists()) {
          for (const card of g.querySelectorAll('.card[data-camera]')) toggleEditCard(card, true);
        }
        orderStatus.textContent = t("str.030", { p0: name });
      });
      document.getElementById('camera-group-add').addEventListener('click', () => {
        const input = document.getElementById('camera-group-new');
        const name = input.value.trim();
        if (!name || name.length > 128) {
          orderStatus.textContent = tt("str.079");
          return;
        }
        if (groups.includes(name)) {
          orderStatus.textContent = t("str.031", { p0: name });
          return;
        }
        groups.push(name);
        renderGroupControls();
        renderGroupSections();
        for (const g of allCameraLists()) {
          for (const card of g.querySelectorAll('.card[data-camera]')) toggleEditCard(card, true);
        }
        orderStatus.textContent = t("str.029", { p0: name });
      });
      groupListInitialized = true;
    }
    document.getElementById('camera-group-list').innerHTML = groups
      .map((g) => `<span class="pill group-order-item" draggable="true" data-group-name="${escapeHtml(g)}">${escapeHtml(g)} <button type="button" class="icon-btn" data-group-remove="${escapeHtml(g)}" title="${tt("str.171")}">×</button></span>`)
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
      input.setAttribute('aria-label', tt("str.081"));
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
      toggle.textContent = isDisabled ? tt("str.015") : tt("str.024");
      const del = document.createElement('button');
      del.type = 'button';
      del.className = 'danger camera-delete';
      del.dataset.cameraAction = 'delete';
      del.dataset.cameraId = card.dataset.camera;
      del.textContent = tt("str.168");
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
      controls.innerHTML = `<button id="camera-order-save">${tt("str.302")}</button><button id="camera-order-cancel">${tt("common.cancel")}</button>`;
      orderStatus.textContent = tt("str.133");
      renderGroupControls();
      document.getElementById('camera-order-save').addEventListener('click', async () => {
        const order = orderedNames();
        const names = {};
        const groupMap = {};
        for (const g of allGrids()) {
          for (const input of g.querySelectorAll('.camera-name-input')) {
            const value = input.value.trim();
            if (!value || value.length > 128) {
              orderStatus.textContent = tt("str.080");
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
          orderStatus.textContent = tt("str.053");
          location.reload();
        } catch (error) {
          orderStatus.textContent = t("str.123", { p0: error.message });
        }
      });
      document.getElementById('camera-order-cancel').addEventListener('click', () => location.reload());
    } else {
      controls.innerHTML = `<button id="camera-order-edit">${tt("str.330")}</button>`;
      orderStatus.textContent = tt("str.141");
    }
  });

  // Reflect group selection changes on the card immediately (until Save).
  function bindCameraListHandlers() {
  const freshGrids = allGrids();
  for (const g of freshGrids) {
    g.addEventListener('change', (event) => {
      const select = event.target.closest('.camera-group-select');
      if (!select) return;
      const camera = select.dataset.groupCamera;
      if (select.value) cameraGroups[camera] = select.value;
      else delete cameraGroups[camera];
      orderStatus.textContent = t("str.462", { p0: escapeHtml(camera), p1: escapeHtml(select.value || tt("str.187")) });
    });
  }
  // On-demand frame for disabled cameras on the dashboard.
  for (const g of freshGrids) {
    g.addEventListener('click', (event) => {
      const btn = event.target.closest('[data-frame-camera]');
      if (!btn) return;
      const id = btn.dataset.frameCamera;
      const thumb = document.querySelector(`[data-offline-thumb="${CSS.escape(id)}"]`);
      if (!thumb) return;
      thumb.textContent = tt("str.192");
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
  for (const g of freshGrids) {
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
        if (!confirm(tt("str.175"))) return;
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
          if (h) h.textContent = `${t("str.406", { p0: document.querySelectorAll('#disabled-cameras-grid .card').length })}`;
        } else if (action === 'enable') {
          grid.appendChild(card);
          toggleEditCard(card, true);
          ensureDisabledGrid(); // keep the section available for future disables
        } else if (action === 'delete') {
          card.remove();
        }
      }
      orderStatus.textContent = t("str.052", { p0: id, p1: action });
    });
  }
  }

  bindCameraListHandlers();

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
    orderStatus.textContent = tt("str.140");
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
      toggle.textContent = show ? tt("str.154") : tt("str.138");
      if (show) refreshBirdseye();
    });
    birdseyeTimer = registerInterval(() => {
      if (wrap.style.display !== 'none') refreshBirdseye();
    }, 2000);
  }

  updatePreviews();
  // M24.4: only poll previews that are actually visible in the viewport.
  observePreviews();
  refreshTimer = registerInterval(updatePreviews, 2000);
  // M24.4: start WS invalidation only after login, with backoff.
  if (authenticated) connectEventSocket();
}

let previewObserver = null;
const visiblePreviews = new WeakSet();

function observePreviews() {
  if (previewObserver) previewObserver.disconnect();
  if (!('IntersectionObserver' in window)) {
    for (const image of document.querySelectorAll('img[data-preview]')) visiblePreviews.add(image);
    return;
  }
  previewObserver = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (entry.isIntersecting) visiblePreviews.add(entry.target);
      else visiblePreviews.delete(entry.target);
    }
  }, { rootMargin: '120px' });
  for (const image of document.querySelectorAll('img[data-preview]')) {
    previewObserver.observe(image);
  }
}

function updatePreviews() {
  if (document.hidden) return;
  for (const image of document.querySelectorAll('img[data-preview]')) {
    if (!visiblePreviews.has(image)) continue;
    setCameraImage(image, `/api/${encodeURIComponent(image.dataset.preview)}/latest.jpg?t=${Date.now()}`);
  }
  installNoSignal(app);
}

// M24.4: use the existing /ws event bus to invalidate views on new events
// instead of relying solely on timers.
let eventSocket = null;
let eventSocketTimer = null;
let eventSocketAttempts = 0;
function connectEventSocket() {
  if (!authenticated) return;
  if (eventSocket && (eventSocket.readyState === WebSocket.OPEN || eventSocket.readyState === WebSocket.CONNECTING)) return;
  if (!('WebSocket' in window)) return;
  if (eventSocketAttempts > 5) return;
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(`${proto}//${location.host}/ws`);
  eventSocket = socket;
  eventSocketAttempts += 1;
  socket.addEventListener('open', () => { eventSocketAttempts = 0; });
  socket.addEventListener('message', (message) => {
    let data;
    try { data = JSON.parse(message.data); } catch (_) { return; }
    if (!data || data.type !== 'event') return;
    const hash = location.hash.split('/')[0];
    if (hash === '#/events' || hash === '#/log' || hash === '#/timeline') {
      clearTimeout(eventSocketTimer);
      eventSocketTimer = registerTimeout(() => route(), 400);
    }
  });
  socket.addEventListener('close', () => {
    eventSocket = null;
    clearTimeout(eventSocketTimer);
    eventSocketTimer = registerTimeout(connectEventSocket, Math.min(30000, 5000 * (eventSocketAttempts + 1)));
  });
}

function eventCard(event, variant = 'grid') {
  const isAudio = event.data?.type === 'audio';
  const thumbnail = event.has_snapshot
    ? `<img class="event-thumb" src="/api/events/${encodeURIComponent(event.id)}/thumbnail.jpg" alt="">`
    : `<div class="event-thumb thumb-off">${isAudio ? tt("str.206") : tt("str.199")}</div>`;
  const flags = [
    isAudio ? `<span class="badge audio">${tt("str.331")}</span>` : '',
    event.score != null ? `<span class="badge score">${Number(event.score).toFixed(2)}</span>` : '',
    event.sub_label ? `<span class="badge">${escapeHtml(event.sub_label)}</span>` : '',
    event.recognized_license_plate ? `<span class="badge plate">${escapeHtml(event.recognized_license_plate)}</span>` : '',
    event.false_positive ? `<span class="badge off">${tt("str.332")}</span>` : '',
  ].join('');

  return `
    <article class="event-card ${variant === 'tall' ? 'event-card-tall' : ''}" data-event="${escapeHtml(event.id)}" data-has-clip="${event.has_clip ? '1' : '0'}">
      <label class="event-select" data-stop-prop="1">
        <input type="checkbox" data-select="${escapeHtml(event.id)}" ${selectedEvents.has(event.id) ? 'checked' : ''}>
      </label>
      ${thumbnail}
      <div class="event-body">
        <div class="event-title">${escapeHtml(event.label)} <span class="muted">· ${escapeHtml(event.camera)}</span></div>
        <div class="muted small">${escapeHtml(formatTime(event.start_time))}</div>
        <div class="badges">${flags}</div>
        ${event.data?.transcript ? `<div class="event-transcript" title="${tt("str.146")}">«${escapeHtml(event.data.transcript)}»</div>` : ''}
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
  const generation = renderGeneration;
  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="row">
      <select id="filter-camera"><option value="">${tt("str.333")}</option></select>
      <input id="filter-label" placeholder="label (person, car…)" list="label-list">
      <input id="filter-plate" placeholder="${tt("str.026")}" aria-label="${tt("str.181")}">
      <datalist id="label-list">
        <option value="person"></option><option value="car"></option>
        <option value="dog"></option><option value="cat"></option>
      </datalist>
      <select id="filter-range">
        <option value="24h">${tt("str.335")}</option>
        <option value="7d">${tt("str.313")}</option>
        <option value="30d">${tt("str.336")}</option>
        <option value="custom">${tt("str.337")}</option>
        <option value="all">${tt("str.338")}</option>
      </select>
      <span id="custom-period" style="display:none">
        <input type="datetime-local" id="filter-from" title="${tt("str.305")}">
        <span class="muted">—</span>
        <input type="datetime-local" id="filter-to" title="${tt("str.303")}">
      </span>
      <button id="filter-apply">${tt("str.138")}</button>
      <button id="filter-summary">${tt("str.311")}</button>
      <button id="filter-today" type="button">${tt("str.312")}</button>
      <button id="filter-week" type="button">${tt("str.313")}</button>
      <button id="events-csv" type="button">${tt("str.314")}</button>
      <span id="events-count" class="muted"></span>
    </section>
    <section class="row" style="gap:.4rem;flex-wrap:wrap;align-items:center;margin-bottom:.4rem">
      <span class="muted small">${tt("str.486")}:</span>
      <select id="event-preset-select"><option value="">—</option></select>
      <button id="event-preset-apply" type="button">${tt("str.138")}</button>
      <input id="event-preset-name" placeholder="${tt("str.486")}">
      <button id="event-preset-save" type="button">${tt("str.487")}</button>
      <button id="event-preset-delete" type="button" class="danger">×</button>
    </section>
    <section class="row" style="margin-bottom:.6rem">
      <input id="semantic-query" placeholder="${tt("str.152")}" aria-label="${tt("str.151")}" style="flex:1">
      <button id="semantic-search">${tt("str.315")}</button>
      <button id="semantic-clear">${tt("str.316")}</button>
    </section>
    <section id="events-summary" class="summary" style="display:none"></section>
    <section id="events-list" class="events-grid"><div class="empty">${tt("str.042")}</div></section>
    <section class="row" style="margin-top:1rem">
      <button id="events-prev">← ${tt("str.317")}</button>
      <span id="events-page" class="muted"></span>
      <button id="events-next">${tt("str.318")} →</button>
    </section>
    <div id="bulk-bar" class="bulk-bar" style="display:none">
      <span id="bulk-count" aria-live="polite"></span>
      <input id="bulk-class-key" placeholder="${tt("str.455")}" style="width:8rem" aria-label="${tt("str.455")}">
      <input id="bulk-class-value" placeholder="${tt("str.456")}" style="width:8rem" aria-label="${tt("str.456")}">
      <button id="bulk-classify">${tt("str.457")}</button>
      <button id="bulk-false">${tt("str.319")}</button>
      <button id="bulk-delete" class="danger">${tt("str.168")} ${tt("str.320")}</button>
      <button id="bulk-clear">${tt("str.321")}</button>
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
    } catch (e) { alert(t("str.124", { p0: e.message })); }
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
  // M26.9: filter presets stored in SQLite.
  const refreshPresets = async () => {
    try {
      const presets = await api('/api/events/presets');
      const select = document.getElementById('event-preset-select');
      if (!select) return;
      select.innerHTML = '<option value="">—</option>' + presets.map((p) =>
        `<option value="${escapeAttr(p.name)}">${escapeHtml(p.name)}</option>`).join('');
    } catch { /* non-fatal */ }
  };
  await refreshPresets();
  document.getElementById('event-preset-apply')?.addEventListener('click', () => {
    const name = document.getElementById('event-preset-select').value;
    if (!name) return;
    api('/api/events/presets').then((presets) => {
      const p = presets.find((x) => x.name === name);
      if (!p) return;
      if (p.camera) document.getElementById('filter-camera').value = p.camera;
      document.getElementById('filter-label').value = (p.labels || []).join(',');
      if (p.after || p.before) {
        document.getElementById('filter-range').value = 'custom';
        document.getElementById('custom-period').style.display = 'inline';
        if (p.after) document.getElementById('filter-from').value = new Date(p.after * 1000).toISOString().slice(0, 16);
        if (p.before) document.getElementById('filter-to').value = new Date(p.before * 1000).toISOString().slice(0, 16);
      }
      eventsPage = 0; loadEvents();
    }).catch(() => {});
  });
  document.getElementById('event-preset-save')?.addEventListener('click', async () => {
    const name = document.getElementById('event-preset-name').value.trim();
    if (!name) return;
    const q = periodParams();
    try {
      await api('/api/events/presets', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          name,
          camera: q.get('camera') || null,
          labels: (q.get('label') || '').split(',').map((s) => s.trim()).filter(Boolean),
          after: q.get('after') ? Number(q.get('after')) : null,
          before: q.get('before') ? Number(q.get('before')) : null,
        }),
      });
      await refreshPresets();
    } catch { /* non-fatal */ }
  });
  document.getElementById('event-preset-delete')?.addEventListener('click', async () => {
    const name = document.getElementById('event-preset-select').value;
    if (!name) return;
    try {
      await api(`/api/events/presets/${encodeURIComponent(name)}`, { method: 'DELETE' });
      await refreshPresets();
    } catch { /* non-fatal */ }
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
  document.getElementById('bulk-classify')?.addEventListener('click', async () => {
    const key = document.getElementById('bulk-class-key').value.trim();
    const value = document.getElementById('bulk-class-value').value.trim();
    if (!key || !value) return;
    try {
      await api('/api/events/bulk/classify', {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids: [...selectedEvents], key, value }),
      });
      loadEvents();
    } catch (error) { alert(t("str.126", { p0: error.message })); }
  });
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
  section.innerHTML = loadingHtml(tt("str.040"));

  const params = periodParams();

  try {
    const data = await api(`/api/events/summary?${params}`);
    section.innerHTML = `
      <div><strong>${data.days.reduce((sum, day) => sum + day.count, 0)}</strong><span>${tt("str.339")}</span></div>
      <div><strong>${data.days.length}</strong><span>${tt("str.340")}</span></div>
      <div><strong>${data.labels.length}</strong><span>${tt("str.341")}</span></div>
      <div><strong>${data.labels.map((item) => item.label).join(', ') || '—'}</strong><span>${tt("str.342")}</span></div>
    `;
  } catch (error) {
    section.innerHTML = `<div class="empty">${t("str.125", { p0: escapeHtml(error.message) })}</div>`;
  }
}

function updateBulkBar() {
  const bar = document.getElementById('bulk-bar');
  if (!bar) return;
  bar.style.display = selectedEvents.size ? 'flex' : 'none';
  document.getElementById('bulk-count').textContent = t("str.021", { p0: selectedEvents.size });
}

async function bulkAction(kind) {
  if (!selectedEvents.size) return;
  const ids = Array.from(selectedEvents);
  if (kind === 'delete' && !confirm(t("str.169", { p0: ids.length }))) return;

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
    alert(t("str.087", { p0: error.message }));
  }
}

async function runSemanticSearch() {
  const input = document.getElementById('semantic-query');
  const list = document.getElementById('events-list');
  const count = document.getElementById('events-count');
  if (!input || !list) return;
  const query = input.value.trim();
  if (!query) return;
  list.innerHTML = `<div class="empty">${tt("str.343")}</div>`;
  try {
    const hits = await api(`/api/events/search?q=${encodeURIComponent(query)}&limit=30`);
    if (!hits.length) {
      list.innerHTML = `<div class="empty">${tt("str.344")}</div>`;
      if (count) count.textContent = tt("str.008");
      return;
    }
    list.innerHTML = hits.map((hit) => eventCard(hit)).join('');
    if (count) count.textContent = t("str.007", { p0: hits.length });
    for (const card of list.querySelectorAll('[data-event]')) {
      card.addEventListener('click', (event) => {
        if (event.target.closest('[data-select]')) return;
        openEvent(card.dataset.event);
      });
    }
  } catch (error) {
    list.innerHTML = `<div class="empty">${t("str.407", { p0: escapeHtml(error.message) })}</div>`;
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
    count.textContent = t("str.006", { p0: events.length, p1: eventsPage + 1 });
    document.getElementById('events-page').textContent = t("str.163", { p0: eventsPage + 1 });
    document.getElementById('events-prev').disabled = eventsPage === 0;
    document.getElementById('events-next').disabled = events.length < EVENTS_PER_PAGE;

    for (const v of list.querySelectorAll('video.event-thumb')) {
      v.pause();
      v.removeAttribute('src');
      v.load();
    }
    list.innerHTML = events.length
      ? events.map(eventCard).join('')
      : `<div class="empty">${tt("str.104")}</div>`;
    for (const card of list.querySelectorAll('[data-event]')) {
      card.addEventListener('click', () => openEvent(card.dataset.event));
      // M24.13: hover preview of the event clip (lazy-loaded on first hover).
      let hoverVideo = null;
      const thumb = card.querySelector('.event-thumb');
      if (thumb && card.dataset.hasClip === '1') {
        card.addEventListener('mouseenter', () => {
          if (!hoverVideo) {
            hoverVideo = document.createElement('video');
            hoverVideo.className = 'event-thumb';
            hoverVideo.muted = true;
            hoverVideo.loop = true;
            hoverVideo.playsInline = true;
            hoverVideo.preload = 'none';
            hoverVideo.src = `/api/events/${encodeURIComponent(card.dataset.event)}/clip.mp4`;
            thumb.replaceWith(hoverVideo);
          }
          hoverVideo.play().catch(() => {});
        });
        card.addEventListener('mouseleave', () => hoverVideo?.pause());
      }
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
          } catch (error) { alert(t("str.092", { p0: error.message })); }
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
    list.innerHTML = `<div class="empty">${t("str.125", { p0: escapeHtml(error.message) })}</div>`;
  }
}

/** Open a single photo in a closable modal (no new tab). */
function openPhotoModal(url, caption = tt("str.182")) {
  const overlay = document.createElement('div');
  overlay.className = 'modal-backdrop photo-modal-backdrop';
  overlay.innerHTML = `
    <div class="modal photo-modal" role="dialog" aria-modal="true" aria-label="${escapeHtml(caption)}">
      <div class="modal-head">
        <h3>${escapeHtml(caption)}</h3>
        <button class="modal-close" aria-label="${tt("str.043")}">×</button>
      </div>
      <div class="photo-modal-body">
        <img class="no-signal-fallback" src="${escapeAttr(url)}" alt="${escapeHtml(caption)}">
      </div>
      <div class="modal-foot">
        <a class="photo-open-link" href="${escapeAttr(url)}" target="_blank" rel="noopener">${tt("str.345")}</a>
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
    alert(t("str.091", { p0: error.message }));
    return;
  }

  const overlay = document.createElement('div');
  overlay.className = 'modal-backdrop';
  overlay.innerHTML = `
    <div class="modal">
      <div class="modal-head">
        <h3>${escapeHtml(event.label)} · ${escapeHtml(event.camera)}</h3>
        <button class="modal-close" aria-label="${tt("str.043")}">×</button>
      </div>
      <div class="modal-body">
        <div class="modal-media">
          ${event.has_snapshot ? `<img class="modal-snapshot" src="/api/events/${encodeURIComponent(event.id)}/snapshot.jpg" alt="">` : `<div class="empty">${tt("str.346")}</div>`}
          ${event.has_snapshot && event.data?.box_norm ? `<img class="modal-snapshot" src="/api/events/${encodeURIComponent(event.id)}/crop.jpg" alt="${tt("str.453")}" title="${tt("str.453")}">` : ''}
          ${event.has_clip ? `<video class="modal-video" controls preload="none" poster="${NO_SIGNAL_URL}" src="/api/events/${encodeURIComponent(event.id)}/clip.mp4"></video>` : ''}
        </div>
        <dl class="details">
          <dt>${tt("str.305")}</dt><dd>${escapeHtml(formatTime(event.start_time))}</dd>
          <dt>${tt("str.303")}</dt><dd>${escapeHtml(formatTime(event.end_time))}</dd>
          <dt>${tt("str.466")}</dt><dd>${escapeHtml(event.sub_label || '—')}</dd>
          <dt>${tt("str.026")}</dt><dd>${escapeHtml(event.recognized_license_plate || '—')}</dd>
          <dt>${tt("str.157")}</dt><dd>${escapeHtml((event.zones || []).join(', ') || '—')}</dd>
          <dt>${tt("str.467")}</dt><dd>${escapeHtml(event.data?.score ?? '—')}</dd>
          ${event.data?.type === 'audio' ? `<dt>${tt("str.468")}</dt><dd>${Math.round(event.data?.rms ?? 0)} / ${escapeHtml((event.data?.dbfs ?? 0).toFixed?.(1) ?? '—')}</dd>` : ''}
          ${event.data?.transcript ? `<dt>${tt("str.146")}</dt><dd class="transcript-text">«${escapeHtml(event.data.transcript)}»</dd>` : ''}
          <dt>${tt("str.469")}</dt><dd>${event.false_positive ? tt("str.191") : tt("str.196")}</dd>
          <dt>${tt("str.067")}</dt><dd>${escapeHtml(JSON.stringify(event.data?.classification || {}))}</dd>
        </dl>
      </div>
      <div class="modal-foot">
        <button id="toggle-false-positive">${event.false_positive ? tt("str.156") : tt("str.111")}</button>
        <span class="field-wrap">
          <input id="classification-input" placeholder="model:value" aria-label="${tt("str.067")}">
          <button type="button" class="field-help" id="classification-help" aria-label="${tt("str.185")}"
                  data-tip="${tt("str.306")}">?</button>
          <span class="help-popover" id="classification-help-popover" hidden>
            ${tt("str.306").split("&#10;").map((line) => `<div>${line}</div>`).join("")}
          </span>
        </span>
        <button id="set-classification">${tt("str.347")}</button>
        <input id="plate-input" placeholder="${tt("str.026")}" value="${escapeHtml(event.recognized_license_plate || '')}" aria-label="${tt("str.026")}">
        <button id="set-plate">${tt("str.348")}</button>
        ${event.has_snapshot ? `<a class="button" href="/api/events/${encodeURIComponent(event.id)}/crop.jpg" download="crop_${encodeURIComponent(event.id)}.jpg">${tt("str.454")}</a>` : ''}
        <button id="delete-event" class="danger">${tt("str.349")}</button>
      </div>
    </div>`;

  const close = () => overlay.remove();
  overlay.addEventListener('click', (e) => { if (e.target === overlay) close(); });
  overlay.querySelector('.modal-close').addEventListener('click', close);
  overlay.querySelector('#delete-event').addEventListener('click', async () => {
    if (!confirm(tt("str.178"))) return;
    try {
      await api(`/api/events/${encodeURIComponent(event.id)}`, { method: 'DELETE' });
      selectedEvents.delete(event.id);
      close();
      loadEvents();
    } catch (error) {
      alert(t("str.099", { p0: error.message }));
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
    } catch (error) { alert(t("str.096", { p0: error.message })); }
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
    } catch (error) { alert(t("str.097", { p0: error.message })); }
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
      alert(t("str.090", { p0: error.message }));
    }
  });

  installNoSignal(overlay);
  document.body.appendChild(overlay);
}

/** Multi-camera simultaneous view: select up to 9 cameras, watch live or a
 *  shared archive period, and download a ZIP of clips for the period. */
async function renderMultiView() {
  const generation = renderGeneration;
  destroyMultiHls();
  app.innerHTML = loadingHtml();

  let cameras = [];
  try {
    cameras = await api('/api/cameras');
  } catch (error) {
    app.innerHTML = errorHtml(error.message, tt("str.136"));
    return;
  }

  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="panel">
      <div class="row" style="justify-content:space-between;align-items:center">
        <h2 style="margin:0">${tt("str.301")} <span class="muted small" id="multi-count">0 / 9</span></h2>
        <div class="row">
          <button id="multi-select-all">${tt("str.350")}</button>
          <button id="multi-clear">${tt("str.351")}</button>
        </div>
      </div>
      <div id="multi-cameras" class="multi-cameras">
        ${cameras.map((camera) => `
          <label class="multi-cam">
            <input type="checkbox" data-multi-cam="${escapeAttr(camera.name)}">
            <span>${escapeHtml(camera.friendly_name || camera.name)}</span>
            ${camera.live_url ? '' : `<span class="badge off">${tt("str.012")}</span>`}
          </label>`).join('')}
      </div>
      <div class="row" style="margin-top:.8rem;align-items:flex-end;flex-wrap:wrap">
        <label class="multi-mode"><input type="radio" name="multi-mode" value="live" checked> Live</label>
        <label class="multi-mode"><input type="radio" name="multi-mode" value="archive"> ${tt("str.186c")}</label>
        <span id="multi-period" style="display:none" class="row">
          <label>${tt("str.305")} <input type="datetime-local" id="multi-from"></label>
          <label>${tt("str.303")} <input type="datetime-local" id="multi-to"></label>
        </span>
        <button id="multi-load">${tt("str.138")}</button>
        <button id="multi-play">▶ ${tt("str.190")}</button>
        <button id="multi-pause">⏸ ${tt("str.190")}</button>
        <button id="multi-reset">↺ ${tt("str.352")}</button>
        <button id="multi-download" class="danger">${tt("str.353")} ZIP</button>
      </div>
      <div id="multi-status" aria-live="polite" class="muted small" style="margin-top:.5rem"></div>
    </section>
    <section id="multi-grid" class="multi-grid"><div class="empty">${tt("str.354")}</div></section>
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
      statusEl.textContent = tt("str.076");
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
    grid.innerHTML = `<div class="empty">${tt("str.354")}</div>`;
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
      alert(tt("str.076"));
      return null;
    }
    if (!list.length) {
      statusEl.textContent = tt("str.020");
      return null;
    }
    return list;
  }

  function periodRange() {
    const from = document.getElementById('multi-from')?.value;
    const to = document.getElementById('multi-to')?.value;
    if (!from || !to) {
      statusEl.textContent = tt("str.179");
      return null;
    }
    const start = new Date(from).getTime() / 1000;
    const end = new Date(to).getTime() / 1000;
    if (!(end > start)) {
      statusEl.textContent = tt("str.069");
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
        <div class="multi-tile-status muted small">${tt("str.192")}</div>`;
      grid.appendChild(tile);

      const video = tile.querySelector('video');
      const tileStatus = tile.querySelector('.multi-tile-status');
      let url;
      if (archive) {
        url = `/api/vod/${encodeURIComponent(name)}/start/${range.start}/end/${range.end}/master.m3u8`;
      } else if (camera?.live_url) {
        url = camera.live_url;
      } else {
        tileStatus.textContent = tt("str.012");
        continue;
      }
      const destroy = attachHls(video, url, {
        lowLatency: !archive,
        config: { manifestLoadingTimeOut: 60000, manifestLoadingMaxRetry: 2 },
        onStatus: (msg) => { tileStatus.textContent = msg; },
      });
      multiHls.push(destroy);
      tileStatus.textContent = archive ? tt("str.186") : 'live';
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
    statusEl.textContent = tt("str.028");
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
      statusEl.textContent = t("str.014", { p0: (blob.size / 1024 / 1024).toFixed(1) });
    } catch (error) {
      statusEl.textContent = t("str.120", { p0: error.message });
      statusEl.style.color = 'var(--err)';
    }
  });
}

let hlsPlayer = null;

async function renderRecordings() {
  const generation = renderGeneration;
  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="row">
      <select id="rec-camera"></select>
      <button id="rec-refresh">${tt("str.355")}</button>
      <span id="rec-status" class="muted"></span>
    </section>
    <section class="panel" id="rec-digest-panel" style="margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">${tt("str.483")}</h3>
      <div class="row" style="flex-wrap:wrap;align-items:center;gap:.5rem">
        <label>${tt("str.480")} <select id="digest-hours"><option value="24">24 ч</option><option value="168">7 дней</option></select></label>
        <button id="digest-preview" type="button">${tt("str.484")}</button>
        <button id="digest-send" type="button">${tt("str.485")}</button>
        <span id="digest-status" class="muted small" aria-live="polite"></span>
      </div>
      <pre id="digest-text" class="config-editor" style="display:none;min-height:6rem"></pre>
    </section>
    <section class="panel" id="rec-zip-panel" style="margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">${tt("str.480")}</h3>
      <div class="row" style="flex-wrap:wrap;align-items:center;gap:.5rem">
        <label>${tt("str.305")} <input id="rec-zip-start" type="datetime-local"></label>
        <label>${tt("str.303")} <input id="rec-zip-end" type="datetime-local"></label>
        <div id="rec-zip-cameras" class="multi-cameras" style="max-height:8rem;overflow:auto"></div>
        <button id="rec-zip-download" type="button">${tt("str.480")}</button>
        <span id="rec-zip-status" class="muted small">${tt("str.481")}</span>
      </div>
    </section>
    <section class="panel" id="rec-purge-panel" style="margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">${tt("str.356")}</h3>
      <div class="row" style="flex-wrap:wrap;align-items:center;gap:.5rem">
        <label>${tt("str.061")} <select id="rec-purge-camera"><option value="">${tt("str.333")}</option></select></label>
        <label>${tt("str.305")} <input id="rec-purge-after" type="date" value="${new Date(Date.now() - 7 * 86400000).toISOString().slice(0, 10)}"></label>
        <label>${tt("str.303")} <input id="rec-purge-before" type="date" value="${new Date(Date.now() + 86400000).toISOString().slice(0, 10)}"></label>
        <button id="rec-purge-count" type="button">${tt("str.431")}</button>
        <button id="rec-purge" class="danger" type="button">${tt("str.432")}</button>
        <span id="rec-purge-status" class="muted small"></span>
      </div>
      <div class="muted small" style="margin-top:.4rem">${tt("str.359")}</div>
    </section>
    <section id="recordings-list"><div class="empty">${tt("str.042")}</div></section>
    <section class="player">
      <h3 id="player-title">${tt("str.360")}</h3>
      <video id="rec-player" controls playsinline poster="${NO_SIGNAL_URL}"></video>
      <div class="row" style="margin-top:.5rem">
        <button id="rec-preview-export" type="button" style="display:none">${tt("str.353")} ${tt("str.361")}</button>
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
      `<div class="empty">${t("str.125", { p0: escapeHtml(error.message) })}</div>`;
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
      purgeStatus.textContent = t("str.085", { p0: r.recordings, p1: (r.bytes / 1024 / 1024 / 1024).toFixed(2) });
    } catch (e) { purgeStatus.textContent = t("str.125", { p0: e.message }); }
  });
  document.getElementById('rec-purge')?.addEventListener('click', async () => {
    const p = purgeRange();
    const camText = p.camera || tt("str.189");
    if (!confirm(t("str.173", { p0: p.after, p1: p.before, p2: camText }))) return;
    try {
      const r = await api('/api/recordings/purge', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(p),
      });
      purgeStatus.textContent = t("str.167", { p0: r.recordings, p1: (r.bytes / 1024 / 1024 / 1024).toFixed(2) });
      loadRecordings();
    } catch (e) { purgeStatus.textContent = t("str.125", { p0: e.message }); }
  });

  // M26.8: Telegram digest preview and send.
  document.getElementById('digest-preview')?.addEventListener('click', async () => {
    const status = document.getElementById('digest-status');
    const box = document.getElementById('digest-text');
    try {
      const r = await api(`/api/telegram/digest?hours=${document.getElementById('digest-hours').value}`);
      box.textContent = r.text;
      box.style.display = 'block';
      status.textContent = '';
    } catch (e) { status.textContent = t("str.125", { p0: e.message }); }
  });
  document.getElementById('digest-send')?.addEventListener('click', async () => {
    const status = document.getElementById('digest-status');
    try {
      await api(`/api/telegram/digest/send?hours=${document.getElementById('digest-hours').value}`, { method: 'POST' });
      status.textContent = tt("str.485");
    } catch (e) { status.textContent = t("str.125", { p0: e.message }); }
  });

  // M26.7: selective ZIP export from the Recordings page.
  document.getElementById('rec-zip-download')?.addEventListener('click', () => {
    const chosen = [...document.querySelectorAll('#rec-zip-cameras input:checked')].map((el) => el.value);
    const status = document.getElementById('rec-zip-status');
    if (!chosen.length || chosen.length > 9) {
      status.textContent = tt("str.481");
      return;
    }
    const startVal = document.getElementById('rec-zip-start').value;
    const endVal = document.getElementById('rec-zip-end').value;
    if (!startVal || !endVal) {
      status.textContent = tt("str.481");
      return;
    }
    const start = Date.parse(startVal) / 1000;
    const end = Date.parse(endVal) / 1000;
    if (!(end > start)) {
      status.textContent = tt("str.481");
      return;
    }
    status.textContent = tt("str.482");
    const q = new URLSearchParams({ cameras: chosen.join(','), start: String(start), end: String(end) });
    const link = document.createElement('a');
    link.href = `/api/vod/download?${q}`;
    link.download = `strazh-${Math.floor(start)}-${Math.floor(end)}.zip`;
    link.click();
    registerTimeout(() => { status.textContent = tt("str.481"); }, 8000);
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
    status.textContent = days.length ? '' : tt("str.044");
    list.innerHTML = days.length
      ? days.map((day) => `
        <div class="day">
          <h3>${escapeHtml(day.day)}</h3>
          <div class="hours">
            ${day.hours.map((hour) => `
              <button class="hour" data-start="${hour.start_time}" data-duration="${hour.duration}">
                ${escapeHtml(hour.hour)}:00 <span class="muted">${t("str.408", { p0: Math.round(hour.duration / 60) })}</span>
              </button>`).join('')}
          </div>
        </div>`).join('')
      : `<div class="empty">${tt("str.044")}</div>`;

    for (const button of list.querySelectorAll('.hour')) {
      button.addEventListener('click', () => {
        playHour(camera, Number(button.dataset.start), Number(button.dataset.duration), button.textContent.trim());
      });
    }
  } catch (error) {
    list.innerHTML = `<div class="empty">${t("str.125", { p0: escapeHtml(error.message) })}</div>`;
  }
}

function playHour(camera, start, duration, label) {
  const video = document.getElementById('rec-player');
  const status = document.getElementById('player-status');
  document.getElementById('player-title').textContent = t("str.045", { p0: label });
  status.textContent = tt("str.027");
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
        status.textContent = t("str.115", { p0: data.type });
      }
    });
  } else {
    video.src = url;
    status.textContent = '';
    video.play().catch(() => {});
  }
}

async function renderCamera(name) {
  const generation = renderGeneration;
  app.innerHTML = loadingHtml(tt("str.036"));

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
    app.innerHTML = errorHtml(error.message, tt("str.136"));
    return;
  }

  if (!camera) {
    if (!isCurrentRender(generation)) return;
    app.innerHTML = `<div class="empty">${tt("str.362")}</div>`;
    return;
  }

  const badges = [
    camera.detect_enabled ? '<span class="badge on">detect</span>' : '<span class="badge">motion</span>',
    camera.record_enabled ? '<span class="badge on">record</span>' : '<span class="badge">no record</span>',
    camera.enabled ? '<span class="badge on">online</span>' : '<span class="badge off">disabled</span>',
  ].join('');

  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="camera-head">
      <div>
        <div class="row" style="align-items:center;gap:.4rem">
          <h2 id="camera-title" style="margin:0">${escapeHtml(camera.friendly_name || camera.name)}</h2>
          <button type="button" id="camera-rename" class="icon-btn" title="${tt("str.132")}" aria-label="${tt("str.132")}">✎</button>
        </div>
        <div class="badges">${badges}</div>
      </div>
      <div class="camera-actions">
        <button type="button" id="camera-frame">${tt("str.334")}</button>
        <button type="button" id="camera-detect">${camera.detect_enabled ? tt("str.108") : tt("str.018")}</button>
        <button type="button" id="camera-power">${camera.enabled ? tt("str.024") : tt("str.015")}</button>
        <button type="button" id="camera-remove" class="danger">${tt("str.168")}</button>
        <a class="muted" href="#/">← ${tt("str.189")}</a>
      </div>
    </section>
    <section class="panel" id="camera-record-panel" style="margin-bottom:1rem">
      <div class="row" style="justify-content:space-between;align-items:center;flex-wrap:wrap;gap:.4rem">
        <div>
          <h3 class="section-title" style="margin:0">${tt("str.325")}</h3>
          <div class="muted small" id="camera-record-status">—</div>
        </div>
        <div class="row">
          <button type="button" id="camera-record-toggle">${camera.record_enabled ? tt("str.107") : tt("str.016")}</button>
          <a class="button" href="#/recordings">${tt("str.363")}</a>
        </div>
      </div>
    </section>
    <div id="camera-action-status" aria-live="polite" class="muted small" style="margin-bottom:.8rem"></div>
    <section class="panel" id="camera-frame-panel" style="display:none;margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">${tt("str.404")}</h3>
      <img id="camera-frame-img" class="camera-preview" alt="${tt("str.059")}">
    </section>
    <section class="camera-layout">
      <div>
        <div class="live-tabs">
          <button data-live="preview" class="active">${tt("str.470")}</button>
          ${camera.live_url ? '<button data-live="live">${tt("str.471")}</button>' : ''}
        </div>
        <img class="camera-preview" data-camera-preview="${escapeHtml(camera.name)}" alt="">
        <video class="camera-live" controls playsinline poster="${NO_SIGNAL_URL}" style="display:none"></video>
      </div>
      <aside class="panel">
        <dl class="details">
          <dt>${tt("str.364")}</dt><dd>${escapeHtml(camera.width)}×${escapeHtml(camera.height)}</dd>
          <dt>${tt("str.472")}</dt><dd>${escapeHtml(camera.fps)}</dd>
          <dt>${tt("str.473")}</dt><dd>${(counters.capture_fps || 0).toFixed(1)}</dd>
          <dt>${tt("str.034")}</dt><dd>${counters.detections || 0}</dd>
          <dt>${tt("str.158")}</dt><dd>${counters.events || 0}</dd>
          <dt>${tt("str.157")}</dt><dd>${escapeHtml((camera.zones || []).join(', ') || '—')}</dd>
        </dl>
        <div class="motion-tuner">
          <div class="row" style="justify-content:space-between;align-items:center">
            <b>${tt("str.474")}</b>
            <span id="motion-status" aria-live="polite" class="muted small"></span>
          </div>
          <label class="tuner-row">${tt("str.475")} <input type="range" id="motion-threshold" min="1" max="255" value="30"><span id="motion-threshold-val">—</span></label>
          <label class="tuner-row">${tt("str.476")} <input type="range" id="motion-area" min="1" max="500" value="10"><span id="motion-area-val">—</span></label>
          <label class="tuner-row">${tt("str.477")} <input type="range" id="motion-height" min="90" max="720" step="30" value="180"><span id="motion-height-val">—</span></label>
          <label class="tuner-row">${tt("str.478")} <input type="range" id="motion-alpha" min="0.01" max="1" step="0.01" value="0.05"><span id="motion-alpha-val">—</span></label>
          <div class="row" style="margin-top:.4rem">
            <button id="motion-save">${tt("str.302")}</button>
            <button id="motion-reset">${tt("str.365")}</button>
          </div>
          <div class="muted small" style="margin-top:.5rem">${tt("str.366")}</div>
          <div class="mask-editor">
            <img id="mask-preview" src="/api/${encodeURIComponent(camera.name)}/latest.jpg" alt="">
            <svg id="mask-overlay" viewBox="0 0 100 100" preserveAspectRatio="none"></svg>
          </div>
          <div class="row" style="margin-top:.3rem">
            <button id="mask-add">${tt("str.367")}</button>
            <button id="mask-undo">${tt("str.368")}</button>
            <button id="mask-clear" class="danger">${tt("str.369")}</button>
          </div>
        </div>
        <div class="row" style="margin-top:1rem">
          <a class="button" href="#/events">${tt("str.370")}</a>
          <a class="button" href="#/recordings">${tt("str.363")}</a>
          <button class="camera-log" data-camera="${escapeHtml(camera.name)}">${tt("str.371")}</button>
        </div>
      </aside>
    </section>
    <h3 class="section-title">${tt("str.372")}</h3>
    <section id="camera-events" class="events-grid events-grid-tall">
      ${events.length ? events.map((event) => eventCard(event, 'tall')).join('') : `<div class="empty">${tt("str.104")}</div>`}
    </section>
    <section class="row" style="margin-top:1rem">
      <button id="camera-events-prev">← ${tt("str.317")}</button>
      <span id="camera-events-page" class="muted"></span>
      <button id="camera-events-next">${tt("str.318")} →</button>
    </section>
    <div id="bulk-bar" class="bulk-bar" style="display:none">
      <span id="bulk-count" aria-live="polite"></span>
      <input id="bulk-class-key" placeholder="${tt("str.455")}" style="width:8rem" aria-label="${tt("str.455")}">
      <input id="bulk-class-value" placeholder="${tt("str.456")}" style="width:8rem" aria-label="${tt("str.456")}">
      <button id="bulk-classify">${tt("str.457")}</button>
      <button id="bulk-false">${tt("str.319")}</button>
      <button id="bulk-delete" class="danger">${tt("str.168")} ${tt("str.320")}</button>
      <button id="bulk-clear">${tt("str.321")}</button>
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
    actionStatus.textContent = tt("str.049");
    img.onload = () => { actionStatus.textContent = tt("str.058"); };
    img.onerror = () => {
      useNoSignal(img);
      actionStatus.textContent = tt("str.094");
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
    input.setAttribute('aria-label', tt("str.081"));
    title.replaceWith(input);
    input.focus();
    input.select();
    const commit = async () => {
      const value = input.value.trim();
      if (!value || value.length > 128) {
        actionStatus.textContent = tt("str.080");
        return;
      }
      if (value !== (camera.friendly_name || camera.name)) {
        try {
          await renameCamera(camera.name, value);
          actionStatus.textContent = tt("str.083");
        } catch (error) {
          actionStatus.textContent = t("str.126", { p0: error.message });
        }
      }
      renderCamera(name);
    };
    let committed = false;
    const commitOnce = async () => {
      if (committed) return;
      committed = true;
      await commit();
    };
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') { event.preventDefault(); commitOnce(); }
      if (event.key === 'Escape') { committed = true; renderCamera(name); }
    });
    input.addEventListener('blur', commitOnce, { once: true });
  });

  // Power / record / detect / delete camera from its own page.
  document.getElementById('camera-detect')?.addEventListener('click', async () => {
    const nextDetect = !camera.detect_enabled;
    try {
      await setCameraDetection(camera.name, nextDetect);
      actionStatus.textContent = nextDetect
        ? tt("str.144")
        : tt("str.145");
      renderCamera(name);
    } catch (error) {
      actionStatus.textContent = t("str.126", { p0: error.message });
    }
  });
  document.getElementById('camera-record-toggle')?.addEventListener('click', async () => {
    const nextRecord = !camera.record_enabled;
    try {
      await setCameraRecording(camera.name, nextRecord);
      actionStatus.textContent = nextRecord
        ? tt("str.046")
        : tt("str.048");
      renderCamera(name);
    } catch (error) {
      actionStatus.textContent = t("str.126", { p0: error.message });
    }
  });
  document.getElementById('camera-power')?.addEventListener('click', async () => {
    const nextEnabled = !camera.enabled;
    if (!confirm(nextEnabled
      ? t("str.017", { p0: camera.friendly_name || camera.name })
      : t("str.025", { p0: camera.friendly_name || camera.name }))) return;
    try {
      await setCameraEnabled(camera.name, nextEnabled);
      actionStatus.textContent = nextEnabled
        ? tt("str.064")
        : tt("str.065");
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
      actionStatus.textContent = t("str.126", { p0: error.message });
    }
  });
  document.getElementById('camera-remove')?.addEventListener('click', async () => {
    if (!confirm(t("str.174", { p0: camera.friendly_name || camera.name }))) return;
    try {
      await deleteCamera(camera.name);
      location.hash = '#/';
    } catch (error) {
      actionStatus.textContent = t("str.126", { p0: error.message });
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
  document.getElementById('camera-events-page').textContent = t("str.163", { p0: eventsPage + 1 });
  document.getElementById('camera-events-prev').addEventListener('click', () => {
    if (eventsPage > 0) { eventsPage -= 1; renderCamera(name); }
  });
  document.getElementById('camera-events-next').addEventListener('click', () => {
    eventsPage += 1; renderCamera(name);
  });
  document.getElementById('bulk-classify')?.addEventListener('click', async () => {
    const key = document.getElementById('bulk-class-key').value.trim();
    const value = document.getElementById('bulk-class-value').value.trim();
    if (!key || !value) return;
    try {
      await api('/api/events/bulk/classify', {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ids: [...selectedEvents], key, value }),
      });
      loadEvents();
    } catch (error) { alert(t("str.126", { p0: error.message })); }
  });
  document.getElementById('bulk-false').addEventListener('click', () => bulkAction('false_positive'));
  document.getElementById('bulk-delete').addEventListener('click', () => bulkAction('delete'));
  document.getElementById('bulk-clear').addEventListener('click', () => { selectedEvents.clear(); renderCamera(name); });

  {
    const el = document.getElementById('camera-record-status');
    if (el) {
      if (!camera.record_enabled) el.textContent = tt("str.047");
      else if (camera.last_segment_age_seconds == null) el.textContent = tt("str.149");
      else if (camera.last_segment_age_seconds > 120) el.textContent = t("str.102", { p0: Math.floor(camera.last_segment_age_seconds / 60) });
      else el.textContent = t("str.150", { p0: Math.floor(camera.last_segment_age_seconds) });
    }
  }
  setupMotionTuner(name);
  updateCameraPreview();
  refreshTimer = registerInterval(updateCameraPreview, 2000);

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
        refreshTimer = registerInterval(updateCameraPreview, 2000);
      }
    });
  }
}

/** Interactive motion tuner: scalar sliders + polygon mask editor. */
async function setupMotionTuner(name) {
  const generation = renderGeneration;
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
      cfg.overridden ? tt("str.203") : tt("str.194");
  } catch (error) {
    document.getElementById('motion-status').textContent = tt("str.195");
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
      document.getElementById('motion-status').textContent = tt("str.205");
    } catch (error) {
      alert(t("str.098", { p0: error.message }));
    }
  });

  document.getElementById('motion-reset').addEventListener('click', async () => {
    try {
      await api(`/api/cameras/${encodeURIComponent(name)}/motion`, { method: 'DELETE' });
      setupMotionTuner(name);
    } catch (error) {
      alert(t("str.095", { p0: error.message }));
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
  const fmtMb = (v) => v == null ? '—' : t("str.004", { p0: Math.round(v) });
  const fmtGb = (v) => v == null ? '—' : t("str.005", { p0: Number(v).toFixed(1) });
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
        ? t("str.000", { p0: ((c.ram_mb / sys.ram_total_mb) * 100).toFixed(1) })
        : '';
      const cls = c.name === 'strazh' || c.name === 'frigate' ? ' class="highlight"' : '';
      return `<tr${cls}>
        <td>${escapeHtml(c.name)}</td>
        <td>${fmtPct(c.cpu_percent)}</td>
        <td>${fmtMb(c.ram_mb)}</td>
        <td class="muted small">${share}</td>
      </tr>`;
    }).join('') : `<tr><td colspan="4" class="muted">${tt("str.373")}</td></tr>`;
  return `
    <h3 class="section-title">${tt("str.147")}</h3>
    <div class="metrics-grid">
      <div class="metric"><span class="metric-label">CPU</span><strong>${fmtPct(sys.cpu_percent)}</strong>${sparkline('cpu', '#4ea1ff')}<span class="muted small">${tt("str.322")}</span></div>
      <div class="metric"><span class="metric-label">RAM</span><strong>${fmtPct(sys.ram_used_percent)}</strong>${sparkline('ram', '#7ad880')}<span class="muted small">${fmtMb(sys.ram_total_mb != null && sys.ram_available_mb != null ? sys.ram_total_mb - sys.ram_available_mb : null)} / ${fmtMb(sys.ram_total_mb)}</span></div>
      <div class="metric"><span class="metric-label">${tt("str.186c")}</span><strong>${fmtPct(sys.disk_used_percent)}</strong>${sparkline('disk', '#f0a35e')}<span class="muted small">${t("str.426", { p0: fmtGb(sys.disk_free_gb), p1: fmtGb(sys.disk_total_gb) })}</span></div>
      <div class="metric"><span class="metric-label">${tt("str.374")}</span><strong>${escapeHtml(sys.disk_path || '—')}</strong><span class="muted small">${tt("str.375")}</span></div>
    </div>
    ${sys.archive_days_left != null ? `<div class="muted small" style="margin-top:.5rem;color:${sys.archive_days_left < 2 ? 'var(--err)' : 'var(--muted)'}">
      ${t("str.435", {
        p0: Math.floor(sys.archive_days_left),
        p1: Number(sys.archive_gib_per_day || 0).toFixed(1),
        p2: sys.archive_cameras_counted ?? 0,
        p3: sys.archive_days_counted ?? 0,
      })}
    </div>` : ''}
    <h4 class="section-title">${tt("str.376")}</h4>
    <div class="table-wrap"><table class="container-metrics">
      <thead><tr><th>${tt("str.377")}</th><th>CPU</th><th>RAM</th><th>${tt("str.378")}</th></tr></thead>
      <tbody>${containerRows}</tbody>
    </table></div>
    <p class="muted small">${tt("str.379")}</p>`;
}

async function renderSystem() {
  const generation = renderGeneration;
  app.innerHTML = loadingHtml();

  let stats;
  let version;
  let recSettings;
  let retention;
  let retentionCameras;
  let cameraNames = {};
  let camState = { record_disabled: [] };
  let sessionRole = 'admin';
  try {
    [stats, version, recSettings, retention, retentionCameras, cameraNames, camState, sessionRole] = await Promise.all([
      api('/api/stats'), api('/api/version'), api('/api/settings/record-cameras'),
      api('/api/settings/retention'), api('/api/settings/retention/cameras'),
      getCameraNames(), getCameraState(),
      fetch('/api/auth/session', { credentials: 'same-origin' }).then((r) => r.json()).then((d) => d.role || 'admin'),
    ]);
  } catch (error) {
    app.innerHTML = errorHtml(error.message, tt("str.136"));
    return;
  }

  const friendlyByCode = cameraNames;
  const cameraLabel = (name) => {
    const friendly = friendlyByCode[name];
    return friendly && friendly !== name ? `${friendly} (${name})` : name;
  };
  const isAdmin = sessionRole === 'admin';
  userRole = sessionRole;
  const adminAttr = isAdmin ? '' : ' data-admin="1" style="display:none"';
  const cameras = stats.cameras || {};
  const sortColumns = [
    { key: 'name', label: tt("str.061") },
    { key: 'capture_fps', label: 'fps' },
    { key: 'frames', label: tt("str.060") },
    { key: 'detections', label: tt("str.034") },
    { key: 'tracks', label: tt("str.165") },
    { key: 'events', label: tt("str.158") },
    { key: 'snapshots', label: tt("str.155") },
    { key: 'read_wait_ms', label: 'Read wait' },
    { key: 'pool_available', label: tt("str.304") },
    { key: 'frame_age', label: tt("str.057") },
    { key: 'skipped', label: 'Skip' },
    { key: 'decode_ms', label: 'Decode' },
    { key: 'queue', label: 'Queue' },
    { key: 'drops', label: 'Drops' },
    { key: 'health', label: tt("str.051") },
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
        <td>${(counters.read_wait_ms || 0).toFixed(1)} ${tt("str.409")}</td>
        <td>${counters.pool_available ?? '—'}/${counters.pool_capacity ?? '—'}</td>
        <td>${counters.last_frame_time ? t("str.001", { p0: Math.max(0, Math.floor(Date.now() / 1000 - counters.last_frame_time)) }) : '—'}</td>
        <td>${counters.skipped || 0}</td>
        <td>${(counters.decode_ms || 0).toFixed(0)} ${tt("str.409")}</td>
        <td>${counters.queue ?? 0}</td>
        <td>${counters.drops || 0}</td>
        <td>
          ${(() => {
            const age = counters.last_frame_time ? Date.now() / 1000 - counters.last_frame_time : 9999;
            const label = age > 120 ? tt("str.198") : age > 30 ? tt("str.188") : tt("str.200");
            const cls = age > 120 ? 'off' : age > 30 ? '' : 'on';
            return `<span class="badge ${cls}">${label}</span> <button type="button" class="icon-btn" data-restart-cam="${escapeAttr(name)}" title="${tt("str.131")}">↻</button>`;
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

  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="summary">
      <div><strong>v${escapeHtml(version.version)}</strong><span>${escapeHtml(version.service)}</span></div>
      <div><strong>${Math.floor((stats.uptime_seconds || 0) / 3600)} ${tt("str.405")}</strong><span>uptime</span></div>
      <div><strong>${Object.keys(cameras).length}</strong><span>${tt("str.323")}</span></div>
      <div><strong><a href="/api/config">config</a></strong><span>YAML (basic auth)</span></div>
    </section>
    ${(!cameraNames || Object.keys(cameraNames).length === 0) ? `
    <section class="panel" id="setup-wizard" data-settings-tab-body="overview">
      <h3 class="section-title">${tt("str.410")}</h3>
      <div class="muted small" id="wizard-status" aria-live="polite">${tt("str.411")}</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <input id="wiz-name" placeholder="${tt("str.068")}" style="width:8rem">
        <input id="wiz-friendly" placeholder="${tt("str.078")}">
        <input id="wiz-input" placeholder="${tt("str.013")}" style="flex:1;min-width:16rem">
        <button id="wiz-add" type="button">${tt("str.385")}</button>
      </div>
      <div id="wiz-frame-row" class="row" style="margin-top:.6rem;display:none;align-items:center">
        <button id="wiz-test-frame" type="button">${tt("str.380")}</button>
        <img id="wiz-frame-img" class="thumb" style="width:240px;display:none" alt="${tt("str.059")}">
        <span id="wiz-frame-status" class="muted small"></span>
      </div>
    </section>` : ''}
    <div class="row settings-tabs" id="system-tabs" style="margin:.8rem 0;gap:.4rem;flex-wrap:wrap">
      <button type="button" class="settings-tab active" data-settings-tab="overview">${tt("str.324")}</button>
      <button type="button" class="settings-tab" data-settings-tab="recording">${tt("str.325")}</button>
      <button type="button" class="settings-tab" data-settings-tab="retention">${tt("str.186c")}</button>
      <button type="button" class="settings-tab" data-settings-tab="users"${adminAttr}>${tt("str.326")}</button>
      <button type="button" class="settings-tab" data-settings-tab="api"${adminAttr}>${tt("str.327")}</button>
    </div>
    <section class="panel" id="host-resources" data-settings-tab-body="overview">
      ${hostResourcesHtml(stats)}
    </section>
    <section class="panel" id="health-chart" data-settings-tab-body="overview">
      <h3 class="section-title">${tt("str.488")}</h3>
      <div id="health-chart-body" class="muted small">…</div>
    </section>
    <section class="panel"${adminAttr}>
      <h3 class="section-title">${tt("str.381")}</h3>
      <div class="muted small" id="restart-status">${tt("str.382")}</div>
      <div class="row" style="margin-top:.6rem">
        <button id="strazh-restart" class="danger">${tt("str.383")}</button>
      </div>
    </section>
    <section class="panel" id="auth-panel" data-settings-tab-body="users" style="display:none">
      <h3 class="section-title">${tt("str.328")}</h3>
      <div class="muted small" id="auth-status" aria-live="polite">${tt("str.386")}</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <input id="pwd-old" type="password" placeholder="${tt("str.164")}" autocomplete="current-password">
        <input id="pwd-new" type="password" placeholder="${tt("str.106")}" autocomplete="new-password">
        <button id="pwd-save" type="button">${tt("str.387")}</button>
      </div>
      <div id="users-list" style="margin-top:.8rem"></div>
      <div class="row" style="margin-top:.5rem;flex-wrap:wrap;align-items:center">
        <input id="user-new-name" placeholder="${tt("str.074")}">
        <input id="user-new-pass" type="password" placeholder="${tt("str.127")}">
        <select id="user-new-role"><option value="viewer">viewer</option><option value="admin">admin</option></select>
        <button id="user-add" type="button">${tt("str.388")}</button>
      </div>
      <div class="muted small" style="margin-top:.6rem">${tt("str.389")}</div>
      <div id="auth-log" class="muted small" style="margin-top:.3rem"></div>
    </section>
    <section class="panel" data-settings-tab-body="recording">
      <h3 class="section-title">${tt("system.recording")}</h3>
      <div class="muted small" id="record-settings-status" aria-live="polite">
        ${t("str.412", { p0: escapeHtml(recSettings.source), p1: recSettings.cameras.length, p2: recSettings.all.length })}
      </div>
      <div class="multi-cameras" style="margin-top:.6rem">
        ${recSettings.all.map((name) => {
          const active = recSettings.cameras.includes(name) && !(camState.record_disabled || []).includes(name);
          return `<label class="multi-cam">
            <input type="checkbox" data-record-cam="${escapeAttr(name)}" ${active ? 'checked' : ''}>
            <span title="${escapeAttr(name)}">${escapeHtml(cameraLabel(name))} ${active ? `<span class="badge on">${tt("str.193")}</span>` : `<span class="badge off">${tt("str.197")}</span>`}</span>
          </label>`;
        }).join('')}
      </div>
      <div class="row" style="margin-top:.7rem">
        <button id="record-save">${tt("str.350")}</button>
        <button id="record-all">${tt("str.350")}</button>
        <button id="record-none">${tt("str.351")}</button>
      </div>
      <div class="muted small" style="margin-top:.4rem">
        ${tt("str.427")}
      </div>
    </section>
    <section class="panel" data-settings-tab-body="retention">
      <h3 class="section-title">${tt("system.retention")}</h3>
      <div class="row" style="align-items:center;flex-wrap:wrap">
        <label>${tt("str.390")} <input type="number" id="retention-days" min="1" max="365" value="${retention.days}" style="width:5rem"></label>
        <button id="retention-save">${tt("str.302")}</button>
        <span class="muted small" id="retention-status" aria-live="polite">${t("str.413", { p0: escapeHtml(retention.source) })}</span>
      </div>
      <div class="muted small" style="margin-top:.5rem" id="retention-estimate">
        ${retention.estimated_bytes_per_day != null
          ? t("str.113", {
              per_day: (retention.estimated_bytes_per_day / 1024 / 1024 / 1024).toFixed(1),
              total: (retention.estimated_bytes_per_day * retention.days / 1024 / 1024 / 1024).toFixed(1),
              cameras: retention.cameras.length || t("str.190"),
              days: retention.days,
            })
          : tt("str.114")}
      </div>
      <div class="muted small" style="margin-top:.8rem">${tt("str.428")}</div>
      <div class="multi-cameras" style="margin-top:.4rem" id="retention-cameras-list">
        ${retentionCamerasList.map((name) => `
          <label class="multi-cam" style="gap:.3rem">
            <span title="${escapeAttr(name)}">${escapeHtml(cameraLabel(name))}</span>
            <input type="number" min="1" max="365" placeholder="${retentionCameras.default_days}" data-ret-cam="${escapeAttr(name)}" value="${retentionCameras.days[name] || ''}" style="width:4rem">
          </label>`).join('') || `<span class="muted small">${tt("str.307")}</span>`}
      </div>
      <div class="muted small" style="margin-top:.4rem">
        ${tt("str.433")}
      </div>
      <div class="row" style="margin-top:.6rem">
        <button id="retention-cam-save">${tt("str.391")}</button>
      </div>
    </section>
    <section class="panel" id="classes-panel" data-settings-tab-body="api" style="display:none">
      <h3 class="section-title">${tt("str.458")}</h3>
      <div class="muted small" id="classes-status" aria-live="polite">${tt("str.459")}</div>
      <textarea id="classes-editor" class="config-editor" spellcheck="false" style="min-height:8rem" aria-label="${tt("str.458")}"></textarea>
      <div class="row" style="margin-top:.6rem">
        <button id="classes-load" type="button">${tt("str.395")}</button>
        <button id="classes-save" type="button">${tt("str.302")}</button>
      </div>
    </section>
    <section class="panel" id="webhooks-panel" data-settings-tab-body="api" style="display:none">
      <h3 class="section-title">${tt("str.436")}</h3>
      <div class="muted small" id="webhooks-status" aria-live="polite">${tt("str.437")}</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <label class="multi-cam"><input id="wh-enabled" type="checkbox"> ${tt("str.438")}</label>
        <input id="wh-url" type="url" placeholder="https://example.com/hook" style="flex:1;min-width:16rem" aria-label="${tt("str.439")}">
        <input id="wh-secret" type="password" placeholder="${tt("str.440")}" style="width:10rem" aria-label="${tt("str.440")}">
      </div>
      <div class="row" style="margin-top:.5rem;flex-wrap:wrap;align-items:center">
        <input id="wh-labels" placeholder="${tt("str.441")}" style="flex:1;min-width:14rem" aria-label="${tt("str.441")}">
        <label class="multi-cam"><input id="wh-started-only" type="checkbox"> ${tt("str.442")}</label>
        <input id="wh-timeout" type="number" min="1" max="30" value="5" style="width:4rem" title="timeout_secs">
        <button id="wh-save" type="button">${tt("str.302")}</button>
      </div>
    </section>
    <section class="panel" id="camera-add-panel" data-settings-tab-body="api" style="display:none">
      <h3 class="section-title">${tt("str.385")}</h3>
      <div class="muted small" id="camera-add-status">${tt("str.463")}</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <input id="cam-new-name" placeholder="${tt("str.068")}" style="width:9rem">
        <input id="cam-new-friendly" placeholder="${tt("str.078")}">
        <input id="cam-new-input" placeholder="${tt("str.013")}" style="flex:1;min-width:16rem">
        <input id="cam-new-fps" type="number" min="1" max="30" value="5" style="width:4rem" title="fps">
        <label class="multi-cam"><input id="cam-new-detect" type="checkbox"> detect</label>
        <label class="multi-cam"><input id="cam-new-record" type="checkbox" checked> record</label>
        <button id="cam-new-add" type="button">${tt("str.385")}</button>
      </div>
    </section>
    <section class="panel" data-settings-tab-body="api">
      <h3 class="section-title">${tt("str.392")}</h3>
      <div class="muted small" id="settings-io-status" aria-live="polite">${tt("str.414")}</div>
      <div class="row" style="margin-top:.6rem;flex-wrap:wrap;align-items:center">
        <button id="settings-export" type="button">${tt("str.353")} JSON</button>
        <input id="settings-import-file" type="file" accept="application/json,.json">
        <button id="settings-import" type="button">${tt("str.393")} JSON</button>
      </div>
    </section>
    <section class="panel" data-settings-tab-body="api">
      <h3 class="section-title">${tt("str.394")}</h3>
      <div class="muted small" id="config-editor-status">
        ${tt("str.415")}
      </div>
      <textarea id="config-editor" class="config-editor" spellcheck="false"
                aria-label="${tt("str.070")}" placeholder="${tt("str.077")}"></textarea>
      <div class="row" style="margin-top:.6rem">
        <button id="config-load">${tt("str.395")}</button>
        <button id="config-save" class="danger">${tt("str.302")}</button>
        <a class="button" href="/api/config" target="_blank" rel="noopener">${tt("str.396")}</a>
        <a class="button" id="config-export" href="/api/config/export" download="strazh-config.yaml">${tt("str.479")}</a>
      </div>
    </section>
    <section class="panel" data-settings-tab-body="overview">
      <h3 class="section-title">${tt("nav.dashboard")}</h3>
      <div class="table-scroll">
        <div class="table-wrap"><table class="table">
          <thead><tr id="system-cameras-head">${tableHeaders()}</tr></thead>
          <tbody id="system-cameras-body">${renderTableRows() || `<tr><td colspan="15" class="muted">${tt("common.no_data")}</td></tr>`}</tbody>
        </table></div>
      </div>
    </section>
    <p class="muted small">
      API: <a href="/api/version">version</a> ·
      <a href="/api/stats">stats</a> ·
      <a href="/api/events">events</a> ·
      <a href="/api/cameras">cameras</a>
    </p>
  `;

  // M26.10: 24-hour camera health chart from /api/health/history.
  api('/api/health/history').then((data) => {
    const box = document.getElementById('health-chart-body');
    if (!box) return;
    const byCam = data.events_by_camera || {};
    const names = Object.keys(byCam).sort();
    if (!names.length) { box.textContent = tt("common.no_data"); return; }
    const rows = names.map((cam) => {
      const hours = byCam[cam] || {};
      const vals = Array.from({ length: 24 }, (_, i) => Number(hours[String(i)] || 0));
      const max = Math.max(1, ...vals);
      const bars = vals.map((v) => `<span title="${v}" style="display:inline-block;width:4px;height:${Math.max(2, Math.round(v / max * 28))}px;background:var(--accent,#4ea1ff);margin-right:2px;vertical-align:bottom"></span>`).join('');
      return `<div class="row" style="gap:.5rem;align-items:center"><span style="width:11rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${escapeHtml(cameraLabel(cam))}</span><span>${bars}</span><span class="muted small">${vals.reduce((a, b) => a + b, 0)}</span></div>`;
    }).join('');
    box.innerHTML = rows;
  }).catch(() => { /* non-fatal */ });

  document.getElementById('system-cameras-head')?.addEventListener('click', (event) => {
    const btn = event.target.closest('[data-sort]');
    if (!btn) return;
    const key = btn.dataset.sort;
    if (sortKey === key) sortAsc = !sortAsc;
    else { sortKey = key; sortAsc = true; }
    document.getElementById('system-cameras-head').innerHTML = tableHeaders();
    document.getElementById('system-cameras-body').innerHTML =
      renderTableRows() || `<tr><td colspan="10" class="muted">${tt("common.no_data")}</td></tr>`;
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
      status.textContent = t("str.063", { p0: wizCamera });
      document.getElementById('wiz-frame-row').style.display = 'flex';
    } catch (e) { status.textContent = t("str.125", { p0: e.message }); }
  });
  document.getElementById('wiz-test-frame')?.addEventListener('click', () => {
    if (!wizCamera) return;
    const img = document.getElementById('wiz-frame-img');
    const st = document.getElementById('wiz-frame-status');
    st.textContent = tt("str.049");
    img.style.display = 'none';
    setCameraImage(img, `/api/cameras/${encodeURIComponent(wizCamera)}/frame?t=${Date.now()}`);
    img.onload = () => { img.style.display = 'block'; st.textContent = tt("str.058"); };
  });

  // M23.1: unified settings tabs.
  document.getElementById('system-cameras-body')?.addEventListener('click', async (event) => {
    const btn = event.target.closest('[data-restart-cam]');
    if (!btn) return;
    const cam = btn.dataset.restartCam;
    try {
      await api(`/api/cameras/${encodeURIComponent(cam)}/restart`, { method: 'POST' });
      btn.title = tt("str.050");
      registerTimeout(() => renderSystem(), 3000);
    } catch (e) { alert(t("str.093", { p0: e.message })); }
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
            <button type="button" class="icon-btn danger" data-del-user="${escapeAttr(u.username)}" title="${tt("str.168")}">×</button>
          </div>`).join('') || `<span class="muted small">${tt("str.416")}</span>`;
        const log = await api('/api/auth/log');
        document.getElementById('auth-log').innerHTML = (log.entries || []).slice(0, 10)
          .map((e) => `<div>${formatTime(e.ts)} · ${escapeHtml(e.username)} · ${escapeHtml(e.event)}${e.detail ? ` (${escapeHtml(e.detail)})` : ''}</div>`).join('') || '—';
      } catch (e) { authStatus.textContent = t("str.125", { p0: e.message }); }
    };
    await renderUsers();
    document.getElementById('pwd-save')?.addEventListener('click', async () => {
      try {
        await api('/api/auth/password', {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ old_password: document.getElementById('pwd-old').value, new_password: document.getElementById('pwd-new').value }),
        });
        authStatus.textContent = tt("str.128");
        document.getElementById('pwd-old').value = '';
        document.getElementById('pwd-new').value = '';
      } catch (e) { authStatus.textContent = t("str.121", { p0: e.message }); }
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
        authStatus.textContent = tt("str.139");
        document.getElementById('user-new-name').value = '';
        document.getElementById('user-new-pass').value = '';
        await renderUsers();
      } catch (e) { authStatus.textContent = t("str.125", { p0: e.message }); }
    });
    document.getElementById('users-list')?.addEventListener('click', async (event) => {
      const btn = event.target.closest('[data-del-user]');
      if (!btn || !confirm(t("str.177", { p0: btn.dataset.delUser }))) return;
      try {
        await api(`/api/auth/users/${encodeURIComponent(btn.dataset.delUser)}`, { method: 'DELETE' });
        await renderUsers();
      } catch (e) { authStatus.textContent = t("str.125", { p0: e.message }); }
    });
  }

  // Settings export / import (M19.5).
  // M22.1: classification dictionary (JSON map key -> [values]).
  const loadClasses = async () => {
    try {
      const res = await api('/api/classes');
      document.getElementById('classes-editor').value = JSON.stringify(res.classes || {}, null, 2);
    } catch (_) { /* optional */ }
  };
  document.getElementById('classes-load')?.addEventListener('click', loadClasses);
  document.getElementById('classes-save')?.addEventListener('click', async () => {
    const status = document.getElementById('classes-status');
    try {
      const classes = JSON.parse(document.getElementById('classes-editor').value);
      await api('/api/classes', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ classes }) });
      status.textContent = tt("str.460");
    } catch (e) { status.textContent = t("str.126", { p0: e.message }); }
  });

  // M22.5: webhooks settings (read, edit, hot-apply without restart).
  (async () => {
    try {
      const w = await api('/api/settings/webhooks');
      document.getElementById('wh-enabled').checked = !!w.enabled;
      document.getElementById('wh-url').value = w.url || '';
      document.getElementById('wh-secret').value = w.secret || '';
      document.getElementById('wh-labels').value = (w.labels || []).join(', ');
      document.getElementById('wh-started-only').checked = !!w.started_only;
      document.getElementById('wh-timeout').value = w.timeout_secs || 5;
      document.getElementById('webhooks-status').textContent = w.enabled ? tt("str.443") : tt("str.444");
    } catch (_) { /* optional endpoint */ }
  })();
  document.getElementById('wh-save')?.addEventListener('click', async () => {
    const status = document.getElementById('webhooks-status');
    try {
      await api('/api/settings/webhooks', {
        method: 'PUT',
        body: JSON.stringify({
          enabled: document.getElementById('wh-enabled').checked,
          url: document.getElementById('wh-url').value.trim(),
          secret: document.getElementById('wh-secret').value,
          labels: document.getElementById('wh-labels').value.split(',').map((x) => x.trim()).filter(Boolean),
          started_only: document.getElementById('wh-started-only').checked,
          timeout_secs: Number(document.getElementById('wh-timeout').value) || 5,
        }),
      });
      status.textContent = tt("str.445");
    } catch (e) { status.textContent = t("str.126", { p0: e.message }); }
  });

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
      status.textContent = tt("str.086");
    } catch (e) { status.textContent = t("str.124", { p0: e.message }); }
  });
  document.getElementById('settings-import')?.addEventListener('click', async () => {
    const status = document.getElementById('settings-io-status');
    const file = document.getElementById('settings-import-file')?.files?.[0];
    if (!file) { status.textContent = tt("str.019"); return; }
    if (!confirm(tt("str.055"))) return;
    try {
      const data = JSON.parse(await file.text());
      const res = await api('/api/settings/import', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(data),
      });
      status.textContent = t("str.054", { p0: res.imported });
    } catch (e) { status.textContent = t("str.118", { p0: e.message }); }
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
        status.textContent = t("str.062", { p0: res.camera, p1: res.config_version });
        for (const id of ['cam-new-name', 'cam-new-friendly', 'cam-new-input']) document.getElementById(id).value = '';
      } catch (error) { status.textContent = t("str.126", { p0: error.message }); }
    });
  }

  // Self-restart (requires STRAZH_RESTART_SOCK on the server).
  document.getElementById('strazh-restart')?.addEventListener('click', async () => {
    if (!confirm(tt("str.130"))) return;
    const btn = document.getElementById('strazh-restart');
    const status = document.getElementById('restart-status');
    btn.disabled = true;
    status.textContent = tt("str.112");
    try {
      await api('/api/system/restart', { method: 'POST' });
      status.textContent = tt("str.153");
      // Poll until the API comes back, then reload the page.
      for (let i = 0; i < 30; i++) {
        await new Promise((r) => setTimeout(r, 2000));
        try {
          await api('/api/version');
          location.reload();
          return;
        } catch { /* still restarting */ }
      }
      status.textContent = tt("str.129");
      btn.disabled = false;
    } catch (error) {
      status.textContent = t("str.119", { p0: error.message });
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
      recordStatus.textContent = t("str.159", { p0: result.cameras.length, p1: result.all.length, p2: result.source });
      const recordOn = new Set(selected);
      for (const input of document.querySelectorAll('[data-record-cam]')) {
        const active = recordOn.has(input.dataset.recordCam);
        const badge = input.parentElement.querySelector('.badge');
        if (badge) {
          badge.className = active ? 'badge on' : 'badge off';
          badge.textContent = active ? tt("str.193") : tt("str.197");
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
          </label>`).join('') || `<span class="muted small">${tt("str.307")}</span>`;
      }
    } catch (error) {
      recordStatus.textContent = t("str.123", { p0: error.message });
    }
  });
  document.getElementById('record-all').addEventListener('click', () => setAllRecords(true));
  document.getElementById('record-none').addEventListener('click', () => setAllRecords(false));
  for (const input of document.querySelectorAll('[data-record-cam]')) {
  }

  document.getElementById('retention-save').addEventListener('click', async () => {
    const days = Number(document.getElementById('retention-days').value);
    if (!days || days < 1 || days > 365) { alert(tt("str.035")); return; }
    try {
      const result = await api('/api/settings/retention', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ days }),
      });
      document.getElementById('retention-status').textContent = t("str.160", { p0: result.days, p1: result.source });
      const est = retention.estimated_bytes_per_day;
      if (est != null) {
        document.getElementById('retention-estimate').textContent =
          `Оценка ${tt("str.186")}а: ~${(est / 1024 / 1024 / 1024).toFixed(1)} ГБ/день; при ${result.days} днях ~${(est * result.days / 1024 / 1024 / 1024).toFixed(1)} ГБ`;
      }
    } catch (error) {
      document.getElementById('retention-status').textContent = t("str.126", { p0: error.message });
    }
  });

  document.getElementById('retention-cam-save').addEventListener('click', async () => {
    const days = {};
    for (const input of document.querySelectorAll('[data-ret-cam]')) {
      const value = input.value.trim();
      if (!value) continue;
      const n = Number(value);
      if (!n || n < 1 || n > 365) { alert(t("str.100", { p0: input.dataset.retCam })); return; }
      days[input.dataset.retCam] = n;
    }
    try {
      const result = await api('/api/settings/retention/cameras', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ days }),
      });
      document.getElementById('retention-status').textContent =
        t("str.162", { p0: Object.keys(result.days).length, p1: result.default_days });
    } catch (error) {
      document.getElementById('retention-status').textContent = t("str.122", { p0: error.message });
    }
  });
  // Config editor (M13.6): load/save YAML with validation and backup.
  const configEditor = document.getElementById('config-editor');
  const configStatus = document.getElementById('config-editor-status');
  document.getElementById('config-load').addEventListener('click', async () => {
    configStatus.textContent = tt("str.038");
    try {
      configEditor.value = await loadConfigYaml();
      configStatus.textContent = tt("str.071");
    } catch (error) {
      configStatus.textContent = t("str.117", { p0: error.message });
    }
  });
  document.getElementById('config-save').addEventListener('click', async () => {
    const text = configEditor.value;
    if (!text.trim()) { configStatus.textContent = tt("str.072"); return; }
    if (!confirm(tt("str.161"))) return;
    configStatus.textContent = tt("str.142");
    try {
      const result = await saveConfigYaml(text);
      configStatus.textContent = t("str.464", { p0: result.backup || tt("str.204") });
    } catch (error) {
      configStatus.textContent = t("str.123", { p0: error.message });
    }
  });

  // Only the tt("str.147") block refreshes; settings inputs stay untouched.
  if (refreshTimer) clearInterval(refreshTimer);
  refreshTimer = registerInterval(async () => {
    if (!location.hash.startsWith('#/system')) return;
    try {
      const fresh = await api('/api/stats');
      const host = document.getElementById('host-resources');
      if (host) host.innerHTML = hostResourcesHtml(fresh);
    } catch (error) { /* keep the last known values */ }
  }, 5000);
}

function showToast(message) {
  let el = document.getElementById('strazh-toast');
  if (!el) {
    el = document.createElement('div');
    el.id = 'strazh-toast';
    el.className = 'pill';
    el.style.cssText = 'position:fixed;bottom:1rem;right:1rem;z-index:9999;background:var(--panel);box-shadow:0 4px 16px rgba(0,0,0,.4)';
    document.body.appendChild(el);
  }
  el.textContent = message;
  clearTimeout(el._timer);
  el._timer = registerTimeout(() => el.remove(), 6000);
}

function safeUrl(value) {
  const raw = String(value || '');
  return /^(https?:|\/|#|data:image\/)/i.test(raw) ? raw : NO_SIGNAL_URL;
}

function escapeAttr(value) {
  return escapeHtml(value).replace(/`/g, '&#96;');
}

async function renderLog(camera = null, personId = null, personName = null) {
  const generation = renderGeneration;
  const params = new URLSearchParams({ limit: '500' });
  if (camera) params.set('camera', camera);
  if (personId) params.set('person_id', personId);

  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <section class="row">
      <h3 class="section-title" style="margin:0">${personName ? t("str.134", { p0: escapeHtml(personName) }) : camera ? t("str.066", { p0: escapeHtml(camera) }) : tt("str.073")}</h3>
      ${camera || personId ? `<button id="log-all">${tt("str.370")}</button>` : ''}
    </section>
    ${!camera && !personId ? `
    <section class="panel" id="log-purge-panel" style="margin-bottom:1rem">
      <h3 class="section-title" style="margin:0 0 .5rem">${tt("str.417")}</h3>
      <div class="row" style="flex-wrap:wrap;align-items:center;gap:.5rem">
        <label>${tt("str.305")} <input id="log-purge-after" type="date" value="${new Date(Date.now() - 7 * 86400000).toISOString().slice(0, 10)}"></label>
        <label>${tt("str.303")} <input id="log-purge-before" type="date" value="${new Date(Date.now() + 86400000).toISOString().slice(0, 10)}"></label>
        <button id="log-purge-count" type="button">${tt("str.429")}</button>
        <button id="log-purge" class="danger" type="button">${tt("str.430")}</button>
        <span id="log-purge-status" class="muted small"></span>
      </div>
      <div class="muted small" style="margin-top:.4rem">${tt("str.418")}</div>
    </section>` : ''}
    <pre id="log-output" class="log-output">${tt("str.042")}</pre>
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
      if (!(b > a)) { status.textContent = tt("str.033"); return null; }
      const entries = await api(`/api/log?after=${a}&limit=5000`);
      return entries.filter((e) => e.time >= a && e.time < b);
    };
    document.getElementById('log-purge-count')?.addEventListener('click', async () => {
      try {
        const entries = await countEvents();
        if (entries) status.textContent = t("str.084", { p0: entries.length });
      } catch (e) { status.textContent = t("str.125", { p0: e.message }); }
    });
    document.getElementById('log-purge')?.addEventListener('click', async () => {
      const { after, before } = range();
      if (!confirm(t("str.170", { p0: after, p1: before }))) return;
      try {
        const res = await api('/api/events/purge', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ after, before }),
        });
        status.textContent = t("str.166", { p0: res.deleted });
        renderLog();
      } catch (e) { status.textContent = t("str.125", { p0: e.message }); }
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
      : tt("str.104");

    for (const element of output.querySelectorAll('[data-person-id]')) {
      element.addEventListener('click', () => {
        renderLog(null, element.dataset.personId, element.textContent);
      });
    }
    for (const element of output.querySelectorAll('[data-camera]')) {
      element.addEventListener('click', () => renderLog(element.dataset.camera));
    }
  } catch (error) {
    document.getElementById('log-output').textContent = t("str.126", { p0: error.message });
  }
}

async function renderTimeline() {
  const generation = renderGeneration;
  app.innerHTML = loadingHtml(tt("str.041"));

  let entries;
  try {
    entries = await api('/api/timeline?limit=200');
  } catch (error) {
    app.innerHTML = errorHtml(error.message, tt("str.136"));
    return;
  }

  if (!isCurrentRender(generation)) return;
  app.innerHTML = `
    <h3 class="section-title">${tt("nav.timeline")}</h3>
    <section class="events-grid">
      ${entries.length ? entries.map((entry) => eventCard(entry)).join('') : `<div class="empty">${tt("str.104")}</div>`}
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
        } catch (error) { alert(t("str.092", { p0: error.message })); }
      });
    }
  }
}

async function renderPersons() {
  const generation = renderGeneration;
  app.innerHTML = loadingHtml(tt("str.039"));

  let persons;
  try {
    persons = await api('/api/persons');
  } catch (error) {
    app.innerHTML = errorHtml(error.message, tt("str.136"));
    return;
  }

  const known = persons.filter((person) => person.known);
  const unknown = persons.filter((person) => !person.known);

  const card = (person) => `
    <article class="card person-card" data-person="${escapeHtml(person.id)}">
      <label class="person-select" data-stop-prop="1">
        <input type="checkbox" data-select-person="${escapeHtml(person.id)}" ${selectedPersons.has(person.id) ? 'checked' : ''}>
      </label>
      <div class="card-head">
        <h3>${escapeHtml(person.name)}</h3>
        <span class="meta">${t("str.419", { p0: person.event_count, p1: person.embedding_count })}</span>
      </div>
      <div class="card-body">
        ${person.snapshots.length
          ? `<img class="person-cover" src="${escapeAttr(person.snapshots[0])}" alt="${escapeHtml(person.name)}" data-person-photo="${escapeAttr(person.snapshots[0])}" data-event-id="${escapeAttr(person.events[0] || '')}" title="${tt("str.110")}">`
          : `<div class="person-cover person-cover-empty">${tt("str.199")}</div>`}
        <div class="badges">
          ${person.known ? '<span class="badge on">known</span>' : '<span class="badge off">unknown</span>'}
          <span class="badge score">${t("str.420", { p0: person.embedding_count })}</span>
        </div>
        <div class="muted small">ID: ${escapeHtml(person.id)} · <a class="person-log" data-person-id="${escapeHtml(person.id)}">${tt("str.421")}</a></div>
        <div class="muted small" style="margin:.5rem 0">
          ${tt("str.422")}
        </div>
        <div class="person-photos">
          ${person.snapshots.length
            ? person.snapshots.map((url, index) => `<img src="${escapeAttr(url)}" alt="${t("str.183", { p0: index + 1 })}" data-person-photo="${escapeAttr(url)}" data-event-id="${escapeAttr(person.events[index] || '')}" title="${tt("str.109")}">`).join('')
            : `<div class="empty">${tt("str.423")}</div>`}
        </div>
        <div class="person-events">
          ${person.events.length
            ? person.events.map((eventId) => `<span class="badge person-event" data-event-id="${escapeHtml(eventId)}">${escapeHtml(eventId)} ✕</span>`).join('')
            : `<span class="muted small">${tt("str.104")}</span>`}
        </div>
        <div class="row" style="margin-top:.6rem">
          <input class="person-name" value="${escapeHtml(person.name)}" aria-label="${tt("str.056")}">
          <button class="person-save">${tt("common.save")}</button>
          <button class="person-confirm">${person.known ? tt("str.157") : tt("str.137")}</button>
        </div>
        <div class="row" style="margin-top:.4rem;flex-wrap:wrap;align-items:center">
          <input class="person-train-file" type="file" accept="image/jpeg,image/png,image/webp" aria-label="${tt("str.446")}">
          <button class="person-train" type="button">${tt("str.447")}</button>
          <span class="muted small person-train-status"></span>
        </div>
        <div class="row" style="margin-top:.4rem">
          <input class="person-add-event" placeholder="event id">
          <button class="person-add">+</button>
          <button class="danger person-delete">${tt("str.168")}</button>
        </div>
      </div>
    </article>`;

  app.innerHTML = `
    <section class="summary">
      <div><strong>${known.length}</strong><span>${tt("str.397")}</span></div>
      <div><strong>${unknown.length}</strong><span>${tt("str.398")}</span></div>
      <div><strong>${persons.length}</strong><span>${tt("str.399")}</span></div>
    </section>
    <section class="panel">
      <div class="row" style="gap:.6rem; flex-wrap:wrap; align-items:center">
        <label class="field-wrap">${tt("str.400")}
          <select id="person-filter" aria-label="${tt("str.180")}">
            <option value="all">${tt("str.190")}</option>
            <option value="known">${tt("str.397")}</option>
            <option value="unknown">${tt("str.398")}</option>
          </select>
        </label>
        <label class="field-wrap">${tt("str.075")}
          <input id="person-min-emb" type="number" min="0" value="0" style="width:5rem" aria-label="${tt("str.075")}">
        </label>
        <button id="persons-reprocess" type="button">${tt("str.448")}</button>
      <button id="person-select-all">${tt("str.350")}</button>
        <button id="person-clear-all">${tt("str.351")}</button>
        <span class="muted small" id="person-bulk-count">${t("str.022", { p0: selectedPersons.size })}</span>
        <button id="person-bulk-confirm" class="danger">${tt("str.401")}</button>
        <button id="person-bulk-delete" class="danger">${tt("str.402")}</button>
      </div>
    </section>
    <h3 class="section-title">${tt("str.397")}</h3>
    <section class="grid">${known.length ? known.map(card).join('') : `<div class="empty">${tt("str.424")}</div>`}</section>
    <h3 class="section-title" style="margin-top:1rem">${tt("str.403")}</h3>
    <section class="grid">${unknown.length ? unknown.map(card).join('') : `<div class="empty">${tt("str.425")}</div>`}</section>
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
    if (el) el.textContent = t("str.022", { p0: selectedPersons.size });
  };
  const refreshSelection = () => {
    for (const input of app.querySelectorAll('[data-select-person]')) {
      input.checked = selectedPersons.has(input.dataset.selectPerson);
    }
    updateBulkCount();
  };
  document.getElementById('persons-reprocess')?.addEventListener('click', async () => {
    const btn = document.getElementById('persons-reprocess');
    btn.disabled = true;
    try {
      const res = await api('/api/persons/reprocess', { method: 'POST' });
      alert(t("str.452", { p0: res.processed, p1: res.linked }));
      renderPersons();
    } catch (error) { alert(t("str.126", { p0: error.message })); }
    finally { btn.disabled = false; }
  });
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
    if (!confirm(t("str.465", { p0: selectedPersons.size }))) return;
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
    } catch (error) { alert(t("str.126", { p0: error.message })); }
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
        else openPhotoModal(safeUrl(photo.dataset.personPhoto), t("str.184", { p0: person.name }));
      });
    }

    element.querySelector('.person-log')?.addEventListener('click', () => {
      renderLog(null, person.id, person.name);
    });

    element.querySelector('.person-train')?.addEventListener('click', async () => {
      const file = element.querySelector('.person-train-file').files[0];
      const status = element.querySelector('.person-train-status');
      if (!file) { status.textContent = tt("str.449"); return; }
      status.textContent = tt("str.450");
      try {
        const response = await fetch(`/api/persons/${encodeURIComponent(id)}/train`, {
          method: 'POST',
          headers: apiHeaders({ method: 'POST', headers: { 'Content-Type': 'application/octet-stream' } }),
          body: file,
        });
        if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
        status.textContent = tt("str.451");
        registerTimeout(() => renderPersons(), 1200);
      } catch (error) { status.textContent = t("str.126", { p0: error.message }); }
    });

    element.querySelector('.person-delete').addEventListener('click', async () => {
      if (!confirm(t("str.176", { p0: person.name }))) return;
      try {
        await api(`/api/persons/${encodeURIComponent(id)}`, { method: 'DELETE' });
        renderPersons();
      } catch (error) { alert(t("str.099", { p0: error.message })); }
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
      } catch (error) { alert(t("str.098", { p0: error.message })); }
    });

    element.querySelector('.person-confirm').addEventListener('click', async () => {
      try {
        await api(`/api/persons/${encodeURIComponent(id)}`, {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ known: !person.known }),
        });
        renderPersons();
      } catch (error) { alert(t("str.089", { p0: error.message })); }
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
      } catch (error) { alert(t("str.088", { p0: error.message })); }
    });

    for (const badge of element.querySelectorAll('.person-event')) {
      badge.addEventListener('click', async () => {
        try {
          await api(`/api/persons/${encodeURIComponent(id)}/events/${encodeURIComponent(badge.dataset.eventId)}`, { method: 'DELETE' });
          renderPersons();
        } catch (error) { alert(t("str.099", { p0: error.message })); }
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
  renderGeneration += 1;
  clearUiTimers();
  abortUiRequests();
  if (refreshTimer) {
    clearInterval(refreshTimer);
    refreshTimer = null;
  }
  if (birdseyeTimer) {
    clearInterval(birdseyeTimer);
    birdseyeTimer = null;
  }
  if (previewObserver) {
    previewObserver.disconnect();
    previewObserver = null;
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

function isCurrentRender(generation) {
  return generation === renderGeneration;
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
    userRole = data.role || (data.authenticated ? 'admin' : '');
  } catch {
    authRequired = false;
    userRole = 'admin';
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
      userRole = data.role || 'admin';
      document.getElementById('login-password').value = '';
      showLoginScreen(false);
      route();
    } catch (e) {
      error.textContent = t("str.116", { p0: e.message });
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
let lastSwCache = null;
if ('serviceWorker' in navigator) {
  window.addEventListener('load', () => {
    navigator.serviceWorker.register('/sw.js').catch(() => { /* offline shell is optional */ });
    navigator.serviceWorker.addEventListener('message', (event) => {
      if (event.data?.type !== 'sw-updated') return;
      if (event.data.cache === lastSwCache) return;
      lastSwCache = event.data.cache;
      if (lastSwCache) showToast(tt("str.461"));
    });
  });
}
initTheme();
applyI18n();
// M24.12: keyboard accessibility for modals (Escape, focus trap, focus restore).
let lastFocusedBeforeModal = null;
document.addEventListener('click', (event) => {
  if (event.target.closest('[data-reload="1"]')) { location.reload(); return; }
  if (event.target.closest('[data-stop-prop="1"]')) event.stopPropagation();
}, true);
document.addEventListener('keydown', (event) => {
  const modal = document.querySelector('.modal-backdrop .modal');
  if (!modal) return;
  if (event.key === 'Escape') {
    event.preventDefault();
    modal.closest('.modal-backdrop')?.remove();
    lastFocusedBeforeModal?.focus?.();
    return;
  }
  if (event.key !== 'Tab') return;
  const focusable = [...modal.querySelectorAll('button, input, select, textarea, a[href], [tabindex]:not([tabindex="-1"])')]
    .filter((el) => !el.disabled && el.offsetParent !== null);
  if (!focusable.length) return;
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault(); last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault(); first.focus();
  }
});
const modalObserver = new MutationObserver(() => {
  const modal = document.querySelector('.modal-backdrop .modal');
  if (modal && !modal.contains(document.activeElement)) {
    lastFocusedBeforeModal = document.activeElement;
    modal.querySelector('input, button, select, textarea, a[href]')?.focus();
  }
});
modalObserver.observe(document.body, { childList: true, subtree: true });

// Language selector: show the active language, choose from a dropdown.
const langMenu = document.getElementById('lang-menu');
const langDropdown = document.getElementById('lang-dropdown');
const langToggle = document.getElementById('lang-toggle');
function closeLangMenu() {
  if (!langDropdown) return;
  langDropdown.style.display = 'none';
  langToggle?.setAttribute('aria-expanded', 'false');
}
langToggle?.addEventListener('click', (event) => {
  event.stopPropagation();
  if (!langDropdown) return;
  const open = langDropdown.style.display !== 'none';
  langDropdown.style.display = open ? 'none' : 'flex';
  langToggle.setAttribute('aria-expanded', open ? 'false' : 'true');
  if (!open) langDropdown.querySelector(`[data-lang="${currentLang}"]`)?.focus();
});
langDropdown?.addEventListener('click', (event) => {
  const item = event.target.closest('[data-lang]');
  if (!item) return;
  event.stopPropagation();
  setLang(item.dataset.lang);
  closeLangMenu();
  langToggle?.focus();
});
document.addEventListener('click', (event) => {
  if (langMenu && !langMenu.contains(event.target)) closeLangMenu();
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') closeLangMenu();
});
initLoginForm();
(async () => {
  await checkAuthSession();
  if (authenticated) {
    refreshStatus();
    registerInterval(refreshStatus, 30000);
    route();
  }
})();

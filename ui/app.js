const app = document.getElementById('app');
const statusPill = document.getElementById('service-status');

let refreshTimer = null;

async function api(path) {
  const response = await fetch(path, { headers: { Accept: 'application/json' } });
  if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
  return response.json();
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

function cameraCard(camera, counters) {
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
  ].join('');

  return `
    <article class="card" data-camera="${escapeHtml(camera.name)}">
      <a class="thumb-link" href="#/camera/${encodeURIComponent(camera.name)}">
        ${online
          ? `<img class="thumb" data-preview="${escapeHtml(camera.name)}" alt="${escapeHtml(camera.friendly_name)}">`
          : '<div class="thumb thumb-off">disabled</div>'}
      </a>
      <div class="card-head">
        <h3>${escapeHtml(camera.friendly_name || camera.name)}</h3>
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
      </div>
    </article>`;
}

async function renderDashboard() {
  app.innerHTML = '<div class="empty">Загрузка камер…</div>';

  let cameras = [];
  let stats = { cameras: {} };
  try {
    [cameras, stats] = await Promise.all([api('/api/cameras'), api('/api/stats')]);
  } catch (error) {
    app.innerHTML = `<div class="empty">Не удалось загрузить камеры: ${escapeHtml(error.message)}</div>`;
    return;
  }

  const visible = cameras.filter((camera) => camera.enabled);
  const counters = stats.cameras || {};
  const totalEvents = Object.values(counters).reduce((sum, item) => sum + (item.events || 0), 0);

  app.innerHTML = `
    <section class="summary">
      <div><strong>${visible.length}</strong><span>камер онлайн</span></div>
      <div><strong>${totalEvents}</strong><span>событий</span></div>
      <div><strong>${Object.values(counters).reduce((sum, item) => sum + (item.detections || 0), 0)}</strong><span>детекций</span></div>
      <div><strong>${stats.uptime_seconds ? Math.floor(stats.uptime_seconds / 3600) : 0} ч</strong><span>uptime</span></div>
    </section>
    <section class="grid">${cameras.map((camera) => cameraCard(camera, counters)).join('')}</section>
  `;

  updatePreviews();
  refreshTimer = setInterval(updatePreviews, 2000);
}

function updatePreviews() {
  for (const image of document.querySelectorAll('img[data-preview]')) {
    image.src = `/api/${encodeURIComponent(image.dataset.preview)}/latest.jpg?t=${Date.now()}`;
  }
}

const pages = {
  dashboard: renderDashboard,
  events: () => { app.innerHTML = '<div class="empty">События: следующий этап M10.3.</div>'; },
  recordings: () => { app.innerHTML = '<div class="empty">Записи: следующий этап M10.4.</div>'; },
  system: () => { app.innerHTML = '<div class="empty">Система: следующий этап M10.6.</div>'; },
};

function route() {
  if (refreshTimer) {
    clearInterval(refreshTimer);
    refreshTimer = null;
  }

  const hash = location.hash.replace(/^#\/?/, '');
  const page = hash.split('/')[0] || 'dashboard';
  for (const link of document.querySelectorAll('[data-page]')) {
    link.classList.toggle('active', link.dataset.page === page);
  }

  const render = pages[page] || pages.dashboard;
  render();
}

window.addEventListener('hashchange', route);
refreshStatus();
setInterval(refreshStatus, 30000);
route();

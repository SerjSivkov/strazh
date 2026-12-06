const app = document.getElementById('app');
const statusPill = document.getElementById('service-status');

async function api(path) {
  const response = await fetch(path, { headers: { Accept: 'application/json' } });
  if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
  return response.json();
}

async function refreshStatus() {
  try {
    const version = await api('/api/version');
    statusPill.textContent = `v${version.version}`;
    statusPill.className = 'pill';
  } catch {
    statusPill.textContent = 'offline';
    statusPill.className = 'pill';
  }
}

const pages = {
  dashboard: () => '<div class="empty">Загрузка камер…</div>',
  events: () => '<div class="empty">События: следующий этап M10.3.</div>',
  recordings: () => '<div class="empty">Записи: следующий этап M10.4.</div>',
  system: () => '<div class="empty">Система: следующий этап M10.6.</div>',
};

function route() {
  const hash = location.hash.replace(/^#\/?/, '');
  const page = hash.split('/')[0] || 'dashboard';
  for (const link of document.querySelectorAll('[data-page]')) {
    link.classList.toggle('active', link.dataset.page === page);
  }
  app.innerHTML = (pages[page] || pages.dashboard)();
}

window.addEventListener('hashchange', route);
refreshStatus();
setInterval(refreshStatus, 30000);
route();

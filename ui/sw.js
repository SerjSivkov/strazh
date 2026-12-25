// Strazh service worker (M14.3).
// Network-first for the UI shell so upgrades are picked up immediately;
// API and media requests are always live (never cached).
const CACHE = 'strazh-shell-v16';
const SHELL = [
  '/',
  '/assets/app.js?v=0.4.53',
  '/assets/i18n.js?v=0.4.53',
  '/assets/style.css?v=0.4.53',
  '/assets/hls.min.js',
  '/assets/favicon.svg',
  '/assets/no-signal.svg',
  '/manifest.webmanifest',
];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE)
      .then((cache) => Promise.allSettled(SHELL.map((url) => cache.add(url))))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))))
      .then(() => self.clients.claim())
      .then(() => self.clients.matchAll({ type: 'window' }))
      .then((clients) => clients.forEach((client) => client.postMessage({ type: 'sw-updated', cache: CACHE }))),
  );
});

self.addEventListener('fetch', (event) => {
  const url = new URL(event.request.url);
  // Never cache API or media — they must reflect the live state.
  if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/live/')) return;
  // Force the cached SW to release clients holding old asset URLs.
  if (url.pathname === '/sw.js') event.respondWith(fetch(event.request, { cache: 'no-store' }));
  if (event.request.method !== 'GET') return;
  // Network only for shell/UI; never overwrite cached assets here so a
  // stale SW cannot pin an old app.js after an upgrade. Offline fallback
  // uses the versioned SHELL snapshot from install.
  event.respondWith(
    fetch(event.request).catch(() => caches.match(event.request)),
  );
});

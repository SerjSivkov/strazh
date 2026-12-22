// Strazh service worker (M14.3).
// Network-first for the UI shell so upgrades are picked up immediately;
// API and media requests are always live (never cached).
const CACHE = 'strazh-shell-v3';
const SHELL = [
  '/',
  '/assets/app.js',
  '/assets/style.css',
  '/assets/hls.min.js',
  '/assets/favicon.svg',
  '/manifest.webmanifest',
];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE).then((cache) => cache.addAll(SHELL)).then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener('fetch', (event) => {
  const url = new URL(event.request.url);
  // Never cache API or media — they must reflect the live state.
  if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/live/')) return;
  if (event.request.method !== 'GET') return;
  event.respondWith(
    fetch(event.request)
      .then((response) => {
        if (response.ok && url.origin === self.location.origin) {
          const copy = response.clone();
          caches.open(CACHE).then((cache) => cache.put(event.request, copy));
        }
        return response;
      })
      .catch(() => caches.match(event.request)),
  );
});

// ORBITAL FRONT — Network-First Service Worker (Pure Static PWA)
// Precaches the static app shell for offline Solo play and PWA installability,
// serves network-first on same-origin GET so GitHub Pages deploys apply immediately,
// and strictly bypasses cross-origin multiplayer requests (Cloud Run /health, /rooms, /ws).

const CACHE_NAME = 'orbital-front-shell-v1';
const CORE_SHELL = [
  './',
  './index.html',
  './app.js',
  './webgl2.js',
  './touch.js',
  './audio-worklet.js',
  './orbital_front_web.wasm',
  './manifest.webmanifest',
  './icon.svg',
  './icon-192.png',
  './icon-512.png',
  './apple-touch-icon.png',
];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(CORE_SHELL))
      .catch(() => {})
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((k) => k !== CACHE_NAME)
            .map((k) => caches.delete(k)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener('fetch', (event) => {
  const req = event.request;
  if (req.method !== 'GET') return;

  const url = new URL(req.url);
  // Strictly bypass cross-origin traffic (Cloud Run multiplayer API & WebSockets).
  if (url.origin !== self.location.origin) return;

  event.respondWith(
    fetch(req)
      .then((resp) => {
        if (resp && resp.ok && resp.type === 'basic') {
          const copy = resp.clone();
          void caches.open(CACHE_NAME).then((cache) => cache.put(req, copy)).catch(() => {});
        }
        return resp;
      })
      .catch(() =>
        caches.match(req).then((cached) => {
          if (cached) return cached;
          if (req.mode === 'navigate') {
            return caches.match('./index.html');
          }
          return Response.error();
        }),
      ),
  );
});

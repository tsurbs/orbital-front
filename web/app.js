// ORBITAL FRONT — Pure Static Browser Runtime
// Loads ./orbital_front_web.wasm (zero-dep C-ABI), drives WebGL2 HDR rendering,
// Web Audio MessagePort streaming, Pointer Lock / keyboard / gamepad input,
// URL invite links (?room=XK42&name=PILOT&server=wss://...), and browser WebSocket/fetch multiplayer.

import { WebGL2Renderer } from './webgl2.js';
import { createTouchController, isMobileOrTouchDevice } from './touch.js';

const WASM_URL = './orbital_front_web.wasm';
const WORKLET_URL = './audio-worklet.js';
const MAX_DPR_HIGH = 2.0;
const MAX_DPR_PERF = 1.25;
const GFX_STORAGE_KEY = 'orbital_front_gfx';
const CONTROLS_STORAGE_KEY = 'orbital_front_controls';
const CAMPAIGN_STORAGE_KEY = 'orbital_front_campaign';
const HTTP_TIMEOUT_MS = 10000;
const AUDIO_CHUNK_FRAMES = 1024;
const AUDIO_CHUNK_FLOATS = AUDIO_CHUNK_FRAMES * 2;
const AUDIO_CHUNK_BYTES = AUDIO_CHUNK_FLOATS * 4;

const FLAG_MAP_MESHES_DIRTY = 1 << 0;
const FLAG_CURSOR_LOCKED = 1 << 1;
const FLAG_IN_LOBBY_TEXT_INPUT = 1 << 2;
const FLAG_CONTROLS_DIRTY = 1 << 3;
const FLAG_CAMPAIGN_DIRTY = 1 << 4;

const MESH_ID_TERRAIN = 0;
const MESH_ID_PLANET_SPHERE = 23;

// Exact 43-key mapping matching web/wasm/ABI.md Section 5 & src/web.rs key_from_index (0..=42).
const CODE_TO_KEY_IDX = Object.freeze({
  KeyW: 0,
  KeyA: 1,
  KeyS: 2,
  KeyD: 3,
  KeyQ: 4,
  KeyE: 5,
  KeyR: 6,
  KeyV: 7,
  KeyC: 8,
  KeyG: 9,
  Space: 10,
  ShiftLeft: 11,
  ShiftRight: 11,
  ControlLeft: 12,
  ControlRight: 12,
  Tab: 13,
  Enter: 14,
  NumpadEnter: 14,
  Escape: 15,
  F3: 16,
  Digit1: 17,
  Numpad1: 17,
  Digit2: 18,
  Numpad2: 18,
  Digit3: 19,
  Numpad3: 19,
  Digit4: 20,
  Numpad4: 20,
  ArrowLeft: 21,
  ArrowRight: 22,
  ArrowUp: 23,
  ArrowDown: 24,
  KeyF: 25,
  KeyI: 26,
  KeyJ: 27,
  KeyK: 28,
  KeyL: 29,
  KeyZ: 30,
  AltLeft: 31,
  AltRight: 31,
  BracketLeft: 32,
  BracketRight: 33,
  KeyT: 34,
  KeyP: 35,
  KeyN: 36,
  KeyB: 37,
  KeyM: 38,
  Digit5: 39,
  Numpad5: 39,
  Digit6: 40,
  Numpad6: 40,
  KeyH: 41,
  KeyX: 42,
});

const PREVENT_DEFAULT_CODES = new Set([
  'Space',
  'Tab',
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'F3',
  'Backspace',
  'AltLeft',
  'AltRight',
]);

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8');

const canvas = document.getElementById('game-canvas');
const splashEl = document.getElementById('splash');
const loadBarEl = document.getElementById('load-bar');
const loadStatusEl = document.getElementById('load-status');
const errorBannerEl = document.getElementById('error-banner');
const errorMessageEl = document.getElementById('error-message');
const gfxBtnEl = document.getElementById('gfx-btn');
const audioBtnEl = document.getElementById('audio-btn');

const state = {
  ready: false,
  exports: null,
  memory: null,
  renderer: null,
  perfMode: false,
  width: 1,
  height: 1,
  dpr: 1,
  frames: 0,
  fps: 0,
  fpsAccumTime: 0,
  fpsAccumFrames: 0,
  lastFrameTime: 0,
  lastRenderStats: { drawCalls: 0, instances: 0, hudQuads: 0, lightCount: 0 },
  flags: 0,
  cursorLockedWanted: false,
  inLobbyTextInput: false,
  wasPointerLocked: false,
  programmaticUnlock: false,
  lockSettleEvents: 0,
  pendingEscRelease: false,
  gamepadWasConnected: false,
  gamepadBaselines: new Map(),
  activeGamepad: null,
  touchInputActive: false,
  lastGamepad: {
    connected: false,
    id: '',
    mapping: '',
    profile: 'none',
    lt: 0,
    rt: 0,
    mask: 0,
  },
  haptics: {
    lastPacked: 0,
    count: 0,
    lastDevice: 'none',
  },
  touch: null,
  lastError: null,
};

function setProgress(pct, label) {
  if (loadBarEl) loadBarEl.style.width = `${pct}%`;
  if (loadStatusEl && label) loadStatusEl.textContent = label;
}

function showFatalError(err) {
  const msg = err instanceof Error ? err.message : String(err);
  state.lastError = msg;
  console.error('[ORBITAL FRONT]', err);
  if (splashEl) splashEl.classList.add('hidden');
  if (errorMessageEl) errorMessageEl.textContent = msg;
  if (errorBannerEl) errorBannerEl.classList.add('visible');
}

function readUtf8(ptr, len) {
  if (!state.memory || ptr === 0 || len === 0) return '';
  return textDecoder.decode(new Uint8Array(state.memory.buffer, ptr, len));
}

function withWasmBytes(bytes, fn) {
  const exports = state.exports;
  if (!exports || !state.memory) return;
  const len = bytes.length;
  const ptr = len > 0 ? exports.of_alloc(len) : 0;
  try {
    if (len > 0 && ptr !== 0) {
      new Uint8Array(state.memory.buffer, ptr, len).set(bytes);
    }
    fn(ptr, len);
  } finally {
    if (len > 0 && ptr !== 0) {
      exports.of_free(ptr, len);
    }
  }
}

function withWasmString(str, fn) {
  const bytes = str ? textEncoder.encode(str) : new Uint8Array(0);
  withWasmBytes(bytes, fn);
}

// ============================================================================
// Browser Multiplayer Host Imports (exact 6 env.js_* functions)
// ============================================================================
const wsMap = new Map();

async function runHttpFetch(reqId, url, method, bodyBytes) {
  const t0 = performance.now();
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), HTTP_TIMEOUT_MS);
  try {
    const init = {
      method,
      headers: method === 'POST'
        ? { 'Content-Type': 'application/json', Accept: 'application/json' }
        : { Accept: 'application/json' },
      signal: controller.signal,
    };
    if (method === 'POST' && bodyBytes) {
      init.body = bodyBytes;
    }
    const resp = await fetch(url, init);
    const buf = await resp.arrayBuffer();
    const bytes = new Uint8Array(buf);
    const rttMs = Math.max(1, Math.round(performance.now() - t0));
    withWasmBytes(bytes, (ptr, len) => {
      state.exports.of_net_http_done(reqId, resp.status >>> 0, ptr, len, rttMs >>> 0);
    });
  } catch (err) {
    const rttMs = Math.max(1, Math.round(performance.now() - t0));
    const msg = err && err.name === 'AbortError'
      ? 'REQUEST TIMED OUT'
      : ((err && err.message) ? String(err.message).slice(0, 60) : 'NETWORK ERROR');
    withWasmString(msg, (ptr, len) => {
      state.exports.of_net_http_done(reqId, 0, ptr, len, rttMs >>> 0);
    });
  } finally {
    clearTimeout(timer);
  }
}

function buildWasmImports() {
  return {
    env: {
      js_now_ms: () => performance.now(),

      js_http_get: (reqId, urlPtr, urlLen) => {
        const url = readUtf8(urlPtr, urlLen);
        void runHttpFetch(reqId >>> 0, url, 'GET', null);
      },

      js_http_post: (reqId, urlPtr, urlLen, bodyPtr, bodyLen) => {
        const url = readUtf8(urlPtr, urlLen);
        // Copy body synchronously before awaiting (WASM memory may grow or reuse stack buffer).
        const bodyCopy = bodyLen > 0 && bodyPtr !== 0
          ? new Uint8Array(state.memory.buffer, bodyPtr, bodyLen).slice()
          : new Uint8Array(0);
        void runHttpFetch(reqId >>> 0, url, 'POST', bodyCopy);
      },

      js_ws_connect: (connId, urlPtr, urlLen) => {
        const id = connId >>> 0;
        const url = readUtf8(urlPtr, urlLen);
        let ws;
        try {
          ws = new WebSocket(url);
          ws.binaryType = 'arraybuffer';
        } catch (err) {
          const msg = err instanceof Error ? err.message : 'WEBSOCKET CONNECT FAILED';
          queueMicrotask(() => {
            if (!state.exports) return;
            withWasmString(msg, (ptr, len) => {
              state.exports.of_net_ws_error(id, ptr, len);
            });
          });
          return;
        }

        wsMap.set(id, ws);
        let settledClose = false;

        ws.onopen = () => {
          if (wsMap.get(id) !== ws || !state.exports) return;
          state.exports.of_net_ws_open(id);
        };

        ws.onmessage = (ev) => {
          if (wsMap.get(id) !== ws || !state.exports) return;
          if (ev.data instanceof ArrayBuffer) {
            const bytes = new Uint8Array(ev.data);
            withWasmBytes(bytes, (ptr, len) => {
              state.exports.of_net_ws_message(id, ptr, len);
            });
          } else if (ev.data instanceof Blob) {
            ev.data.arrayBuffer().then((ab) => {
              if (wsMap.get(id) !== ws || !state.exports) return;
              const bytes = new Uint8Array(ab);
              withWasmBytes(bytes, (ptr, len) => {
                state.exports.of_net_ws_message(id, ptr, len);
              });
            }).catch(() => {});
          }
        };

        ws.onerror = () => {
          if (wsMap.get(id) !== ws || settledClose || !state.exports) return;
          settledClose = true;
          wsMap.delete(id);
          withWasmString('WEBSOCKET ERROR', (ptr, len) => {
            state.exports.of_net_ws_error(id, ptr, len);
          });
        };

        ws.onclose = (ev) => {
          if (wsMap.get(id) !== ws || settledClose || !state.exports) return;
          settledClose = true;
          wsMap.delete(id);
          state.exports.of_net_ws_close(id, (ev.code || 1006) >>> 0);
        };
      },

      js_ws_send: (connId, ptr, len) => {
        const ws = wsMap.get(connId >>> 0);
        if (!ws || ws.readyState !== WebSocket.OPEN || !state.memory || len === 0) return;
        const payload = new Uint8Array(state.memory.buffer, ptr, len).slice();
        ws.send(payload);
      },

      js_ws_close: (connId) => {
        const id = connId >>> 0;
        const ws = wsMap.get(id);
        if (!ws) return;
        wsMap.delete(id);
        try {
          ws.close(1000);
        } catch {
          // Ignore close errors on already-closing sockets.
        }
      },
    },
  };
}

async function loadWasmModule(imports) {
  const resp = await fetch(WASM_URL);
  if (!resp.ok) {
    throw new Error(`Failed to fetch ${WASM_URL} (HTTP ${resp.status})`);
  }

  const ct = (resp.headers.get('content-type') || '').toLowerCase();
  if (typeof WebAssembly.instantiateStreaming === 'function' && ct.includes('application/wasm')) {
    try {
      return await WebAssembly.instantiateStreaming(resp.clone(), imports);
    } catch {
      // Fallback to ArrayBuffer instantiation if streaming fails.
    }
  }

  const bytes = await resp.arrayBuffer();
  return await WebAssembly.instantiate(bytes, imports);
}

// ============================================================================
// Web Audio Streaming Engine (AudioWorklet MessagePort + Fallback)
// ============================================================================
const audio = {
  ctx: null,
  gain: null,
  node: null,
  mode: 'standby', // 'standby' | 'worklet' | 'script' | 'unavailable'
  muted: false,
  initializing: false,
  pcmPtr: 0,

  updateButton() {
    if (!audioBtnEl) return;
    if (this.mode === 'unavailable') {
      audioBtnEl.textContent = 'SFX: N/A';
    } else if (this.muted) {
      audioBtnEl.textContent = 'SFX: MUTED';
    } else if (this.ctx && this.ctx.state === 'running') {
      audioBtnEl.textContent = 'SFX: ON';
    } else {
      audioBtnEl.textContent = 'SFX: STANDBY';
    }
  },

  pumpChunk() {
    if (!this.node || this.mode !== 'worklet' || !state.exports || !state.memory || !this.pcmPtr) {
      return;
    }
    state.exports.of_audio_render(this.pcmPtr, AUDIO_CHUNK_FRAMES);
    const src = new Float32Array(state.memory.buffer, this.pcmPtr, AUDIO_CHUNK_FLOATS);
    const copy = new Float32Array(AUDIO_CHUNK_FLOATS);
    copy.set(src);
    this.node.port.postMessage(copy, [copy.buffer]);
  },

  async ensureStarted() {
    if (!state.ready || this.mode === 'unavailable') return;
    if (this.ctx) {
      if (this.ctx.state === 'suspended') {
        try {
          await this.ctx.resume();
        } catch {
          // Will retry on next gesture.
        }
      }
      this.updateButton();
      return;
    }
    if (this.initializing) return;
    this.initializing = true;

    try {
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      if (!AudioCtx) {
        this.mode = 'unavailable';
        this.updateButton();
        return;
      }

      const ctx = new AudioCtx({ latencyHint: 'interactive' });
      const gain = ctx.createGain();
      gain.gain.value = this.muted ? 0.0 : 1.0;
      gain.connect(ctx.destination);

      if (!this.pcmPtr) {
        this.pcmPtr = state.exports.of_alloc(AUDIO_CHUNK_BYTES);
      }
      state.exports.of_audio_set_sample_rate(Math.round(ctx.sampleRate));

      if (ctx.audioWorklet && typeof AudioWorkletNode === 'function') {
        try {
          await ctx.audioWorklet.addModule(WORKLET_URL);
          const workletNode = new AudioWorkletNode(ctx, 'orbital-audio-processor', {
            numberOfInputs: 0,
            numberOfOutputs: 1,
            outputChannelCount: [2],
          });
          workletNode.connect(gain);
          workletNode.port.onmessage = (ev) => {
            if (!this.muted && ctx.state === 'running') {
              const avail = typeof ev.data === 'number' ? ev.data : 0;
              this.pumpChunk();
              if (avail < AUDIO_CHUNK_FRAMES) {
                this.pumpChunk();
              }
            }
          };
          this.ctx = ctx;
          this.gain = gain;
          this.node = workletNode;
          this.mode = 'worklet';

          if (ctx.state === 'suspended') {
            await ctx.resume();
          }
          // Prime ring buffer with 3 chunks (~64ms) for glitch-free startup.
          this.pumpChunk();
          this.pumpChunk();
          this.pumpChunk();
          this.updateButton();
          return;
        } catch (workletErr) {
          console.warn('[ORBITAL FRONT] AudioWorklet unavailable, falling back:', workletErr);
        }
      }

      // Graceful ScriptProcessorNode fallback when AudioWorklet is unavailable
      if (typeof ctx.createScriptProcessor === 'function') {
        const sp = ctx.createScriptProcessor(AUDIO_CHUNK_FRAMES, 0, 2);
        sp.onaudioprocess = (ev) => {
          const outL = ev.outputBuffer.getChannelData(0);
          const outR = ev.outputBuffer.getChannelData(1);
          if (!state.exports || !state.memory || !this.pcmPtr || this.muted) {
            outL.fill(0);
            outR.fill(0);
            return;
          }
          state.exports.of_audio_render(this.pcmPtr, AUDIO_CHUNK_FRAMES);
          const pcm = new Float32Array(state.memory.buffer, this.pcmPtr, AUDIO_CHUNK_FLOATS);
          for (let i = 0; i < AUDIO_CHUNK_FRAMES; ++i) {
            outL[i] = pcm[i * 2];
            outR[i] = pcm[i * 2 + 1];
          }
        };
        sp.connect(gain);
        this.ctx = ctx;
        this.gain = gain;
        this.node = sp;
        this.mode = 'script';
        if (ctx.state === 'suspended') {
          await ctx.resume();
        }
        this.updateButton();
        return;
      }

      this.mode = 'unavailable';
      this.updateButton();
    } catch (err) {
      console.warn('[ORBITAL FRONT] Web Audio init skipped:', err);
      this.mode = 'unavailable';
      this.updateButton();
    } finally {
      this.initializing = false;
    }
  },

  toggleMute() {
    if (this.mode === 'unavailable') {
      this.updateButton();
      return;
    }
    // Clicking SFX: STANDBY as the very first user gesture starts & unmutes audio
    // instead of flipping muted = true and skipping ensureStarted().
    if (!this.ctx || (!this.muted && this.ctx.state !== 'running')) {
      this.muted = false;
      void this.ensureStarted().then(() => {
        if (this.gain && this.ctx && !this.muted) {
          this.gain.gain.setTargetAtTime(1.0, this.ctx.currentTime, 0.015);
        }
        if (!this.muted && this.mode === 'worklet' && this.ctx && this.ctx.state === 'running') {
          this.pumpChunk();
          this.pumpChunk();
        }
        this.updateButton();
      });
      this.updateButton();
      return;
    }
    this.muted = !this.muted;
    if (this.gain && this.ctx) {
      this.gain.gain.setTargetAtTime(this.muted ? 0.0 : 1.0, this.ctx.currentTime, 0.015);
    }
    if (!this.muted && this.ctx.state === 'suspended') {
      void this.ensureStarted();
    }
    if (!this.muted && this.mode === 'worklet' && this.ctx && this.ctx.state === 'running') {
      this.pumpChunk();
      this.pumpChunk();
    }
    this.updateButton();
  },
};

function readStoredGfxMode() {
  try {
    return window.localStorage.getItem(GFX_STORAGE_KEY);
  } catch {
    return null;
  }
}

function writeStoredGfxMode(mode) {
  try {
    window.localStorage.setItem(GFX_STORAGE_KEY, mode);
  } catch {
    // Ignore storage access errors in restricted/private browser contexts.
  }
}

function loadStoredControlsIntoWasm() {
  if (!state.exports || typeof state.exports.of_controls_import !== 'function') return;
  let saved = null;
  try {
    saved = window.localStorage.getItem(CONTROLS_STORAGE_KEY);
  } catch {
    saved = null;
  }
  if (!saved || saved.length === 0) return;
  withWasmString(saved, (ptr, len) => {
    state.exports.of_controls_import(ptr, len);
  });
}

function exportControlsFromWasm() {
  if (!state.exports || !state.memory || typeof state.exports.of_controls_export !== 'function') {
    return '';
  }
  const cap = 512;
  const ptr = state.exports.of_alloc(cap);
  if (!ptr) return '';
  try {
    const len = state.exports.of_controls_export(ptr, cap) >>> 0;
    return len > 0 ? readUtf8(ptr, Math.min(len, cap)) : '';
  } finally {
    state.exports.of_free(ptr, cap);
  }
}

function persistControlsFromWasm() {
  const serialized = exportControlsFromWasm();
  if (!serialized) return;
  try {
    window.localStorage.setItem(CONTROLS_STORAGE_KEY, serialized);
  } catch {
    // Ignore storage access errors in restricted/private browser contexts.
  }
}

function loadStoredCampaignIntoWasm() {
  if (!state.exports || typeof state.exports.of_campaign_import !== 'function') return;
  let saved = null;
  try {
    saved = window.localStorage.getItem(CAMPAIGN_STORAGE_KEY);
  } catch {
    saved = null;
  }
  if (!saved || saved.length === 0) return;
  withWasmString(saved, (ptr, len) => {
    state.exports.of_campaign_import(ptr, len);
  });
}

function exportCampaignFromWasm() {
  if (!state.exports || !state.memory || typeof state.exports.of_campaign_export !== 'function') {
    return '';
  }
  const cap = 1024;
  const ptr = state.exports.of_alloc(cap);
  if (!ptr) return '';
  try {
    const len = state.exports.of_campaign_export(ptr, cap) >>> 0;
    return len > 0 ? readUtf8(ptr, Math.min(len, cap)) : '';
  } finally {
    state.exports.of_free(ptr, cap);
  }
}

function persistCampaignFromWasm() {
  const serialized = exportCampaignFromWasm();
  if (!serialized) return;
  try {
    window.localStorage.setItem(CAMPAIGN_STORAGE_KEY, serialized);
  } catch {
    // Ignore storage access errors in restricted/private browser contexts.
  }
}

function resolveInitialPerfMode() {
  const params = new URLSearchParams(window.location.search);
  const perfParam = params.get('perf');
  if (perfParam !== null) {
    const norm = perfParam.trim().toLowerCase();
    if (norm === '1' || norm === 'true') return true;
    if (norm === '0' || norm === 'false') return false;
  }
  const stored = readStoredGfxMode();
  if (stored === 'perf') return true;
  if (stored === 'high') return false;
  // Auto-default mobile/touch devices to PERF mode for smooth 60 FPS out of the box.
  return isMobileOrTouchDevice();
}

function updateGfxButton() {
  if (!gfxBtnEl) return;
  gfxBtnEl.textContent = state.perfMode ? 'GFX: PERF' : 'GFX: HIGH';
  gfxBtnEl.classList.toggle('perf-active', state.perfMode);
  gfxBtnEl.setAttribute('aria-pressed', state.perfMode ? 'true' : 'false');
}

function setPerfMode(enabled, persist = true) {
  const next = Boolean(enabled);
  state.perfMode = next;
  if (persist) {
    writeStoredGfxMode(next ? 'perf' : 'high');
  }
  updateGfxButton();
  if (state.renderer) {
    state.renderer.setPerfMode(next);
  }
  syncCanvasSize();
}

if (gfxBtnEl) {
  gfxBtnEl.addEventListener('mousedown', (ev) => {
    ev.stopPropagation();
  });
  gfxBtnEl.addEventListener('click', (ev) => {
    ev.stopPropagation();
    setPerfMode(!state.perfMode, true);
    canvas.focus({ preventScroll: true });
  });
}

if (audioBtnEl) {
  audioBtnEl.addEventListener('mousedown', (ev) => {
    ev.stopPropagation();
  });
  audioBtnEl.addEventListener('click', (ev) => {
    ev.stopPropagation();
    audio.toggleMute();
    canvas.focus({ preventScroll: true });
  });
}

// ============================================================================
// Viewport Sizing & Pointer Lock Helpers
// ============================================================================
function syncCanvasSize() {
  const rect = canvas.getBoundingClientRect();
  const maxDpr = state.perfMode ? MAX_DPR_PERF : MAX_DPR_HIGH;
  const dpr = Math.min(window.devicePixelRatio || 1, maxDpr);
  const w = Math.max(1, Math.round((rect.width || window.innerWidth || 1280) * dpr));
  const h = Math.max(1, Math.round((rect.height || window.innerHeight || 720) * dpr));
  state.dpr = dpr;

  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
    state.width = w;
    state.height = h;
    if (state.exports) {
      state.exports.of_resize(w, h);
    }
    if (state.renderer) {
      state.renderer.resize(w, h);
    }
  } else {
    state.width = w;
    state.height = h;
  }
}

function updateGameplayUiState() {
  document.body.classList.toggle('in-gameplay', state.cursorLockedWanted);
  if (state.touch) {
    state.touch.setGameState(state.cursorLockedWanted, state.inLobbyTextInput);
  }
}

function registerServiceWorker() {
  if (!('serviceWorker' in navigator)) return;
  const isLocal =
    window.location.hostname === 'localhost' || window.location.hostname === '127.0.0.1';
  if (!window.isSecureContext && !isLocal) return;
  navigator.serviceWorker.register('./sw.js', { scope: './' }).catch(() => {
    // Ignore registration errors in restricted/private browser contexts.
  });
}

function requestPointerLockSafe() {
  if (!canvas.requestPointerLock) return;
  if (document.pointerLockElement === canvas) return;
  try {
    const res = canvas.requestPointerLock();
    if (res && typeof res.catch === 'function') {
      res.catch(() => {});
    }
  } catch {
    // Browser may reject pointer lock outside user gesture or in headless mode.
  }
}

function exitPointerLockSafe() {
  if (document.pointerLockElement !== canvas) return;
  if (!document.exitPointerLock) return;
  state.programmaticUnlock = true;
  try {
    document.exitPointerLock();
  } catch {
    state.programmaticUnlock = false;
  }
}

function eventToCanvasPx(ev) {
  const rect = canvas.getBoundingClientRect();
  const sx = canvas.width / Math.max(rect.width, 1);
  const sy = canvas.height / Math.max(rect.height, 1);
  return [
    (ev.clientX - rect.left) * sx,
    (ev.clientY - rect.top) * sy,
  ];
}

// ============================================================================
// Keyboard, Mouse, Wheel, Clipboard & Gamepad Input Bridge
// ============================================================================
function attachInputListeners() {
  window.addEventListener('keydown', (ev) => {
    if (!state.ready) return;
    if (ev.target && ev.target.id === 'mobile-kbd') return;
    void audio.ensureStarted();

    // Let browser/OS shortcuts (Cmd+R, Cmd+W, Cmd+Shift+I, Ctrl+R) pass through.
    if (ev.metaKey) return;

    if (state.inLobbyTextInput) {
      if (ev.code === 'Backspace') {
        ev.preventDefault();
        state.exports.of_backspace();
        return;
      }
      if (ev.code === 'Enter' || ev.code === 'NumpadEnter') {
        ev.preventDefault();
        state.exports.of_key(14, 1);
        return;
      }
      if (ev.code === 'Escape') {
        ev.preventDefault();
        state.exports.of_key(15, 1);
        return;
      }
      if (ev.key.length === 1 && !ev.ctrlKey && !ev.altKey) {
        const ch = ev.key.charCodeAt(0);
        if (ch >= 32 && ch <= 126) {
          ev.preventDefault();
          state.exports.of_text_char(ch);
          return;
        }
      }
    }

    const keyIdx = CODE_TO_KEY_IDX[ev.code];
    if (PREVENT_DEFAULT_CODES.has(ev.code) && !ev.ctrlKey) {
      ev.preventDefault();
    }
    if (keyIdx !== undefined) {
      if (ev.isTrusted !== false) {
        state.touchInputActive = false;
        if (typeof state.exports.of_set_hardware_keyboard === 'function') {
          state.exports.of_set_hardware_keyboard(1);
        }
      }
      if (typeof state.exports.of_touch_mode === 'function') {
        state.exports.of_touch_mode(0);
      }
      state.exports.of_key(keyIdx, 1);
    }
  });

  window.addEventListener('keyup', (ev) => {
    if (!state.ready) return;
    if (ev.target && ev.target.id === 'mobile-kbd') return;
    const keyIdx = CODE_TO_KEY_IDX[ev.code];
    if (keyIdx !== undefined) {
      state.exports.of_key(keyIdx, 0);
    }
  });

  window.addEventListener('paste', (ev) => {
    if (!state.ready || !state.inLobbyTextInput) return;
    const text = ev.clipboardData ? ev.clipboardData.getData('text') : '';
    if (!text) return;
    ev.preventDefault();
    for (let i = 0; i < text.length; ++i) {
      const ch = text.charCodeAt(i);
      if (ch >= 32 && ch <= 126) {
        state.exports.of_text_char(ch);
      }
    }
  });

  canvas.addEventListener('contextmenu', (ev) => {
    ev.preventDefault();
  });

  canvas.addEventListener('webglcontextlost', (ev) => {
    ev.preventDefault();
    state.ready = false;
    showFatalError('WebGL2 GPU context was lost. Reload the page to restore rendering.');
  });

  window.addEventListener('mousemove', (ev) => {
    if (!state.ready) return;
    if (state.touch && state.touch.isSyntheticMouseSuppressed()) return;
    const [x, y] = eventToCanvasPx(ev);
    let dx = ev.movementX || 0;
    let dy = ev.movementY || 0;
    if (document.pointerLockElement === canvas && state.lockSettleEvents > 0) {
      dx = 0;
      dy = 0;
      state.lockSettleEvents -= 1;
    }
    if (Math.hypot(dx, dy) > 1.0 && typeof state.exports.of_touch_mode === 'function') {
      state.exports.of_touch_mode(0);
    }
    state.exports.of_mouse_move(x, y, dx, dy);
  });

  canvas.addEventListener('mousedown', (ev) => {
    if (!state.ready) return;
    if (state.touch && state.touch.isSyntheticMouseSuppressed()) return;
    void audio.ensureStarted();
    canvas.focus({ preventScroll: true });

    const [x, y] = eventToCanvasPx(ev);
    if (typeof state.exports.of_touch_mode === 'function') {
      state.exports.of_touch_mode(0);
    }
    state.exports.of_mouse_move(x, y, 0, 0);
    state.exports.of_mouse_button(ev.button >>> 0, 1);

    const touchEnabled = state.touch && state.touch.getStats().enabled;
    if (state.cursorLockedWanted && !touchEnabled && document.pointerLockElement !== canvas) {
      requestPointerLockSafe();
    }
    if (ev.button === 1 || ev.button === 2) {
      ev.preventDefault();
    }
  });

  window.addEventListener('mouseup', (ev) => {
    if (!state.ready) return;
    if (state.touch && state.touch.isSyntheticMouseSuppressed()) return;
    const [x, y] = eventToCanvasPx(ev);
    if (typeof state.exports.of_touch_mode === 'function') {
      state.exports.of_touch_mode(0);
    }
    state.exports.of_mouse_move(x, y, 0, 0);
    state.exports.of_mouse_button(ev.button >>> 0, 0);
  });

  canvas.addEventListener('wheel', (ev) => {
    if (!state.ready) return;
    ev.preventDefault();
    const precise = ev.deltaMode === 0 ? 1 : 0;
    const dy = ev.deltaMode === 2 ? -ev.deltaY * 4.0 : -ev.deltaY;
    if (typeof state.exports.of_touch_mode === 'function') {
      state.exports.of_touch_mode(0);
    }
    state.exports.of_wheel(dy, precise);
  }, { passive: false });

  document.addEventListener('pointerlockchange', () => {
    const nowLocked = document.pointerLockElement === canvas;
    document.body.classList.toggle('pointer-locked', nowLocked);
    if (state.exports) {
      state.exports.of_set_cursor_locked(nowLocked ? 1 : 0);
    }
    if (nowLocked) {
      state.lockSettleEvents = 2;
    } else if (
      state.wasPointerLocked &&
      state.cursorLockedWanted &&
      !state.programmaticUnlock &&
      document.visibilityState === 'visible' &&
      state.exports
    ) {
      // Browser swallows the Escape keydown when exiting Pointer Lock; forward a clean pause pulse.
      state.exports.of_key(15, 1);
      state.pendingEscRelease = true;
    }
    state.programmaticUnlock = false;
    state.wasPointerLocked = nowLocked;
    updateGameplayUiState();
  });

  window.addEventListener('blur', () => {
    if (state.exports) {
      state.exports.of_clear_inputs();
    }
  });

  document.addEventListener('visibilitychange', () => {
    if (document.hidden && state.exports) {
      state.exports.of_clear_inputs();
    }
  });

  window.addEventListener('gamepaddisconnected', (ev) => {
    if (ev && ev.gamepad) {
      state.gamepadBaselines.delete(`${ev.gamepad.index}:${ev.gamepad.id || ''}`);
      if (state.activeGamepad && state.activeGamepad.index === ev.gamepad.index) {
        state.activeGamepad = null;
      }
    }
  });

  if (typeof ResizeObserver === 'function') {
    const ro = new ResizeObserver(() => syncCanvasSize());
    ro.observe(canvas);
  }
  window.addEventListener('resize', () => syncCanvasSize());
}

// ============================================================================
// Multi-Profile Web Gamepad Mapper (Standard + Raw HID macOS/USB/BT)
// ============================================================================
function clampRange(v, lo, hi) {
  if (!Number.isFinite(v)) return 0;
  return v < lo ? lo : (v > hi ? hi : v);
}

function sanitizeGamepadAxis(v) {
  return clampRange(v, -1, 1);
}

function readButtonPressed(btn) {
  return Boolean(btn && (btn.pressed || (Number.isFinite(btn.value) && btn.value > 0.5)));
}

function readButtonTrigger(btn) {
  if (!btn) return 0;
  const val = Number.isFinite(btn.value) ? clampRange(btn.value, 0, 1) : 0;
  return btn.pressed ? Math.max(val, 1) : val;
}

// Normalizes an analog trigger axis resting at -1.0 (pulled -> +1.0) into [0.0, 1.0].
// Uses the captured resting baseline so uninitialized 0.0 axes never auto-fire at rest.
function normNeg1To1(val, base) {
  if (!Number.isFinite(val)) return 0;
  const v = clampRange(val, -1, 1);
  const b = Number.isFinite(base) ? clampRange(base, -1, 1) : -1;
  if (b <= -0.5) {
    return clampRange((v - b) / Math.max(1 - b, 0.001), 0, 1);
  }
  if (v <= -0.5) return 0;
  const zeroFloor = Math.max(b, 0);
  return clampRange((v - zeroFloor) / Math.max(1 - zeroFloor, 0.001), 0, 1);
}

// Decodes standard HID 8-way POV hat axis (axes[9] in [-1..+1], neutral > 1.05 or ~0.0).
// Exact compass steps: 2*k/7 - 1 for k=0..7 (N, NE, E, SE, S, SW, W, NW).
function decodePovHatAxis(val) {
  if (!Number.isFinite(val) || val < -1.05 || val > 1.05 || Math.abs(val) < 0.04) {
    return 0;
  }
  let bestIdx = -1;
  let bestDist = 0.1;
  for (let k = 0; k < 8; ++k) {
    const target = (2 * k) / 7 - 1;
    const dist = Math.abs(val - target);
    if (dist < bestDist) {
      bestDist = dist;
      bestIdx = k;
    }
  }
  let mask = 0;
  if (bestIdx === 0 || bestIdx === 1 || bestIdx === 7) mask |= 1 << 8;  // DpadUp
  if (bestIdx === 3 || bestIdx === 4 || bestIdx === 5) mask |= 1 << 9;  // DpadDown
  if (bestIdx === 5 || bestIdx === 6 || bestIdx === 7) mask |= 1 << 10; // DpadLeft
  if (bestIdx === 1 || bestIdx === 2 || bestIdx === 3) mask |= 1 << 11; // DpadRight
  return mask;
}

function isDigitalHatVal(val) {
  if (!Number.isFinite(val)) return false;
  return Math.abs(val) < 0.05 || Math.abs(Math.abs(val) - 1) < 0.05;
}

function decodeDigitalHatAxes(axX, axY, baseX, baseY) {
  const bx = Number.isFinite(baseX) ? baseX : 0;
  const by = Number.isFinite(baseY) ? baseY : 0;
  if (Math.abs(bx) >= 0.05 || Math.abs(by) >= 0.05) return null;
  if (!isDigitalHatVal(axX) || !isDigitalHatVal(axY)) return null;
  let mask = 0;
  if (axY <= -0.5) mask |= 1 << 8;  // DpadUp
  if (axY >= 0.5) mask |= 1 << 9;   // DpadDown
  if (axX <= -0.5) mask |= 1 << 10; // DpadLeft
  if (axX >= 0.5) mask |= 1 << 11;  // DpadRight
  return mask;
}

function mapWebGamepad(gp, baselineAxes) {
  const axes = gp && gp.axes ? gp.axes : [];
  const btns = gp && gp.buttons ? gp.buttons : [];
  const mapping = gp && gp.mapping ? String(gp.mapping) : '';
  const id = gp && gp.id ? String(gp.id).toLowerCase() : '';
  const hasBaseline = Array.isArray(baselineAxes) && baselineAxes.length > 0;
  const baseAt = (idx) => {
    if (hasBaseline && Number.isFinite(baselineAxes[idx])) return baselineAxes[idx];
    return Number.isFinite(axes[idx]) ? axes[idx] : 0;
  };
  const pressed = (idx) => readButtonPressed(btns[idx]);

  let profile = 'standard';
  let lx = 0;
  let ly = 0;
  let rx = 0;
  let ry = 0;
  let lt = 0;
  let rt = 0;
  let mask = 0;
  let triggerAxes = null;

  const isXboxVendor =
    id.includes('xbox') ||
    id.includes('045e') ||
    id.includes('xinput') ||
    id.includes('8bitdo') ||
    id.includes('microsoft');
  const isSwitchVendor =
    id.includes('057e') ||
    id.includes('nintendo') ||
    id.includes('pro controller');

  if (mapping === 'standard') {
    profile = 'standard';
    lx = sanitizeGamepadAxis(axes[0]);
    ly = -sanitizeGamepadAxis(axes[1]); // +1 = up, -1 = down
    rx = sanitizeGamepadAxis(axes[2]);
    ry = -sanitizeGamepadAxis(axes[3]); // +1 = up, -1 = down
    lt = readButtonTrigger(btns[6]);
    rt = readButtonTrigger(btns[7]);

    // Safety fallback if standard-mapped device exposes analog triggers on axes[4]/axes[5]
    // instead of (or with missing) buttons[6]/buttons[7].
    const hasNegTriggerAxes =
      axes.length >= 6 && baseAt(4) <= -0.85 && baseAt(5) <= -0.85;
    if (btns.length < 8 || (lt === 0 && rt === 0 && hasNegTriggerAxes)) {
      if (axes.length >= 6) {
        lt = Math.max(lt, normNeg1To1(axes[4], hasBaseline ? baselineAxes[4] : -1));
        rt = Math.max(rt, normNeg1To1(axes[5], hasBaseline ? baselineAxes[5] : -1));
        if (hasNegTriggerAxes) {
          triggerAxes = [4, 5];
        }
      }
    }

    if (pressed(0)) mask |= 1 << 0;  // A
    if (pressed(1)) mask |= 1 << 1;  // B
    if (pressed(2)) mask |= 1 << 2;  // X
    if (pressed(3)) mask |= 1 << 3;  // Y
    if (pressed(4)) mask |= 1 << 4;  // LB
    if (pressed(5)) mask |= 1 << 5;  // RB
    if (pressed(10)) mask |= 1 << 6; // L3
    if (pressed(11)) mask |= 1 << 7; // R3
    if (pressed(12)) mask |= 1 << 8; // DpadUp
    if (pressed(13)) mask |= 1 << 9; // DpadDown
    if (pressed(14)) mask |= 1 << 10; // DpadLeft
    if (pressed(15)) mask |= 1 << 11; // DpadRight
    if (pressed(9)) mask |= 1 << 12; // Menu / Start
    if (pressed(8)) mask |= 1 << 13; // View / Back
  } else if (
    !isXboxVendor &&
    !isSwitchVendor &&
    axes.length >= 6 &&
    btns.length >= 12 &&
    (id.includes('054c') ||
      id.includes('dualsense') ||
      id.includes('dualshock') ||
      id.includes('playstation') ||
      id.includes('wireless controller'))
  ) {
    // Raw HID DualShock 4 / DualSense
    profile = 'raw-playstation';
    triggerAxes = [3, 4];
    lx = sanitizeGamepadAxis(axes[0]);
    ly = -sanitizeGamepadAxis(axes[1]);
    rx = sanitizeGamepadAxis(axes[2]);
    ry = -sanitizeGamepadAxis(axes[5] ?? axes[3]);
    lt = Math.max(
      normNeg1To1(axes[3], hasBaseline ? baselineAxes[3] : -1),
      btns[6] && btns[6].pressed ? 1 : 0,
    );
    rt = Math.max(
      normNeg1To1(axes[4], hasBaseline ? baselineAxes[4] : -1),
      btns[7] && btns[7].pressed ? 1 : 0,
    );

    if (pressed(1)) mask |= 1 << 0;  // A (Cross)
    if (pressed(2)) mask |= 1 << 1;  // B (Circle)
    if (pressed(0)) mask |= 1 << 2;  // X (Square)
    if (pressed(3)) mask |= 1 << 3;  // Y (Triangle)
    if (pressed(4)) mask |= 1 << 4;  // LB (L1)
    if (pressed(5)) mask |= 1 << 5;  // RB (R1)
    if (pressed(10)) mask |= 1 << 6; // L3
    if (pressed(11)) mask |= 1 << 7; // R3
    if (pressed(9)) mask |= 1 << 12; // Menu (Options)
    if (pressed(8)) mask |= 1 << 13; // View (Share/Create)

    if (axes.length >= 10) {
      mask |= decodePovHatAxis(axes[9]);
    } else if (btns.length >= 18) {
      if (pressed(14)) mask |= 1 << 8;  // DpadUp
      if (pressed(15)) mask |= 1 << 9;  // DpadDown
      if (pressed(16)) mask |= 1 << 10; // DpadLeft
      if (pressed(17)) mask |= 1 << 11; // DpadRight
    }
  } else if (isSwitchVendor) {
    // Raw HID Nintendo Switch Pro / Joy-Con (digital ZL/ZR triggers)
    profile = 'raw-switch';
    lx = sanitizeGamepadAxis(axes[0]);
    ly = -sanitizeGamepadAxis(axes[1]);
    rx = sanitizeGamepadAxis(axes[2]);
    ry = -sanitizeGamepadAxis(axes[3]);
    lt = readButtonTrigger(btns[6]);
    rt = readButtonTrigger(btns[7]);

    if (pressed(1)) mask |= 1 << 0;  // A
    if (pressed(0)) mask |= 1 << 1;  // B
    if (pressed(3)) mask |= 1 << 2;  // X
    if (pressed(2)) mask |= 1 << 3;  // Y
    if (pressed(4)) mask |= 1 << 4;  // LB
    if (pressed(5)) mask |= 1 << 5;  // RB
    if (pressed(10)) mask |= 1 << 6; // L3
    if (pressed(11)) mask |= 1 << 7; // R3
    if (pressed(9)) mask |= 1 << 12; // Menu (+)
    if (pressed(8)) mask |= 1 << 13; // View (-)

    if (axes.length >= 10) {
      mask |= decodePovHatAxis(axes[9]);
    } else if (btns.length >= 16) {
      if (pressed(12)) mask |= 1 << 8;
      if (pressed(13)) mask |= 1 << 9;
      if (pressed(14)) mask |= 1 << 10;
      if (pressed(15)) mask |= 1 << 11;
    }
  } else {
    // Raw HID Xbox / XInput / 8BitDo / Generic
    const isXpad25 = axes.length >= 6 && baseAt(2) <= -0.85 && baseAt(5) <= -0.85;
    const isXbox45 =
      !isXpad25 &&
      axes.length >= 6 &&
      (baseAt(4) <= -0.85 || baseAt(5) <= -0.85 || isXboxVendor);

    if (isXpad25) {
      profile = 'raw-xpad-2-5';
      triggerAxes = [2, 5];
      lx = sanitizeGamepadAxis(axes[0]);
      ly = -sanitizeGamepadAxis(axes[1]);
      lt = normNeg1To1(axes[2], hasBaseline ? baselineAxes[2] : -1);
      rx = sanitizeGamepadAxis(axes[3]);
      ry = -sanitizeGamepadAxis(axes[4]);
      rt = normNeg1To1(axes[5], hasBaseline ? baselineAxes[5] : -1);
    } else if (isXbox45) {
      profile = 'raw-xbox-4-5';
      triggerAxes = [4, 5];
      lx = sanitizeGamepadAxis(axes[0]);
      ly = -sanitizeGamepadAxis(axes[1]);
      rx = sanitizeGamepadAxis(axes[2]);
      ry = -sanitizeGamepadAxis(axes[3]);
      lt = normNeg1To1(axes[4], hasBaseline ? baselineAxes[4] : -1);
      rt = normNeg1To1(axes[5], hasBaseline ? baselineAxes[5] : -1);
    } else {
      profile = 'raw-generic';
      lx = sanitizeGamepadAxis(axes[0]);
      ly = -sanitizeGamepadAxis(axes[1]);
      rx = sanitizeGamepadAxis(axes[2]);
      ry = -sanitizeGamepadAxis(axes[3]);
      lt = readButtonTrigger(btns[6]);
      rt = readButtonTrigger(btns[7]);
    }

    if (pressed(0)) mask |= 1 << 0; // A
    if (pressed(1)) mask |= 1 << 1; // B
    if (pressed(2)) mask |= 1 << 2; // X
    if (pressed(3)) mask |= 1 << 3; // Y
    if (pressed(4)) mask |= 1 << 4; // LB
    if (pressed(5)) mask |= 1 << 5; // RB

    // Never map btns[6]/btns[7] to lt/rt when trigger axes are detected.
    if (isXpad25) {
      if (pressed(6)) mask |= 1 << 13; // View / Back
      if (pressed(7)) mask |= 1 << 12; // Menu / Start
      if (btns.length >= 11) {
        if (pressed(9)) mask |= 1 << 6;  // L3
        if (pressed(10)) mask |= 1 << 7; // R3
      } else {
        if (pressed(8)) mask |= 1 << 6;
        if (pressed(9)) mask |= 1 << 7;
      }
    } else if (isXbox45 && btns.length <= 11) {
      if (pressed(6)) mask |= 1 << 13; // View / Back
      if (pressed(7)) mask |= 1 << 12; // Menu / Start
      if (btns.length === 11) {
        if (pressed(9)) mask |= 1 << 6;
        if (pressed(10)) mask |= 1 << 7;
      } else {
        if (pressed(8)) mask |= 1 << 6;
        if (pressed(9)) mask |= 1 << 7;
      }
    } else {
      if (pressed(10)) mask |= 1 << 6; // L3
      if (pressed(11)) mask |= 1 << 7; // R3
      if (pressed(9)) mask |= 1 << 12; // Menu / Start
      if (pressed(8)) mask |= 1 << 13; // View / Back
    }

    // D-pad decoding: POV hat axis (axes[9]), digital hat axes (axes[6]/axes[7] when length === 8),
    // single-axis POV hat (axes[6] when length === 7 and resting > 1.05), or button fallbacks.
    let hatHandled = false;
    if (axes.length >= 10) {
      mask |= decodePovHatAxis(axes[9]);
      hatHandled = true;
    } else if (axes.length === 8) {
      const digitalMask = decodeDigitalHatAxes(
        axes[6],
        axes[7],
        hasBaseline ? baselineAxes[6] : 0,
        hasBaseline ? baselineAxes[7] : 0,
      );
      if (digitalMask !== null) {
        mask |= digitalMask;
        hatHandled = true;
      }
    } else if (
      axes.length === 7 &&
      ((hasBaseline && Math.abs(baselineAxes[6]) > 1.05) || Math.abs(axes[6]) > 1.05)
    ) {
      mask |= decodePovHatAxis(axes[6]);
      hatHandled = true;
    }

    if (!hatHandled) {
      if (btns.length >= 16) {
        if (pressed(12)) mask |= 1 << 8;  // DpadUp
        if (pressed(13)) mask |= 1 << 9;  // DpadDown
        if (pressed(14)) mask |= 1 << 10; // DpadLeft
        if (pressed(15)) mask |= 1 << 11; // DpadRight
      } else if (btns.length >= 15) {
        if (pressed(11)) mask |= 1 << 8;  // DpadUp
        if (pressed(12)) mask |= 1 << 9;  // DpadDown
        if (pressed(13)) mask |= 1 << 10; // DpadLeft
        if (pressed(14)) mask |= 1 << 11; // DpadRight
      }
    }
  }

  return {
    profile,
    lx,
    ly,
    rx,
    ry,
    lt: clampRange(lt, 0, 1),
    rt: clampRange(rt, 0, 1),
    mask: mask >>> 0,
    triggerAxes,
  };
}

function getOrUpdateGamepadBaseline(gp) {
  const key = `${gp.index}:${gp.id || ''}`;
  const axes = gp.axes || [];
  let baseline = state.gamepadBaselines.get(key);
  if (!baseline || baseline.length !== axes.length) {
    baseline = Array.from(axes, (v) => (Number.isFinite(v) ? v : 0));
    state.gamepadBaselines.set(key, baseline);
    return baseline;
  }

  // Upgrade all-zero initial snapshots once the first idle HID report settles resting -1.0 triggers.
  const allNearZero = baseline.every((v) => Math.abs(v) < 0.05);
  if (allNearZero && axes.length >= 6) {
    const btns = gp.buttons || [];
    let anyPressed = false;
    for (let i = 0; i < btns.length; ++i) {
      if (readButtonPressed(btns[i])) {
        anyPressed = true;
        break;
      }
    }
    const leftStickCentered =
      Math.abs(axes[0] || 0) < 0.15 && Math.abs(axes[1] || 0) < 0.15;
    if (!anyPressed && leftStickCentered) {
      const pair45 =
        axes[4] <= -0.85 &&
        axes[5] <= -0.85 &&
        Math.abs(axes[2] || 0) < 0.15 &&
        Math.abs(axes[3] || 0) < 0.15;
      const pair25 =
        axes[2] <= -0.85 &&
        axes[5] <= -0.85 &&
        Math.abs(axes[3] || 0) < 0.15 &&
        Math.abs(axes[4] || 0) < 0.15;
      const pair34 =
        axes[3] <= -0.85 &&
        axes[4] <= -0.85 &&
        Math.abs(axes[2] || 0) < 0.15 &&
        Math.abs(axes[5] || 0) < 0.15;
      if (pair45 || pair25 || pair34) {
        for (let i = 0; i < axes.length; ++i) {
          baseline[i] = Number.isFinite(axes[i]) ? axes[i] : 0;
        }
      }
    }
  }
  return baseline;
}

function selectActiveGamepad(pads) {
  let gp = null;
  const activeKeys = new Set();
  if (pads) {
    for (let i = 0; i < pads.length; ++i) {
      const pad = pads[i];
      if (pad && pad.connected) {
        activeKeys.add(`${pad.index}:${pad.id || ''}`);
        if (!gp) gp = pad;
        if (pad.mapping === 'standard' && gp.mapping !== 'standard') {
          gp = pad;
        }
      }
    }
  }
  return { gp, activeKeys };
}

function pollGamepad() {
  if (!state.exports) return;
  const getGamepads =
    typeof navigator.getGamepads === 'function'
      ? () => navigator.getGamepads()
      : (typeof navigator.webkitGetGamepads === 'function'
          ? () => navigator.webkitGetGamepads()
          : null);
  if (!getGamepads) return;
  const { gp, activeKeys } = selectActiveGamepad(getGamepads());

  for (const key of state.gamepadBaselines.keys()) {
    if (!activeKeys.has(key)) {
      state.gamepadBaselines.delete(key);
    }
  }

  if (!gp) {
    state.activeGamepad = null;
    state.lastGamepad = {
      connected: false,
      id: '',
      mapping: '',
      profile: 'none',
      lt: 0,
      rt: 0,
      mask: 0,
    };
    if (state.gamepadWasConnected) {
      state.gamepadWasConnected = false;
      state.exports.of_gamepad(0, 0, 0, 0, 0, 0, 0, 0);
    }
    return;
  }

  state.activeGamepad = gp;
  state.gamepadWasConnected = true;
  const baseline = getOrUpdateGamepadBaseline(gp);
  const mapped = mapWebGamepad(gp, baseline);

  // Learn resting -1.0 baseline on known trigger axes if they started uninitialized at 0.0.
  if (mapped.triggerAxes && gp.axes) {
    for (const idx of mapped.triggerAxes) {
      if (baseline[idx] > -0.5 && Number.isFinite(gp.axes[idx]) && gp.axes[idx] <= -0.85) {
        baseline[idx] = gp.axes[idx];
      }
    }
  }

  state.lastGamepad = {
    connected: true,
    id: gp.id || '',
    mapping: gp.mapping || '',
    profile: mapped.profile,
    lt: mapped.lt,
    rt: mapped.rt,
    mask: mapped.mask,
  };

  const hasGamepadActivity =
    Math.abs(mapped.lx) > 0.15 ||
    Math.abs(mapped.ly) > 0.15 ||
    Math.abs(mapped.rx) > 0.15 ||
    Math.abs(mapped.ry) > 0.15 ||
    mapped.lt > 0.1 ||
    mapped.rt > 0.1 ||
    mapped.mask !== 0;
  if (hasGamepadActivity) {
    state.touchInputActive = false;
  }

  state.exports.of_gamepad(
    1,
    mapped.lx,
    mapped.ly,
    mapped.rx,
    mapped.ry,
    mapped.lt,
    mapped.rt,
    mapped.mask,
  );
}

// ============================================================================
// Web Controller & Mobile Haptics Bridge (W3C Gamepad Haptics + Mobile Vibrate)
// ============================================================================
// Crisp multi-beat mobile vibration arrays [buzzMs, pauseMs, buzzMs] keyed by
// packed cueTag (cue_id + 1, 1..=22) for signature high-impact events (PRD 062).
const MOBILE_HAPTIC_WAVEFORMS = Object.freeze({
  1: [38, 28, 52],   // KillConfirm
  2: [45, 25, 75],   // ShieldBreak
  3: [35, 35, 65],   // CpCapture
  15: [28, 20, 34],  // HeadshotConfirm
  21: [85, 35, 110], // SubsystemDestroy
  22: [90, 30, 70],  // PlayerEliminated
});

function dispatchWebHaptic(packed) {
  const p = packed >>> 0;
  if (p === 0) return;

  const duration = p & 0xff;
  const strongMagnitude = ((p >>> 8) & 0xff) / 255;
  const weakMagnitude = ((p >>> 16) & 0xff) / 255;
  const cueTag = (p >>> 24) & 0xff;
  let device = 'none';

  const gp = state.activeGamepad;
  const useGamepad = Boolean(
    gp && gp.connected && state.lastGamepad.connected && !state.touchInputActive,
  );
  if (
    useGamepad &&
    gp.vibrationActuator &&
    typeof gp.vibrationActuator.playEffect === 'function'
  ) {
    device = 'gamepad-dual-rumble';
    try {
      const res = gp.vibrationActuator.playEffect('dual-rumble', {
        startDelay: 0,
        duration,
        strongMagnitude,
        weakMagnitude,
      });
      if (res && typeof res.catch === 'function') {
        res.catch(() => {});
      }
    } catch {
      // Ignore browser actuator rejections (e.g., unfocused tab or unsupported effect).
    }
  } else if (
    useGamepad &&
    gp.hapticActuators &&
    gp.hapticActuators[0] &&
    typeof gp.hapticActuators[0].pulse === 'function'
  ) {
    device = 'gamepad-pulse';
    try {
      const res = gp.hapticActuators[0].pulse(
        Math.max(strongMagnitude, weakMagnitude),
        duration,
      );
      if (res && typeof res.catch === 'function') {
        res.catch(() => {});
      }
    } catch {
      // Ignore legacy actuator rejections.
    }
  } else if (typeof navigator.vibrate === 'function') {
    device = 'navigator-vibrate';
    try {
      const waveform = MOBILE_HAPTIC_WAVEFORMS[cueTag];
      if (waveform) {
        navigator.vibrate(waveform);
      } else {
        navigator.vibrate(Math.max(28, Math.min(duration, 180)));
      }
    } catch {
      // Ignore vibration rejections outside user gesture.
    }
  }

  state.haptics.lastPacked = p;
  state.haptics.count += 1;
  state.haptics.lastDevice = device;
}

// ============================================================================
// URL Invite Parameter Wiring (?room=XK42&name=PILOT&server=wss://...)
// ============================================================================
function applyUrlParams() {
  const params = new URLSearchParams(window.location.search);
  const server = (params.get('server') || '').trim();
  const room = (params.get('room') || '').trim();
  const name = (params.get('name') || '').trim();
  const autoJoinParam = params.get('autojoin');

  if (server.length > 0) {
    withWasmString(server, (ptr, len) => {
      state.exports.of_set_server_url(ptr, len);
    });
  }

  const autoJoin = autoJoinParam !== null
    ? (autoJoinParam !== '0' && autoJoinParam.toLowerCase() !== 'false' ? 1 : 0)
    : (room.length > 0 ? 1 : 0);

  if (room.length > 0 || name.length > 0 || autoJoin !== 0) {
    const roomBytes = textEncoder.encode(room);
    const nameBytes = textEncoder.encode(name);
    withWasmBytes(roomBytes, (rPtr, rLen) => {
      withWasmBytes(nameBytes, (nPtr, nLen) => {
        state.exports.of_configure_mp(rPtr, rLen, nPtr, nLen, autoJoin >>> 0);
      });
    });
  }
}

// ============================================================================
// Main Simulation & Render Loop
// ============================================================================
function frameLoop(now) {
  requestAnimationFrame(frameLoop);
  if (!state.ready) return;

  const dtSec = state.lastFrameTime > 0
    ? Math.min(Math.max((now - state.lastFrameTime) * 0.001, 0), 0.1)
    : 1 / 60;
  state.lastFrameTime = now;

  pollGamepad();

  const flags = state.exports.of_frame(dtSec) >>> 0;
  state.flags = flags;

  if (typeof state.exports.of_haptics_take === 'function') {
    const packedHaptic = state.exports.of_haptics_take() >>> 0;
    if (packedHaptic !== 0) {
      dispatchWebHaptic(packedHaptic);
    }
  }

  if (state.pendingEscRelease) {
    state.pendingEscRelease = false;
    state.exports.of_key(15, 0);
  }

  // Persist remapped controls / tuning to localStorage whenever modified in-game
  if ((flags & FLAG_CONTROLS_DIRTY) !== 0) {
    persistControlsFromWasm();
  }
  // Persist Galactic Campaign V1 state to localStorage whenever modified
  if ((flags & FLAG_CAMPAIGN_DIRTY) !== 0) {
    persistCampaignFromWasm();
  }

  // Re-upload Terrain (0) and PlanetSphere (23) whenever a map swap/generation occurs
  if ((flags & FLAG_MAP_MESHES_DIRTY) !== 0) {
    state.exports.of_rebuild_map_meshes();
    state.renderer.uploadMesh(MESH_ID_TERRAIN, state.exports, state.memory);
    state.renderer.uploadMesh(MESH_ID_PLANET_SPHERE, state.exports, state.memory);
  }

  const wantLock = (flags & FLAG_CURSOR_LOCKED) !== 0;
  const nextLobbyText = (flags & FLAG_IN_LOBBY_TEXT_INPUT) !== 0;
  const lockChanged = wantLock !== state.cursorLockedWanted;
  const lobbyChanged = nextLobbyText !== state.inLobbyTextInput;
  state.inLobbyTextInput = nextLobbyText;
  if (lockChanged) {
    state.cursorLockedWanted = wantLock;
    if (!wantLock && document.pointerLockElement === canvas) {
      exitPointerLockSafe();
    }
  }
  if (lockChanged || lobbyChanged) {
    updateGameplayUiState();
  }

  state.lastRenderStats = state.renderer.render(state.exports, state.memory);
  state.frames += 1;

  state.fpsAccumTime += dtSec;
  state.fpsAccumFrames += 1;
  if (state.fpsAccumTime >= 0.5) {
    state.fps = Math.round(state.fpsAccumFrames / state.fpsAccumTime);
    state.fpsAccumTime = 0;
    state.fpsAccumFrames = 0;
  }
}

// ============================================================================
// QA & Telemetry Debug Hook
// ============================================================================
window.__orbitalFront = {
  setPerfMode(enabled) {
    setPerfMode(enabled, true);
  },
  exportControls() {
    return exportControlsFromWasm();
  },
  importControls(text) {
    if (!state.exports || typeof state.exports.of_controls_import !== 'function') return;
    withWasmString(String(text || ''), (ptr, len) => {
      state.exports.of_controls_import(ptr, len);
    });
    persistControlsFromWasm();
  },
  exportCampaign() {
    return exportCampaignFromWasm();
  },
  importCampaign(text) {
    if (!state.exports || typeof state.exports.of_campaign_import !== 'function') return 0;
    let ok = 0;
    withWasmString(String(text || ''), (ptr, len) => {
      ok = state.exports.of_campaign_import(ptr, len) >>> 0;
    });
    if (ok) persistCampaignFromWasm();
    return ok;
  },
  getStats() {
    return {
      ready: state.ready,
      frames: state.frames,
      fps: state.fps,
      width: state.width,
      height: state.height,
      dpr: state.dpr,
      perfMode: state.renderer ? state.renderer.perfMode : state.perfMode,
      shadowSize: state.renderer ? state.renderer.shadowSize : 0,
      hdrFloat: state.renderer ? state.renderer.hdrFloatSupported : false,
      drawCalls: state.lastRenderStats.drawCalls,
      instances: state.lastRenderStats.instances,
      hudQuads: state.lastRenderStats.hudQuads,
      lightCount: state.lastRenderStats.lightCount,
      flags: state.flags,
      cursorLockedWanted: state.cursorLockedWanted,
      pointerLocked: document.pointerLockElement === canvas,
      inLobbyTextInput: state.inLobbyTextInput,
      audioState: audio.ctx ? audio.ctx.state : 'uninitialized',
      audioMode: audio.mode,
      audioMuted: audio.muted,
      gamepad: { ...state.lastGamepad },
      haptics: { ...state.haptics },
      touch: state.touch
        ? state.touch.getStats()
        : { active: false, enabled: false, fullscreen: false, portrait: window.innerHeight > window.innerWidth },
      wasmMemoryBytes: state.memory ? state.memory.buffer.byteLength : 0,
      lastError: state.lastError,
    };
  },
};

// ============================================================================
// Boot Sequence
// ============================================================================
async function boot() {
  try {
    setProgress(18, 'INITIALIZING WEBGL2 HDR PIPELINE...');
    state.perfMode = resolveInitialPerfMode();
    updateGfxButton();
    syncCanvasSize();
    const renderer = new WebGL2Renderer(canvas, { perfMode: state.perfMode });
    state.renderer = renderer;

    setProgress(42, 'LOADING ORBITAL FRONT WASM...');
    const wasmResult = await loadWasmModule(buildWasmImports());
    state.exports = wasmResult.instance.exports;
    state.memory = state.exports.memory;

    setProgress(68, 'GENERATING BATTLEFIELD & MESHES...');
    const params = new URLSearchParams(window.location.search);
    const seedParam = Number.parseInt(params.get('seed') || '', 10);
    const seed = Number.isFinite(seedParam) && seedParam > 0 ? (seedParam >>> 0) : 42;
    state.exports.of_init(seed, state.width, state.height);
    const initialTouch = isMobileOrTouchDevice();
    state.touchInputActive = initialTouch;
    if (typeof state.exports.of_set_hardware_keyboard === 'function') {
      state.exports.of_set_hardware_keyboard(initialTouch ? 0 : 1);
    }
    if (typeof state.exports.of_touch_mode === 'function') {
      state.exports.of_touch_mode(initialTouch ? 1 : 0);
    }
    loadStoredControlsIntoWasm();
    loadStoredCampaignIntoWasm();
    applyUrlParams();

    setProgress(84, 'COMPILING SHADERS & BAKING PBR TEXTURES...');
    renderer.initPrograms(state.exports, state.memory);
    renderer.uploadTextures(state.exports, state.memory);
    renderer.uploadAllMeshes(state.exports, state.memory);

    attachInputListeners();
    state.touch = createTouchController({
      canvas,
      getExports: () => state.exports,
      eventToCanvasPx,
      onUserGesture: () => {
        void audio.ensureStarted();
      },
      onTouchActivity: () => {
        state.touchInputActive = true;
      },
      onSyncCanvasSize: syncCanvasSize,
    });
    registerServiceWorker();
    state.ready = true;
    setProgress(100, 'READY FOR DEPLOYMENT');

    // Run one immediate synchronous frame before hiding splash so first revealed frame is rendered.
    const initFlags = state.exports.of_frame(0) >>> 0;
    state.flags = initFlags;
    state.cursorLockedWanted = (initFlags & FLAG_CURSOR_LOCKED) !== 0;
    state.inLobbyTextInput = (initFlags & FLAG_IN_LOBBY_TEXT_INPUT) !== 0;
    state.lastRenderStats = renderer.render(state.exports, state.memory);
    state.frames = 1;
    updateGameplayUiState();

    if (splashEl) splashEl.classList.add('hidden');
    requestAnimationFrame(frameLoop);
  } catch (err) {
    showFatalError(err);
  }
}

void boot();

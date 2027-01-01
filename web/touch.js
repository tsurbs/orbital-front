// ORBITAL FRONT — Mobile Multi-Touch Controls, Landscape Fullscreen & Native Keyboard Bridge
// Zero dependencies, pure ES module. Hidden completely on desktop non-touch browsers
// unless ?touch=1 is passed or a real touch event occurs.

const KEY_Q = 4;
const KEY_E = 5;
const KEY_R = 6;
const KEY_C = 8;
const KEY_SPACE = 10;
const KEY_SHIFT = 11;
const KEY_ENTER = 14;
const KEY_ESCAPE = 15;
const KEY_M = 38;
const KEY_X = 42;

const JOY_RADIUS = 46;
const JOY_DEADZONE = 0.12;
const JOY_SPRINT_THRESHOLD = 0.86;
const TOUCH_LOOK_SENS = 1.85;
const SYNTHETIC_MOUSE_GUARD_MS = 500;

function clamp(v, lo, hi) {
  return v < lo ? lo : (v > hi ? hi : v);
}

export function parseTouchQueryParam() {
  const params = new URLSearchParams(window.location.search);
  const raw = params.get('touch');
  if (raw === null) return null;
  const norm = raw.trim().toLowerCase();
  if (norm === '1' || norm === 'true') return true;
  if (norm === '0' || norm === 'false') return false;
  return null;
}

export function isMobileOrTouchDevice() {
  const forced = parseTouchQueryParam();
  if (forced !== null) return forced;
  const coarse = Boolean(window.matchMedia && window.matchMedia('(pointer: coarse)').matches);
  const touchPts = typeof navigator.maxTouchPoints === 'number' && navigator.maxTouchPoints > 0;
  const mobileUa = /Android|iPhone|iPad|iPod|Mobile/i.test(navigator.userAgent || '');
  return coarse || touchPts || mobileUa;
}

export function isStandalonePwa() {
  const mFull = Boolean(window.matchMedia && window.matchMedia('(display-mode: fullscreen)').matches);
  const mStandalone = Boolean(window.matchMedia && window.matchMedia('(display-mode: standalone)').matches);
  const iosStandalone = window.navigator && window.navigator.standalone === true;
  return mFull || mStandalone || iosStandalone;
}

export function isDocumentFullscreen() {
  return Boolean(document.fullscreenElement || document.webkitFullscreenElement);
}

export function canRequestFullscreen() {
  if (isStandalonePwa()) return false;
  const el = document.documentElement;
  const supported = Boolean(
    document.fullscreenEnabled ||
    document.webkitFullscreenEnabled ||
    (el && (typeof el.requestFullscreen === 'function' || typeof el.webkitRequestFullscreen === 'function')),
  );
  return supported;
}

export function createTouchController({
  canvas,
  getExports,
  eventToCanvasPx,
  onUserGesture,
  onTouchActivity,
  onSyncCanvasSize,
}) {
  const touchHudEl = document.getElementById('touch-hud');
  const joyBaseEl = document.getElementById('touch-joy-base');
  const joyNubEl = document.getElementById('touch-joy-nub');
  const fsBtnEl = document.getElementById('fs-btn');
  const rotateOverlayEl = document.getElementById('rotate-overlay');
  const rotateDismissEl = document.getElementById('rotate-dismiss-btn');
  const mobileKbdEl = document.getElementById('mobile-kbd');

  const btnFire = document.getElementById('tb-fire');
  const btnZoom = document.getElementById('tb-zoom');
  const btnJump = document.getElementById('tb-jump');
  const btnOrd = document.getElementById('tb-ord');
  const btnDash = document.getElementById('tb-dash');
  const btnBoard = document.getElementById('tb-board');
  const btnLock = document.getElementById('tb-lock');
  const btnPause = document.getElementById('tb-pause');
  const btnMap = document.getElementById('tb-map');
  const btnWeap = document.getElementById('tb-weap');

  const touchParam = parseTouchQueryParam();
  const forceDisabled = touchParam === false;
  const initialEnabled =
    touchParam === true ||
    (!forceDisabled &&
      (Boolean(window.matchMedia && window.matchMedia('(pointer: coarse)').matches) ||
        (typeof navigator.maxTouchPoints === 'number' && navigator.maxTouchPoints > 0)));

  let enabled = initialEnabled;
  let inGameplay = false;
  let inLobbyTextInput = false;
  let portraitDismissed = false;
  let lastTouchMs = 0;

  // Multi-touch finger slots (independent touch.identifier tracking)
  let menuTouchId = null;
  let joyTouchId = null;
  let joyOriginX = 0;
  let joyOriginY = 0;
  let joySprintHeld = false;
  let lookTouchId = null;
  let lookLastX = 0;
  let lookLastY = 0;
  let fireTouchId = null;
  let fireLastX = 0;
  let fireLastY = 0;
  let zoomActive = false;

  const heldKeys = new Set();
  const buttonTouchIds = new Map();

  function isPortrait() {
    return window.innerHeight > window.innerWidth;
  }

  function exportsSafe() {
    return typeof getExports === 'function' ? getExports() : null;
  }

  function notifyTouchMode(active) {
    const exp = exportsSafe();
    if (exp && typeof exp.of_touch_mode === 'function') {
      exp.of_touch_mode(active ? 1 : 0);
    }
  }

  function setKeyHeld(keyIdx, down) {
    const exp = exportsSafe();
    if (down) {
      heldKeys.add(keyIdx);
      if (exp) exp.of_key(keyIdx, 1);
    } else {
      heldKeys.delete(keyIdx);
      if (exp) exp.of_key(keyIdx, 0);
    }
  }

  function setZoom(next) {
    const target = Boolean(next);
    if (target === zoomActive) return;
    zoomActive = target;
    if (btnZoom) {
      btnZoom.classList.toggle('active', zoomActive);
      btnZoom.setAttribute('aria-pressed', zoomActive ? 'true' : 'false');
    }
    const exp = exportsSafe();
    if (exp) {
      exp.of_mouse_button(2, zoomActive ? 1 : 0);
    }
    if (zoomActive && joySprintHeld) {
      joySprintHeld = false;
      setKeyHeld(KEY_SHIFT, false);
    }
  }

  function resetJoystickVisual() {
    if (joyBaseEl) {
      joyBaseEl.classList.remove('active');
      joyBaseEl.style.left = '';
      joyBaseEl.style.top = '';
      joyBaseEl.style.bottom = '';
    }
    if (joyNubEl) {
      joyNubEl.style.transform = 'translate(-50%, -50%)';
    }
  }

  function releaseJoystick() {
    joyTouchId = null;
    resetJoystickVisual();
    const exp = exportsSafe();
    if (exp && typeof exp.of_touch_move === 'function') {
      exp.of_touch_move(0, 0, 0);
    }
    if (joySprintHeld) {
      joySprintHeld = false;
      setKeyHeld(KEY_SHIFT, false);
    }
  }

  function updateJoystick(clientX, clientY) {
    const dx = clientX - joyOriginX;
    const dy = clientY - joyOriginY;
    const dist = Math.hypot(dx, dy);
    const clampedDist = Math.min(dist, JOY_RADIUS);
    const angle = dist > 1e-4 ? Math.atan2(dy, dx) : 0;
    const vx = Math.cos(angle) * clampedDist;
    const vy = Math.sin(angle) * clampedDist;

    if (joyNubEl) {
      joyNubEl.style.transform = `translate(calc(-50% + ${vx.toFixed(1)}px), calc(-50% + ${vy.toFixed(1)}px))`;
    }

    const normMag = clamp(dist / JOY_RADIUS, 0, 1);
    let strafe = 0;
    let forward = 0;
    if (normMag > JOY_DEADZONE) {
      const scaled = (normMag - JOY_DEADZONE) / (1 - JOY_DEADZONE);
      strafe = (vx / JOY_RADIUS) * (scaled / Math.max(normMag, 1e-4));
      forward = (-vy / JOY_RADIUS) * (scaled / Math.max(normMag, 1e-4));
      const len = Math.hypot(strafe, forward);
      if (len > 1) {
        strafe /= len;
        forward /= len;
      }
    }

    const exp = exportsSafe();
    if (exp && typeof exp.of_touch_move === 'function') {
      exp.of_touch_move(1, strafe, forward);
    }

    const wantSprint = forward > JOY_SPRINT_THRESHOLD && !zoomActive;
    if (wantSprint !== joySprintHeld) {
      joySprintHeld = wantSprint;
      setKeyHeld(KEY_SHIFT, wantSprint);
    }
  }

  function clearTouchInputs() {
    menuTouchId = null;
    lookTouchId = null;
    releaseJoystick();

    const exp = exportsSafe();
    if (fireTouchId !== null) {
      fireTouchId = null;
      if (btnFire) btnFire.classList.remove('pressed');
      if (exp) exp.of_mouse_button(0, 0);
    }
    setZoom(false);

    if (heldKeys.size > 0) {
      for (const k of Array.from(heldKeys)) {
        if (exp) exp.of_key(k, 0);
      }
      heldKeys.clear();
    }
    for (const el of buttonTouchIds.keys()) {
      el.classList.remove('pressed');
    }
    buttonTouchIds.clear();
  }

  function syncTouchCursorLock() {
    const exp = exportsSafe();
    if (!exp) return;
    if (enabled && inGameplay) {
      exp.of_set_cursor_locked(1);
    } else if (document.pointerLockElement !== canvas) {
      exp.of_set_cursor_locked(0);
    }
  }

  function updateRotateOverlay() {
    if (!rotateOverlayEl) return;
    const portrait = isPortrait();
    if (!portrait) {
      portraitDismissed = false;
    }
    const show = enabled && portrait && !portraitDismissed;
    rotateOverlayEl.classList.toggle('visible', show);
    rotateOverlayEl.setAttribute('aria-hidden', show ? 'false' : 'true');
  }

  function updateFullscreenButton() {
    if (!fsBtnEl) return;
    if (!canRequestFullscreen()) {
      fsBtnEl.hidden = true;
      return;
    }
    fsBtnEl.hidden = false;
    const active = isDocumentFullscreen();
    fsBtnEl.textContent = active ? 'EXIT FS' : 'FS';
    fsBtnEl.classList.toggle('fs-active', active);
    fsBtnEl.setAttribute('aria-pressed', active ? 'true' : 'false');
  }

  async function toggleFullscreen() {
    const docEl = document.documentElement;
    try {
      if (isDocumentFullscreen()) {
        if (typeof document.exitFullscreen === 'function') {
          await document.exitFullscreen();
        } else if (typeof document.webkitExitFullscreen === 'function') {
          document.webkitExitFullscreen();
        }
      } else {
        if (typeof docEl.requestFullscreen === 'function') {
          await docEl.requestFullscreen({ navigationUI: 'hide' });
        } else if (typeof docEl.webkitRequestFullscreen === 'function') {
          docEl.webkitRequestFullscreen();
        }
        if (screen.orientation && typeof screen.orientation.lock === 'function') {
          screen.orientation.lock('landscape').catch(() => {});
        }
      }
    } catch {
      // Fullscreen or orientation lock rejected by browser policy; continue gracefully.
    }
    updateFullscreenButton();
    if (typeof onSyncCanvasSize === 'function') {
      onSyncCanvasSize();
    }
  }

  function enableTouchMode() {
    if (forceDisabled) return;
    notifyTouchMode(true);
    if (enabled) return;
    enabled = true;
    document.body.classList.add('touch-active');
    syncTouchCursorLock();
    updateRotateOverlay();
  }

  function syncBodyClasses() {
    document.body.classList.toggle('touch-active', enabled);
    if (touchHudEl) {
      touchHudEl.setAttribute('aria-hidden', enabled && inGameplay ? 'false' : 'true');
    }
    updateRotateOverlay();
    updateFullscreenButton();
  }

  function syncMobileKeyboard(focusNow) {
    if (!mobileKbdEl) return;
    if (enabled && inLobbyTextInput) {
      if (focusNow || document.activeElement !== mobileKbdEl) {
        mobileKbdEl.value = '';
        try {
          mobileKbdEl.focus({ preventScroll: true });
        } catch {
          // Ignore focus restrictions outside gesture.
        }
      }
    } else if (document.activeElement === mobileKbdEl) {
      mobileKbdEl.blur();
    }
  }

  // --------------------------------------------------------------------------
  // Canvas Touch Handlers (Menu Tapping + Floating Left Stick + Right Drag Aim)
  // --------------------------------------------------------------------------
  canvas.addEventListener(
    'touchstart',
    (ev) => {
      if (forceDisabled) return;
      lastTouchMs = performance.now();
      enableTouchMode();
      if (typeof onTouchActivity === 'function') onTouchActivity();
      if (typeof onUserGesture === 'function') onUserGesture();

      const exp = exportsSafe();
      if (!exp) return;
      ev.preventDefault();

      if (!inGameplay) {
        if (menuTouchId === null && ev.changedTouches.length > 0) {
          const t = ev.changedTouches[0];
          menuTouchId = t.identifier;
          const [x, y] = eventToCanvasPx(t);
          exp.of_mouse_move(x, y, 0, 0);
          exp.of_mouse_button(0, 1);
        }
        return;
      }

      const rect = canvas.getBoundingClientRect();
      const splitX = rect.left + rect.width * 0.46;
      const pad = 62;

      for (let i = 0; i < ev.changedTouches.length; ++i) {
        const t = ev.changedTouches[i];
        if (t.clientX < splitX && joyTouchId === null) {
          joyTouchId = t.identifier;
          joyOriginX = clamp(t.clientX, rect.left + pad, splitX - 24);
          joyOriginY = clamp(t.clientY, rect.top + pad, rect.bottom - pad);
          if (joyBaseEl) {
            joyBaseEl.classList.add('active');
            joyBaseEl.style.left = `${joyOriginX}px`;
            joyBaseEl.style.top = `${joyOriginY}px`;
            joyBaseEl.style.bottom = 'auto';
          }
          updateJoystick(t.clientX, t.clientY);
        } else if (lookTouchId === null) {
          lookTouchId = t.identifier;
          lookLastX = t.clientX;
          lookLastY = t.clientY;
        }
      }
    },
    { passive: false },
  );

  canvas.addEventListener(
    'touchmove',
    (ev) => {
      if (forceDisabled) return;
      lastTouchMs = performance.now();
      notifyTouchMode(true);
      const exp = exportsSafe();
      if (!exp) return;
      ev.preventDefault();

      if (!inGameplay) {
        for (let i = 0; i < ev.changedTouches.length; ++i) {
          const t = ev.changedTouches[i];
          if (t.identifier === menuTouchId) {
            const [x, y] = eventToCanvasPx(t);
            exp.of_mouse_move(x, y, 0, 0);
            break;
          }
        }
        return;
      }

      for (let i = 0; i < ev.changedTouches.length; ++i) {
        const t = ev.changedTouches[i];
        if (t.identifier === joyTouchId) {
          updateJoystick(t.clientX, t.clientY);
        } else if (t.identifier === lookTouchId) {
          const ddx = t.clientX - lookLastX;
          const ddy = t.clientY - lookLastY;
          lookLastX = t.clientX;
          lookLastY = t.clientY;
          exp.of_mouse_move(0, 0, ddx * TOUCH_LOOK_SENS, ddy * TOUCH_LOOK_SENS);
        }
      }
    },
    { passive: false },
  );

  function handleCanvasTouchEnd(ev) {
    if (forceDisabled) return;
    lastTouchMs = performance.now();
    const exp = exportsSafe();

    for (let i = 0; i < ev.changedTouches.length; ++i) {
      const t = ev.changedTouches[i];
      if (t.identifier === menuTouchId) {
        menuTouchId = null;
        if (exp) {
          const [x, y] = eventToCanvasPx(t);
          exp.of_mouse_move(x, y, 0, 0);
          exp.of_mouse_button(0, 0);
        }
        // iOS Safari requires focus() synchronously inside a user gesture to raise keyboard.
        if (inLobbyTextInput) {
          syncMobileKeyboard(true);
        }
      }
      if (t.identifier === joyTouchId) {
        releaseJoystick();
      }
      if (t.identifier === lookTouchId) {
        lookTouchId = null;
      }
    }
  }

  canvas.addEventListener('touchend', handleCanvasTouchEnd, { passive: true });
  canvas.addEventListener('touchcancel', handleCanvasTouchEnd, { passive: true });

  // --------------------------------------------------------------------------
  // Action Buttons & Top Utility Pills
  // --------------------------------------------------------------------------
  function bindHoldButton(el, keyIdx, opts = {}) {
    if (!el) return;

    const press = () => {
      notifyTouchMode(true);
      if (typeof onUserGesture === 'function') onUserGesture();
      if (opts.clearZoom) setZoom(false);
      el.classList.add('pressed');
      setKeyHeld(keyIdx, true);
    };
    const release = () => {
      el.classList.remove('pressed');
      setKeyHeld(keyIdx, false);
    };

    el.addEventListener(
      'touchstart',
      (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        lastTouchMs = performance.now();
        if (typeof onTouchActivity === 'function') onTouchActivity();
        if (buttonTouchIds.has(el) || ev.changedTouches.length === 0) return;
        buttonTouchIds.set(el, ev.changedTouches[0].identifier);
        press();
      },
      { passive: false },
    );

    const onEnd = (ev) => {
      ev.stopPropagation();
      lastTouchMs = performance.now();
      const id = buttonTouchIds.get(el);
      if (id === undefined) return;
      for (let i = 0; i < ev.changedTouches.length; ++i) {
        if (ev.changedTouches[i].identifier === id) {
          buttonTouchIds.delete(el);
          release();
          break;
        }
      }
    };
    el.addEventListener('touchend', onEnd, { passive: true });
    el.addEventListener('touchcancel', onEnd, { passive: true });

    // Desktop ?touch=1 QA mouse click fallback (guarded against real touch synthesis)
    el.addEventListener('mousedown', (ev) => {
      ev.stopPropagation();
      if (performance.now() - lastTouchMs < SYNTHETIC_MOUSE_GUARD_MS) return;
      press();
    });
    const onMouseUp = (ev) => {
      ev.stopPropagation();
      if (performance.now() - lastTouchMs < SYNTHETIC_MOUSE_GUARD_MS) return;
      if (heldKeys.has(keyIdx)) release();
    };
    el.addEventListener('mouseup', onMouseUp);
    el.addEventListener('mouseleave', onMouseUp);
  }

  // FIRE button: holds primary fire + drag-while-firing aim tracking
  if (btnFire) {
    btnFire.addEventListener(
      'touchstart',
      (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        lastTouchMs = performance.now();
        notifyTouchMode(true);
        if (typeof onTouchActivity === 'function') onTouchActivity();
        if (typeof onUserGesture === 'function') onUserGesture();
        if (fireTouchId !== null || ev.changedTouches.length === 0) return;
        const t = ev.changedTouches[0];
        fireTouchId = t.identifier;
        fireLastX = t.clientX;
        fireLastY = t.clientY;
        btnFire.classList.add('pressed');
        const exp = exportsSafe();
        if (exp) exp.of_mouse_button(0, 1);
      },
      { passive: false },
    );

    btnFire.addEventListener(
      'touchmove',
      (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        lastTouchMs = performance.now();
        notifyTouchMode(true);
        if (fireTouchId === null) return;
        const exp = exportsSafe();
        if (!exp) return;
        for (let i = 0; i < ev.changedTouches.length; ++i) {
          const t = ev.changedTouches[i];
          if (t.identifier === fireTouchId) {
            const ddx = t.clientX - fireLastX;
            const ddy = t.clientY - fireLastY;
            fireLastX = t.clientX;
            fireLastY = t.clientY;
            exp.of_mouse_move(0, 0, ddx * TOUCH_LOOK_SENS, ddy * TOUCH_LOOK_SENS);
            break;
          }
        }
      },
      { passive: false },
    );

    const onFireEnd = (ev) => {
      ev.stopPropagation();
      lastTouchMs = performance.now();
      if (fireTouchId === null) return;
      for (let i = 0; i < ev.changedTouches.length; ++i) {
        if (ev.changedTouches[i].identifier === fireTouchId) {
          fireTouchId = null;
          btnFire.classList.remove('pressed');
          const exp = exportsSafe();
          if (exp) exp.of_mouse_button(0, 0);
          break;
        }
      }
    };
    btnFire.addEventListener('touchend', onFireEnd, { passive: true });
    btnFire.addEventListener('touchcancel', onFireEnd, { passive: true });

    btnFire.addEventListener('mousedown', (ev) => {
      ev.stopPropagation();
      if (performance.now() - lastTouchMs < SYNTHETIC_MOUSE_GUARD_MS) return;
      notifyTouchMode(true);
      if (typeof onUserGesture === 'function') onUserGesture();
      btnFire.classList.add('pressed');
      const exp = exportsSafe();
      if (exp) exp.of_mouse_button(0, 1);
    });
    const onFireMouseUp = (ev) => {
      ev.stopPropagation();
      if (performance.now() - lastTouchMs < SYNTHETIC_MOUSE_GUARD_MS) return;
      if (btnFire.classList.contains('pressed')) {
        btnFire.classList.remove('pressed');
        const exp = exportsSafe();
        if (exp) exp.of_mouse_button(0, 0);
      }
    };
    btnFire.addEventListener('mouseup', onFireMouseUp);
    btnFire.addEventListener('mouseleave', onFireMouseUp);
  }

  // ZOOM tap-toggle button (ADS / Marksman 3.0x scope)
  if (btnZoom) {
    btnZoom.addEventListener(
      'touchstart',
      (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        lastTouchMs = performance.now();
        notifyTouchMode(true);
        if (typeof onTouchActivity === 'function') onTouchActivity();
        if (typeof onUserGesture === 'function') onUserGesture();
        setZoom(!zoomActive);
      },
      { passive: false },
    );
    btnZoom.addEventListener('mousedown', (ev) => {
      ev.stopPropagation();
      if (performance.now() - lastTouchMs < SYNTHETIC_MOUSE_GUARD_MS) return;
      notifyTouchMode(true);
      if (typeof onUserGesture === 'function') onUserGesture();
      setZoom(!zoomActive);
    });
  }

  bindHoldButton(btnJump, KEY_SPACE);
  bindHoldButton(btnOrd, KEY_Q);
  bindHoldButton(btnDash, KEY_C);
  bindHoldButton(btnBoard, KEY_E, { clearZoom: true });
  bindHoldButton(btnLock, KEY_X);
  bindHoldButton(btnPause, KEY_ESCAPE, { clearZoom: true });
  bindHoldButton(btnMap, KEY_M, { clearZoom: true });
  bindHoldButton(btnWeap, KEY_R);

  // --------------------------------------------------------------------------
  // Native Mobile Keyboard Bridge for Online Lobby Room Codes (#mobile-kbd)
  // --------------------------------------------------------------------------
  if (mobileKbdEl) {
    mobileKbdEl.addEventListener('input', () => {
      const exp = exportsSafe();
      if (!exp || !inLobbyTextInput) {
        mobileKbdEl.value = '';
        return;
      }
      const val = mobileKbdEl.value || '';
      for (let i = 0; i < val.length; ++i) {
        const ch = val.charCodeAt(i);
        if (ch >= 32 && ch <= 126) {
          exp.of_text_char(ch);
        }
      }
      mobileKbdEl.value = '';
    });

    mobileKbdEl.addEventListener('keydown', (ev) => {
      const exp = exportsSafe();
      if (!exp || !inLobbyTextInput) return;
      if (ev.key === 'Backspace' || ev.code === 'Backspace') {
        ev.preventDefault();
        exp.of_backspace();
      } else if (ev.key === 'Enter' || ev.code === 'Enter') {
        ev.preventDefault();
        exp.of_key(KEY_ENTER, 1);
        setTimeout(() => {
          const e = exportsSafe();
          if (e) e.of_key(KEY_ENTER, 0);
        }, 50);
        mobileKbdEl.blur();
      } else if (ev.key === 'Escape' || ev.code === 'Escape') {
        ev.preventDefault();
        exp.of_key(KEY_ESCAPE, 1);
        setTimeout(() => {
          const e = exportsSafe();
          if (e) e.of_key(KEY_ESCAPE, 0);
        }, 50);
        mobileKbdEl.blur();
      }
    });
  }

  // --------------------------------------------------------------------------
  // Fullscreen Button & Portrait Rotate Overlay
  // --------------------------------------------------------------------------
  if (fsBtnEl) {
    fsBtnEl.addEventListener('mousedown', (ev) => ev.stopPropagation());
    fsBtnEl.addEventListener('touchstart', (ev) => ev.stopPropagation(), { passive: true });
    fsBtnEl.addEventListener('click', (ev) => {
      ev.stopPropagation();
      if (typeof onUserGesture === 'function') onUserGesture();
      void toggleFullscreen();
      canvas.focus({ preventScroll: true });
    });
  }

  if (rotateDismissEl) {
    rotateDismissEl.addEventListener('click', (ev) => {
      ev.stopPropagation();
      portraitDismissed = true;
      updateRotateOverlay();
    });
  }

  document.addEventListener('fullscreenchange', () => {
    updateFullscreenButton();
    if (typeof onSyncCanvasSize === 'function') onSyncCanvasSize();
  });
  document.addEventListener('webkitfullscreenchange', () => {
    updateFullscreenButton();
    if (typeof onSyncCanvasSize === 'function') onSyncCanvasSize();
  });
  window.addEventListener('resize', () => updateRotateOverlay());
  window.addEventListener('orientationchange', () => {
    updateRotateOverlay();
    if (typeof onSyncCanvasSize === 'function') {
      setTimeout(() => onSyncCanvasSize(), 80);
    }
  });
  window.addEventListener('blur', () => clearTouchInputs());
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) clearTouchInputs();
  });

  syncBodyClasses();

  return {
    setGameState(nextInGameplay, nextInLobbyTextInput) {
      const gameplayChanged = nextInGameplay !== inGameplay;
      const lobbyInputChanged = nextInLobbyTextInput !== inLobbyTextInput;
      inGameplay = Boolean(nextInGameplay);
      inLobbyTextInput = Boolean(nextInLobbyTextInput);

      if (gameplayChanged) {
        if (!inGameplay) {
          clearTouchInputs();
        } else if (enabled) {
          notifyTouchMode(true);
        }
        syncTouchCursorLock();
        syncBodyClasses();
      }
      if (lobbyInputChanged) {
        syncMobileKeyboard(false);
      }
    },
    isSyntheticMouseSuppressed() {
      return lastTouchMs > 0 && performance.now() - lastTouchMs < SYNTHETIC_MOUSE_GUARD_MS;
    },
    clearInputs() {
      clearTouchInputs();
    },
    getStats() {
      return {
        active: enabled && inGameplay,
        enabled,
        fullscreen: isDocumentFullscreen() || isStandalonePwa(),
        portrait: isPortrait(),
      };
    },
  };
}

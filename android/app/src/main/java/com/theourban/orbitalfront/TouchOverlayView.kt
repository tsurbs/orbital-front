package com.theourban.orbitalfront

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.min
import kotlin.math.sin

/**
 * Lightweight zero-allocation Canvas multi-touch HUD matching `web/touch.js` ergonomics.
 *
 * - Outside gameplay (`!inGameplay`): passes single-finger taps/drags directly as surface-pixel
 *   `nativeMouseMove` + `nativeMouseButton(0, ...)` so Title, Online Lobby, Redeployment, Pause,
 *   and Controls menus are directly tappable, plus a compact top-right `PERF/HIGH` pill.
 * - Inside gameplay (`inGameplay`): floating left-45% virtual analog joystick (auto-sprint >88%),
 *   right-55% touch-drag aim, drag-while-firing `FIRE`, tap-toggle `ZOOM`, combat action arc
 *   (`JUMP`, `ORD`, `DASH`, `BOARD`, `LOCK`), and top-left utility pills (`PAUSE`, `MAP`, `WEAP`, `PERF/HIGH`).
 * - Auto-hides when a hardware controller sends input and reappears immediately on touch.
 */
class TouchOverlayView(
    context: Context,
    private val onTogglePerfMode: () -> Unit,
    private val onTouchActivity: () -> Unit = {},
) : View(context) {

    private companion object {
        const val JOY_DEADZONE: Float = 0.12f
        const val JOY_SPRINT_THRESHOLD: Float = 0.88f
        const val TOUCH_LOOK_SENS: Float = 1.65f
        const val INVALID_POINTER: Int = -1
    }

    private enum class ButtonKind {
        FIRE,
        ZOOM,
        HOLD_KEY,
        PERF_TOGGLE,
    }

    private class CircleButton(
        val label: String,
        val kind: ButtonKind,
        val keyIdx: Int = -1,
        val clearZoom: Boolean = false,
        val isAccentAmber: Boolean = false,
    ) {
        var cx: Float = 0f
        var cy: Float = 0f
        var radius: Float = 0f
        var pointerId: Int = INVALID_POINTER
        var pressed: Boolean = false

        fun contains(x: Float, y: Float): Boolean {
            val dx = x - cx
            val dy = y - cy
            val r = radius * 1.12f
            return dx * dx + dy * dy <= r * r
        }
    }

    private class PillButton(
        var label: String,
        val kind: ButtonKind,
        val keyIdx: Int = -1,
        val clearZoom: Boolean = false,
    ) {
        val rect: RectF = RectF()
        var pointerId: Int = INVALID_POINTER
        var pressed: Boolean = false

        fun contains(x: Float, y: Float): Boolean =
            x >= rect.left - 8f && x <= rect.right + 8f && y >= rect.top - 8f && y <= rect.bottom + 8f
    }

    private val density: Float = resources.displayMetrics.density

    // Surface pixel dimensions reported by GLSurfaceView.Renderer.onSurfaceChanged
    @Volatile
    private var surfaceWidth: Float = 0f

    @Volatile
    private var surfaceHeight: Float = 0f

    // Safe insets for camera cutouts / system gesture areas
    private var safeLeft: Float = 0f
    private var safeTop: Float = 0f
    private var safeRight: Float = 0f
    private var safeBottom: Float = 0f

    private var inGameplay: Boolean = false
    private var perfMode: Boolean = true
    private var hapticsEnabled: Boolean = true
    private var touchHudVisible: Boolean = true

    // Multi-touch pointer tracking
    private var menuPointerId: Int = INVALID_POINTER
    private var joyPointerId: Int = INVALID_POINTER
    private var joyRestX: Float = 0f
    private var joyRestY: Float = 0f
    private var joyOriginX: Float = 0f
    private var joyOriginY: Float = 0f
    private var joyNubX: Float = 0f
    private var joyNubY: Float = 0f
    private var joyRadius: Float = 52f * density
    private var joySprintHeld: Boolean = false

    private var lookPointerId: Int = INVALID_POINTER
    private var lookLastX: Float = 0f
    private var lookLastY: Float = 0f

    private var fireLastX: Float = 0f
    private var fireLastY: Float = 0f
    private var zoomActive: Boolean = false

    // Gameplay right-side action buttons (pre-allocated)
    private val btnFire = CircleButton("FIRE", ButtonKind.FIRE, isAccentAmber = true)
    private val btnZoom = CircleButton("ZOOM", ButtonKind.ZOOM)
    private val btnJump = CircleButton("JUMP", ButtonKind.HOLD_KEY, NativeBridge.KEY_SPACE)
    private val btnOrd = CircleButton("ORD", ButtonKind.HOLD_KEY, NativeBridge.KEY_Q, isAccentAmber = true)
    private val btnDash = CircleButton("DASH", ButtonKind.HOLD_KEY, NativeBridge.KEY_C)
    private val btnBoard = CircleButton("BOARD", ButtonKind.HOLD_KEY, NativeBridge.KEY_E, clearZoom = true)
    private val btnLock = CircleButton("LOCK", ButtonKind.HOLD_KEY, NativeBridge.KEY_X)

    private val circleButtons = arrayOf(btnFire, btnZoom, btnJump, btnOrd, btnDash, btnBoard, btnLock)

    // Top-left gameplay utility pills
    private val pillPause = PillButton("PAUSE", ButtonKind.HOLD_KEY, NativeBridge.KEY_ESCAPE, clearZoom = true)
    private val pillMap = PillButton("MAP", ButtonKind.HOLD_KEY, NativeBridge.KEY_M, clearZoom = true)
    private val pillWeap = PillButton("WEAP", ButtonKind.HOLD_KEY, NativeBridge.KEY_R)
    private val pillPerfGame = PillButton("PERF", ButtonKind.PERF_TOGGLE)
    private val gameplayPills = arrayOf(pillPause, pillMap, pillWeap, pillPerfGame)

    // Compact top-right PERF/HIGH pill visible on menu screens
    private val pillPerfMenu = PillButton("PERF", ButtonKind.PERF_TOGGLE)

    // Pre-allocated Paints (zero allocations in onDraw)
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = Typeface.MONOSPACE
        textAlign = Paint.Align.CENTER
        isFakeBoldText = true
    }

    init {
        isFocusable = false
        isClickable = true
        isHapticFeedbackEnabled = true
    }

    fun setSurfaceSize(width: Int, height: Int) {
        surfaceWidth = width.coerceAtLeast(1).toFloat()
        surfaceHeight = height.coerceAtLeast(1).toFloat()
    }

    fun setSafeInsets(left: Int, top: Int, right: Int, bottom: Int) {
        safeLeft = left.toFloat()
        safeTop = top.toFloat()
        safeRight = right.toFloat()
        safeBottom = bottom.toFloat()
        if (width > 0 && height > 0) {
            layoutControls(width.toFloat(), height.toFloat())
            invalidate()
        }
    }

    fun updateState(
        nextInGameplay: Boolean,
        nextPerfMode: Boolean,
        nextHapticsEnabled: Boolean = hapticsEnabled,
    ) {
        var dirty = false
        if (nextInGameplay != inGameplay) {
            inGameplay = nextInGameplay
            clearAllInputs()
            dirty = true
        }
        if (nextPerfMode != perfMode) {
            perfMode = nextPerfMode
            val label = if (perfMode) "PERF" else "HIGH"
            pillPerfGame.label = label
            pillPerfMenu.label = label
            dirty = true
        }
        hapticsEnabled = nextHapticsEnabled
        if (dirty) invalidate()
    }

    private fun performUtilityPillHaptic() {
        if (hapticsEnabled) {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
        }
    }

    fun hideForGamepad() {
        if (touchHudVisible) {
            touchHudVisible = false
            clearAllInputs()
            invalidate()
        }
    }

    fun clearAllInputs() {
        if (menuPointerId != INVALID_POINTER) {
            menuPointerId = INVALID_POINTER
            NativeBridge.nativeMouseButton(0, false)
        }
        releaseJoystick()
        lookPointerId = INVALID_POINTER
        if (btnFire.pointerId != INVALID_POINTER || btnFire.pressed) {
            btnFire.pointerId = INVALID_POINTER
            btnFire.pressed = false
            NativeBridge.nativeMouseButton(0, false)
        }
        setZoom(false)
        for (btn in circleButtons) {
            if (btn.pressed && btn.kind == ButtonKind.HOLD_KEY) {
                NativeBridge.nativeKey(btn.keyIdx, false)
            }
            btn.pointerId = INVALID_POINTER
            btn.pressed = false
        }
        for (pill in gameplayPills) {
            if (pill.pressed && pill.kind == ButtonKind.HOLD_KEY) {
                NativeBridge.nativeKey(pill.keyIdx, false)
            }
            pill.pointerId = INVALID_POINTER
            pill.pressed = false
        }
        pillPerfMenu.pointerId = INVALID_POINTER
        pillPerfMenu.pressed = false
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (w > 0 && h > 0) {
            layoutControls(w.toFloat(), h.toFloat())
        }
    }

    private fun layoutControls(w: Float, h: Float) {
        val dp = density.coerceAtLeast(1f)
        val minDimDp = min(w, h) / dp
        val scale = (minDimDp / 400f).coerceIn(0.78f, 1.12f)
        val padL = maxOf(safeLeft, 14f * dp)
        val padT = maxOf(safeTop, 8f * dp)
        val padR = maxOf(safeRight, 14f * dp)
        val padB = maxOf(safeBottom, 12f * dp)

        // Resting left virtual joystick: natural left-thumb zone, clear of bottom-left radar
        joyRadius = 44f * dp * scale
        joyRestX = padL + 138f * dp * scale
        joyRestY = h - padB - 76f * dp * scale
        if (joyPointerId == INVALID_POINTER) {
            joyOriginX = joyRestX
            joyOriginY = joyRestY
            joyNubX = joyRestX
            joyNubY = joyRestY
        }

        // Right-side ergonomic combat arc: clear of bottom-right status panel and right ALT bar
        val fireR = 32f * dp * scale
        val secR = 20f * dp * scale
        val anchorX = w - padR - 74f * dp * scale
        val anchorY = h - padB - 144f * dp * scale

        btnFire.cx = anchorX
        btnFire.cy = anchorY
        btnFire.radius = fireR

        // Inner & upper semi-circle arc around FIRE
        btnZoom.cx = anchorX - 68f * dp * scale
        btnZoom.cy = anchorY - 12f * dp * scale
        btnZoom.radius = secR * 1.05f

        btnJump.cx = anchorX - 6f * dp * scale
        btnJump.cy = anchorY - 72f * dp * scale
        btnJump.radius = secR

        btnOrd.cx = anchorX - 62f * dp * scale
        btnOrd.cy = anchorY - 72f * dp * scale
        btnOrd.radius = secR

        btnDash.cx = anchorX - 96f * dp * scale
        btnDash.cy = anchorY + 46f * dp * scale
        btnDash.radius = secR * 0.94f

        btnBoard.cx = anchorX - 122f * dp * scale
        btnBoard.cy = anchorY - 22f * dp * scale
        btnBoard.radius = secR * 0.94f

        btnLock.cx = anchorX - 18f * dp * scale
        btnLock.cy = anchorY - 126f * dp * scale
        btnLock.radius = secR * 0.92f

        // Compact top-left utility pills during gameplay (well left of top-center ticket bar)
        val pillH = 24f * dp * scale
        val pillW = 48f * dp * scale
        val pillGap = 6f * dp * scale
        var px = padL + 2f * dp
        val py = padT + 4f * dp
        for (pill in gameplayPills) {
            pill.rect.set(px, py, px + pillW, py + pillH)
            px += pillW + pillGap
        }

        // Compact bottom-right PERF/HIGH pill in menus (clear of top-right [P] ONLINE and center DEPLOY)
        val menuPillW = 54f * dp * scale
        val menuPillH = 24f * dp * scale
        pillPerfMenu.rect.set(
            w - padR - menuPillW,
            h - padB - menuPillH - 4f * dp,
            w - padR,
            h - padB - 4f * dp,
        )
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        onTouchActivity()
        if (!touchHudVisible) {
            touchHudVisible = true
            invalidate()
        }

        val action = event.actionMasked
        val actionIndex = event.actionIndex
        val actionPointerId = event.getPointerId(actionIndex)

        if (!inGameplay) {
            return handleMenuTouch(event, action, actionIndex, actionPointerId)
        }
        return handleGameplayTouch(event, action, actionIndex, actionPointerId)
    }

    private fun handleMenuTouch(
        event: MotionEvent,
        action: Int,
        actionIndex: Int,
        pointerId: Int,
    ): Boolean {
        val x = event.getX(actionIndex)
        val y = event.getY(actionIndex)

        when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (pillPerfMenu.pointerId == INVALID_POINTER && pillPerfMenu.contains(x, y)) {
                    pillPerfMenu.pointerId = pointerId
                    pillPerfMenu.pressed = true
                    performUtilityPillHaptic()
                    onTogglePerfMode()
                    invalidate()
                    return true
                }
                if (menuPointerId == INVALID_POINTER) {
                    menuPointerId = pointerId
                    val sx = viewToSurfaceX(x)
                    val sy = viewToSurfaceY(y)
                    NativeBridge.nativeMouseMove(sx, sy, 0f, 0f)
                    NativeBridge.nativeMouseButton(0, true)
                }
            }
            MotionEvent.ACTION_MOVE -> {
                if (menuPointerId != INVALID_POINTER) {
                    val idx = event.findPointerIndex(menuPointerId)
                    if (idx >= 0) {
                        NativeBridge.nativeMouseMove(
                            viewToSurfaceX(event.getX(idx)),
                            viewToSurfaceY(event.getY(idx)),
                            0f,
                            0f,
                        )
                    }
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_CANCEL -> {
                if (pointerId == pillPerfMenu.pointerId || action == MotionEvent.ACTION_CANCEL) {
                    pillPerfMenu.pointerId = INVALID_POINTER
                    pillPerfMenu.pressed = false
                    invalidate()
                }
                if (pointerId == menuPointerId || action == MotionEvent.ACTION_CANCEL) {
                    val idx = event.findPointerIndex(menuPointerId)
                    if (idx >= 0) {
                        NativeBridge.nativeMouseMove(
                            viewToSurfaceX(event.getX(idx)),
                            viewToSurfaceY(event.getY(idx)),
                            0f,
                            0f,
                        )
                    }
                    menuPointerId = INVALID_POINTER
                    NativeBridge.nativeMouseButton(0, false)
                }
            }
        }
        return true
    }

    private fun handleGameplayTouch(
        event: MotionEvent,
        action: Int,
        actionIndex: Int,
        pointerId: Int,
    ): Boolean {
        when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                val x = event.getX(actionIndex)
                val y = event.getY(actionIndex)
                handleGameplayPointerDown(pointerId, x, y)
                invalidate()
            }
            MotionEvent.ACTION_MOVE -> {
                var dirty = false
                for (i in 0 until event.pointerCount) {
                    val pid = event.getPointerId(i)
                    val px = event.getX(i)
                    val py = event.getY(i)
                    when (pid) {
                        joyPointerId -> {
                            updateJoystick(px, py)
                            dirty = true
                        }
                        lookPointerId -> {
                            val ddx = px - lookLastX
                            val ddy = py - lookLastY
                            lookLastX = px
                            lookLastY = py
                            NativeBridge.nativeMouseMove(
                                0f,
                                0f,
                                ddx * TOUCH_LOOK_SENS / density,
                                ddy * TOUCH_LOOK_SENS / density,
                            )
                        }
                        btnFire.pointerId -> {
                            val ddx = px - fireLastX
                            val ddy = py - fireLastY
                            fireLastX = px
                            fireLastY = py
                            NativeBridge.nativeMouseMove(
                                0f,
                                0f,
                                ddx * TOUCH_LOOK_SENS / density,
                                ddy * TOUCH_LOOK_SENS / density,
                            )
                        }
                    }
                }
                if (dirty) invalidate()
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                releaseGameplayPointer(pointerId)
                invalidate()
            }
            MotionEvent.ACTION_CANCEL -> {
                clearAllInputs()
            }
        }
        return true
    }

    private fun handleGameplayPointerDown(pointerId: Int, x: Float, y: Float) {
        // 1. Check top-left utility pills first
        for (pill in gameplayPills) {
            if (pill.pointerId == INVALID_POINTER && pill.contains(x, y)) {
                pill.pointerId = pointerId
                pill.pressed = true
                performUtilityPillHaptic()
                when (pill.kind) {
                    ButtonKind.PERF_TOGGLE -> onTogglePerfMode()
                    ButtonKind.HOLD_KEY -> {
                        if (pill.clearZoom) setZoom(false)
                        NativeBridge.nativeKey(pill.keyIdx, true)
                    }
                    else -> {}
                }
                return
            }
        }

        // 2. Check right-side circular combat buttons
        for (btn in circleButtons) {
            if (btn.pointerId == INVALID_POINTER && btn.contains(x, y)) {
                btn.pointerId = pointerId
                btn.pressed = true
                when (btn.kind) {
                    ButtonKind.FIRE -> {
                        fireLastX = x
                        fireLastY = y
                        NativeBridge.nativeMouseButton(0, true)
                    }
                    ButtonKind.ZOOM -> {
                        setZoom(!zoomActive)
                    }
                    ButtonKind.HOLD_KEY -> {
                        if (btn.clearZoom) setZoom(false)
                        NativeBridge.nativeKey(btn.keyIdx, true)
                    }
                    else -> {}
                }
                return
            }
        }

        // 3. Left 45% -> floating virtual analog joystick
        val splitX = width * 0.45f
        if (x < splitX && joyPointerId == INVALID_POINTER) {
            joyPointerId = pointerId
            val margin = joyRadius + 10f * density
            joyOriginX = x.coerceIn(maxOf(safeLeft, 8f * density) + margin * 0.7f, splitX - 24f * density)
            joyOriginY = y.coerceIn(maxOf(safeTop, 42f * density) + margin * 0.7f, height - maxOf(safeBottom, 8f * density) - margin * 0.7f)
            updateJoystick(x, y)
            return
        }

        // 4. Right 55% (or secondary touch) -> touch-drag look
        if (lookPointerId == INVALID_POINTER) {
            lookPointerId = pointerId
            lookLastX = x
            lookLastY = y
        }
    }

    private fun releaseGameplayPointer(pointerId: Int) {
        if (pointerId == joyPointerId) {
            releaseJoystick()
            return
        }
        if (pointerId == lookPointerId) {
            lookPointerId = INVALID_POINTER
            return
        }
        for (btn in circleButtons) {
            if (btn.pointerId == pointerId) {
                btn.pointerId = INVALID_POINTER
                btn.pressed = false
                when (btn.kind) {
                    ButtonKind.FIRE -> NativeBridge.nativeMouseButton(0, false)
                    ButtonKind.HOLD_KEY -> NativeBridge.nativeKey(btn.keyIdx, false)
                    else -> {}
                }
                return
            }
        }
        for (pill in gameplayPills) {
            if (pill.pointerId == pointerId) {
                pill.pointerId = INVALID_POINTER
                pill.pressed = false
                if (pill.kind == ButtonKind.HOLD_KEY) {
                    NativeBridge.nativeKey(pill.keyIdx, false)
                }
                return
            }
        }
    }

    private fun updateJoystick(x: Float, y: Float) {
        val dx = x - joyOriginX
        val dy = y - joyOriginY
        val dist = hypot(dx, dy)
        val clamped = min(dist, joyRadius)
        val angle = if (dist > 1e-4f) atan2(dy, dx) else 0f
        val vx = cos(angle) * clamped
        val vy = sin(angle) * clamped
        joyNubX = joyOriginX + vx
        joyNubY = joyOriginY + vy

        val normMag = (dist / joyRadius).coerceIn(0f, 1f)
        var strafe = 0f
        var forward = 0f
        if (normMag > JOY_DEADZONE) {
            val scaled = (normMag - JOY_DEADZONE) / (1f - JOY_DEADZONE)
            val inv = scaled / maxOf(normMag, 1e-4f)
            strafe = (vx / joyRadius) * inv
            forward = (-vy / joyRadius) * inv
            val len = hypot(strafe, forward)
            if (len > 1f) {
                strafe /= len
                forward /= len
            }
        }
        NativeBridge.nativeTouchMove(true, strafe, forward)

        val wantSprint = forward > JOY_SPRINT_THRESHOLD && !zoomActive
        if (wantSprint != joySprintHeld) {
            joySprintHeld = wantSprint
            NativeBridge.nativeKey(NativeBridge.KEY_SHIFT, wantSprint)
        }
    }

    private fun releaseJoystick() {
        joyPointerId = INVALID_POINTER
        joyOriginX = joyRestX
        joyOriginY = joyRestY
        joyNubX = joyRestX
        joyNubY = joyRestY
        NativeBridge.nativeTouchMove(false, 0f, 0f)
        if (joySprintHeld) {
            joySprintHeld = false
            NativeBridge.nativeKey(NativeBridge.KEY_SHIFT, false)
        }
    }

    private fun setZoom(active: Boolean) {
        if (zoomActive == active) return
        zoomActive = active
        NativeBridge.nativeMouseButton(2, zoomActive)
        if (zoomActive && joySprintHeld) {
            joySprintHeld = false
            NativeBridge.nativeKey(NativeBridge.KEY_SHIFT, false)
        }
    }

    private fun viewToSurfaceX(vx: Float): Float {
        val vw = width.coerceAtLeast(1).toFloat()
        val sw = if (surfaceWidth > 0f) surfaceWidth else vw
        return (vx / vw) * sw
    }

    private fun viewToSurfaceY(vy: Float): Float {
        val vh = height.coerceAtLeast(1).toFloat()
        val sh = if (surfaceHeight > 0f) surfaceHeight else vh
        return (vy / vh) * sh
    }

    override fun onDraw(canvas: Canvas) {
        if (!touchHudVisible) return

        if (!inGameplay) {
            drawPill(canvas, pillPerfMenu, activeHighlight = !perfMode)
            return
        }

        drawJoystick(canvas)
        for (btn in circleButtons) {
            val active = btn.pressed || (btn.kind == ButtonKind.ZOOM && zoomActive)
            drawCircleButton(canvas, btn, active)
        }
        for (pill in gameplayPills) {
            val active = pill.pressed || (pill.kind == ButtonKind.PERF_TOGGLE && !perfMode)
            drawPill(canvas, pill, active)
        }
    }

    private fun drawJoystick(canvas: Canvas) {
        val active = joyPointerId != INVALID_POINTER
        fillPaint.color = if (active) 0x3A091928 else 0x22091928
        canvas.drawCircle(joyOriginX, joyOriginY, joyRadius, fillPaint)

        strokePaint.strokeWidth = (if (active) 2.2f else 1.5f) * density
        strokePaint.color = if (joySprintHeld) 0xCCFF9F2E.toInt() else if (active) 0xB829E0FF.toInt() else 0x6229E0FF
        canvas.drawCircle(joyOriginX, joyOriginY, joyRadius, strokePaint)

        // Subtle directional tick marks inside the ring
        val tick = joyRadius * 0.16f
        strokePaint.strokeWidth = 1.2f * density
        strokePaint.color = 0x4829E0FF
        canvas.drawLine(joyOriginX, joyOriginY - joyRadius + 4f * density, joyOriginX, joyOriginY - joyRadius + 4f * density + tick, strokePaint)
        canvas.drawLine(joyOriginX, joyOriginY + joyRadius - 4f * density, joyOriginX, joyOriginY + joyRadius - 4f * density - tick, strokePaint)
        canvas.drawLine(joyOriginX - joyRadius + 4f * density, joyOriginY, joyOriginX - joyRadius + 4f * density + tick, joyOriginY, strokePaint)
        canvas.drawLine(joyOriginX + joyRadius - 4f * density, joyOriginY, joyOriginX + joyRadius - 4f * density - tick, joyOriginY, strokePaint)

        // Inner thumb nub
        val nubR = joyRadius * 0.38f
        fillPaint.color = if (joySprintHeld) 0x99FF9F2E.toInt() else if (active) 0x8C29E0FF.toInt() else 0x4429E0FF
        canvas.drawCircle(joyNubX, joyNubY, nubR, fillPaint)
        strokePaint.strokeWidth = 1.8f * density
        strokePaint.color = if (joySprintHeld) 0xFFFFC168.toInt() else 0xD874ECFF.toInt()
        canvas.drawCircle(joyNubX, joyNubY, nubR, strokePaint)
    }

    private fun drawCircleButton(canvas: Canvas, btn: CircleButton, active: Boolean) {
        val baseFill = when {
            btn.isAccentAmber && active -> 0xB8FF7A1A.toInt()
            btn.isAccentAmber -> 0x48D95A18
            active -> 0x8C1EB8D8.toInt()
            else -> 0x360A1B2E
        }
        val ringColor = when {
            btn.isAccentAmber && active -> 0xFFFFC168.toInt()
            btn.isAccentAmber -> 0xCCFF9F2E.toInt()
            active -> 0xFF7BF2FF.toInt()
            else -> 0x9229E0FF.toInt()
        }

        fillPaint.color = baseFill
        canvas.drawCircle(btn.cx, btn.cy, btn.radius, fillPaint)

        strokePaint.strokeWidth = (if (active) 2.4f else 1.7f) * density
        strokePaint.color = ringColor
        canvas.drawCircle(btn.cx, btn.cy, btn.radius, strokePaint)

        textPaint.textSize = btn.radius * (if (btn.label.length >= 5) 0.42f else 0.48f)
        textPaint.color = if (active) 0xFFFFFFFF.toInt() else 0xE6E4F7FF.toInt()
        val textY = btn.cy - (textPaint.descent() + textPaint.ascent()) * 0.5f
        canvas.drawText(btn.label, btn.cx, textY, textPaint)
    }

    private fun drawPill(canvas: Canvas, pill: PillButton, activeHighlight: Boolean) {
        val corner = 6f * density
        fillPaint.color = if (activeHighlight) 0x8C1A4D66.toInt() else 0x52091624
        canvas.drawRoundRect(pill.rect, corner, corner, fillPaint)

        strokePaint.strokeWidth = 1.4f * density
        strokePaint.color = if (activeHighlight) 0xEEFF9F2E.toInt() else 0x8829E0FF.toInt()
        canvas.drawRoundRect(pill.rect, corner, corner, strokePaint)

        textPaint.textSize = (pill.rect.height() * 0.46f).coerceIn(9f * density, 14f * density)
        textPaint.color = if (activeHighlight) 0xFFFFD38C.toInt() else 0xDCE6F7FF.toInt()
        val textY = pill.rect.centerY() - (textPaint.descent() + textPaint.ascent()) * 0.5f
        canvas.drawText(pill.label, pill.rect.centerX(), textY, textPaint)
    }
}

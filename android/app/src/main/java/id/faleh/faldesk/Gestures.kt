package id.faleh.faldesk

import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import kotlin.math.abs
import kotlin.math.hypot

/**
 * Sentuhan menjadi mouse:
 * ketuk = klik; tahan = klik kanan; tahan lalu geser = seret;
 * satu jari = menggeser gambar bila sedang di-zoom, selain itu menggerakkan kursor;
 * dua jari = gulir, atau cubit untuk zoom.
 */
class Gestures(private val view: View, private val port: Viewport, private val moved: () -> Unit, private val clicked: () -> Unit) {
    private enum class Mode { Idle, Pressed, Held, Drag, Move, Two, Scroll, Pinch, Done }

    /** PC tujuan hanya mengizinkan melihat: gambar tetap bisa di-zoom dan digeser. */
    var viewOnly = false

    /** Yang terakhir diklik, supaya bisa ditampilkan lagi saat keyboard muncul. */
    var last: Pair<Int, Int>? = null
        private set

    private val slop = ViewConfiguration.get(view.context).scaledTouchSlop.toFloat()
    private val doubleSlop = ViewConfiguration.get(view.context).scaledDoubleTapSlop / 2f
    private var mode = Mode.Idle
    private var x = 0f
    private var y = 0f
    private var span = 0f
    private var tapAt = 0L
    private var tapX = 0f
    private var tapY = 0f
    private var wheelX = 0f
    private var wheelY = 0f

    private val hold = Runnable {
        mode = if (viewOnly || port.toHost(x, y) == null) Mode.Done else Mode.Held
        if (mode == Mode.Held) view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    fun on(e: MotionEvent) {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                mode = Mode.Pressed
                at(e.x, e.y)
                view.postDelayed(hold, ViewConfiguration.getLongPressTimeout().toLong())
            }
            MotionEvent.ACTION_POINTER_DOWN -> if (mode == Mode.Pressed || mode == Mode.Move) {
                view.removeCallbacks(hold)
                mode = Mode.Two
                at(middle(e, 0), middle(e, 1))
                span = spread(e)
            }
            MotionEvent.ACTION_MOVE -> if (e.pointerCount >= 2) two(e) else one(e.x, e.y)
            // Jari yang tersisa tidak boleh ikut menggeser.
            MotionEvent.ACTION_POINTER_UP -> if (mode != Mode.Drag) mode = Mode.Done
            MotionEvent.ACTION_UP -> up(e.eventTime)
            MotionEvent.ACTION_CANCEL -> cancel()
        }
    }

    fun cancel() {
        view.removeCallbacks(hold)
        if (mode == Mode.Drag) Core.button(right = false, down = false)
        mode = Mode.Idle
    }

    private fun one(nx: Float, ny: Float) {
        val far = hypot(nx - x, ny - y) > slop
        when (mode) {
            Mode.Pressed -> if (far) { view.removeCallbacks(hold); mode = Mode.Move; at(nx, ny) }
            // Seretan dimulai dari titik yang ditahan, bukan dari tempat jari sekarang.
            Mode.Held -> if (far) { point(x, y); Core.button(right = false, down = true); mode = Mode.Drag; point(nx, ny) }
            Mode.Drag -> point(nx, ny)
            Mode.Move -> {
                if (port.pannable) { port.pan(nx - x, ny - y); moved() } else if (!viewOnly) point(nx, ny)
                at(nx, ny)
            }
            else -> {}
        }
    }

    private fun two(e: MotionEvent) {
        val (mx, my) = middle(e, 0) to middle(e, 1)
        val wide = spread(e)
        if (mode == Mode.Two) {
            if (abs(wide - span) > slop * 1.5f) mode = Mode.Pinch
            else if (hypot(mx - x, my - y) > slop) {
                mode = if (viewOnly) Mode.Pinch else Mode.Scroll
                // Windows menggulir jendela di bawah kursor.
                if (mode == Mode.Scroll) point(x, y)
                wheelX = 0f
                wheelY = 0f
            } else return
            at(mx, my)
            span = wide
            return
        }
        when (mode) {
            Mode.Pinch -> { port.pan(mx - x, my - y); port.zoomBy(wide / span, mx, my); moved() }
            Mode.Scroll -> {
                // Isi halaman mengikuti jari.
                wheelX -= port.hostPixels(mx - x) * WHEEL
                wheelY += port.hostPixels(my - y) * WHEEL
                val (dx, dy) = wheelX.toInt() to wheelY.toInt()
                if (dx != 0 || dy != 0) { Core.wheel(dx, dy); wheelX -= dx; wheelY -= dy }
            }
            else -> return
        }
        at(mx, my)
        span = wide
    }

    private fun up(now: Long) {
        view.removeCallbacks(hold)
        when (mode) {
            Mode.Pressed -> if (!viewOnly) {
                // Ketukan kedua disamakan letaknya, karena Windows menuntut klik ganda di titik yang sama.
                val again = now - tapAt < ViewConfiguration.getDoubleTapTimeout() + 100 && hypot(x - tapX, y - tapY) < doubleSlop
                if (!again) { tapX = x; tapY = y }
                tapAt = now
                click(tapX, tapY, right = false)
            }
            Mode.Held -> click(x, y, right = true)
            Mode.Drag -> Core.button(right = false, down = false)
            else -> {}
        }
        mode = Mode.Idle
    }

    private fun click(px: Float, py: Float, right: Boolean) {
        val at = port.toHost(px, py) ?: return
        last = at
        Core.move(at.first, at.second)
        Core.button(right, true)
        Core.button(right, false)
        clicked()
    }

    private fun point(px: Float, py: Float) { port.toHost(px, py, clamped = true)?.let { (hx, hy) -> Core.move(hx, hy) } }
    private fun at(nx: Float, ny: Float) { x = nx; y = ny }
    private fun middle(e: MotionEvent, axis: Int) = if (axis == 0) (e.getX(0) + e.getX(1)) / 2 else (e.getY(0) + e.getY(1)) / 2
    private fun spread(e: MotionEvent) = hypot(e.getX(0) - e.getX(1), e.getY(0) - e.getY(1)).coerceAtLeast(1f)

    /** Kebanyakan aplikasi bergeser sekitar 100 piksel per takik 120. */
    private companion object { const val WHEEL = 1.2f }
}

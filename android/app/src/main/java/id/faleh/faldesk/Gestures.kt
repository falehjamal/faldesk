package id.faleh.faldesk

import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max

/**
 * Layar HP sebagai touchpad. Letak jari tidak berarti apa-apa; semuanya terjadi di tempat kursor:
 * satu jari = menggerakkan kursor; ketuk = klik; ketuk dua jari, atau tahan = klik kanan;
 * tahan lalu geser = seret; dua jari = gulir, atau cubit untuk zoom.
 */
class Gestures(private val view: View, private val port: Viewport, private val moved: () -> Unit, private val clicked: () -> Unit) {
    private enum class Mode { Idle, Pressed, Held, Drag, Move, Two, Scroll, Pinch, Done }

    /** PC tujuan hanya mengizinkan melihat: satu jari menggeser gambar yang di-zoom. */
    var viewOnly = false

    private val density = view.resources.displayMetrics.density
    private val slop = ViewConfiguration.get(view.context).scaledTouchSlop.toFloat()
    private var mode = Mode.Idle
    private var x = 0f
    private var y = 0f
    private var time = 0L
    private var span = 0f
    private var wheelX = 0f
    private var wheelY = 0f

    /** Saat jari pertama menyentuh: letaknya, waktunya, kursornya, dan sejauh apa ia bergeser sejak itu. */
    private var downX = 0f
    private var downY = 0f
    private var downAt = 0L
    private var home = 0 to 0
    private var far = 0f

    private val hold = Runnable {
        mode = if (viewOnly) Mode.Done else Mode.Held
        if (mode == Mode.Held) view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    fun on(e: MotionEvent) {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                mode = Mode.Pressed
                at(e.x, e.y, e.eventTime)
                downX = x; downY = y; downAt = time; home = port.cursor; far = 0f
                view.postDelayed(hold, ViewConfiguration.getLongPressTimeout().toLong())
            }
            MotionEvent.ACTION_POINTER_DOWN -> when (mode) {
                Mode.Pressed, Mode.Move -> {
                    view.removeCallbacks(hold)
                    mode = Mode.Two
                    at(middle(e, 0), middle(e, 1), e.eventTime)
                    span = spread(e)
                }
                // Jari lain tidak boleh membuat seretannya melompat.
                Mode.Drag -> at(e.x, e.y, e.eventTime)
                else -> {}
            }
            MotionEvent.ACTION_MOVE -> if (e.pointerCount >= 2 && mode != Mode.Drag) two(e) else one(e)
            MotionEvent.ACTION_POINTER_UP -> when (mode) {
                Mode.Drag -> { val left = if (e.actionIndex == 0) 1 else 0; at(e.getX(left), e.getY(left), e.eventTime) }
                // Jari yang tersisa tidak boleh ikut menggeser.
                else -> { if (mode == Mode.Two && brief(e, TAP_TWO)) click(right = true); mode = Mode.Done }
            }
            MotionEvent.ACTION_UP -> up(e)
            MotionEvent.ACTION_CANCEL -> cancel()
        }
    }

    fun cancel() {
        view.removeCallbacks(hold)
        if (mode == Mode.Drag) Core.button(right = false, down = false)
        mode = Mode.Idle
    }

    private fun one(e: MotionEvent) {
        far = max(far, hypot(e.x - downX, e.y - downY))
        when (mode) {
            // Geseran kecil pun harus terasa; bila ternyata ketukan, kursornya dikembalikan.
            Mode.Pressed -> if (far > slop / 2) { view.removeCallbacks(hold); mode = Mode.Move; slide(e) }
            Mode.Held -> if (far > slop) { point(); Core.button(right = false, down = true); mode = Mode.Drag; slide(e) }
            Mode.Move, Mode.Drag -> slide(e)
            else -> {}
        }
    }

    private fun slide(e: MotionEvent) {
        val (dx, dy) = e.x - x to e.y - y
        if (viewOnly) port.pan(dx, dy) else {
            val gain = Viewport.gain(hypot(dx, dy) / density / (e.eventTime - time).coerceAtLeast(1))
            port.nudge(dx * gain, dy * gain)
            point()
        }
        moved()
        at(e.x, e.y, e.eventTime)
    }

    private fun two(e: MotionEvent) {
        val (mx, my) = middle(e, 0) to middle(e, 1)
        val wide = spread(e)
        if (mode == Mode.Two) {
            if (abs(wide - span) > slop * 1.5f) mode = Mode.Pinch
            else if (hypot(mx - x, my - y) > slop) {
                mode = if (viewOnly) Mode.Pinch else Mode.Scroll
                // Windows menggulir jendela di bawah kursor.
                if (mode == Mode.Scroll) point()
                wheelX = 0f
                wheelY = 0f
            } else return
            at(mx, my, e.eventTime)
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
        at(mx, my, e.eventTime)
        span = wide
    }

    private fun up(e: MotionEvent) {
        view.removeCallbacks(hold)
        when (mode) {
            Mode.Pressed -> click(right = false)
            // Dikembalikan supaya klik ganda jatuh di titik yang sama, seperti yang dituntut Windows.
            Mode.Move -> if (!viewOnly && brief(e, TAP)) { port.cursor = home; moved(); click(right = false) }
            Mode.Held -> click(right = true)
            Mode.Drag -> Core.button(right = false, down = false)
            else -> {}
        }
        mode = Mode.Idle
    }

    private fun brief(e: MotionEvent, limit: Long) = far < slop && e.eventTime - downAt < limit

    private fun click(right: Boolean) {
        if (viewOnly) return
        point()
        Core.button(right, true)
        Core.button(right, false)
        clicked()
    }

    /** Selalu dikirim sebelum bertindak, karena mouse di PC bisa saja sudah dipindahkan orang di sana. */
    private fun point() = port.cursor.let { (px, py) -> Core.move(px, py) }
    private fun at(nx: Float, ny: Float, now: Long) { x = nx; y = ny; time = now }
    private fun middle(e: MotionEvent, axis: Int) = if (axis == 0) (e.getX(0) + e.getX(1)) / 2 else (e.getY(0) + e.getY(1)) / 2
    private fun spread(e: MotionEvent) = hypot(e.getX(0) - e.getX(1), e.getY(0) - e.getY(1)).coerceAtLeast(1f)

    private companion object {
        /** Kebanyakan aplikasi bergeser sekitar 100 piksel per takik 120. */
        const val WHEEL = 1.2f

        /** Ketukan paling lama sekian milidetik bila jarinya sempat bergeser sedikit, dan bila dua jari. */
        const val TAP = 200L
        const val TAP_TWO = 300L
    }
}

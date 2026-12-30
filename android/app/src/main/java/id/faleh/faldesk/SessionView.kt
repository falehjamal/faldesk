package id.faleh.faldesk

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.os.Build
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.inputmethod.InputMethodManager
import android.widget.TextView
import android.widget.Toast
import kotlin.math.roundToInt

/** Layar PC tujuan beserta sentuhan, keyboard, dan baris tombolnya. */
@SuppressLint("ViewConstructor")
class SessionView(context: Context, video: Pair<Int, Int>) : ViewGroup(context), SurfaceHolder.Callback, Typist {
    private val port = Viewport().apply { video(video.first, video.second) }
    private val gestures = Gestures(this, port, ::place) { typing.restart() }
    private val screen = SurfaceView(context).apply { holder.addCallback(this@SessionView); pivotX = 0f; pivotY = 0f }
    private val typing = Typing(context, this)
    private val bar = KeyBar(context) { press(it); typing.restart() }.apply { visibility = GONE }
    private val status = label()
    private val keyboard = label().apply { text = "⌨"; textSize = 22f; contentDescription = "Keyboard"; visibility = GONE; setOnClickListener { togglePanel() } }
    private var ime = 0
    private var line = ""

    init {
        setBackgroundColor(Color.BLACK)
        for (v in listOf(screen, typing, status, keyboard, bar)) addView(v)
        if (Build.VERSION.SDK_INT >= 30) setOnApplyWindowInsetsListener { _, insets ->
            val new = insets.getInsets(WindowInsets.Type.ime()).bottom
            if (new != ime) { ime = new; requestLayout() }
            insets
        }
    }

    fun resize(size: Pair<Int, Int>) { port.video(size.first, size.second); requestLayout() }
    fun say(text: String) { line = text; showStatus() }

    fun access(control: Boolean) {
        gestures.viewOnly = !control
        keyboard.visibility = if (control) VISIBLE else GONE
        if (!control) closePanel()
        showStatus()
    }

    /** `true` bila ada baris tombol yang ditutup. */
    fun closePanel(): Boolean {
        if (bar.visibility != VISIBLE) return false
        bar.release()
        bar.visibility = GONE
        context.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(windowToken, 0)
        return true
    }

    /** Aplikasi ditinggalkan: jangan sampai ada tombol yang tersangkut di PC. */
    fun leave() {
        gestures.cancel()
        bar.release()
        Core.releaseAll()
    }

    private fun togglePanel() {
        if (closePanel()) return
        bar.visibility = VISIBLE
        typing.requestFocus()
        context.getSystemService(InputMethodManager::class.java).showSoftInput(typing, 0)
    }

    private fun showStatus() { status.text = if (gestures.viewOnly) "$line   Hanya melihat" else line }

    // ---------------------------------------------------------------- tata letak

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val (w, h) = MeasureSpec.getSize(widthSpec) to MeasureSpec.getSize(heightSpec)
        setMeasuredDimension(w, h)
        val (free, exact) = MeasureSpec.makeMeasureSpec(w, MeasureSpec.AT_MOST) to { n: Int -> MeasureSpec.makeMeasureSpec(n, MeasureSpec.EXACTLY) }
        for (v in listOf(status, keyboard)) v.measure(free, MeasureSpec.makeMeasureSpec(h, MeasureSpec.AT_MOST))
        bar.measure(exact(w), exact(dp(44)))
        typing.measure(exact(1), exact(1))
        val under = ime + if (bar.visibility == VISIBLE) bar.measuredHeight else 0
        port.area(w, h, h - under)
        screen.measure(exact(port.baseWidth.roundToInt()), exact(port.baseHeight.roundToInt()))
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        val (w, h) = r - l to b - t
        screen.layout(0, 0, screen.measuredWidth, screen.measuredHeight)
        typing.layout(0, 0, 1, 1)
        status.layout(w - status.measuredWidth, 0, w, status.measuredHeight)
        keyboard.layout(0, 0, keyboard.measuredWidth, keyboard.measuredHeight)
        bar.layout(0, h - ime - bar.measuredHeight, w, h - ime)
        // Yang baru diklik biasanya kotak yang mau diisi, jadi jangan sampai tertutup.
        if (bar.visibility == VISIBLE) gestures.last?.let(port::reveal)
        place()
    }

    /** Digeser dan diperbesar tanpa menata ulang; gambarnya tetap setajam aslinya. */
    private fun place() {
        screen.scaleX = port.zoom
        screen.scaleY = port.zoom
        screen.translationX = port.x
        screen.translationY = port.y
    }

    // ---------------------------------------------------------------- input

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean { gestures.on(e); return true }

    override fun type(text: String) {
        var all = true
        val first = if (bar.holding) text.offsetByCodePoints(0, 1) else 0
        // Tombol yang ditahan hanya berlaku untuk satu huruf.
        if (first > 0) { all = Core.type(text.substring(0, first), true); bar.release(); typing.restart() }
        if (first < text.length) all = Core.type(text.substring(first), false) && all
        if (!all) Toast.makeText(context, "Perbarui FalDesk di PC tujuan untuk mengetik huruf ini.", Toast.LENGTH_LONG).show()
    }

    override fun press(key: Key) {
        Core.key(key.scancode, key.extended, true)
        Core.key(key.scancode, key.extended, false)
        bar.release()
    }

    override fun dispatchKeyEvent(e: KeyEvent): Boolean {
        if (gestures.viewOnly) return super.dispatchKeyEvent(e)
        val down = e.action == KeyEvent.ACTION_DOWN
        Keys.of(e.keyCode)?.let { key ->
            Core.key(key.scancode, key.extended, down)
            if (!down && !KeyEvent.isModifierKey(e.keyCode)) bar.release()
            return true
        }
        val held = e.isCtrlPressed || e.isAltPressed || e.isMetaPressed
        // Dengan Ctrl ditahan Android tidak memberi huruf apa pun, jadi diminta tanpa Ctrl.
        val letter = if (held) e.getUnicodeChar(0) else e.unicodeChar
        if (letter == 0 || letter and KeyCharacterMap.COMBINING_ACCENT != 0) return super.dispatchKeyEvent(e)
        if (down) String(Character.toChars(letter)).let { if (held) Core.type(it, true) else type(it) }
        return true
    }

    // ---------------------------------------------------------------- video

    override fun surfaceCreated(holder: SurfaceHolder) = Core.surface(holder.surface)
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}
    override fun surfaceDestroyed(holder: SurfaceHolder) = Core.surface(null)

    private fun label() = TextView(context).apply { setTextColor(Color.WHITE); setBackgroundColor(0x99000000.toInt()); setPadding(dp(10), dp(4), dp(10), dp(4)) }
    private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()
}

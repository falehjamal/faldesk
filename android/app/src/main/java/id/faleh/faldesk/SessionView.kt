package id.faleh.faldesk

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.os.Build
import android.view.Gravity
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.inputmethod.InputMethodManager
import android.text.TextUtils
import android.widget.ImageView
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import kotlin.math.max
import kotlin.math.roundToInt

/** Layar PC tujuan beserta kursor, touchpad, keyboard, dan baris tombolnya. */
@SuppressLint("ViewConstructor")
class SessionView(context: Context, video: Pair<Int, Int>, fileMenu: (View) -> Unit, pasteHere: () -> Unit, turn: (View) -> Unit) : ViewGroup(context), SurfaceHolder.Callback, Typist {
    private val port = Viewport().apply { video(video.first, video.second) }
    private val gestures = Gestures(this, port, ::place) { typing.restart() }
    private val screen = SurfaceView(context).apply { holder.addCallback(this@SessionView); pivotX = 0f; pivotY = 0f }
    /** Digambar di HP, jadi langsung mengikuti jari tanpa menunggu jaringan. */
    private val cursor = ImageView(context).apply { setImageResource(R.drawable.cursor); visibility = GONE }
    private val typing = Typing(context, this)
    private val bar = KeyBar(context) { press(it); typing.restart() }.apply { visibility = GONE }
    private val status = label()
    private val keyboard = label().apply { text = "⌨"; textSize = 22f; contentDescription = "Keyboard"; visibility = GONE; setOnClickListener { togglePanel() } }
    private val file = label().apply { text = "File"; textSize = 16f; gravity = Gravity.CENTER_VERTICAL; visibility = GONE; setOnClickListener(fileMenu) }
    private val paste = label().apply { text = "Tempel"; textSize = 16f; gravity = Gravity.CENTER_VERTICAL; visibility = GONE; setOnClickListener { pasteHere() } }
    private val rotate = label().apply { text = "↻"; textSize = 22f; contentDescription = "Layar"; setOnClickListener(turn) }

    /** Kabar transfer file, di samping tombolnya, atau di bawahnya bila HP tegak. */
    private val moving = label().apply { textSize = 13f; gravity = Gravity.CENTER_VERTICAL; maxLines = 1; ellipsize = TextUtils.TruncateAt.MIDDLE; visibility = GONE; setOnClickListener(fileMenu) }
    private val progress = ProgressBar(context, null, android.R.attr.progressBarStyleHorizontal).apply { max = 100; visibility = GONE }
    private var ime = 0

    /** Tinggi lubang kamera di tepi atas; hanya ada saat HP tegak. */
    private var notch = 0
    private var line = ""

    init {
        setBackgroundColor(Color.BLACK)
        for (v in listOf(screen, typing, status, keyboard, file, paste, rotate, moving, progress, cursor, bar)) addView(v)
        if (Build.VERSION.SDK_INT >= 30) setOnApplyWindowInsetsListener { _, insets ->
            val new = insets.getInsets(WindowInsets.Type.ime()).bottom to insets.getInsets(WindowInsets.Type.displayCutout()).top
            if (new != ime to notch) { ime = new.first; notch = new.second; requestLayout() }
            insets
        }
    }

    fun resize(size: Pair<Int, Int>) { port.video(size.first, size.second); requestLayout() }
    fun say(text: String) { line = text; showStatus() }

    /** Kosong berarti tidak ada yang perlu dikabarkan. [percent] negatif bila belum ada yang bisa dihitung. */
    fun moving(text: String, percent: Int) {
        moving.text = text
        moving.visibility = if (text.isEmpty()) GONE else VISIBLE
        progress.visibility = if (percent < 0) GONE else VISIBLE
        progress.progress = percent
    }

    /** [files]: PC tujuan mengenal transfer file; [clip]: PC tujuan berbagi clipboard. */
    fun access(control: Boolean, files: Boolean, clip: Boolean) {
        file.visibility = if (files) VISIBLE else GONE
        paste.visibility = if (clip) VISIBLE else GONE
        gestures.viewOnly = !control
        for (v in listOf(keyboard, cursor)) v.visibility = if (control) VISIBLE else GONE
        if (control) hint() else closePanel()
        showStatus()
    }

    /** Sekali saja: tanpa ini, orang mengetuk langsung tombol yang dilihatnya, dan kliknya jatuh di tempat lain. */
    private fun hint() {
        val seen = context.getSharedPreferences("petunjuk", Context.MODE_PRIVATE)
        if (seen.getBoolean("touchpad", false)) return
        seen.edit().putBoolean("touchpad", true).apply()
        Toast.makeText(context, "Layar ini menjadi touchpad. Geser untuk menggerakkan kursor, ketuk untuk klik.", Toast.LENGTH_LONG).show()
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
        for (v in listOf(keyboard, rotate, cursor)) v.measure(free, MeasureSpec.makeMeasureSpec(h, MeasureSpec.AT_MOST))
        // Setinggi tombol keyboard; status di kanan, dan kabarnya mendapat sisa tempatnya.
        for (v in listOf(file, paste)) v.measure(free, exact(keyboard.measuredHeight))
        val room = (w - listOf(keyboard, file, paste, rotate).sumOf(::width)).coerceAtLeast(0)
        status.measure(MeasureSpec.makeMeasureSpec(room, MeasureSpec.AT_MOST), MeasureSpec.makeMeasureSpec(h, MeasureSpec.AT_MOST))
        moving.measure(if (h > w) free else MeasureSpec.makeMeasureSpec((room - status.measuredWidth - dp(24)).coerceAtLeast(0), MeasureSpec.AT_MOST), exact(keyboard.measuredHeight))
        progress.measure(exact(moving.measuredWidth), exact(dp(4)))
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
        status.layout(w - status.measuredWidth, notch, w, notch + status.measuredHeight)
        var left = 0
        for (v in listOf(keyboard, file, paste, rotate)) if (v.visibility != GONE) { v.layout(left, notch, left + v.measuredWidth, notch + v.measuredHeight); left += v.measuredWidth }
        val (x, y) = if (h > w) 0 to notch + max(keyboard.measuredHeight, status.measuredHeight) else left to notch
        moving.layout(x, y, x + moving.measuredWidth, y + moving.measuredHeight)
        // Menempel di tepi bawah kabarnya.
        progress.layout(moving.left, moving.bottom - progress.measuredHeight, moving.right, moving.bottom)
        cursor.layout(0, 0, cursor.measuredWidth, cursor.measuredHeight)
        bar.layout(0, h - ime - bar.measuredHeight, w, h - ime)
        place()
    }

    /** Digeser dan diperbesar tanpa menata ulang; gambarnya tetap setajam aslinya. */
    private fun place() {
        screen.scaleX = port.zoom
        screen.scaleY = port.zoom
        screen.translationX = port.x
        screen.translationY = port.y
        // Ujung panahnya satu dp dari sudut gambarnya.
        cursor.translationX = port.cursorX - resources.displayMetrics.density
        cursor.translationY = port.cursorY - resources.displayMetrics.density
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

    private fun width(v: View) = if (v.visibility == GONE) 0 else v.measuredWidth
    private fun label() = TextView(context).apply { setTextColor(Color.WHITE); setBackgroundColor(0x99000000.toInt()); setPadding(dp(10), dp(4), dp(10), dp(4)) }
    private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()
}

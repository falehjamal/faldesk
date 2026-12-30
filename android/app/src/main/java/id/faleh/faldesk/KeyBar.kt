package id.faleh.faldesk

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.view.Gravity
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView

/** Baris tombol yang tidak ada di keyboard HP. */
@SuppressLint("ViewConstructor")
class KeyBar(context: Context, press: (Key) -> Unit) : HorizontalScrollView(context) {
    /** Ctrl, Alt, Shift, dan Win yang sedang ditahan di PC. */
    private val held = linkedMapOf<Key, TextView>()
    val holding get() = held.isNotEmpty()

    init {
        setBackgroundColor(0xFF1E1E1E.toInt())
        isHorizontalScrollBarEnabled = false
        val row = LinearLayout(context)
        fun add(label: String, tap: (TextView) -> Unit) {
            row.addView(TextView(context).apply {
                text = label
                textSize = 15f
                gravity = Gravity.CENTER
                minWidth = dp(46)
                setPadding(dp(12), 0, dp(12), 0)
                paint(this, false)
                setOnClickListener { tap(this) }
            }, LinearLayout.LayoutParams(WRAP_CONTENT, MATCH_PARENT))
        }
        val plain = { label: String, key: Key -> add(label) { press(key) } }
        val sticky = { label: String, key: Key -> add(label) { toggle(key, it) } }
        plain("Esc", Keys.ESC)
        plain("Tab", Keys.TAB)
        sticky("Ctrl", Keys.CTRL)
        sticky("Alt", Keys.ALT)
        sticky("Shift", Keys.SHIFT)
        sticky("Win", Keys.WIN)
        for ((label, key) in listOf("←" to Keys.LEFT, "↑" to Keys.UP, "↓" to Keys.DOWN, "→" to Keys.RIGHT)) plain(label, key)
        for ((label, key) in listOf("Del" to Keys.DELETE, "Home" to Keys.HOME, "End" to Keys.END, "PgUp" to Keys.PAGE_UP, "PgDn" to Keys.PAGE_DOWN)) plain(label, key)
        for (n in 1..12) plain("F$n", Keys.f(n))
        addView(row, LayoutParams(WRAP_CONTENT, MATCH_PARENT))
    }

    /** Benar-benar ditahan di PC, jadi Ctrl+klik jalan, dan Win dua kali membuka menu Start. */
    private fun toggle(key: Key, view: TextView) {
        val on = key !in held
        if (on) held[key] = view else held.remove(key)
        Core.key(key.scancode, key.extended, on)
        paint(view, on)
    }

    /** Dilepas setelah satu tombol lain, seperti Shift di keyboard HP. */
    fun release() {
        for ((key, view) in held.entries.reversed()) { Core.key(key.scancode, key.extended, false); paint(view, false) }
        held.clear()
    }

    private fun paint(view: TextView, on: Boolean) {
        view.setTextColor(if (on) Color.BLACK else Color.WHITE)
        view.setBackgroundColor(if (on) 0xFF8AB4F8.toInt() else Color.TRANSPARENT)
    }

    private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()
}

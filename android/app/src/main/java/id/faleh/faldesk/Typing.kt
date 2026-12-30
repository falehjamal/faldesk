package id.faleh.faldesk

import android.annotation.SuppressLint
import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager

/** Tombol Windows: scancode set 1, dan apakah termasuk tombol tambahan. */
data class Key(val scancode: Int, val extended: Boolean = false)

object Keys {
    val CTRL = Key(0x1D)
    val ALT = Key(0x38)
    val SHIFT = Key(0x2A)
    val WIN = Key(0x5B, true)
    val ESC = Key(0x01)
    val TAB = Key(0x0F)
    val ENTER = Key(0x1C)
    val BACKSPACE = Key(0x0E)
    val DELETE = Key(0x53, true)
    val LEFT = Key(0x4B, true)
    val RIGHT = Key(0x4D, true)
    val UP = Key(0x48, true)
    val DOWN = Key(0x50, true)
    val HOME = Key(0x47, true)
    val END = Key(0x4F, true)
    val PAGE_UP = Key(0x49, true)
    val PAGE_DOWN = Key(0x51, true)
    fun f(n: Int) = Key(if (n <= 10) 0x3A + n else 0x57 + n - 11)

    /** Tombol tanpa huruf, dari keyboard Bluetooth atau keyboard layar. */
    fun of(code: Int): Key? = when (code) {
        KeyEvent.KEYCODE_DEL -> BACKSPACE
        KeyEvent.KEYCODE_FORWARD_DEL -> DELETE
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> ENTER
        KeyEvent.KEYCODE_TAB -> TAB
        KeyEvent.KEYCODE_ESCAPE -> ESC
        KeyEvent.KEYCODE_DPAD_LEFT -> LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT -> RIGHT
        KeyEvent.KEYCODE_DPAD_UP -> UP
        KeyEvent.KEYCODE_DPAD_DOWN -> DOWN
        KeyEvent.KEYCODE_MOVE_HOME -> HOME
        KeyEvent.KEYCODE_MOVE_END -> END
        KeyEvent.KEYCODE_PAGE_UP -> PAGE_UP
        KeyEvent.KEYCODE_PAGE_DOWN -> PAGE_DOWN
        in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> f(code - KeyEvent.KEYCODE_F1 + 1)
        KeyEvent.KEYCODE_CTRL_LEFT -> CTRL
        KeyEvent.KEYCODE_CTRL_RIGHT -> Key(0x1D, true)
        KeyEvent.KEYCODE_ALT_LEFT -> ALT
        KeyEvent.KEYCODE_ALT_RIGHT -> Key(0x38, true)
        KeyEvent.KEYCODE_SHIFT_LEFT -> SHIFT
        KeyEvent.KEYCODE_SHIFT_RIGHT -> Key(0x36)
        KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT -> WIN
        else -> null
    }
}

/** Tujuan ketikan. */
interface Typist {
    fun type(text: String)
    fun press(key: Key)
}

/**
 * Keyboard HP mengirim kata yang masih bisa berubah, sedangkan PC hanya mengenal ketikan.
 * Setiap perubahan menjadi hapus seperlunya, lalu ketik sisanya.
 */
class Draft(private val to: Typist) {
    private var word = ""

    fun change(new: String) {
        val same = word.commonPrefixWith(new)
        val gone = word.substring(same.length)
        repeat(gone.codePointCount(0, gone.length)) { to.press(Keys.BACKSPACE) }
        if (new.length > same.length) to.type(new.substring(same.length))
        word = new
    }

    fun commit(text: String) { change(text); word = "" }
    fun finish() { word = "" }
}

/** Kotak ketik tak terlihat yang menerima keyboard HP. */
@SuppressLint("ViewConstructor")
class Typing(context: Context, private val to: Typist) : View(context) {
    init { isFocusable = true; isFocusableInTouchMode = true }

    override fun onCheckIsTextEditor() = true

    /**
     * Mengakhiri kata yang sedang ditulis. Setelah klik atau tombol panah, kursor PC sudah pindah,
     * jadi saran kata dari keyboard tidak boleh lagi menghapus apa pun.
     */
    fun restart() { if (isFocused) post { context.getSystemService(InputMethodManager::class.java).restartInput(this) } }

    override fun onCreateInputConnection(out: EditorInfo): InputConnection {
        // Tanpa koreksi otomatis, dan keyboard diminta tidak mempelajari ketikan. Bukan tipe
        // sandi: sebagian HP lalu memakai keyboard aman yang serba terbatas.
        out.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_FLAG_MULTI_LINE
        out.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        val draft = Draft(to)
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence, cursor: Int): Boolean { draft.commit(text.toString()); return true }
            override fun setComposingText(text: CharSequence, cursor: Int): Boolean { draft.change(text.toString()); return true }
            override fun finishComposingText(): Boolean { draft.finish(); return true }
            override fun setComposingRegion(start: Int, end: Int) = true
            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                repeat(before) { to.press(Keys.BACKSPACE) }
                repeat(after) { to.press(Keys.DELETE) }
                return true
            }
            override fun performEditorAction(action: Int): Boolean { to.press(Keys.ENTER); return true }
        }
    }
}

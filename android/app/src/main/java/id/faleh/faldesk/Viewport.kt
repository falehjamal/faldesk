package id.faleh.faldesk

import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** Letak gambar PC di layar HP, dan kursor di atasnya. Hitungan murni, tanpa Android. */
class Viewport {
    private var video = 16f to 9f
    private var width = 0f
    private var height = 0f

    /** Tinggi yang tidak tertutup keyboard dan baris tombol. */
    private var open = 0f

    /** Kursor di layar PC, 0..1. */
    private var u = 0.5f
    private var v = 0.5f

    var zoom = 1f
        private set
    var x = 0f
        private set
    var y = 0f
        private set

    /** Skala saat seluruh gambar pas di layar. */
    val base get() = min(width / video.first, height / video.second)
    val baseWidth get() = video.first * base
    val baseHeight get() = video.second * base
    private val shownWidth get() = baseWidth * zoom
    private val shownHeight get() = baseHeight * zoom

    /** Kursor di layar HP. */
    val cursorX get() = x + u * shownWidth
    val cursorY get() = y + v * shownHeight

    /** Kursor di layar PC, 0..65535. */
    var cursor: Pair<Int, Int>
        get() = (u * 65535).roundToInt() to (v * 65535).roundToInt()
        set(at) { u = at.first / 65535f; v = at.second / 65535f; follow() }

    fun video(w: Int, h: Int) { video = max(w, 1).toFloat() to max(h, 1).toFloat(); follow() }
    fun area(w: Int, h: Int, open: Int) { width = w.toFloat(); height = h.toFloat(); this.open = open.coerceIn(1, max(h, 1)).toFloat(); follow() }

    /** Menggerakkan kursor sejauh ini di layar HP, jadi makin diperbesar makin teliti. */
    fun nudge(dx: Float, dy: Float) {
        u = (u + dx / shownWidth).coerceIn(0f, 1f)
        v = (v + dy / shownHeight).coerceIn(0f, 1f)
        follow()
    }

    fun pan(dx: Float, dy: Float) { x += dx; y += dy; pull() }

    /** Titik di antara kedua jari tetap di tempatnya. */
    fun zoomBy(factor: Float, atX: Float, atY: Float) {
        val new = (zoom * factor).coerceIn(1f, MAX)
        val k = new / zoom
        x = atX - (atX - x) * k
        y = atY - (atY - y) * k
        zoom = new
        pull()
    }

    /** Piksel layar HP menjadi piksel layar PC. */
    fun hostPixels(d: Float) = d / (base * zoom)

    /** Gambar mengikuti kursor. */
    private fun follow() {
        clamp()
        x += cursorX.coerceIn(reach(x, shownWidth, width)) - cursorX
        y += cursorY.coerceIn(reach(y, shownHeight, open)) - cursorY
        clamp()
    }

    /** Kursor mengikuti gambar, supaya siap dipakai di bagian yang baru diperbesar. */
    private fun pull() {
        clamp()
        u = ((cursorX.coerceIn(reach(x, shownWidth, width)) - x) / shownWidth).coerceIn(0f, 1f)
        v = ((cursorY.coerceIn(reach(y, shownHeight, open)) - y) / shownHeight).coerceIn(0f, 1f)
    }

    /** Tempat kursor boleh berada: di atas gambar, dan tidak sampai ke tepi layar selama masih ada gambar di luarnya. */
    private fun reach(at: Float, size: Float, room: Float): ClosedFloatingPointRange<Float> {
        val gap = { hidden: Float -> max(-hidden, min(hidden, min(width, open) * EDGE)) }
        return gap(-at)..room - gap(at + size - room)
    }

    private fun clamp() {
        x = place(x, shownWidth, width)
        y = place(y, shownHeight, open)
    }

    private fun place(at: Float, size: Float, room: Float) = if (size <= room) (room - size) / 2 else at.coerceIn(room - size, 0f)

    companion object {
        const val MAX = 6f

        /** Bagian layar di tepi yang membuat gambar mulai bergeser. */
        private const val EDGE = 0.15f

        /** Pelan untuk membidik, cepat untuk menyeberangi layar. `speed` dalam dp per milidetik. */
        fun gain(speed: Float) = min(0.7f + 1.3f * speed, 2.2f)
    }
}

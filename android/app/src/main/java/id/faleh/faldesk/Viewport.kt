package id.faleh.faldesk

import kotlin.math.max
import kotlin.math.min

/** Letak gambar PC di layar HP: zoom, geser, dan pemetaan sentuhan. Hitungan murni, tanpa Android. */
class Viewport {
    private var video = 16f to 9f
    private var width = 0f
    private var height = 0f

    /** Tinggi yang tidak tertutup keyboard dan baris tombol. */
    private var open = 0f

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

    /** Ada bagian gambar yang tidak terlihat, jadi bisa digeser. */
    val pannable get() = shownWidth > width + 1 || shownHeight > open + 1

    fun video(w: Int, h: Int) { video = max(w, 1).toFloat() to max(h, 1).toFloat(); clamp() }
    fun area(w: Int, h: Int, open: Int) { width = w.toFloat(); height = h.toFloat(); this.open = open.coerceIn(1, max(h, 1)).toFloat(); clamp() }

    fun pan(dx: Float, dy: Float) { x += dx; y += dy; clamp() }

    /** Titik di bawah jari tetap di bawah jari. */
    fun zoomBy(factor: Float, atX: Float, atY: Float) {
        val new = (zoom * factor).coerceIn(1f, MAX)
        val k = new / zoom
        x = atX - (atX - x) * k
        y = atY - (atY - y) * k
        zoom = new
        clamp()
    }

    /** Titik layar menjadi 0..65535 di layar PC; `null` di luar gambar, kecuali `clamped`. */
    fun toHost(px: Float, py: Float, clamped: Boolean = false): Pair<Int, Int>? {
        val (u, v) = (px - x) / shownWidth to (py - y) / shownHeight
        if (!clamped && (u < 0 || u > 1 || v < 0 || v > 1)) return null
        return (u * 65535).toInt().coerceIn(0, 65535) to (v * 65535).toInt().coerceIn(0, 65535)
    }

    /** Menggeser seperlunya supaya titik di layar PC ini terlihat, misalnya saat keyboard muncul. */
    fun reveal(at: Pair<Int, Int>) {
        val (px, py) = x + at.first / 65535f * shownWidth to y + at.second / 65535f * shownHeight
        val margin = open * 0.2f
        val dx = if (px < 0 || px > width) width / 2 - px else 0f
        val dy = if (py < margin || py > open - margin) open / 2 - py else 0f
        pan(dx, dy)
    }

    /** Piksel layar HP menjadi piksel layar PC. */
    fun hostPixels(d: Float) = d / (base * zoom)

    private fun clamp() {
        x = place(x, shownWidth, width)
        y = place(y, shownHeight, open)
    }

    private fun place(at: Float, size: Float, room: Float) = if (size <= room) (room - size) / 2 else at.coerceIn(room - size, 0f)

    companion object { const val MAX = 6f }
}

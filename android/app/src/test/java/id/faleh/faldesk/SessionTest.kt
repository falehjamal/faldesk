package id.faleh.faldesk

import android.content.pm.ActivityInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionTest {
    /** Layar HP 1600x720 yang menampilkan PC 1920x1080: gambar 1280x720 di tengah. */
    private fun port() = Viewport().apply { video(1920, 1080); area(1600, 720, 720) }

    private fun assertVisible(p: Viewport, open: Float = 720f) =
        assertTrue("${p.cursorX}, ${p.cursorY}", p.cursorX in -0.1f..1600.1f && p.cursorY in -0.1f..open + 0.1f)

    @Test fun cursorReachesEveryCorner() {
        for (zoom in listOf(1f, 1.05f, 3f, 6f)) {
            val p = port()
            p.zoomBy(zoom, 800f, 360f)
            for ((dx, dy, want) in listOf(Triple(-1f, -1f, 0 to 0), Triple(1f, -1f, 65535 to 0), Triple(1f, 1f, 65535 to 65535), Triple(-1f, 1f, 0 to 65535))) {
                repeat(2000) { p.nudge(dx * 7, dy * 7); assertVisible(p) }
                assertEquals("zoom $zoom", want, p.cursor)
            }
        }
    }

    @Test fun cursorIsFinerWhenZoomedIn() {
        val travel = { zoom: Float -> port().run { zoomBy(zoom, 800f, 360f); val from = cursor.first; nudge(64f, 0f); cursor.first - from } }
        assertEquals("64 dari 1280 piksel", 65535 * 0.05f, travel(1f).toFloat(), 2f)
        assertEquals(travel(1f) / 4f, travel(4f).toFloat(), 2f)
        assertTrue(Viewport.gain(0.02f) < 1f && Viewport.gain(1.5f) > 2f && Viewport.gain(50f) < 3f)
    }

    @Test fun pictureFollowsTheCursorWithoutJumping() {
        val p = port()
        p.zoomBy(4f, 800f, 360f)
        val still = p.x
        p.nudge(300f, 0f)
        assertEquals("masih di tengah, gambarnya diam", still, p.x, 0.01f)
        repeat(200) {
            val (x, at) = p.x to p.cursorX
            p.nudge(5f, 0f)
            assertTrue("gambar melompat", x - p.x in -0.01f..5.01f && p.cursorX - at in -0.01f..5.01f)
        }
        assertTrue(p.x < still)
    }

    @Test fun zoomingBringsTheCursorAlong() {
        val p = port()
        p.zoomBy(5f, 300f, 100f)
        assertVisible(p)
        val (x, y) = p.x to p.y
        p.nudge(1f, 1f)
        assertTrue("gambar melompat balik", kotlin.math.abs(p.x - x) <= 1.01f && kotlin.math.abs(p.y - y) <= 1.01f)
        p.pan(-9999f, -9999f)
        assertVisible(p)
    }

    @Test fun pictureNeverLeavesTheScreen() {
        val p = port()
        p.zoomBy(2f, 800f, 360f)
        p.pan(99999f, 99999f)
        assertEquals(0f, p.x, 0.01f)
        assertEquals(0f, p.y, 0.01f)
        p.pan(-99999f, -99999f)
        assertEquals(1600f - 2560f, p.x, 0.01f)
        assertEquals(720f - 1440f, p.y, 0.01f)
        p.zoomBy(0.01f, 0f, 0f)
        assertEquals(1f, p.zoom, 0f)
        assertEquals(160f, p.x, 0.01f)
    }

    @Test fun keyboardDoesNotHideTheCursor() {
        val p = port()
        p.cursor = 30000 to 60000
        p.area(1600, 720, 300)
        assertEquals(30000 to 60000, p.cursor)
        assertVisible(p, 300f)
        repeat(500) { p.nudge(0f, 7f) }
        assertEquals("taskbar tetap terjangkau", 65535, p.cursor.second)
        assertVisible(p, 300f)
    }

    private class Log : Typist {
        val all = StringBuilder()
        override fun type(text: String) { all.append(text) }
        override fun press(key: Key) { all.append(if (key == Keys.BACKSPACE) '<' else '?') }
    }

    @Test fun wordsThatChangeWhileTypingEndUpRight() {
        val log = Log()
        val d = Draft(log)
        for (w in listOf("s", "sa", "say", "saya")) d.change(w)
        d.commit("saya ")
        d.change("teh")
        d.commit("the ")
        assertEquals("saya teh<<he ", log.all.toString())
        log.all.clear()
        d.change("a😀")
        d.commit("a")
        assertEquals("emoji dihapus sebagai satu huruf", "a😀<", log.all.toString())
    }

    @Test fun onlyPicturesLargerThanAPhotoAreShrunk() {
        for ((w, h, by) in listOf(Triple(1080, 2400, 1), Triple(4000, 3000, 1), Triple(8000, 6000, 2), Triple(16320, 12240, 4), Triple(1, 50000, 1))) assertEquals("$w x $h", by, Clip.shrink(w, h))
    }

    /** Layar HP 720x1600 yang tegak: gambar 720x405, kursornya tetap sampai ke semua sudut. */
    @Test fun uprightPhoneShowsTheWholePicture() {
        val p = port()
        p.zoomBy(3f, 1200f, 600f)
        p.area(720, 1600, 1600)
        assertTrue("kursor hilang saat HP diputar", p.cursorX in -0.1f..720.1f && p.cursorY in -0.1f..1600.1f)
        p.zoomBy(0.01f, 0f, 0f)
        assertEquals(405f, p.baseHeight, 0.01f)
        assertEquals("di tengah", (1600f - 405f) / 2, p.y, 0.01f)
        repeat(500) { p.nudge(7f, 7f) }
        assertEquals(65535 to 65535, p.cursor)
    }

    @Test fun turningUpsideDownTwiceComesBack() {
        for (rotation in 0..3) {
            val once = MainActivity.upsideDown(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE, rotation)
            assertEquals("berlawanan dari yang tampil", if (rotation < 2) ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE, once)
            for (now in listOf(once, ActivityInfo.SCREEN_ORIENTATION_PORTRAIT)) assertEquals(now, MainActivity.upsideDown(MainActivity.upsideDown(now, rotation), rotation))
        }
    }
}

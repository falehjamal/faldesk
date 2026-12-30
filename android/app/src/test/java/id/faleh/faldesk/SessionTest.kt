package id.faleh.faldesk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionTest {
    /** Layar HP 1600x720 yang menampilkan PC 1920x1080: gambar 1280x720 di tengah. */
    private fun port(open: Int = 720) = Viewport().apply { video(1920, 1080); area(1600, 720, open) }

    @Test fun touchesLandOnTheSameSpotAtAnyZoom() {
        val p = port()
        assertEquals(160f, p.x, 0.01f)
        assertEquals(0 to 0, p.toHost(160f, 0f))
        assertEquals(65535 to 65535, p.toHost(1440f, 720f))
        assertNull("pinggiran hitam bukan layar PC", p.toHost(100f, 300f))
        assertEquals(0, p.toHost(100f, 300f, clamped = true)!!.first)
        val before = p.toHost(500f, 200f)!!
        p.zoomBy(3f, 500f, 200f)
        val after = p.toHost(500f, 200f)!!
        assertTrue("$before $after", kotlin.math.abs(before.first - after.first) < 40 && kotlin.math.abs(before.second - after.second) < 40)
    }

    @Test fun pictureNeverLeavesTheScreen() {
        val p = port()
        assertTrue(!p.pannable)
        p.zoomBy(2f, 800f, 360f)
        p.pan(99999f, 99999f)
        assertEquals(0f, p.x, 0.01f)
        assertEquals(0f, p.y, 0.01f)
        p.pan(-99999f, -99999f)
        assertEquals(65535 to 65535, p.toHost(1600f, 720f))
        p.zoomBy(0.01f, 0f, 0f)
        assertEquals(1f, p.zoom, 0f)
        assertEquals(160f, p.x, 0.01f)
    }

    @Test fun keyboardDoesNotHideWhatWasClicked() {
        val p = port(open = 300)
        assertTrue(p.pannable)
        p.reveal(30000 to 60000)
        val y = p.y + 60000 / 65535f * 720
        assertTrue("$y", y in 0f..300f)
        p.pan(0f, -99999f)
        assertEquals("taskbar tetap terjangkau", 65535, p.toHost(800f, 300f)!!.second)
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
}

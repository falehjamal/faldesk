package id.faleh.faldesk

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.widget.Toast
import java.io.ByteArrayOutputStream
import kotlin.concurrent.thread

/** Salin-tempel dari sisi HP. Pengirimannya di Rust. */
class Clip(private val on: Activity) {
    private val board = on.getSystemService(ClipboardManager::class.java)

    /** Hanya saat diminta: Android memberi tahu orangnya setiap kali clipboard dibaca. */
    fun paste() {
        val item = board.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0) ?: return say("Belum ada yang disalin di HP ini.")
        val (uri, text) = item.uri to item.text?.toString()
        when {
            uri != null && on.contentResolver.getType(uri)?.startsWith("image/") == true -> thread {
                val png = runCatching { png(uri) }.getOrNull()
                if (png != null) Core.paste(true, png) else on.runOnUiThread { say("Gambar yang disalin tidak bisa dibuka.") }
            }
            !text.isNullOrEmpty() -> Core.paste(false, text.toByteArray())
            else -> say("Yang disalin bukan teks atau gambar. Pakai tombol File untuk mengirim file.")
        }
    }

    /** Foto kamera dikecilkan; file aslinya bisa dikirim lewat tombol File. */
    private fun png(uri: Uri): ByteArray {
        val from = on.contentResolver
        val image = if (Build.VERSION.SDK_INT >= 28) ImageDecoder.decodeBitmap(ImageDecoder.createSource(from, uri)) { d, info, _ ->
            d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            d.setTargetSampleSize(shrink(info.size.width, info.size.height))
        } else {
            val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            from.openInputStream(uri).use { BitmapFactory.decodeStream(it, null, o) }
            o.inSampleSize = shrink(o.outWidth, o.outHeight)
            o.inJustDecodeBounds = false
            from.openInputStream(uri).use { BitmapFactory.decodeStream(it, null, o) }!!
        }
        return ByteArrayOutputStream().also { image.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }

    /** `teks`, `gambar`, atau `gagal`, lalu tab dan isinya; sama dengan di `crates/android/src/lib.rs`. */
    fun on(text: String) {
        val value = text.substringAfter('\t')
        when (text.substringBefore('\t')) {
            "teks" -> put(ClipData.newPlainText("FalDesk", value))
            // Alamatnya selalu baru, supaya aplikasi lain tidak menampilkan gambar sebelumnya.
            "gambar" -> put(ClipData.newUri(on.contentResolver, "FalDesk", Uri.parse("content://${on.packageName}.apk/${System.currentTimeMillis()}/${ApkProvider.PICTURE}")))
            "gagal" -> say(value)
        }
    }

    private fun put(clip: ClipData) {
        if (runCatching { board.setPrimaryClip(clip) }.isFailure) return say("Yang disalin di PC terlalu panjang untuk HP ini.")
        // Sejak Android 13 sistemnya sendiri yang mengabarkan.
        if (Build.VERSION.SDK_INT <= 32) say("Disalin dari PC")
    }

    private fun say(text: String) = Toast.makeText(on, text, Toast.LENGTH_LONG).show()

    companion object {
        /** Pembagi panjang dan lebar supaya gambarnya paling besar 12 megapiksel. */
        fun shrink(width: Int, height: Int): Int = generateSequence(1) { it * 2 }.first { (width / it).toLong() * (height / it) <= 12_600_000 }
    }
}

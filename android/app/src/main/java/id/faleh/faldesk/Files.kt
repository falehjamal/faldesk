package id.faleh.faldesk

import android.Manifest.permission.POST_NOTIFICATIONS
import android.Manifest.permission.WRITE_EXTERNAL_STORAGE
import android.app.Activity
import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.system.Os
import android.system.OsConstants
import android.view.View
import android.widget.PopupMenu
import android.widget.Toast
import java.io.File
import kotlin.concurrent.thread

/** Transfer file dari sisi HP: memilih, membuka, dan mengabarkannya. Pengirimannya di Rust. */
class Files(private val on: Activity, private val show: (String) -> Unit, private val changed: () -> Unit) {
    /** `jalan`, `di sini`, `di sana`, `gagal`, atau kosong; sama dengan di `tell_files`. */
    private var state = ""

    /** Pemilih file sedang di depan, jadi FalDesk-nya sendiri tampak ditinggalkan. */
    var picking = false
        private set
    val moving get() = state == "jalan"

    /** Aplikasi sedang terlihat; bila tidak, hasilnya dikabarkan lewat notifikasi. */
    var visible = true
    private var fetchFolder = false

    fun menu(at: View) {
        PopupMenu(on, at).apply {
            fun add(label: String, go: () -> Unit) = menu.add(label).setOnMenuItemClickListener { go(); true }
            when (state) {
                "jalan" -> add("Batalkan transfer", Core::stopFiles)
                "di sini" -> add("Buka folder Download", ::openDownloads)
                "di sana" -> add("Tunjukkan di PC itu", Core::revealFiles)
            }
            add("Kirim file ke PC", ::pick)
            add("Ambil file dari PC") { fetch(false) }
            add("Ambil folder dari PC") { fetch(true) }
        }.show()
    }

    fun on(text: String) {
        val (kind, line) = text.split('\t', limit = 2).let { it[0] to it.getOrElse(1) { "" } }
        val before = moving
        state = kind
        show(line)
        if (moving) TransferService.show(on, line) else if (before) {
            TransferService.stop(on, line.takeUnless { visible })
            // Android 10 ke bawah tidak mendaftarkan file baru dengan sendirinya.
            if (kind == "di sini" && Build.VERSION.SDK_INT <= 29) MediaScannerConnection.scanFile(on, arrayOf(downloads().path), null, null)
        }
        changed()
    }

    // ---------------------------------------------------------------- mengirim

    private fun pick() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        try { on.startActivityForResult(i, PICK); picking = true } catch (_: ActivityNotFoundException) { say("HP ini tidak punya pemilih file.") }
    }

    /** `true` bila hasilnya memang milik pemilih file ini. */
    fun picked(request: Int, data: Intent?): Boolean {
        if (request != PICK) return false
        picking = false
        val clip = data?.clipData
        val all = if (clip != null) (0 until clip.itemCount).map { clip.getItemAt(it).uri } else listOfNotNull(data?.data)
        if (all.isEmpty()) return true
        askToNotify()
        // File di awan diunduh dulu saat dibuka, jadi tidak di thread utama.
        thread {
            val open = all.mapNotNull { uri -> runCatching { name(uri) to open(uri) }.getOrNull() }
            if (open.size < all.size) on.runOnUiThread { say("${all.size - open.size} file tidak bisa dibuka.") }
            if (open.isNotEmpty()) Core.sendFiles(Array(open.size) { open[it].first }, IntArray(open.size) { open[it].second.detachFd() })
        }
        return true
    }

    private fun name(uri: Uri) = on.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
        ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: uri.lastPathSegment ?: "file"

    private fun open(uri: Uri): ParcelFileDescriptor {
        val direct = on.contentResolver.openFileDescriptor(uri, "r") ?: error("tidak bisa dibuka")
        if (OsConstants.S_ISREG(Os.fstat(direct.fileDescriptor).st_mode)) return direct
        // Hanya bisa dibaca berurutan, padahal kiriman yang terputus harus bisa dilanjutkan dari tengah.
        val copy = File.createTempFile("kirim", null, on.cacheDir)
        try {
            ParcelFileDescriptor.AutoCloseInputStream(direct).use { from -> copy.outputStream().use(from::copyTo) }
            return ParcelFileDescriptor.open(copy, ParcelFileDescriptor.MODE_READ_ONLY)
        } finally { copy.delete() } // Isinya bertahan selama masih terbuka.
    }

    // ---------------------------------------------------------------- mengambil

    private fun fetch(folder: Boolean) {
        fetchFolder = folder
        if (Build.VERSION.SDK_INT <= 29 && on.checkSelfPermission(WRITE_EXTERNAL_STORAGE) != PERMISSION_GRANTED) return on.requestPermissions(arrayOf(WRITE_EXTERNAL_STORAGE), STORE)
        askToNotify()
        Core.fetchFiles(folder)
    }

    fun allowed(request: Int, results: IntArray) {
        if (request != STORE) return
        if (results.firstOrNull() == PERMISSION_GRANTED) fetch(fetchFolder) else say("Tanpa izin penyimpanan, file dari PC tidak bisa disimpan.")
    }

    private fun openDownloads() {
        try { on.startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS)) } catch (_: ActivityNotFoundException) { say("Buka folder Download lewat aplikasi pengelola file.") }
    }

    /** Tanpa izin ini kirimannya tetap berjalan, hanya tidak terlihat dari luar FalDesk. */
    private fun askToNotify() { if (Build.VERSION.SDK_INT >= 33 && on.checkSelfPermission(POST_NOTIFICATIONS) != PERMISSION_GRANTED) on.requestPermissions(arrayOf(POST_NOTIFICATIONS), NOTIFY) }

    private fun say(text: String) = Toast.makeText(on, text, Toast.LENGTH_LONG).show()

    companion object {
        private const val PICK = 1
        private const val STORE = 2
        private const val NOTIFY = 3

        fun downloads(): File = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
    }
}

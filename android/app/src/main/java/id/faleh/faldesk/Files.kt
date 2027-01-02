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
class Files(private val on: Activity, private val show: (String, Int) -> Unit, private val changed: () -> Unit) {
    /** Jalur kirim dan ambil: `tawaran`, `jalan`, `selesai`, `gagal`, atau kosong; sama dengan di `tell_files`. */
    private var states = listOf("", "")

    /** Pemilih file sedang di depan, jadi FalDesk-nya sendiri tampak ditinggalkan. */
    var picking = false
        private set
    val moving get() = "jalan" in states

    /** Boleh mengendalikan, jadi boleh juga mengirim dan mengambil. Tawaran dari sana bisa dijawab tanpa itu. */
    var canMove = false

    /** Transfer didahulukan daripada layar atau tidak; `null` bila PC tujuan belum mengenalnya. */
    var rush: Boolean? = null

    /** Aplikasi sedang terlihat; bila tidak, hasilnya dikabarkan lewat notifikasi. */
    var visible = true
    /** Dilanjutkan setelah izin penyimpanan diberikan. */
    private var pending = {}

    fun menu(at: View) {
        PopupMenu(on, at).apply {
            fun add(label: String, go: () -> Unit) = menu.add(label).setOnMenuItemClickListener { go(); true }
            val (send, get) = states
            if (get == "tawaran") { add("Terima file itu") { store(Core::acceptFiles) }; add("Tolak") { Core.stopFiles(false) } }
            if (send == "jalan") add("Batalkan pengiriman") { Core.stopFiles(true) }
            if (get == "jalan") add("Batalkan pengambilan") { Core.stopFiles(false) }
            if (get == "selesai") add("Buka folder Download", ::openDownloads)
            if (send == "selesai") add("Tunjukkan di PC itu", Core::revealFiles)
            if (!canMove) return@apply
            add("Kirim file ke PC", ::pick)
            add("Ambil file dari PC") { store { Core.fetchFiles(false) } }
            add("Ambil folder dari PC") { store { Core.fetchFiles(true) } }
            rush?.let { now -> menu.add("Prioritaskan transfer file").setCheckable(true).setChecked(now).setOnMenuItemClickListener { Core.rush(!now); rush = !now; true } }
        }.show()
    }

    fun on(text: String) {
        val (send, get, percent, line) = text.split('\t', limit = 4)
        val (before, old) = moving to states
        states = listOf(send, get)
        show(if (get == "tawaran") "$line. Ketuk untuk menjawab" else line, percent.toInt())
        if (moving) TransferService.show(on, line, percent.toInt()) else if (before) TransferService.stop(on, line.takeUnless { visible })
        // Android 10 ke bawah tidak mendaftarkan file baru dengan sendirinya.
        if (get == "selesai" && old[1] == "jalan" && Build.VERSION.SDK_INT <= 29) MediaScannerConnection.scanFile(on, arrayOf(downloads().path), null, null)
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

    /** Memastikan file bisa disimpan sebelum [go] memulainya. */
    private fun store(go: () -> Unit) {
        pending = go
        if (Build.VERSION.SDK_INT <= 29 && on.checkSelfPermission(WRITE_EXTERNAL_STORAGE) != PERMISSION_GRANTED) return on.requestPermissions(arrayOf(WRITE_EXTERNAL_STORAGE), STORE)
        askToNotify()
        go()
    }

    fun allowed(request: Int, results: IntArray) {
        if (request != STORE) return
        if (results.firstOrNull() == PERMISSION_GRANTED) store(pending) else say("Tanpa izin penyimpanan, file dari PC tidak bisa disimpan.")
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

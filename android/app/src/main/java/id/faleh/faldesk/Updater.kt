package id.faleh.faldesk

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Intent
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.provider.Settings
import android.widget.Toast
import java.io.File
import java.io.FileNotFoundException

/** Menawarkan versi baru, mengunduhnya, lalu menyerahkannya ke pemasang Android. */
class Updater(private val activity: Activity) {
    /** Sesi sedang terbuka: jangan ditanya sekarang. */
    var busy = false
        set(value) { field = value; if (!value) offer() }

    private var version: String? = null
    /** Versi yang sudah ditawarkan sejak FalDesk dibuka. */
    private var asked: String? = null

    /** Pengguna sendiri yang memeriksa, jadi jawabannya selalu ditampilkan. */
    private var checking = false

    /** Versi baru tidak ditawarkan sendiri; masih bisa dicek dari Pengaturan. */
    var quiet: Boolean
        get() = store.getBoolean(QUIET, false)
        set(value) = store.edit().putBoolean(QUIET, value).apply()
    private val store get() = activity.getSharedPreferences("pembaruan", Activity.MODE_PRIVATE)

    private var dialog: AlertDialog? = null

    /** Sudah terunduh, tinggal menunggu izin memasang. */
    private var ready = false

    fun on(text: String) {
        val value = text.substringAfter('\t')
        when (text.substringBefore('\t')) {
            "ada" -> { version = value; offer() }
            "terbaru" -> answer("FalDesk sudah versi terbaru.")
            "gagalcek" -> answer("Tidak bisa memeriksa. Periksa koneksi internet.")
            "unduh" -> dialog?.setMessage("Mengunduh, $value%")
            "siap" -> { dialog?.dismiss(); ready = true; if (allowed()) install() else askPermission() }
            "gagal" -> { dialog?.dismiss(); show(value, "Coba lagi", action = ::download) }
        }
    }

    /** Sepulang dari halaman izin, pemasangan langsung dilanjutkan. */
    fun resume() { if (ready && allowed()) install() }

    fun check() { checking = true; say("Memeriksa versi baru..."); Core.checkUpdate() }

    private fun answer(text: String) { if (checking) say(text); checking = false }
    private fun say(text: String) = Toast.makeText(activity, text, Toast.LENGTH_SHORT).show()

    private fun offer() {
        if (busy || version == null || !checking && (quiet || asked == version)) return
        asked = version
        checking = false
        val now = activity.packageManager.getPackageInfo(activity.packageName, 0).versionName
        show("Yang terpasang versi $now.", "Perbarui", mute = !quiet, ::download)
    }

    /** [mute]: dengan tombol untuk tidak ditawari lagi. */
    private fun show(message: String, yes: String, mute: Boolean = false, action: () -> Unit) {
        if (activity.isFinishing || activity.isDestroyed) return
        dialog = AlertDialog.Builder(activity).setTitle("FalDesk $version tersedia").setMessage(message)
            .setPositiveButton(yes) { _, _ -> action() }.setNegativeButton("Nanti", null)
            .apply { if (mute) setNeutralButton("Jangan tampilkan lagi") { _, _ -> quiet = true } }.show()
    }

    private fun download() {
        dialog = AlertDialog.Builder(activity).setTitle("FalDesk $version").setMessage("Mengunduh, 0%").setCancelable(false).show()
        Core.download()
    }

    private fun allowed() = activity.packageManager.canRequestPackageInstalls()

    private fun askPermission() = show("Android perlu izin sekali agar FalDesk bisa memasang pembaruannya sendiri. Nyalakan izinnya di halaman berikut, lalu kembali ke sini.", "Buka izin") {
        activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}")))
    }

    private fun install() {
        ready = false
        val open = Intent(Intent.ACTION_VIEW).setDataAndType(Uri.parse("content://${activity.packageName}.apk/${ApkProvider.NAME}"), "application/vnd.android.package-archive").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        try { activity.startActivity(open) } catch (_: ActivityNotFoundException) { show("HP ini tidak punya pemasang aplikasi. Unduh dari faldesk.faleh.id.", "Coba lagi", action = ::install) }
    }
}

private const val QUIET = "diam"

/** Meminjamkan APK yang sudah diperiksa ke pemasang Android, gambar yang disalin di PC ke aplikasi tempat menempelnya, dan hanya itu. */
class ApkProvider : ContentProvider() {
    companion object {
        const val NAME = "FalDesk.apk"

        /** Ditulis oleh Rust; sama dengan `PICTURE` di `crates/android/src/lib.rs`. */
        const val PICTURE = "salinan.png"
    }

    private fun file(uri: Uri) = File(context!!.filesDir, when (uri.lastPathSegment) { NAME -> "pembaruan/$NAME"; PICTURE -> PICTURE; else -> throw FileNotFoundException() })

    override fun onCreate() = true
    override fun getType(uri: Uri) = if (uri.lastPathSegment == PICTURE) "image/png" else "application/vnd.android.package-archive"
    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor = ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY)

    /** Yang membukanya menanyakan nama dan ukurannya. */
    override fun query(uri: Uri, columns: Array<String>?, where: String?, args: Array<String>?, order: String?): Cursor =
        MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)).apply { addRow(arrayOf(uri.lastPathSegment, file(uri).length())) }

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun update(uri: Uri, values: ContentValues?, where: String?, args: Array<String>?) = 0
    override fun delete(uri: Uri, where: String?, args: Array<String>?) = 0
}

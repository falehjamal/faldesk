package id.faleh.faldesk

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.Surface

/** Urutannya sama dengan `Event` di `crates/android/src/lib.rs`. */
enum class Event { Peers, Connecting, Connected, Live, Lost, Ended, Broken, Size, Access, Update, Files, Clip }

/** Cara masuk; urutannya sama dengan di `Core_connect` di `crates/android/src/lib.rs`. */
enum class Way { Pin, PinAndSave, Ask, Login, Password, PasswordAndSave }

/** Inti FalDesk yang ditulis dengan Rust. */
object Core {
    init { System.loadLibrary("faldesk_android") }

    private val main = Handler(Looper.getMainLooper())

    /** Hanya dipakai dari thread utama. */
    var listener: ((Event, String) -> Unit)? = null

    external fun start(context: Context, dir: String, downloads: String, name: String)
    fun connect(to: String, pin: String, way: Way) = connect(to, pin, way.ordinal)
    private external fun connect(to: String, pin: String, way: Int)

    /** Menghapus login yang tersimpan di HP ini. */
    external fun forget(to: String)
    external fun disconnect()

    /** Kode server isian pengguna; kosong berarti bawaan. */
    external fun serverCode(): String

    /** `false` bila kodenya tidak lengkap. */
    external fun setServerCode(code: String): Boolean

    /** Memeriksa versi baru sekarang juga; jawabannya lewat [Event.Update]. */
    external fun checkUpdate()

    /** Mengunduh versi baru; kabarnya lewat [Event.Update]. */
    external fun download()

    /** Kembali setelah layar lama tidak dipakai lagi; `null` saat layar akan dihancurkan. */
    external fun surface(surface: Surface?)

    /** Posisi 0..65535 di layar PC tujuan. */
    external fun move(x: Int, y: Int)
    external fun button(right: Boolean, down: Boolean)

    /** Satuan roda Windows, 120 per takik. */
    external fun wheel(dx: Int, dy: Int)
    external fun key(scancode: Int, extended: Boolean, down: Boolean)

    /** `false` bila ada huruf yang tidak bisa diketik di FalDesk versi lama. */
    external fun type(text: String, held: Boolean): Boolean
    external fun releaseAll()

    /** Mengirim file yang sudah dibuka; [fds] menjadi milik sisi Rust. Kabarnya lewat [Event.Files]. */
    external fun sendFiles(names: Array<String>, fds: IntArray)

    /** Mengambil file atau folder, yang dipilih di layar PC tujuan. */
    external fun fetchFiles(folder: Boolean)
    external fun revealFiles()

    /** Membatalkan yang sedang dikirim ([sending]) atau diambil, atau menolak yang ditawarkan. */
    external fun stopFiles(sending: Boolean)

    /** Menerima yang ditawarkan orang di PC tujuan. */
    external fun acceptFiles()

    /** Mendahulukan transfer file daripada layar selama sesi ini, atau tidak lagi. */
    external fun rush(on: Boolean)

    /** Menghitamkan monitor PC tujuan, atau menampilkannya lagi. */
    external fun darken(on: Boolean)

    /** Menaruh teks UTF-8 atau gambar PNG di clipboard PC tujuan, lalu menempelkannya. Yang gagal dikabarkan lewat [Event.Clip]. */
    external fun paste(image: Boolean, data: ByteArray)

    /** FalDesk sedang di depan. Selagi tidak, yang disalin di PC tidak menimpa clipboard HP ini. */
    external fun front(on: Boolean)

    /** Dipanggil Rust, dari thread mana pun. */
    private fun onEvent(kind: Int, text: String) { main.post { listener?.invoke(Event.entries[kind], text) } }
}

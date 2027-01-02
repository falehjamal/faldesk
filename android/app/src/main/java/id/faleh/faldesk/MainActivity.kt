package id.faleh.faldesk

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.provider.Settings
import android.text.InputType
import android.view.Gravity
import android.view.Surface
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.CheckBox
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher

/** Memilih PC dan memasukkan PIN; selebihnya di [SessionView]. */
class MainActivity : Activity() {
    private lateinit var home: View
    private lateinit var peers: LinearLayout
    private lateinit var to: EditText
    private lateinit var pin: EditText
    private lateinit var save: CheckBox

    /** Yang diketik password permanen, bukan PIN. */
    private lateinit var password: CheckBox
    private lateinit var go: TextView
    private lateinit var ask: TextView
    private var connecting = false
    private lateinit var note: TextView
    private lateinit var multicast: WifiManager.MulticastLock

    private var session: SessionView? = null
    private var size = 16 to 9

    /** Monitor PC tujuan sedang hitam atau tidak; `null` bila tidak bisa dihitamkan. */
    private var dark: Boolean? = null
    private var back: OnBackInvokedCallback? = null
    private var backAt = 0L
    private lateinit var updater: Updater
    private val files = Files(this, { text, percent -> session?.moving(text, percent) }) { if (!started) away() }
    private lateinit var clip: Clip
    private var started = false
    private val leave = Runnable { Core.disconnect() }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        multicast = applicationContext.getSystemService(WifiManager::class.java).createMulticastLock("faldesk")
        build()
        updater = Updater(this)
        clip = Clip(this)
        Core.listener = ::on
        Core.start(applicationContext, filesDir.path, Files.downloads().path, Settings.Global.getString(contentResolver, "device_name") ?: Build.MODEL)
    }

    override fun onStart() { super.onStart(); started = true; files.visible = true; Core.front(true); multicast.acquire(); window.decorView.removeCallbacks(leave) }
    override fun onResume() { super.onResume(); updater.resume() }

    override fun onStop() {
        multicast.release()
        started = false
        files.visible = false
        Core.front(false)
        away()
        super.onStop()
    }

    /**
     * Sebentar melihat pesan tidak memutus sesi, tapi jangan sampai menghabiskan kuota.
     * Diulang di tiap kabar transfer, jadi yang masih bergerak ditunggu dan yang macet tidak.
     */
    private fun away() {
        window.decorView.removeCallbacks(leave)
        if (session != null) window.decorView.postDelayed(leave, if (files.picking || files.moving) 5 * 60_000L else 60_000L)
    }

    @Deprecated("Penggantinya hanya ada di pustaka tambahan")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) { if (!files.picked(request, data)) @Suppress("DEPRECATION") super.onActivityResult(request, result, data) }
    override fun onRequestPermissionsResult(request: Int, names: Array<String>, results: IntArray) = files.allowed(request, results)

    override fun onDestroy() {
        Core.listener = null
        Core.disconnect()
        TransferService.stop(this, null)
        super.onDestroy()
    }

    private fun on(event: Event, text: String) {
        when (event) {
            Event.Peers -> list(text)
            Event.Connecting -> busy(true, when (text) {
                "izin" -> "Menunggu persetujuan. Minta orang di PC itu memilih Izinkan."
                "bangun" -> "PC itu tidak menjawab. Mencoba membangunkannya..."
                else -> "Menyambungkan..."
            })
            Event.Size -> { size = text.split('x').let { (w, h) -> w.toInt() to h.toInt() }; session?.resize(size) }
            Event.Connected -> { busy(false, ""); if (session == null) open(); session?.say("Terhubung") }
            Event.Live -> session?.say(text)
            Event.Access -> text.split(' ').let { dark = if ("gelap" in it) true else if ("terang" in it) false else null; files.canMove = "file" in it; files.rush = if ("utama" in it) true else if ("biasa" in it) false else null; session?.access("kendali" in it, "file" in it, "clip" in it) }
            Event.Files -> files.on(text)
            Event.Clip -> clip.on(text)
            Event.Lost -> session?.say("Terputus, menyambung ulang...")
            Event.Ended -> { close(); busy(false, text) }
            Event.Update -> updater.on(text)
            Event.Broken -> note.text = "Jaringan bermasalah: $text"
        }
    }

    // ---------------------------------------------------------------- halaman utama

    private fun build() {
        fun text(value: String, size: Float, color: Int) = TextView(this).apply { text = value; textSize = size; setTextColor(getColor(color)) }
        fun field(hint: String, type: Int) = EditText(this).apply {
            this.hint = hint
            inputType = type
            isSingleLine = true
            textSize = 17f
            setTextColor(getColor(R.color.text))
            setHintTextColor(getColor(R.color.dim))
            background = box(R.color.page, R.color.line)
            setPadding(dp(14), 0, dp(14), 0)
            // Saat HP miring, keyboard tidak boleh mengambil alih seluruh layar.
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
        }
        peers = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        to = field("ID, nama PC, atau alamat IP", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS)
        pin = field("PIN", InputType.TYPE_CLASS_NUMBER).apply {
            imeOptions = imeOptions or EditorInfo.IME_ACTION_GO
            setOnEditorActionListener { _, _, _ -> if (!connecting) connectWithPin(); true }
        }
        save = CheckBox(this).apply { this.text = "Simpan login, lain kali tanpa PIN"; textSize = 15f; setTextColor(getColor(R.color.text)) }
        password = CheckBox(this).apply {
            this.text = "Pakai password permanen"
            textSize = 15f
            setTextColor(getColor(R.color.text))
            setOnCheckedChangeListener { _, on ->
                pin.setText("")
                pin.hint = if (on) "Password" else "PIN"
                pin.inputType = if (on) InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD else InputType.TYPE_CLASS_NUMBER
            }
        }
        go = action("Sambungkan", R.color.solid, R.color.on_solid).apply { setOnClickListener { if (connecting) cancel() else connectWithPin() } }
        ask = action("Minta izin tanpa PIN", R.color.page, R.color.text, R.color.line).apply { setOnClickListener { connect(to.text.toString(), "", Way.Ask) } }
        note = text("", 15f, R.color.dim)
        val page = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(24), dp(20), dp(24))
            fun put(v: View, top: Int, height: Int = WRAP_CONTENT) = addView(v, LinearLayout.LayoutParams(MATCH_PARENT, height).apply { topMargin = dp(top) })
            put(text("FalDesk", 28f, R.color.text), 0)
            put(text("Kendalikan PC atau Mac dari HP ini.", 15f, R.color.dim), 2)
            put(to, 24, dp(52))
            put(pin, 10, dp(52))
            put(password, 6, dp(44))
            put(save, 0, dp(44))
            put(go, 6, dp(52))
            put(ask, 8, dp(52))
            put(note, 12)
            put(text("PC di WiFi ini, dan yang loginnya tersimpan", 15f, R.color.dim), 24)
            put(peers, 4)
            put(text("Pengaturan", 15f, R.color.dim).apply { setPadding(0, dp(14), 0, dp(14)); setOnClickListener { settings() } }, 20)
        }
        home = ScrollView(this).apply { fitsSystemWindows = true; addView(page) }
        setContentView(home)
        list("")
    }

    /** Satu PC per baris: tujuan, tab, nama, tab, lalu `login` bila bisa langsung masuk. */
    private fun list(text: String) {
        peers.removeAllViews()
        val found = text.lines().filter { '\t' in it }
        if (found.isEmpty()) peers.addView(TextView(this).apply {
            this.text = "Belum ada yang terlihat. Buka FalDesk di PC tujuan, lalu tunggu beberapa detik."
            textSize = 15f
            setTextColor(getColor(R.color.dim))
        })
        for (line in found) {
            val (target, name, login) = line.split('\t')
            peers.addView(action(if (login.isEmpty()) name else "$name  (login tersimpan)", R.color.page, R.color.text, R.color.line).apply {
                gravity = Gravity.CENTER_VERTICAL
                if (login.isNotEmpty()) {
                    setOnClickListener { if (!connecting) connect(target, "", Way.Login) }
                    setOnLongClickListener { forget(target, name); true }
                } else setOnClickListener { to.setText(name); pin.setText(""); pin.requestFocus(); getSystemService(InputMethodManager::class.java).showSoftInput(pin, 0) }
            }, LinearLayout.LayoutParams(MATCH_PARENT, dp(52)).apply { topMargin = dp(8) })
        }
    }

    private fun action(label: String, fill: Int, color: Int, line: Int = fill) = TextView(this).apply {
        text = label
        textSize = 16f
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        gravity = Gravity.CENTER
        isFocusable = true
        setPadding(dp(14), 0, dp(14), 0)
        setTextColor(getColor(color))
        background = RippleDrawable(ColorStateList.valueOf(0x33888888), box(fill, line), null)
    }

    private fun box(fill: Int, line: Int) = GradientDrawable().apply { cornerRadius = dp(8).toFloat(); setColor(getColor(fill)); setStroke(dp(1), getColor(line)) }

    private fun settings() {
        val code = EditText(this).apply { hint = "Kode server"; setText(Core.serverCode()); inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_FLAG_MULTI_LINE }
        val tell = CheckBox(this).apply { text = "Beri tahu bila ada versi baru"; isChecked = !updater.quiet; setOnCheckedChangeListener { _, on -> updater.quiet = !on } }
        val dialog = AlertDialog.Builder(this)
            .setTitle("Pengaturan")
            .setMessage("Hanya perlu diisi bila memakai server FalDesk sendiri. Kosongkan untuk memakai server bawaan.\n\nFalDesk ${packageManager.getPackageInfo(packageName, 0).versionName}")
            .setView(LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(20), 0, dp(20), 0); addView(code); addView(tell) })
            .setPositiveButton("Simpan", null)
            .setNegativeButton("Batal", null)
            .setNeutralButton("Cek pembaruan") { _, _ -> updater.check() }
            .show()
        // Kode yang salah tidak menutup dialognya.
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            if (Core.setServerCode(code.text.toString())) dialog.dismiss() else code.error = "Kode server tidak lengkap. Salin seluruhnya dari server."
        }
    }

    private fun forget(target: String, name: String) {
        AlertDialog.Builder(this)
            .setTitle("Lupakan login $name?")
            .setMessage("Berikutnya HP ini perlu PIN atau izin lagi untuk masuk ke PC itu.")
            .setPositiveButton("Lupakan") { _, _ -> Core.forget(target) }
            .setNegativeButton("Batal", null)
            .show()
    }

    private fun connectWithPin() = connect(to.text.toString(), pin.text.toString(), when {
        password.isChecked -> if (save.isChecked) Way.PasswordAndSave else Way.Password
        else -> if (save.isChecked) Way.PinAndSave else Way.Pin
    })

    private fun connect(target: String, pin: String, way: Way) {
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(this.pin.windowToken, 0)
        Core.connect(target, pin, way)
    }

    /** Yang belum tersambung dihentikan tanpa kabar dari inti, jadi tampilannya dikembalikan di sini. */
    private fun cancel() { Core.disconnect(); busy(false, "") }

    private fun busy(on: Boolean, text: String) {
        connecting = on
        go.text = if (on) "Batal" else "Sambungkan"
        ask.isEnabled = !on
        ask.alpha = if (on) 0.4f else 1f
        note.text = text
    }

    // ---------------------------------------------------------------- sesi

    private fun open() {
        val view = SessionView(this, size, files::menu, clip::paste, ::turn)
        session = view
        home.visibility = View.GONE
        updater.busy = true
        addContentView(view, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        requestedOrientation = getPreferences(MODE_PRIVATE).getInt(FACING, ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE)
        // Keyboard menutupi gambar, tidak mengecilkannya; SessionView menggeser sendiri.
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        hideBars()
        if (Build.VERSION.SDK_INT >= 33) back = OnBackInvokedCallback(::goBack).also { onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, it) }
    }

    /** Arah layar HP, yang berlaku juga untuk sesi berikutnya, dan monitor PC tujuan. */
    private fun turn(at: View) {
        PopupMenu(this, at).apply {
            fun add(label: String, to: () -> Int) = menu.add(label).setOnMenuItemClickListener {
                requestedOrientation = to()
                getPreferences(MODE_PRIVATE).edit().putInt(FACING, requestedOrientation).apply()
                true
            }
            add("Landscape") { ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE }
            add("Portrait") { ActivityInfo.SCREEN_ORIENTATION_PORTRAIT }
            @Suppress("DEPRECATION") // Penggantinya baru ada di Android 11.
            add("Balik 180°") { upsideDown(requestedOrientation, windowManager.defaultDisplay.rotation) }
            dark?.let { on -> menu.add(if (on) "Tampilkan lagi layar PC itu" else "Hitamkan layar PC itu").setOnMenuItemClickListener { Core.darken(!on); true } }
        }.show()
    }

    private fun hideBars() { if (Build.VERSION.SDK_INT >= 30) window.insetsController?.hide(WindowInsets.Type.systemBars()) }

    /** Android memunculkan lagi bilahnya sepulang dari latar belakang. */
    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        if (focused) { if (session != null) hideBars() } else session?.leave()
    }

    private fun close() {
        val view = session ?: return
        (view.parent as ViewGroup).removeView(view)
        session = null
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(true)
        home.visibility = View.VISIBLE
        updater.busy = false
        requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        if (Build.VERSION.SDK_INT >= 30) window.insetsController?.show(WindowInsets.Type.systemBars())
        if (Build.VERSION.SDK_INT >= 33) back?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
        back = null
    }

    /** Usapan dari tepi mudah tidak sengaja, jadi sesi baru berakhir di yang kedua. */
    private fun goBack() {
        if (session?.closePanel() == true) return
        val now = SystemClock.uptimeMillis()
        if (now - backAt < 2500) return Core.disconnect()
        backAt = now
        Toast.makeText(this, "Tekan Kembali sekali lagi untuk mengakhiri sesi.", Toast.LENGTH_SHORT).show()
    }

    @Deprecated("Untuk Android 12 ke bawah")
    override fun onBackPressed() { if (session != null) goBack() else @Suppress("DEPRECATION") super.onBackPressed() }

    private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()

    companion object {
        private const val FACING = "arah"

        /** Kebalikan dari yang tampil. [rotation] hanya dilihat selama arahnya masih dipilih sensor. */
        fun upsideDown(now: Int, rotation: Int) = when (now) {
            ActivityInfo.SCREEN_ORIENTATION_PORTRAIT -> ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT
            ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT -> ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE -> ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE -> ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
            else -> if (rotation == Surface.ROTATION_180 || rotation == Surface.ROTATION_270) ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
        }
    }
}

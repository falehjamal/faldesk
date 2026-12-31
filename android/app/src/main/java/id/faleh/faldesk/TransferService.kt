package id.faleh.faldesk

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log

/** Menjaga proses dan CPU tetap hidup selama file dipindahkan, walau FalDesk tidak sedang di depan. */
class TransferService : Service() {
    private var awake: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val note = note(this, line, percent)
        if (Build.VERSION.SDK_INT >= 29) startForeground(ID, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else startForeground(ID, note)
        if (awake == null) awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "faldesk:transfer").apply { acquire(6 * 60 * 60_000L) }
        alive = this
        // Kirimannya selesai sebelum layanan ini sempat menyala.
        if (!running) stopSelf()
        return START_NOT_STICKY
    }

    /** Android 15 membatasi layanan ini enam jam sehari, dan menutup paksa yang tidak berhenti sendiri. */
    override fun onTimeout(startId: Int, fgsType: Int) = stopSelf()

    /** Aplikasinya disingkirkan dari daftar terakhir, jadi sesinya juga berakhir. */
    override fun onTaskRemoved(intent: Intent?) = stopSelf()

    override fun onDestroy() { if (alive === this) alive = null; awake?.let { if (it.isHeld) it.release() } }

    companion object {
        private const val ID = 1
        private const val DONE = 2
        private const val CHANNEL = "transfer"
        private var running = false

        /** Android menutup paksa aplikasi yang menghentikan layanannya sebelum `startForeground`. */
        private var alive: TransferService? = null
        private var line = ""
        private var percent = -1

        /** [part]: persennya, atau negatif bila belum bisa dihitung. */
        fun show(context: Context, text: String, part: Int) {
            val same = text == line
            line = text
            percent = part
            if (running) { if (!same) manager(context).notify(ID, note(context, text, part)); return }
            running = true
            manager(context).cancel(DONE)
            // Ditolak bila FalDesk sudah di latar belakang; kirimannya tetap jalan selama prosesnya hidup.
            try { context.startForegroundService(Intent(context, TransferService::class.java)) } catch (e: IllegalStateException) { Log.w("FalDesk", "layanan transfer: $e") }
        }

        /** [result]: kabar yang tetap tinggal, bila orangnya sedang tidak melihat FalDesk. */
        fun stop(context: Context, result: String?) {
            running = false
            alive?.stopSelf()
            manager(context).cancel(ID)
            if (!result.isNullOrEmpty()) manager(context).notify(DONE, note(context, result, null))
        }

        private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

        /** [percent] `null` berarti sudah selesai. */
        private fun note(context: Context, text: String, percent: Int?): Notification {
            manager(context).createNotificationChannel(NotificationChannel(CHANNEL, "Transfer file", NotificationManager.IMPORTANCE_LOW))
            val open = PendingIntent.getActivity(context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
            return Notification.Builder(context, CHANNEL).setSmallIcon(android.R.drawable.stat_sys_download).setContentTitle("FalDesk").setContentText(text)
                .setOngoing(percent != null).setAutoCancel(percent == null).setOnlyAlertOnce(true).setContentIntent(open)
                .apply { if (percent != null) setProgress(100, percent.coerceAtLeast(0), percent < 0) }.build()
        }
    }
}

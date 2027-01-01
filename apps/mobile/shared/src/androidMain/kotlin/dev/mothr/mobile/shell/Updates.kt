package dev.mothr.mobile.shell

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.IntentCompat
import dev.mothr.bridge.InstallOutcome
import dev.mothr.bridge.Updater
import java.io.File
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/**
 * Updates from Mothr's GitHub releases. Rust finds the newest one and downloads its APK, checked
 * against the release's SHA256SUMS; Android's PackageInstaller installs it. The first update asks
 * to allow installs from Mothr and to confirm; on Android 12+ later ones can go through without
 * asking, as Mothr then installed itself.
 *
 * Debug builds can test against another releases API:
 * `adb shell run-as dev.mothr.mobile sh -c 'echo http://10.0.2.2:8799/api > files/update-api'`.
 */
internal class AndroidUpdater(private val app: Context) : Updater {
    override fun abi(): String = Build.SUPPORTED_ABIS.firstOrNull() ?: "arm64-v8a"

    override fun api(): String? {
        if (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return null
        return File(app.filesDir, "update-api").takeIf { it.isFile }?.readText()?.trim()?.ifEmpty { null }
    }

    override fun folder(): String = File(app.cacheDir, "updates").path

    override fun install(apk: String): InstallOutcome {
        // Sideloaded apps need the user's OK to install packages, once.
        if (!app.packageManager.canRequestPackageInstalls()) {
            Screen.ask(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${app.packageName}")))
            if (!app.packageManager.canRequestPackageInstalls()) return InstallOutcome.Cancelled
        }
        return try {
            // One that was left without an answer: this one takes its place.
            abandonOthers()
            val installer = app.packageManager.packageInstaller
            val id = installer.createSession(params())
            val outcome = ArrayBlockingQueue<InstallOutcome>(1)
            waiting[id] = outcome
            try {
                commit(id, File(apk))
                outcome.poll(10, TimeUnit.MINUTES) ?: InstallOutcome.Cancelled
            } finally {
                waiting.remove(id)
            }
        } catch (e: Exception) {
            InstallOutcome.Failed(e.message ?: "Couldn't install the update")
        }
    }

    private fun abandonOthers() {
        val installer = app.packageManager.packageInstaller
        for (session in installer.mySessions) {
            try {
                installer.abandonSession(session.sessionId)
            } catch (_: SecurityException) {
                // It ended in the meantime.
            }
            waiting[session.sessionId]?.offer(InstallOutcome.Cancelled)
        }
    }

    private fun params() =
        PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(app.packageName)
            if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        }

    private fun commit(id: Int, apk: File) {
        app.packageManager.packageInstaller.openSession(id).use { session ->
            apk.inputStream().use { input ->
                session.openWrite("mothr.apk", 0, apk.length()).use { out ->
                    input.copyTo(out)
                    session.fsync(out)
                }
            }
            val status = Intent(app, UpdateReceiver::class.java).setAction(UpdateReceiver.ACTION)
            // The installer fills in the result, so this one must be mutable.
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
            session.commit(PendingIntent.getBroadcast(app, id, status, flags).intentSender)
        }
    }

    companion object {
        /** From [UpdateReceiver] to the [install] that waits, by the installer's session. */
        val waiting = ConcurrentHashMap<Int, ArrayBlockingQueue<InstallOutcome>>()
    }
}

/** The system installer's progress: ask the user to confirm, or report how it ended. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val outcome = when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java) ?: return
                context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return
            }
            PackageInstaller.STATUS_SUCCESS -> InstallOutcome.Installed
            PackageInstaller.STATUS_FAILURE_ABORTED -> InstallOutcome.Cancelled
            else -> InstallOutcome.Failed(intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "Couldn't install the update")
        }
        AndroidUpdater.waiting[intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1)]?.offer(outcome)
    }

    internal companion object {
        const val ACTION = "dev.mothr.mobile.UPDATE_STATUS"
    }
}

/**
 * Android doesn't restart an app it just updated, or start one with the phone. This brings the
 * process back up, so the background connection (and its notifications) carry on.
 */
class UpdatedReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {}
}

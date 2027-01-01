package dev.mothr.mobile.shell

import android.annotation.SuppressLint
import android.app.Application
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import android.util.Log
import android.view.HapticFeedbackConstants
import android.widget.Toast
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.FileProvider
import androidx.core.content.edit
import com.google.android.gms.tasks.Tasks
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import dev.mothr.bridge.Buzz
import dev.mothr.bridge.Device
import dev.mothr.bridge.Permit
import dev.mothr.bridge.SharedFile
import java.io.File
import java.io.IOException
import java.util.concurrent.CancellationException
import java.util.concurrent.ExecutionException

internal class AndroidDevice(private val app: Application) : Device {
    private val prefs = app.getSharedPreferences("mothr", Context.MODE_PRIVATE)

    /** The Compose app's settings (multiplatform-settings used the default file). */
    private val old = app.getSharedPreferences("${app.packageName}_preferences", Context.MODE_PRIVATE)

    override fun version(): String = app.packageManager.getPackageInfo(app.packageName, 0).versionName ?: "0.0.0"

    override fun read(key: String): String? = prefs.getString(key, null)

    override fun write(key: String, value: String) = prefs.edit { putString(key, value) }

    override fun legacy(): Map<String, String> = old.all.mapNotNull { (k, v) -> v?.let { k to it.toString() } }.toMap()

    override fun forgetLegacy() = old.edit { clear() }

    // Handing things to other apps

    override fun openUrl(url: String) {
        if (!start(Intent(Intent.ACTION_VIEW, Uri.parse(url)))) toast("No app opens web pages here")
    }

    override fun shareText(text: String) {
        start(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null))
    }

    override fun shareFile(file: SharedFile) = guarded("Couldn't share the file") {
        val copy = keep(file)
        val send = Intent(Intent.ACTION_SEND)
            .setType(file.mime.substringBefore(';'))
            .putExtra(Intent.EXTRA_STREAM, uri(copy))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        start(Intent.createChooser(send, copy.name))
    }

    override fun saveFile(file: SharedFile) = guarded("Couldn't save the file") {
        // The name's extension says what it is; a type would make some pickers add their own.
        val create = Intent(Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*")
            .putExtra(Intent.EXTRA_TITLE, plainName(file.name))
        val target = Screen.ask(create)?.data ?: return@guarded
        val out = app.contentResolver.openOutputStream(target, "wt") ?: throw IOException("no stream for $target")
        out.use { it.write(file.bytes) }
        toast("Saved")
    }

    override fun showPage(title: String, file: SharedFile) = guarded("Couldn't open the page") {
        val copy = keep(file)
        if (file.mime.startsWith("text/html")) {
            start(Intent(app, PageActivity::class.java).putExtra(PageActivity.EXTRA_TITLE, title).putExtra(PageActivity.EXTRA_FILE, copy.name))
            return@guarded
        }
        val view = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri(copy), file.mime.substringBefore(';'))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (!start(view)) shareFile(file)
    }

    private fun keep(file: SharedFile): File {
        val copy = File(shared(app).apply { mkdirs() }, plainName(file.name))
        copy.writeBytes(file.bytes)
        return copy
    }

    /** A name from the computer can't leave the folder. */
    private fun plainName(name: String) = name.substringAfterLast('/').substringAfterLast('\\').trim('.').ifBlank { "file" }

    private fun uri(file: File): Uri = FileProvider.getUriForFile(app, "${app.packageName}.files", file)

    private fun start(intent: Intent): Boolean = try {
        val activity = Screen.activity
        if (activity != null) activity.startActivity(intent) else app.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        true
    } catch (_: ActivityNotFoundException) {
        false
    }

    // Asking the user

    override fun canScan() = true

    /**
     * Google's code scanner. Play services owns the camera screen and hands back only the text,
     * so the app needs no camera permission.
     */
    override fun scan(): String? {
        val activity = Screen.activity ?: return null
        val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        return try {
            Screen.asking { Tasks.await(GmsBarcodeScanning.getClient(activity, options).startScan()) }.rawValue
        } catch (_: CancellationException) {
            null
        } catch (e: ExecutionException) {
            Log.w("mothr", "scanner", e)
            toast("Couldn't open the scanner. Paste the link instead.")
            null
        }
    }

    override fun pickFiles(imagesOnly: Boolean): List<SharedFile> {
        val pick = when {
            imagesOnly && Build.VERSION.SDK_INT >= 33 ->
                Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*").putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, 10)
            else -> Intent(Intent.ACTION_GET_CONTENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(if (imagesOnly) "image/*" else "*/*")
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        val answer = Screen.ask(pick) ?: return emptyList()
        val clip = answer.clipData
        val uris = if (clip != null) List(clip.itemCount) { clip.getItemAt(it).uri } else listOfNotNull(answer.data)
        return uris.mapNotNull(::readPicked)
    }

    private fun readPicked(uri: Uri): SharedFile? = try {
        val resolver = app.contentResolver
        val (name, size) = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) to it.getLong(1) else null
        } ?: (null to 0L)
        if (size > MAX_FILE) {
            toast("${name ?: "That file"} is too large to send")
            null
        } else {
            resolver.openInputStream(uri)?.use {
                SharedFile(name ?: "file", resolver.getType(uri) ?: "application/octet-stream", it.readBytes())
            }
        }
    } catch (e: Exception) {
        Log.w("mothr", "reading $uri", e)
        toast("Couldn't read that file")
        null
    }

    // The system

    override fun haptic(kind: Buzz) {
        val activity = Screen.activity ?: return
        val effect = when {
            kind == Buzz.TICK -> HapticFeedbackConstants.CLOCK_TICK
            Build.VERSION.SDK_INT < 30 -> HapticFeedbackConstants.LONG_PRESS
            kind == Buzz.SUCCESS -> HapticFeedbackConstants.CONFIRM
            else -> HapticFeedbackConstants.REJECT
        }
        activity.runOnUiThread { activity.window.decorView.performHapticFeedback(effect) }
    }

    override fun notificationsAllowed() = NotificationManagerCompat.from(app).areNotificationsEnabled()

    /** Android asks once or twice; after that only its settings can turn them on. */
    override fun askNotifications() {
        val activity = Screen.activity ?: return
        val permission = "android.permission.POST_NOTIFICATIONS"
        val canAsk = Build.VERSION.SDK_INT >= 33 &&
            (!prefs.getBoolean(ASKED, false) || ActivityCompat.shouldShowRequestPermissionRationale(activity, permission))
        if (canAsk) {
            prefs.edit { putBoolean(ASKED, true) }
            activity.runOnUiThread { ActivityCompat.requestPermissions(activity, arrayOf(permission), 1) }
        } else {
            start(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, app.packageName))
        }
    }

    override fun missingPermits(): List<Permit> = buildList {
        if (Build.VERSION.SDK_INT >= 34 && !app.getSystemService(NotificationManager::class.java).canUseFullScreenIntent()) add(Permit.FULL_SCREEN)
        if (!app.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(app.packageName)) add(Permit.BATTERY)
    }

    @SuppressLint("BatteryLife", "InlinedApi") // Mothr holds a connection of its own, and only asks when the user taps it.
    override fun askPermit(permit: Permit) {
        val self = Uri.parse("package:${app.packageName}")
        val asked = when (permit) {
            Permit.FULL_SCREEN -> start(Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, self))
            Permit.BATTERY -> start(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, self)) ||
                start(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
        }
        if (!asked) toast("Android has no page for this here")
    }

    override fun chooseRingtone(onSilent: Boolean) {
        start(
            Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, app.packageName)
                .putExtra(Settings.EXTRA_CHANNEL_ID, if (onSilent) CHANNEL_RING_ALARM else CHANNEL_RING),
        )
    }

    override fun keepAlive(on: Boolean) = ConnectionService.keep(app, on)

    override fun backInside(on: Boolean) {
        Screen.backInside = on
    }

    override fun setDark(dark: Boolean) {
        Screen.dark = dark
    }

    private fun toast(text: String) {
        Handler(Looper.getMainLooper()).post { Toast.makeText(app, text, Toast.LENGTH_SHORT).show() }
    }

    private inline fun guarded(failure: String, work: () -> Unit) {
        try {
            work()
        } catch (e: Exception) {
            Log.w("mothr", failure, e)
            toast(failure)
        }
    }

    companion object {
        private const val ASKED = "asked_notifications"
        private const val MAX_FILE = 64L * 1024 * 1024

        /** Files on their way to another app or to [PageActivity]; the FileProvider serves it. */
        fun shared(context: Context) = File(context.cacheDir, "shared")
    }
}

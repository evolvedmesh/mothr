@file:OptIn(ExperimentalForeignApi::class, BetaInteropApi::class)

package dev.mothr.mobile.shell

import dev.mothr.bridge.Buzz
import dev.mothr.bridge.Device
import dev.mothr.bridge.Permit
import dev.mothr.bridge.SharedFile
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.useContents
import platform.AVFoundation.AVCaptureDevice
import platform.AVFoundation.AVMediaTypeVideo
import platform.CoreGraphics.CGRectMake
import platform.Foundation.NSBundle
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.NSUserDefaults
import platform.Foundation.writeToURL
import platform.UIKit.UIActivityViewController
import platform.UIKit.UIApplication
import platform.UIKit.UIDocumentPickerViewController
import platform.UIKit.UIImpactFeedbackGenerator
import platform.UIKit.UIImpactFeedbackStyle
import platform.UIKit.UIModalPresentationFullScreen
import platform.UIKit.UINotificationFeedbackGenerator
import platform.UIKit.UINotificationFeedbackType
import platform.UIKit.UIViewController
import platform.UIKit.popoverPresentationController

internal class IosDevice(private val notifier: IosNotifier) : Device {
    private val defaults = NSUserDefaults.standardUserDefaults

    /** Whether Mothr looks for waiting agents while it is off the screen. */
    var keepsAlive = false
        private set

    override fun version(): String =
        NSBundle.mainBundle.objectForInfoDictionaryKey("CFBundleShortVersionString") as? String ?: "0.0.0"

    override fun read(key: String): String? = defaults.stringForKey(PREFIX + key)

    override fun write(key: String, value: String) = defaults.setObject(value, forKey = PREFIX + key)

    /** The Compose app's settings, beside the system's own in the same place. */
    override fun legacy(): Map<String, String> =
        legacyKeys().mapNotNull { key -> defaults.objectForKey(key)?.let { key to it.toString() } }.toMap()

    override fun forgetLegacy() = legacyKeys().forEach(defaults::removeObjectForKey)

    private fun legacyKeys(): List<String> =
        defaults.dictionaryRepresentation().keys.filterIsInstance<String>().filter { it in LEGACY || it.startsWith("computer.") }

    // Handing things to other apps

    override fun openUrl(url: String) = onMain {
        NSURL.URLWithString(url)?.let { UIApplication.sharedApplication.openURL(it, emptyMap<Any?, Any>(), null) }
    }

    override fun shareText(text: String) = onMain { share(text) }

    override fun shareFile(file: SharedFile) = onMain { keep(file)?.let(::share) }

    override fun saveFile(file: SharedFile) = onMain {
        keep(file)?.let { present(UIDocumentPickerViewController(forExportingURLs = listOf(it), asCopy = true)) }
    }

    override fun showPage(title: String, file: SharedFile) = onMain {
        val page = PageController(title, file)
        page.modalPresentationStyle = UIModalPresentationFullScreen
        present(page)
    }

    private fun share(item: Any) {
        val sheet = UIActivityViewController(activityItems = listOf(item), applicationActivities = null)
        // An iPad shows it as a popover, which has to come from somewhere.
        front()?.view?.let { view ->
            sheet.popoverPresentationController?.sourceView = view
            sheet.popoverPresentationController?.sourceRect =
                view.bounds.useContents { CGRectMake(size.width / 2, size.height / 2, 1.0, 1.0) }
        }
        present(sheet)
    }

    private fun present(controller: UIViewController) {
        front()?.presentViewController(controller, animated = true, completion = null)
    }

    private fun keep(file: SharedFile): NSURL? {
        // A name from the computer can't leave the folder.
        val name = file.name.substringAfterLast('/').trim('.').ifBlank { "file" }
        val url = NSURL.fileURLWithPath(NSTemporaryDirectory() + name)
        return url.takeIf { file.bytes.toData().writeToURL(it, atomically = true) }
    }

    // Asking the user

    override fun canScan() = AVCaptureDevice.defaultDeviceWithMediaType(AVMediaTypeVideo) != null

    override fun scan(): String? = scanCode()

    override fun pickFiles(imagesOnly: Boolean): List<SharedFile> = if (imagesOnly) pickPhotos() else pickDocuments()

    // The system

    override fun haptic(kind: Buzz) = onMain {
        when (kind) {
            Buzz.TICK -> UIImpactFeedbackGenerator(UIImpactFeedbackStyle.UIImpactFeedbackStyleLight).impactOccurred()
            Buzz.SUCCESS -> buzz(UINotificationFeedbackType.UINotificationFeedbackTypeSuccess)
            Buzz.WARNING -> buzz(UINotificationFeedbackType.UINotificationFeedbackTypeWarning)
        }
    }

    private fun buzz(type: UINotificationFeedbackType) = UINotificationFeedbackGenerator().notificationOccurred(type)

    override fun notificationsAllowed() = notifier.allowed

    override fun askNotifications() = notifier.ask()

    /** Nothing rings like a call here. */
    override fun missingPermits(): List<Permit> = emptyList()

    override fun askPermit(permit: Permit) = Unit

    override fun chooseRingtone(onSilent: Boolean) = Unit

    override fun keepAlive(on: Boolean) {
        keepsAlive = on
    }

    /** iOS has no Back; the app draws its own. */
    override fun backInside(on: Boolean) = Unit

    /** The status bar follows through gpui-mobile. */
    override fun setDark(dark: Boolean) = Unit

    private companion object {
        const val PREFIX = "mothr."
        val LEGACY = setOf(
            "computers", "current_computer", "pairing_link", "theme_mode", "last_agent",
            "run_in_background", "auto_update", "compact_chats",
        )
    }
}

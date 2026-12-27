@file:OptIn(ExperimentalForeignApi::class, BetaInteropApi::class)

package dev.mothr.mobile.shell

import dev.mothr.bridge.checkOnce
import dev.mothr.bridge.install
import dev.mothr.bridge.openLink
import dev.mothr.bridge.paused
import dev.mothr.bridge.registerIosApp
import dev.mothr.bridge.resumed
import dev.mothr.bridge.setFontScale
import dev.mothr.bridge.setInsets
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.convert
import kotlinx.cinterop.usePinned
import platform.BackgroundTasks.BGAppRefreshTaskRequest
import platform.BackgroundTasks.BGTask
import platform.BackgroundTasks.BGTaskScheduler
import platform.Foundation.NSData
import platform.Foundation.NSDate
import platform.Foundation.NSURL
import platform.Foundation.NSURLComponents
import platform.Foundation.NSURLQueryItem
import platform.Foundation.create
import platform.Foundation.dateWithTimeIntervalSinceNow
import platform.UIKit.UIApplication
import platform.UIKit.UIBackgroundTaskIdentifier
import platform.UIKit.UIBackgroundTaskInvalid
import platform.UIKit.UIFont
import platform.UIKit.UIFontTextStyleBody
import platform.UIKit.UIViewController
import platform.UIKit.UIWindow
import platform.darwin.DISPATCH_QUEUE_PRIORITY_DEFAULT
import platform.darwin.DISPATCH_TIME_FOREVER
import platform.darwin.dispatch_async
import platform.darwin.dispatch_get_global_queue
import platform.darwin.dispatch_get_main_queue
import platform.darwin.dispatch_semaphore_create
import platform.darwin.dispatch_semaphore_signal
import platform.darwin.dispatch_semaphore_wait
import platform.posix.memcpy

// What AppDelegate.swift calls. This and the files beside it type-check, but have never run on a
// device: see apps/mobile/README.md.

private const val REFRESH = "dev.mothr.mobile.refresh"

private val notifier = IosNotifier()
private val device = IosDevice(notifier)

/** First thing at launch: the device goes to Rust, and Rust's window to the run loop. */
fun startMothr() {
    notifier.register()
    // Background tasks have to be registered before launch finishes.
    BGTaskScheduler.sharedScheduler.registerForTaskWithIdentifier(REFRESH, null) { task -> task?.let(::refresh) }
    install(device, notifier, null)
    registerIosApp()
}

fun enteredForeground() {
    endGrace()
    notifier.readPermission { resumed() }
    // The body text is 17 points at the normal size.
    setFontScale((UIFont.preferredFontForTextStyle(UIFontTextStyleBody).pointSize / 17.0).toFloat())
}

/**
 * iOS lets no app hold a socket open in the background. Mothr stays connected for the grace
 * period (about 30 s), so a request that comes right after leaving still notifies, then looks in
 * when iOS grants a background refresh.
 */
fun enteredBackground() {
    paused()
    if (!device.keepsAlive) return
    scheduleRefresh()
    endGrace()
    grace = UIApplication.sharedApplication.beginBackgroundTaskWithName("mothr.grace") { endGrace() }
}

/** `mothr://pair?link=…` */
fun openedUrl(url: NSURL): Boolean {
    val items = NSURLComponents(url, false).queryItems ?: return false
    val link = items.filterIsInstance<NSURLQueryItem>().firstOrNull { it.name == "link" }?.value ?: return false
    openLink(link)
    return true
}

fun reportInsets(top: Double, right: Double, bottom: Double, left: Double, keyboard: Double) =
    setInsets(top.toFloat(), right.toFloat(), bottom.toFloat(), left.toFloat(), keyboard.toFloat())

private var grace: UIBackgroundTaskIdentifier = UIBackgroundTaskInvalid

private fun endGrace() {
    if (grace == UIBackgroundTaskInvalid) return
    UIApplication.sharedApplication.endBackgroundTask(grace)
    grace = UIBackgroundTaskInvalid
}

private fun scheduleRefresh() {
    val request = BGAppRefreshTaskRequest(REFRESH)
    request.earliestBeginDate = NSDate.dateWithTimeIntervalSinceNow(15.0 * 60)
    BGTaskScheduler.sharedScheduler.submitTaskRequest(request, null)
}

private fun refresh(task: BGTask) {
    if (device.keepsAlive) scheduleRefresh()
    task.expirationHandler = { task.setTaskCompletedWithSuccess(false) }
    background {
        checkOnce(20_000u)
        task.setTaskCompletedWithSuccess(true)
    }
}

// Helpers for the files beside this one

internal fun background(work: () -> Unit) =
    dispatch_async(dispatch_get_global_queue(DISPATCH_QUEUE_PRIORITY_DEFAULT.convert(), 0u), work)

internal fun onMain(work: () -> Unit) = dispatch_async(dispatch_get_main_queue(), work)

/** Run [show] on the main thread and wait for the answer it gives. Not for the main thread. */
internal fun <T> ask(show: (answer: (T) -> Unit) -> Unit): T? {
    val done = dispatch_semaphore_create(0)
    var result: T? = null
    onMain {
        show { answer ->
            result = answer
            dispatch_semaphore_signal(done)
        }
    }
    dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER)
    return result
}

/** The controller to present on: the front-most of the app's window. */
internal fun front(): UIViewController? {
    val window = UIApplication.sharedApplication.windows.filterIsInstance<UIWindow>().firstOrNull { it.isKeyWindow() }
    var top = window?.rootViewController
    while (top?.presentedViewController != null) top = top.presentedViewController
    return top
}

internal fun ByteArray.toData(): NSData =
    if (isEmpty()) NSData() else usePinned { NSData.create(bytes = it.addressOf(0), length = size.convert()) }

internal fun NSData.toBytes(): ByteArray {
    val out = ByteArray(length.toInt())
    if (out.isNotEmpty()) out.usePinned { memcpy(it.addressOf(0), bytes, length) }
    return out
}

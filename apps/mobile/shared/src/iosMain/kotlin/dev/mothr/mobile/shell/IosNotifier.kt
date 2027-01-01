package dev.mothr.mobile.shell

import dev.mothr.bridge.Notice
import dev.mothr.bridge.NoticeLook
import dev.mothr.bridge.Notifier
import dev.mothr.bridge.answer
import dev.mothr.bridge.openChat
import dev.mothr.bridge.resumed
import dev.mothr.bridge.seen
import platform.Foundation.NSURL
import platform.UIKit.UIApplication
import platform.UIKit.UIApplicationOpenSettingsURLString
import platform.UserNotifications.UNAuthorizationOptionAlert
import platform.UserNotifications.UNAuthorizationOptionBadge
import platform.UserNotifications.UNAuthorizationOptionSound
import platform.UserNotifications.UNAuthorizationStatusAuthorized
import platform.UserNotifications.UNAuthorizationStatusNotDetermined
import platform.UserNotifications.UNMutableNotificationContent
import platform.UserNotifications.UNNotificationInterruptionLevel
import platform.UserNotifications.UNNotification
import platform.UserNotifications.UNNotificationAction
import platform.UserNotifications.UNNotificationActionOptionAuthenticationRequired
import platform.UserNotifications.UNNotificationActionOptionDestructive
import platform.UserNotifications.UNNotificationActionOptionForeground
import platform.UserNotifications.UNNotificationActionOptionNone
import platform.UserNotifications.UNNotificationCategory
import platform.UserNotifications.UNNotificationCategoryOptionNone
import platform.UserNotifications.UNNotificationDefaultActionIdentifier
import platform.UserNotifications.UNNotificationPresentationOptionBanner
import platform.UserNotifications.UNNotificationPresentationOptionList
import platform.UserNotifications.UNNotificationPresentationOptionSound
import platform.UserNotifications.UNNotificationPresentationOptions
import platform.UserNotifications.UNNotificationRequest
import platform.UserNotifications.UNNotificationResponse
import platform.UserNotifications.UNNotificationSound
import platform.UserNotifications.UNUserNotificationCenter
import platform.UserNotifications.UNUserNotificationCenterDelegateProtocol
import platform.darwin.NSObject

/**
 * What Rust wants the user to hear about. A request an agent is blocked on has its quick replies
 * as actions. iOS lets no app ring over the lock screen without being a phone app; one that would
 * ring elsewhere is marked as time-sensitive.
 */
internal class IosNotifier : Notifier {
    private val center = UNUserNotificationCenter.currentNotificationCenter()
    private val taps = Taps()

    /** One category per notification with quick replies: iOS ties actions to categories. */
    private val categories = mutableMapOf<String, UNNotificationCategory>()

    var allowed = false
        private set

    fun register() {
        center.delegate = taps
    }

    fun readPermission(then: () -> Unit) = center.getNotificationSettingsWithCompletionHandler { settings ->
        allowed = settings?.authorizationStatus == UNAuthorizationStatusAuthorized
        then()
    }

    /** iOS asks once; after that only its settings can turn them on. */
    fun ask() = center.getNotificationSettingsWithCompletionHandler { settings ->
        if (settings?.authorizationStatus == UNAuthorizationStatusNotDetermined) {
            val options = UNAuthorizationOptionAlert or UNAuthorizationOptionSound or UNAuthorizationOptionBadge
            center.requestAuthorizationWithOptions(options) { granted, _ ->
                allowed = granted
                resumed()
            }
        } else {
            onMain {
                openPage(UIApplicationOpenSettingsURLString)
            }
        }
    }

    // Rust calls these from its own threads; `categories` belongs to the main one.

    override fun show(notice: Notice) = onMain {
        val content = UNMutableNotificationContent()
        content.setTitle(notice.title)
        content.setSubtitle(notice.context)
        content.setBody(notice.body)
        if (!notice.quiet) content.setSound(UNNotificationSound.defaultSound)
        if (notice.ring != null) content.setInterruptionLevel(UNNotificationInterruptionLevel.UNNotificationInterruptionLevelTimeSensitive)
        content.setThreadIdentifier(notice.chat)
        content.setUserInfo(
            mapOf(
                "key" to notice.key,
                "computer" to notice.computer,
                "chat" to notice.chat,
                "url" to notice.url.orEmpty(),
                "commands" to notice.replies.map { it.command },
            ),
        )
        val link = notice.link?.let { UNNotificationAction.actionWithIdentifier(LINK, it, UNNotificationActionOptionForeground) }
        if (notice.replies.isNotEmpty() || link != null) {
            val actions = notice.replies.mapIndexed { i, reply ->
                val options = UNNotificationActionOptionAuthenticationRequired or
                    if (reply.allow || notice.look != NoticeLook.PERMISSION) UNNotificationActionOptionNone else UNNotificationActionOptionDestructive
                UNNotificationAction.actionWithIdentifier("$REPLY$i", reply.label, options)
            } + listOfNotNull(link)
            categories[notice.key] = UNNotificationCategory.categoryWithIdentifier(
                notice.key, actions, emptyList<String>(), UNNotificationCategoryOptionNone,
            )
            center.setNotificationCategories(categories.values.toSet())
            content.setCategoryIdentifier(notice.key)
        }
        center.addNotificationRequest(UNNotificationRequest.requestWithIdentifier(notice.key, content, null), null)
    }

    override fun withdraw(key: String) = onMain {
        center.removeDeliveredNotificationsWithIdentifiers(listOf(key))
        center.removePendingNotificationRequestsWithIdentifiers(listOf(key))
        if (categories.remove(key) != null) center.setNotificationCategories(categories.values.toSet())
    }

    override fun failed(reason: String) {
        val content = UNMutableNotificationContent()
        content.setTitle("Couldn't send your answer")
        content.setBody(reason)
        center.addNotificationRequest(UNNotificationRequest.requestWithIdentifier("failed", content, null), null)
    }

    override fun badge(chats: UInt) = center.setBadgeCount(chats.toLong(), null)

    override fun status(text: String) = Unit
}

private const val REPLY = "reply."
private const val LINK = "link"

/** On the main thread. */
private fun openPage(url: String) {
    NSURL.URLWithString(url)?.let { UIApplication.sharedApplication.openURL(it, emptyMap<Any?, Any>(), null) }
}

private class Taps : NSObject(), UNUserNotificationCenterDelegateProtocol {
    override fun userNotificationCenter(
        center: UNUserNotificationCenter,
        willPresentNotification: UNNotification,
        withCompletionHandler: (UNNotificationPresentationOptions) -> Unit,
    ) = withCompletionHandler(
        UNNotificationPresentationOptionBanner or UNNotificationPresentationOptionList or UNNotificationPresentationOptionSound,
    )

    override fun userNotificationCenter(
        center: UNUserNotificationCenter,
        didReceiveNotificationResponse: UNNotificationResponse,
        withCompletionHandler: () -> Unit,
    ) {
        val info = didReceiveNotificationResponse.notification.request.content.userInfo
        val action = didReceiveNotificationResponse.actionIdentifier
        val computer = info["computer"] as? String
        val chat = info["chat"] as? String
        val url = (info["url"] as? String)?.takeIf { it.isNotEmpty() }
        val command = action.removePrefix(REPLY).toIntOrNull()?.let { (info["commands"] as? List<*>)?.getOrNull(it) as? String }
        when {
            computer == null || chat == null -> withCompletionHandler()
            command != null -> background {
                answer(info["key"] as? String ?: "", computer, chat, command)
                onMain(withCompletionHandler)
            }
            else -> {
                if (action == LINK || action == UNNotificationDefaultActionIdentifier) {
                    if (action != LINK && chat.isNotEmpty()) openChat(computer, chat) else url?.let(::openPage)
                    background { seen(info["key"] as? String ?: "", computer) }
                }
                withCompletionHandler()
            }
        }
    }
}

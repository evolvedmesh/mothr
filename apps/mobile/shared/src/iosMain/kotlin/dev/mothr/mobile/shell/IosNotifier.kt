package dev.mothr.mobile.shell

import dev.mothr.bridge.Notice
import dev.mothr.bridge.Notifier
import dev.mothr.bridge.answer
import dev.mothr.bridge.openChat
import dev.mothr.bridge.resumed
import platform.Foundation.NSURL
import platform.UIKit.UIApplication
import platform.UIKit.UIApplicationOpenSettingsURLString
import platform.UserNotifications.UNAuthorizationOptionAlert
import platform.UserNotifications.UNAuthorizationOptionBadge
import platform.UserNotifications.UNAuthorizationOptionSound
import platform.UserNotifications.UNAuthorizationStatusAuthorized
import platform.UserNotifications.UNAuthorizationStatusNotDetermined
import platform.UserNotifications.UNMutableNotificationContent
import platform.UserNotifications.UNNotification
import platform.UserNotifications.UNNotificationAction
import platform.UserNotifications.UNNotificationActionOptionDestructive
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

/** Every request an agent is blocked on, with its quick replies as actions. */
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
                NSURL.URLWithString(UIApplicationOpenSettingsURLString)
                    ?.let { UIApplication.sharedApplication.openURL(it, emptyMap<Any?, Any>(), null) }
            }
        }
    }

    // Rust calls these from its own threads; `categories` belongs to the main one.

    override fun show(notice: Notice) = onMain {
        val content = UNMutableNotificationContent()
        content.setTitle(notice.title)
        content.setSubtitle(notice.context)
        content.setBody(notice.body)
        content.setSound(UNNotificationSound.defaultSound)
        content.setThreadIdentifier(notice.chat)
        content.setUserInfo(
            mapOf(
                "key" to notice.key,
                "computer" to notice.computer,
                "chat" to notice.chat,
                "commands" to notice.replies.map { it.command },
            ),
        )
        if (notice.replies.isNotEmpty()) {
            val actions = notice.replies.mapIndexed { i, reply ->
                val options = if (reply.allow || !notice.permission) UNNotificationActionOptionNone else UNNotificationActionOptionDestructive
                UNNotificationAction.actionWithIdentifier("$REPLY$i", reply.label, options)
            }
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
        val command = action.removePrefix(REPLY).toIntOrNull()?.let { (info["commands"] as? List<*>)?.getOrNull(it) as? String }
        when {
            computer == null || chat == null -> withCompletionHandler()
            command != null -> background {
                answer(info["key"] as? String ?: "", computer, chat, command)
                onMain(withCompletionHandler)
            }
            else -> {
                if (action == UNNotificationDefaultActionIdentifier) openChat(computer, chat)
                withCompletionHandler()
            }
        }
    }
}

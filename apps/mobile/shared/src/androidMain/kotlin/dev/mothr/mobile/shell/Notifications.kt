package dev.mothr.mobile.shell

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import dev.mothr.bridge.Notice
import dev.mothr.bridge.Notifier
import dev.mothr.bridge.answer
import kotlin.concurrent.thread

const val EXTRA_COMPUTER = "computer"
const val EXTRA_CHAT = "chat"

internal const val CHANNEL_NEEDS_YOU = "needs_you"
internal const val CHANNEL_CONNECTION = "connection"

/** Opens the app, at a chat when [chat] is given. */
internal fun openApp(context: Context, request: Int, computer: String? = null, chat: String? = null): PendingIntent =
    PendingIntent.getActivity(
        context,
        request,
        Intent().setClassName(context, "dev.mothr.mobile.MainActivity")
            .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(EXTRA_COMPUTER, computer)
            .putExtra(EXTRA_CHAT, chat),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

/** Every request an agent is blocked on, with its quick replies as buttons. */
internal class AndroidNotifier(private val app: Context) : Notifier {
    private val manager = NotificationManagerCompat.from(app)

    init {
        manager.createNotificationChannelsCompat(
            listOf(
                NotificationChannelCompat.Builder(CHANNEL_NEEDS_YOU, NotificationManager.IMPORTANCE_HIGH)
                    .setName("Needs you")
                    .setDescription("An agent is waiting for a permission or an answer")
                    .build(),
                NotificationChannelCompat.Builder(CHANNEL_CONNECTION, NotificationManager.IMPORTANCE_MIN)
                    .setName("Connection")
                    .setDescription("Shown while Mothr stays connected in the background")
                    .setShowBadge(false)
                    .build(),
            ),
        )
    }

    override fun show(notice: Notice) {
        val n = NotificationCompat.Builder(app, CHANNEL_NEEDS_YOU)
            .setSmallIcon(if (notice.permission) R.drawable.ic_stat_permission else R.drawable.ic_stat_question)
            .setColor(0xFF000000.toInt() or notice.color.toInt())
            .setContentTitle(notice.title)
            .setContentText(notice.body.lineSequence().first())
            .setStyle(NotificationCompat.BigTextStyle().bigText(notice.body))
            .setSubText(notice.context)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setWhen(notice.updatedMs)
            .setShowWhen(true)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setGroup(GROUP)
            .setContentIntent(openApp(app, notice.key.hashCode(), notice.computer, notice.chat))
        notice.replies.forEachIndexed { i, reply ->
            val intent = Intent(app, NotificationReceiver::class.java)
                .setAction(NotificationReceiver.ACTION_REPLY)
                .putExtra(NotificationReceiver.EXTRA_KEY, notice.key)
                .putExtra(EXTRA_COMPUTER, notice.computer)
                .putExtra(EXTRA_CHAT, notice.chat)
                .putExtra(NotificationReceiver.EXTRA_COMMAND, reply.command)
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            n.addAction(0, reply.label, PendingIntent.getBroadcast(app, (notice.key + i).hashCode(), intent, flags))
        }
        post(notice.key, ATTENTION_ID, n.build())
    }

    override fun withdraw(key: String) = manager.cancel(key, ATTENTION_ID)

    override fun failed(reason: String) {
        val n = NotificationCompat.Builder(app, CHANNEL_NEEDS_YOU)
            .setSmallIcon(R.drawable.ic_stat_connected)
            .setContentTitle("Couldn't send your answer")
            .setContentText(reason)
            .setAutoCancel(true)
            .setContentIntent(openApp(app, 0))
            .build()
        post("failed", ATTENTION_ID, n)
    }

    /** Android's icon badges come from the notifications. */
    override fun badge(chats: UInt) = Unit

    override fun status(text: String) {
        ConnectionService.text = text
        if (ConnectionService.running) post(null, ConnectionService.NOTIFICATION_ID, ConnectionService.build(app))
    }

    @SuppressLint("MissingPermission") // areNotificationsEnabled covers it
    private fun post(tag: String?, id: Int, n: Notification) {
        if (manager.areNotificationsEnabled()) manager.notify(tag, id, n)
    }

    private companion object {
        const val GROUP = "dev.mothr.mobile.NEEDS_YOU"
        const val ATTENTION_ID = 2
    }
}

/** Allow / Deny / an answer tapped on a "Needs you" notification. */
class NotificationReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != ACTION_REPLY) return
        fun extra(name: String) = intent.getStringExtra(name).orEmpty()
        val pending = goAsync()
        thread {
            try {
                answer(extra(EXTRA_KEY), extra(EXTRA_COMPUTER), extra(EXTRA_CHAT), extra(EXTRA_COMMAND))
            } finally {
                pending.finish()
            }
        }
    }

    internal companion object {
        const val ACTION_REPLY = "dev.mothr.mobile.REPLY"
        const val EXTRA_KEY = "key"
        const val EXTRA_COMMAND = "command"
    }
}

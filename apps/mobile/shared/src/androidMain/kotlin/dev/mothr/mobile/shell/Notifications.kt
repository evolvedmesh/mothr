package dev.mothr.mobile.shell

import android.annotation.SuppressLint
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.media.AudioAttributes
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import androidx.core.graphics.createBitmap
import androidx.core.graphics.drawable.IconCompat
import dev.mothr.bridge.Notice
import dev.mothr.bridge.NoticeLook
import dev.mothr.bridge.Notifier
import dev.mothr.bridge.answer
import kotlin.concurrent.thread

const val EXTRA_COMPUTER = "computer"
const val EXTRA_CHAT = "chat"

/** The notification that was tapped. */
const val EXTRA_KEY = "key"

internal const val CHANNEL_NEEDS_YOU = "needs_you"
internal const val CHANNEL_NEWS = "news"
internal const val CHANNEL_RING = "ring"
internal const val CHANNEL_RING_ALARM = "ring_alarm"
internal const val CHANNEL_CONNECTION = "connection"

/** Opens the app, at a chat when [chat] is given. */
private fun appIntent(context: Context, computer: String? = null, chat: String? = null, key: String? = null): Intent =
    Intent().setClassName(context, "dev.mothr.mobile.MainActivity")
        .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        .putExtra(EXTRA_COMPUTER, computer)
        .putExtra(EXTRA_CHAT, chat)
        .putExtra(EXTRA_KEY, key)

internal fun openApp(context: Context): PendingIntent =
    PendingIntent.getActivity(context, 0, appIntent(context), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

/**
 * What Rust wants the user to hear about. A request an agent is blocked on has its quick replies
 * as buttons, and can ring as a call: see [Ringing].
 */
internal class AndroidNotifier(private val app: Context) : Notifier {
    private val manager = NotificationManagerCompat.from(app)
    private val ringing = Ringing(app, this)

    /** From before Android killed the process: these were heard. */
    private val leftOver = manager.activeNotifications.mapNotNullTo(HashSet()) { it.tag }

    init {
        Ringing.instance = ringing
        fun ring(id: String, name: String, about: String, sound: Uri, usage: Int) =
            NotificationChannelCompat.Builder(id, NotificationManager.IMPORTANCE_HIGH)
                .setName(name)
                .setDescription(about)
                .setSound(sound, AudioAttributes.Builder().setUsage(usage).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
                .setVibrationEnabled(true)
                .setVibrationPattern(longArrayOf(0, 1000, 1000))
                .build()
        manager.createNotificationChannelsCompat(
            listOf(
                NotificationChannelCompat.Builder(CHANNEL_NEEDS_YOU, NotificationManager.IMPORTANCE_HIGH)
                    .setName("Needs you")
                    .setDescription("An agent asked a question or needs your permission")
                    .build(),
                ring(
                    CHANNEL_RING, "Ringing", "Your phone rings when an agent needs you",
                    Settings.System.DEFAULT_RINGTONE_URI, AudioAttributes.USAGE_NOTIFICATION_RINGTONE,
                ),
                ring(
                    CHANNEL_RING_ALARM, "Ringing on silent", "Rings at your alarm volume, also when the phone is on silent",
                    Settings.System.DEFAULT_ALARM_ALERT_URI, AudioAttributes.USAGE_ALARM,
                ),
                NotificationChannelCompat.Builder(CHANNEL_NEWS, NotificationManager.IMPORTANCE_DEFAULT)
                    .setName("Updates")
                    .setDescription("Finished chats, GitHub activity and usage limits")
                    .build(),
                NotificationChannelCompat.Builder(CHANNEL_CONNECTION, NotificationManager.IMPORTANCE_MIN)
                    .setName("Connection")
                    .setDescription("Shows that Mothr is connected to your computer in the background")
                    .setShowBadge(false)
                    .build(),
            ),
        )
    }

    override fun show(notice: Notice) {
        if (!manager.areNotificationsEnabled()) return
        val quiet = leftOver.remove(notice.key) || notice.quiet
        val ring = notice.ring.takeIf { !quiet }
        if (ring == null || ring.afterSecs > 0u) post(notice, if (quiet) Sound.NONE else Sound.ONCE)
        if (ring != null) ringing.add(notice, ring.afterSecs.toLong())
    }

    enum class Sound { NONE, ONCE, RING }

    fun isUp(key: String) = manager.activeNotifications.any { it.tag == key }

    fun post(notice: Notice, sound: Sound) {
        val rings = sound == Sound.RING
        val alarm = notice.ring?.onSilent == true
        val channel = when {
            rings -> if (alarm) CHANNEL_RING_ALARM else CHANNEL_RING
            notice.waiting -> CHANNEL_NEEDS_YOU
            else -> CHANNEL_NEWS
        }
        val n = NotificationCompat.Builder(app, channel)
            .setSmallIcon(icon(notice.look))
            .setColor(0xFF000000.toInt() or notice.color.toInt())
            .setContentTitle(notice.title)
            .setContentText(notice.body.lineSequence().first())
            .setStyle(NotificationCompat.BigTextStyle().bigText(notice.body))
            .setSubText(notice.context)
            .setCategory(
                when {
                    rings -> NotificationCompat.CATEGORY_CALL
                    notice.waiting -> NotificationCompat.CATEGORY_MESSAGE
                    else -> NotificationCompat.CATEGORY_STATUS
                },
            )
            .setPriority(if (rings || notice.waiting) NotificationCompat.PRIORITY_HIGH else NotificationCompat.PRIORITY_DEFAULT)
            .setWhen(notice.updatedMs)
            .setShowWhen(true)
            .setAutoCancel(!rings)
            .setOnlyAlertOnce(!rings)
            .setSilent(sound == Sound.NONE)
            .setGroup(if (rings) null else GROUP)
            .setContentIntent(PendingIntent.getActivity(app, notice.key.hashCode(), openIntent(app, notice), FLAGS))
        if (rings) call(n, notice) else notice.replies.forEachIndexed { i, reply ->
            val intent = Intent(app, NotificationReceiver::class.java)
                .setAction(NotificationReceiver.ACTION_REPLY)
                .putExtra(EXTRA_KEY, notice.key)
                .putExtra(EXTRA_COMPUTER, notice.computer)
                .putExtra(EXTRA_CHAT, notice.chat)
                .putExtra(NotificationReceiver.EXTRA_COMMAND, reply.command)
            val send = PendingIntent.getBroadcast(app, (notice.key + i).hashCode(), intent, FLAGS)
            // Whoever picks up a locked phone can't allow anything on the user's computer.
            n.addAction(NotificationCompat.Action.Builder(0, reply.label, send).setAuthenticationRequired(true).build())
        }
        val link = notice.link
        if (!rings && link != null) n.addAction(0, link, PendingIntent.getActivity(app, (notice.key + "link").hashCode(), LinkActivity.intent(app, notice), FLAGS))
        val built = n.build()
        if (rings) built.flags = built.flags or Notification.FLAG_INSISTENT
        post(notice.key, ATTENTION_ID, built)
    }

    /**
     * Android's own incoming call: Answer opens the chat, Decline leaves the request for later. Its
     * quick replies are on the page a tap opens, where a call app shows who is calling.
     */
    private fun call(n: NotificationCompat.Builder, notice: Notice) {
        val stop = Intent(app, NotificationReceiver::class.java)
            .setAction(NotificationReceiver.ACTION_SILENCE)
            .putExtra(EXTRA_KEY, notice.key)
        val decline = PendingIntent.getBroadcast(app, (notice.key + "silence").hashCode(), stop, FLAGS)
        val answer = PendingIntent.getActivity(app, ANSWER_REQUEST, ringIntent(app, answer = true), FLAGS)
        val page = PendingIntent.getActivity(app, RING_REQUEST, ringIntent(app, answer = false), FLAGS)
        val caller = Person.Builder().setName(notice.title).setIcon(face(notice)).setImportant(true).build()
        n.setStyle(NotificationCompat.CallStyle.forIncomingCall(caller, decline, answer))
            .setContentIntent(page)
            .setFullScreenIntent(page, true)
            .setDeleteIntent(decline)
    }

    /** The picture of who calls: what it is about, in the agent's colour. */
    private fun face(notice: Notice): IconCompat {
        val size = (48 * app.resources.displayMetrics.density).toInt()
        val bitmap = createBitmap(size, size)
        val canvas = Canvas(bitmap)
        canvas.drawCircle(size / 2f, size / 2f, size / 2f, Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFF000000.toInt() or notice.color.toInt() })
        ContextCompat.getDrawable(app, icon(notice.look))?.mutate()?.apply {
            setTint(Color.WHITE)
            setBounds(size / 4, size / 4, size - size / 4, size - size / 4)
            draw(canvas)
        }
        return IconCompat.createWithBitmap(bitmap)
    }

    private fun icon(look: NoticeLook) = when (look) {
        NoticeLook.PERMISSION -> R.drawable.ic_stat_permission
        NoticeLook.QUESTION -> R.drawable.ic_stat_question
        NoticeLook.DONE -> R.drawable.ic_stat_done
        NoticeLook.FAILED -> R.drawable.ic_stat_failed
        NoticeLook.NEWS -> R.drawable.ic_stat_news
    }

    override fun withdraw(key: String) {
        leftOver.remove(key)
        remove(key)
        ringing.withdrawn(key)
    }

    fun remove(key: String) = manager.cancel(key, ATTENTION_ID)

    override fun failed(reason: String) {
        val n = NotificationCompat.Builder(app, CHANNEL_NEEDS_YOU)
            .setSmallIcon(R.drawable.ic_stat_connected)
            .setContentTitle("Couldn't send your answer")
            .setContentText(reason)
            .setAutoCancel(true)
            .setContentIntent(openApp(app))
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

    internal companion object {
        fun remove(context: Context, key: String) = NotificationManagerCompat.from(context).cancel(key, ATTENTION_ID)

        private const val GROUP = "dev.mothr.mobile.NEEDS_YOU"
        private const val ATTENTION_ID = 2
        private const val RING_REQUEST = 3
        private const val ANSWER_REQUEST = 4
        private const val FLAGS = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE

        /** The page of what rings; with [answer], as if its green button had been pressed. */
        fun ringIntent(context: Context, answer: Boolean): Intent = Intent(context, RingActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_USER_ACTION)
            .putExtra(RingActivity.EXTRA_ANSWER, answer)

        /** What a tap opens: the chat, the web page it is about, or just the app. */
        fun openIntent(context: Context, notice: Notice): Intent {
            return when {
                notice.chat.isNotEmpty() -> appIntent(context, notice.computer, notice.chat, notice.key)
                notice.url != null -> LinkActivity.intent(context, notice)
                else -> appIntent(context)
            }
        }
    }
}

/** Allow / Deny / an answer / Decline tapped on a notification. */
class NotificationReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        fun extra(name: String) = intent.getStringExtra(name).orEmpty()
        if (intent.action == ACTION_SILENCE) Ringing.instance?.silence(extra(EXTRA_KEY))
        if (intent.action != ACTION_REPLY) return
        // Android 11 and older don't ask for the unlock themselves. Newer ones have, though the phone
        // may still say that it is locked.
        if (Build.VERSION.SDK_INT < 31 && context.getSystemService(KeyguardManager::class.java).isDeviceLocked) {
            Ringing.instance?.failed("Unlock your phone first, then answer again.")
            return
        }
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
        const val ACTION_SILENCE = "dev.mothr.mobile.SILENCE"
        const val EXTRA_COMMAND = "command"
    }
}

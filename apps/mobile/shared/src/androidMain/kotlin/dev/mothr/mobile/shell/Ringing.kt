package dev.mothr.mobile.shell

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.telecom.DisconnectCause
import dev.mothr.bridge.Notice
import dev.mothr.mobile.shell.AndroidNotifier.Sound
import java.lang.ref.WeakReference

/**
 * Notifications that ring as a call, one at a time. Android is told of the call ([Calls]) and says
 * when it may be heard; then it repeats the ring channel's sound and vibration for as long as the
 * notification is up, and opens [RingActivity] over the lock screen. This decides when one starts,
 * and that it doesn't go on forever: what nobody reacts to stays as a silent notification.
 *
 * Everything happens on the main thread.
 */
internal class Ringing(private val app: Context, private val notifier: AndroidNotifier) {
    private val main = Handler(Looper.getMainLooper())

    /** Not rung yet: still giving the user time to answer elsewhere, or waiting for their turn. */
    private val waiting = LinkedHashMap<String, Notice>()
    private val due = LinkedHashSet<String>()

    /** The one that rings. */
    var current: Notice? = null
        private set

    /** It can be heard: Android had its say. */
    private var heard = false
    private var call: ChatCall? = null
    private var screen: WeakReference<RingActivity>? = null
    private val timeout = Runnable { current?.let { hush(it.key, DisconnectCause.MISSED) } }

    /** Android took the call and never came back to it. */
    private val unanswered = Runnable { current?.let { ring(it) } }

    /** The phone may sleep between now and the end of the ring. */
    private val awake = app.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "mothr:ring")
        .apply { setReferenceCounted(false) }

    fun add(notice: Notice, afterSecs: Long) {
        main.post {
            waiting[notice.key] = notice
            stayAwake(afterSecs)
            main.postDelayed({ if (notice.key in waiting && due.add(notice.key)) next() }, afterSecs * 1000)
        }
    }

    @SuppressLint("WakelockTimeout") // It has one.
    private fun stayAwake(afterSecs: Long) = awake.acquire((afterSecs + RING_SECS + 5) * 1000)

    private fun next() {
        // Tapped or swiped away: Android doesn't say so for every way to do that.
        current?.let { if (heard && !notifier.isUp(it.key)) end(DisconnectCause.REJECTED) }
        val key = due.firstOrNull() ?: return rest()
        if (current != null) {
            waiting[key]?.let { if (!notifier.isUp(key)) notifier.post(it, Sound.NONE) }
            return
        }
        due.remove(key)
        val notice = waiting.remove(key) ?: return next()
        // It was up while it waited, and the user swiped it away: they know.
        if ((notice.ring?.afterSecs ?: 0u) > 0u && !notifier.isUp(key)) return next()
        current = notice
        stayAwake(0)
        main.postDelayed(timeout, RING_SECS * 1000)
        when {
            Calls.talking(app) -> refused(key)
            Calls.ring(app, key, notice.title) -> main.postDelayed(unanswered, ASK_MS)
            else -> ring(notice)
        }
    }

    private fun ring(notice: Notice) {
        main.removeCallbacks(unanswered)
        if (heard) return
        if (notifier.isUp(notice.key)) {
            // It was up while it waited. Android lights the screen only for a new notification.
            notifier.remove(notice.key)
            main.postDelayed({ if (current === notice) ring(notice) }, GONE_MS)
            return
        }
        heard = true
        notifier.post(notice, Sound.RING)
        screen?.get()?.show(notice)
    }

    /** Android made a call of it. */
    fun connected(call: ChatCall) {
        this.call = call
    }

    /** Android lets [key] ring. */
    fun rings(key: String) {
        main.post { current?.takeIf { it.key == key }?.let(::ring) }
    }

    /** The user is on the phone, or it rings for somebody else: an ordinary notification. */
    fun refused(key: String) {
        main.post {
            val notice = current?.takeIf { it.key == key } ?: return@post
            end(DisconnectCause.BUSY)
            notifier.post(notice, Sound.ONCE)
            next()
        }
    }

    /** The user took it with a headset, a watch or a car: the same as Answer on the screen. */
    fun answered(key: String) {
        main.post {
            if (current?.key != key) return@post
            screen?.get()?.take() ?: app.startActivity(AndroidNotifier.ringIntent(app, answer = true))
            // Android may keep the page from opening while another app is in front.
            main.postDelayed({ hush(key, DisconnectCause.LOCAL) }, ASK_MS)
        }
    }

    /** It was answered, here or anywhere else. */
    fun withdrawn(key: String) {
        main.post {
            waiting.remove(key)
            due.remove(key)
            if (current?.key == key) end(DisconnectCause.ANSWERED_ELSEWHERE)
            next()
        }
    }

    /**
     * The user doesn't want to hear it now: no others either, they are all there to be seen.
     * With [look], [RingActivity] stays for reading on.
     */
    fun silence(key: String, look: Boolean = false) {
        main.post { hush(key, DisconnectCause.REJECTED, look) }
    }

    fun failed(why: String) = notifier.failed(why)

    /** The user went to see what it is about. */
    fun taken(key: String) = notifier.withdraw(key)

    private fun hush(key: String, why: Int, look: Boolean = false) {
        val notice = current?.takeIf { it.key == key } ?: return
        // Only a notification that goes away stops its sound for certain.
        val up = notifier.isUp(key)
        notifier.remove(key)
        if (up || !heard) notifier.post(notice, Sound.NONE)
        waiting.keys.removeAll(due)
        due.clear()
        end(why)
        rest(look)
    }

    private fun end(why: Int) {
        current = null
        heard = false
        call?.end(why)
        call = null
        main.removeCallbacks(timeout)
        main.removeCallbacks(unanswered)
    }

    private fun rest(look: Boolean = false) {
        if (current != null) return
        if (!look) screen?.get()?.finish()
        if (waiting.isEmpty() && awake.isHeld) awake.release()
    }

    fun attach(activity: RingActivity) {
        screen = WeakReference(activity)
    }

    fun detach(activity: RingActivity) {
        if (screen?.get() === activity) screen = null
    }

    companion object {
        /** As long as a phone call usually rings. */
        private const val RING_SECS = 45L

        /** How long Android may take to do something about a call. */
        private const val ASK_MS = 2500L

        /** How long a notification takes to go away. */
        private const val GONE_MS = 300L

        @Volatile
        var instance: Ringing? = null
    }
}

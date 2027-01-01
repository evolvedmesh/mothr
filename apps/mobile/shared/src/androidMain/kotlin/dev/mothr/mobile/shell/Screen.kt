package dev.mothr.mobile.shell

import android.app.Activity
import android.app.Application
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.core.view.WindowCompat
import dev.mothr.bridge.paused
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** The activity the services work through, and whether anything of Mothr is on screen. */
object Screen {
    private var current: WeakReference<Activity>? = null

    val activity: Activity? get() = current?.get()

    /** The theme Rust last drew, for the icons of the system bars. */
    @Volatile
    var dark = true
        set(value) {
            field = value
            activity?.let { a -> a.runOnUiThread { applyBars(a) } }
        }

    /** Whether Back stays in the app; the activity listens. */
    @Volatile
    var backInside = false
        set(value) {
            field = value
            (activity as? BackListener)?.let { a -> activity?.runOnUiThread { a.backInsideChanged() } }
        }

    interface BackListener {
        fun backInsideChanged()
    }

    fun attach(activity: Activity) {
        current = WeakReference(activity)
        applyBars(activity)
    }

    fun detach(activity: Activity) {
        if (current?.get() === activity) current = null
    }

    fun applyBars(activity: Activity) {
        WindowCompat.getInsetsController(activity.window, activity.window.decorView).run {
            isAppearanceLightStatusBars = !dark
            isAppearanceLightNavigationBars = !dark
        }
    }

    // Asking another activity (a file picker, a settings page). The callers are Rust's threads,
    // which wait here for the answer.

    private class Question(var answer: Intent? = null, val latch: CountDownLatch = CountDownLatch(1))

    private val questions = ConcurrentHashMap<Int, Question>()
    private val nextCode = AtomicInteger(1000)
    private val away = AtomicInteger()

    /** While [work] has another app's screen up for an answer, the user hasn't left Mothr. */
    internal fun <T> asking(work: () -> T): T {
        away.incrementAndGet()
        try {
            return work()
        } finally {
            away.decrementAndGet()
        }
    }

    /** What [intent]'s activity answers, or null when the user backs out or it can't open. */
    fun ask(intent: Intent): Intent? = asking { open(intent) }

    private fun open(intent: Intent): Intent? {
        val activity = activity ?: return null
        val code = nextCode.getAndIncrement()
        val question = Question()
        questions[code] = question
        activity.runOnUiThread {
            try {
                @Suppress("DEPRECATION")
                activity.startActivityForResult(intent, code)
            } catch (e: RuntimeException) {
                Log.w("mothr", "nothing opens $intent", e)
                question.latch.countDown()
            }
        }
        question.latch.await(30, TimeUnit.MINUTES)
        questions.remove(code)
        return question.answer
    }

    /** From the activity's `onActivityResult`. */
    fun answered(requestCode: Int, resultCode: Int, data: Intent?) {
        val question = questions[requestCode] ?: return
        if (resultCode == Activity.RESULT_OK) question.answer = data
        question.latch.countDown()
    }

    /** Tell Rust when the last of the app's own activities leaves the screen. */
    fun watch(app: Application) {
        app.registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            private var started = 0
            private val main = Handler(Looper.getMainLooper())
            private val leave = Runnable { paused() }

            override fun onActivityStarted(activity: Activity) {
                // It covers the lock screen, or another app: the user isn't in Mothr yet.
                if (activity is RingActivity) return
                started++
                main.removeCallbacks(leave)
            }

            override fun onActivityStopped(activity: Activity) {
                if (activity is RingActivity) return
                if (--started > 0) return
                // Someone who takes longer over a file has probably gone somewhere else.
                if (away.get() > 0) main.postDelayed(leave, 60_000) else paused()
            }

            override fun onActivityCreated(activity: Activity, state: Bundle?) {}
            override fun onActivityResumed(activity: Activity) {}
            override fun onActivityPaused(activity: Activity) {}
            override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
            override fun onActivityDestroyed(activity: Activity) {}
        })
    }
}

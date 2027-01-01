package dev.mothr.mobile.shell

import android.app.Activity
import android.app.KeyguardManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager.LayoutParams
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import dev.mothr.bridge.Notice
import dev.mothr.bridge.NoticeLook
import dev.mothr.bridge.answer
import kotlin.concurrent.thread

/**
 * A chat that rings, full screen and over the lock screen, as an incoming call: what it asks and
 * its quick replies, Answer for the chat itself, and Decline for later. Everything but that one
 * asks to unlock the phone first, so a pocket can't approve a command.
 */
class RingActivity : Activity() {
    private var notice: Notice? = null
    private var seen = false
    private val keyguard by lazy { getSystemService(KeyguardManager::class.java) }

    private fun dp(v: Int) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics).toInt()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val ringing = Ringing.instance
        // Answered or timed out while this was on its way.
        val now = ringing?.current ?: return finish()
        if (Build.VERSION.SDK_INT >= 27) {
            setShowWhenLocked(true)
            setTurnScreenOn(true)
        } else {
            @Suppress("DEPRECATION")
            window.addFlags(LayoutParams.FLAG_SHOW_WHEN_LOCKED or LayoutParams.FLAG_TURN_SCREEN_ON)
        }
        window.addFlags(LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        Screen.applyBars(this)
        ringing.attach(this)
        show(now)
        if (intent.getBooleanExtra(EXTRA_ANSWER, false)) take()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.getBooleanExtra(EXTRA_ANSWER, false)) take()
    }

    /** It was answered: quiet at once, and the chat as soon as the phone is unlocked. */
    fun take() {
        val notice = notice ?: return
        mute()
        unlocked { open(notice) }
    }

    override fun onDestroy() {
        Ringing.instance?.detach(this)
        super.onDestroy()
    }

    /** The volume keys stop the sound, as they do for a call. */
    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode != KeyEvent.KEYCODE_VOLUME_DOWN && keyCode != KeyEvent.KEYCODE_VOLUME_UP) return super.onKeyDown(keyCode, event)
        mute()
        return true
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) seen = true
    }

    /** So does the power button. Before it was on screen, the screen is only just coming on. */
    override fun onStop() {
        if (seen && !getSystemService(PowerManager::class.java).isInteractive) mute()
        super.onStop()
    }

    private fun mute() {
        notice?.let { Ringing.instance?.silence(it.key, look = true) }
        window.clearFlags(LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    @Deprecated("Android 12 and older")
    override fun onBackPressed() = later()

    private fun later() {
        notice?.let { Ringing.instance?.silence(it.key) }
        finish()
    }

    /** Do [work] with the phone unlocked; nothing happens when the user doesn't unlock it. */
    private fun unlocked(work: () -> Unit) {
        if (!keyguard.isKeyguardLocked) return work()
        keyguard.requestDismissKeyguard(this, object : KeyguardManager.KeyguardDismissCallback() {
            override fun onDismissSucceeded() = work()
        })
    }

    fun show(notice: Notice) {
        this.notice = notice
        val dark = Screen.dark
        val ink = if (dark) 0xFFECECF1.toInt() else 0xFF17181C.toInt()
        val muted = if (dark) 0xFF9A9CA8.toInt() else 0xFF62646F.toInt()
        val ground = if (dark) 0xFF0B0C0F.toInt() else 0xFFFCFCFD.toInt()
        val line = if (dark) 0xFF2A2C34.toInt() else 0xFFDCDDE3.toInt()
        // What the lock screen may not say, this doesn't either.
        val hidden = keyguard.isKeyguardLocked && keyguard.isKeyguardSecure &&
            Settings.Secure.getInt(contentResolver, "lock_screen_allow_private_notifications", 1) == 0

        fun text(of: String, size: Float, color: Int) = TextView(this).apply {
            text = of
            textSize = size
            setTextColor(color)
            gravity = Gravity.CENTER
        }
        val accent = 0xFF000000.toInt() or notice.color.toInt()
        val mark = ImageView(this).apply {
            setImageResource(if (notice.look == NoticeLook.PERMISSION) R.drawable.ic_stat_permission else R.drawable.ic_stat_question)
            imageTintList = ColorStateList.valueOf(accent)
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(accent and 0x00FFFFFF or 0x26000000)
            }
            setPadding(dp(20), dp(20), dp(20), dp(20))
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        val context = text(if (hidden) "Mothr" else notice.context, 14f, muted).apply {
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
        }
        val title = text(if (hidden) "An agent needs you" else notice.title, 24f, ink).apply { typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL) }
        val body = text(if (hidden) "Unlock your phone to see the question." else notice.body, 16f, if (hidden) muted else ink)

        val top = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            addView(mark, LinearLayout.LayoutParams(dp(72), dp(72)).apply { bottomMargin = dp(24) })
            addView(context, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(8) })
            addView(title, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(16) })
            addView(body, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        val scroll = ScrollView(this).apply {
            isFillViewport = true
            addView(top)
        }

        fun button(label: String, filled: Boolean, press: () -> Unit) = text(label, 16f, if (filled) ground else ink).apply {
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            minHeight = dp(52)
            setPadding(dp(16), dp(12), dp(16), dp(12))
            val shape = GradientDrawable().apply {
                cornerRadius = dp(14).toFloat()
                if (filled) setColor(ink) else setColor(ground)
                if (!filled) setStroke(dp(1), line)
            }
            background = RippleDrawable(ColorStateList.valueOf(muted and 0x00FFFFFF or 0x40000000), shape, null)
            isClickable = true
            isFocusable = true
            accessibilityDelegate = ButtonRole
            setOnClickListener { press() }
        }
        val buttons = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        fun add(view: View) = buttons.addView(view, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(10) })
        if (!hidden) {
            for (reply in notice.replies) {
                add(button(reply.label, reply.allow) { unlocked { reply(notice, reply.command) } })
            }
        }
        // The two buttons every phone has, where it has them.
        fun round(image: Int, color: Int, label: String, press: () -> Unit) = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            val disc = ImageView(this@RingActivity).apply {
                setImageResource(image)
                scaleType = ImageView.ScaleType.CENTER
                val shape = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(color)
                }
                background = RippleDrawable(ColorStateList.valueOf(0x40FFFFFF), shape, null)
                contentDescription = label
                isClickable = true
                isFocusable = true
                accessibilityDelegate = ButtonRole
                setOnClickListener { press() }
            }
            addView(disc, LinearLayout.LayoutParams(dp(72), dp(72)))
            addView(
                text(label, 14f, muted).apply { importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO },
                LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(8) },
            )
        }
        val calls = LinearLayout(this).apply {
            addView(round(R.drawable.ic_call_decline, 0xFFDC3B3B.toInt(), "Decline", ::later), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(round(R.drawable.ic_call_answer, 0xFF1F9D55.toInt(), "Answer", ::take), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }
        buttons.addView(calls, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(28), 0, dp(20)) })

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(ground)
            addView(scroll, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(buttons, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            view.setPadding(bars.left + dp(24), bars.top + dp(24), bars.right + dp(24), bars.bottom + dp(16))
            WindowInsetsCompat.CONSUMED
        }
        setContentView(root)
        title.accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE
    }

    private fun reply(notice: Notice, command: String) {
        // Rust takes the notification away, and with it the ring.
        thread { answer(notice.key, notice.computer, notice.chat, command) }
        finish()
    }

    private fun open(notice: Notice) {
        Ringing.instance?.taken(notice.key)
        try {
            startActivity(AndroidNotifier.openIntent(this, notice))
        } catch (e: ActivityNotFoundException) {
            Log.w("mothr", "nothing opens ${notice.url}", e)
        }
        finish()
    }

    internal companion object {
        const val EXTRA_ANSWER = "answer"
    }

    private object ButtonRole : View.AccessibilityDelegate() {
        override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
            super.onInitializeAccessibilityNodeInfo(host, info)
            info.className = "android.widget.Button"
        }
    }
}

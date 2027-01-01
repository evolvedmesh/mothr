package dev.mothr.mobile

import android.annotation.SuppressLint
import android.content.Intent
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import dev.gpui.mobile.GpuiInputActivity
import dev.mothr.bridge.back
import dev.mothr.bridge.openChat
import dev.mothr.bridge.openLink
import dev.mothr.bridge.resumed
import dev.mothr.bridge.seen
import dev.mothr.bridge.setFontScale
import dev.mothr.bridge.setInsets
import dev.mothr.mobile.shell.EXTRA_CHAT
import dev.mothr.mobile.shell.EXTRA_COMPUTER
import dev.mothr.mobile.shell.EXTRA_KEY
import dev.mothr.mobile.shell.Screen
import kotlin.concurrent.thread

/**
 * The surface Mothr is drawn on, edge to edge. GPUI outlives this activity: a new one after the
 * app was swiped away shows the same window again.
 */
class MainActivity : GpuiInputActivity(), Screen.BackListener {
    private lateinit var surface: SurfaceView

    override fun onCreate(savedInstanceState: Bundle?) {
        installSplashScreen().setKeepOnScreenCondition { !Gpui.ready() }
        super.onCreate(savedInstanceState)
        Screen.attach(this)
        Gpui.attach(this)

        WindowCompat.setDecorFitsSystemWindows(window, false)
        surface = SurfaceView(this)
        surface.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {}

            // Always follows surfaceCreated, too.
            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) =
                Gpui.surfaceChanged(holder.surface, resources.displayMetrics.density)

            override fun surfaceDestroyed(holder: SurfaceHolder) = Gpui.surfaceDestroyed(holder.surface)
        })
        @SuppressLint("ClickableViewAccessibility") // GPUI has an accessibility tree of its own.
        surface.setOnTouchListener { _, event -> touch(event) }
        setContentView(surface)

        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { view, insets ->
            // The system reports where the keyboard ends up before it moves there.
            if (!keyboardMoving) laidOut(insets)
            if (keyboardWanted && insets.getInsets(WindowInsetsCompat.Type.ime()).bottom == 0) checkKeyboardSoon(KEYBOARD_SETTLE_MS)
            ViewCompat.onApplyWindowInsets(view, insets)
        }
        ViewCompat.setWindowInsetsAnimationCallback(window.decorView, KeyboardMotion())
        backInsideChanged()
        setFontScale(resources.configuration.fontScale)
        if (savedInstanceState == null) handle(intent)
    }

    /** What the system covers, now. */
    private fun laidOut(insets: WindowInsetsCompat) {
        val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
        val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
        val d = resources.displayMetrics.density
        setInsets(bars.top / d, bars.right / d, bars.bottom / d, bars.left / d, keyboard / d)
    }

    private var keyboardMoving = false

    /** Has the screen move along with the keyboard, frame by frame. */
    private inner class KeyboardMotion : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
        private fun ofKeyboard(animation: WindowInsetsAnimationCompat) = animation.typeMask and WindowInsetsCompat.Type.ime() != 0

        override fun onPrepare(animation: WindowInsetsAnimationCompat) {
            if (ofKeyboard(animation)) keyboardMoving = true
        }

        override fun onProgress(insets: WindowInsetsCompat, running: MutableList<WindowInsetsAnimationCompat>): WindowInsetsCompat {
            if (keyboardMoving) laidOut(insets)
            return insets
        }

        override fun onEnd(animation: WindowInsetsAnimationCompat) {
            if (!ofKeyboard(animation)) return
            keyboardMoving = false
            ViewCompat.getRootWindowInsets(window.decorView)?.let(::laidOut)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handle(intent)
    }

    /** A tapped notification opens its chat; `mothr://pair?link=…` carries a pairing link. */
    private fun handle(intent: Intent?) {
        intent ?: return
        // Reopened from the recent apps: the intent is the one that first started it.
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        val chat = intent.getStringExtra(EXTRA_CHAT)
        val computer = intent.getStringExtra(EXTRA_COMPUTER).orEmpty()
        if (chat != null) openChat(computer, chat)
        intent.getStringExtra(EXTRA_KEY)?.let { key -> thread { seen(key, computer) } }
        val uri = intent.data?.takeIf { it.isHierarchical }
        uri?.getQueryParameter("link")?.let { openLink(it) }
    }

    override fun onResume() {
        super.onResume()
        Gpui.active(true)
        resumed()
    }

    override fun onPause() {
        Gpui.active(false)
        super.onPause()
    }

    override fun onDestroy() {
        keyboardCheck.removeCallbacksAndMessages(null)
        Screen.detach(this)
        super.onDestroy()
    }

    /** The activity handles these changes itself, so what is on screen stays. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        Gpui.configuration(newConfig.uiMode)
        setFontScale(newConfig.fontScale)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        Screen.answered(requestCode, resultCode, data)
    }

    // Back

    private var backCallback: Any? = null

    /**
     * Without a callback, Android leaves the app by itself and shows the home screen behind it
     * while the finger moves.
     */
    override fun backInsideChanged() {
        if (Build.VERSION.SDK_INT < 33) return
        val listening = backCallback as OnBackInvokedCallback?
        if (Screen.backInside && listening == null) {
            val callback = OnBackInvokedCallback(::goBack)
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback)
            backCallback = callback
        } else if (!Screen.backInside && listening != null) {
            onBackInvokedDispatcher.unregisterOnBackInvokedCallback(listening)
            backCallback = null
        }
    }

    private fun goBack() {
        if (!back()) moveTaskToBack(true)
    }

    @Deprecated("Android 12 and older")
    override fun onBackPressed() = goBack()

    // Input

    private fun touch(event: MotionEvent): Boolean {
        val n = event.pointerCount
        Gpui.touch(
            event.actionMasked,
            event.actionIndex,
            IntArray(n) { event.getPointerId(it) },
            FloatArray(n * 2) { if (it % 2 == 0) event.getX(it / 2) else event.getY(it / 2) },
        )
        return true
    }

    /**
     * Real keyboards. Text goes through the text input like the on-screen keyboard's while a
     * field has it; everything else (Enter, arrows, shortcuts) is a key press for GPUI.
     */
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.isSystem || event.action == KeyEvent.ACTION_MULTIPLE) return super.dispatchKeyEvent(event)
        val text = event.unicodeChar >= ' '.code && !event.isCtrlPressed && !event.isMetaPressed
        if (text && gpuiIsTyping()) return super.dispatchKeyEvent(event)
        Gpui.key(event.keyCode, event.action, event.metaState)
        return true
    }

    // The on-screen keyboard. GPUI asks for it through these two; when the user or the system
    // closes it, only the insets say so, and GPUI has to know to open it again at the next tap.

    private var keyboardWanted = false
    private val keyboardCheck = Handler(Looper.getMainLooper())

    override fun gpuiShowInput(session: Long, text: String, start: Int, end: Int, inputType: Int, imeOptions: Int, raw: Boolean) {
        super.gpuiShowInput(session, text, start, end, inputType, imeOptions, raw)
        runOnUiThread {
            keyboardWanted = true
            // Asking can come to nothing (just after a resume, say). Then no insets change either.
            checkKeyboardSoon(KEYBOARD_SHOW_MS)
        }
    }

    override fun gpuiHideKeyboard(session: Long) {
        super.gpuiHideKeyboard(session)
        runOnUiThread { keyboardWanted = false }
    }

    private fun checkKeyboardSoon(after: Long) {
        keyboardCheck.removeCallbacksAndMessages(null)
        keyboardCheck.postDelayed({
            val shown = ViewCompat.getRootWindowInsets(window.decorView)?.isVisible(WindowInsetsCompat.Type.ime()) == true
            if (keyboardWanted && !shown && hasWindowFocus()) {
                keyboardWanted = false
                gpuiKeyboardClosed()
            }
        }, after)
    }

    private companion object {
        /** Moving to another field hides and shows the keyboard in a row. */
        const val KEYBOARD_SETTLE_MS = 500L
        const val KEYBOARD_SHOW_MS = 900L
    }
}

package dev.mothr.mobile.shell

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import dev.mothr.bridge.Notice
import dev.mothr.bridge.seen
import kotlin.concurrent.thread

/**
 * Opens the web page a notification is about, and has every device know that it was read. Shows
 * nothing itself: Android lets only an activity open another from a notification.
 */
class LinkActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val key = intent.getStringExtra(EXTRA_KEY).orEmpty()
        val computer = intent.getStringExtra(EXTRA_COMPUTER).orEmpty()
        // A button leaves its notification up.
        AndroidNotifier.remove(this, key)
        thread { seen(key, computer) }
        intent.data?.let {
            try {
                startActivity(Intent(Intent.ACTION_VIEW, it).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            } catch (_: ActivityNotFoundException) {
                // No browser on this phone.
            }
        }
        finish()
    }

    internal companion object {
        fun intent(context: Context, notice: Notice): Intent = Intent(context, LinkActivity::class.java)
            .setData(Uri.parse(notice.url))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            .putExtra(EXTRA_KEY, notice.key)
            .putExtra(EXTRA_COMPUTER, notice.computer)
    }
}

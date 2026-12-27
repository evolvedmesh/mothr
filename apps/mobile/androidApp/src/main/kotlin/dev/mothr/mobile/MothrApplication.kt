package dev.mothr.mobile

import android.app.Application
import dev.mothr.mobile.shell.installShell

/**
 * Hands the device to Rust before an activity, the connection service or a receiver needs it.
 * Paired computers are connected from here on, with or without a screen.
 */
class MothrApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        installShell(this)
    }
}

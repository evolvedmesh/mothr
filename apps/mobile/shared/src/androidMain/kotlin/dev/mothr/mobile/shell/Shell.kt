package dev.mothr.mobile.shell

import android.app.Application
import dev.mothr.bridge.install

/** Hand everything Android does for the app to Rust. Once, from `Application.onCreate`. */
fun installShell(app: Application) {
    Screen.watch(app)
    install(AndroidDevice(app), AndroidNotifier(app), AndroidUpdater(app))
}

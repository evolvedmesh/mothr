package dev.mothr.mobile

import android.app.Activity
import android.view.Surface

/** GPUI, on a thread of its own in libmothr.so (`crates/mothr-mobile/src/android.rs`). */
object Gpui {
    init {
        System.loadLibrary("mothr")
    }

    @JvmStatic external fun attach(activity: Activity)
    @JvmStatic external fun ready(): Boolean
    @JvmStatic external fun surfaceChanged(surface: Surface, scale: Float)
    @JvmStatic external fun surfaceDestroyed(surface: Surface)
    @JvmStatic external fun active(on: Boolean)
    @JvmStatic external fun configuration(uiMode: Int)
    @JvmStatic external fun touch(action: Int, index: Int, ids: IntArray, at: FloatArray)
    @JvmStatic external fun key(code: Int, action: Int, meta: Int)
}

//! The activity's side of GPUI on Android: `dev.mothr.mobile.Gpui` hands over its surface, touches
//! and keys here.
//!
//! GPUI runs on a thread that lives as long as the process, not the activity (gpui-mobile's
//! `host`). The connection service keeps the process going after the activity is swiped away, and
//! the next activity then gets the same window back, with the chat that was open in it.

use gpui_mobile::android::host::{self, HostId, Pointer};
use jni::objects::{JClass, JFloatArray, JIntArray, JObject};
use jni::{EnvUnowned, errors::LogErrorAndDefault};
use ndk::native_window::NativeWindow;
use std::sync::atomic::{AtomicBool, Ordering};

/// The one window there is; every activity shows it.
const HOST: HostId = 1;

static READY: AtomicBool = AtomicBool::new(false);

fn window(env: &jni::Env<'_>, surface: &JObject<'_>) -> Option<NativeWindow> {
    // SAFETY: called from Java with a live `Surface`.
    unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) }
}

/// Where a `NativeActivity` would start the app. There is none here, but android-activity (inside
/// gpui-mobile) refers to it, and the library wouldn't load without.
#[unsafe(no_mangle)]
fn android_main() {}

/// From every `onCreate`: which activity is on, and GPUI's thread if it isn't running yet.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_attach<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, activity: JObject<'l>) {
    env.with_env(|env| -> jni::errors::Result<()> {
        if let Err(e) = host::set_activity(env, HOST, &activity) {
            log::error!("activity: {e}");
        }
        host::on_open_window(|_, cx| {
            crate::start(cx);
            READY.store(true, Ordering::Release);
        });
        host::start_with_assets(mothr_pocket::Assets, |_| {});
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

/// Whether there is something to draw (the splash screen stays until then).
#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_ready<'l>(_: EnvUnowned<'l>, _: JClass<'l>) -> bool {
    READY.load(Ordering::Acquire)
}

/// A new surface, or a new size for the one GPUI has.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_surfaceChanged<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, surface: JObject<'l>, scale: f32) {
    env.with_env(|env| -> jni::errors::Result<()> {
        if let Some(window) = window(env, &surface) {
            host::surface_created(HOST, window, scale);
        }
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

/// Returns once GPUI has let go of the surface.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_surfaceDestroyed<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, surface: JObject<'l>) {
    env.with_env(|env| -> jni::errors::Result<()> {
        if let Some(window) = window(env, &surface) {
            // The next activity's surface can come before the last one's is gone.
            host::surface_destroyed_for(HOST, window.ptr().as_ptr());
        }
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_active<'l>(_: EnvUnowned<'l>, _: JClass<'l>, on: bool) {
    if on { host::resumed(HOST) } else { host::paused(HOST) }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_configuration<'l>(_: EnvUnowned<'l>, _: JClass<'l>, ui_mode: i32) {
    host::configuration_changed(ui_mode);
}

/// A `MotionEvent`: the ids of its pointers, and their x and y one after the other.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_touch<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    action: i32,
    index: i32,
    ids: JIntArray<'l>,
    at: JFloatArray<'l>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let mut id = vec![0; ids.len(env)?];
        ids.get_region(env, 0, &mut id)?;
        let mut xy = vec![0.0; at.len(env)?];
        at.get_region(env, 0, &mut xy)?;
        let pointers: Vec<Pointer> = id.iter().zip(xy.as_chunks().0).map(|(&id, &[x, y])| Pointer { id, x, y }).collect();
        host::motion_event(action as u32, index as usize, &pointers);
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

/// A key of a real keyboard: 0 down, 1 up.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_mothr_mobile_Gpui_key<'l>(_: EnvUnowned<'l>, _: JClass<'l>, code: i32, action: i32, meta: i32) {
    host::key(code, action, meta);
}

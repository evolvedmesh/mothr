// gpui-mobile's entry points for an iOS host (vendor/gpui-mobile/src/ios/ffi.rs). They are in the
// Rust library inside MothrShared.
#import <UIKit/UIKit.h>
#include <stdbool.h>

/// Starts GPUI with the app `registerIosApp()` registered.
void gpui_ios_run_demo(void);
void *gpui_ios_get_window(void);
/// Draws a frame when one is due. `false`: nothing moves, wait for the waker.
bool gpui_ios_request_frame(void *window);
void gpui_ios_set_frame_waker(void *window, void (*waker)(void *context), void *context);

void gpui_ios_will_enter_foreground(void *app);
void gpui_ios_did_become_active(void *app);
void gpui_ios_will_resign_active(void *app);
void gpui_ios_did_enter_background(void *app);
void gpui_ios_will_terminate(void *app);

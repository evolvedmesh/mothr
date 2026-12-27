import MothrShared
import UIKit

/// The whole native side of the iOS app: hand the device to Rust (IosShell.kt), run GPUI, drive
/// its frames, and pass on what UIKit says. Every screen is drawn by crates/mothr-pocket.
@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    private var gpui: UnsafeMutableRawPointer?
    private var frames: CADisplayLink?
    private var keyboard: CGFloat = 0
    private var insets: UIEdgeInsets?
    private var reportedKeyboard: CGFloat = 0

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        IosShellKt.startMothr()
        gpui_ios_run_demo()
        gpui = gpui_ios_get_window()
        NotificationCenter.default.addObserver(
            self, selector: #selector(keyboardMoved),
            name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
        // iOS starts the app in the background too, for a refresh.
        if application.applicationState != .background { startFrames() }
        return true
    }

    // MARK: Frames

    /// GPUI says after each frame whether it wants another. The link rests in between until the
    /// waker starts it again, so a still screen costs nothing.
    private func startFrames() {
        guard frames == nil, let gpui else { return }
        let link = CADisplayLink(target: self, selector: #selector(frame))
        link.add(to: .main, forMode: .common)
        frames = link
        gpui_ios_set_frame_waker(gpui, { context in
            let app = Unmanaged<AppDelegate>.fromOpaque(context!).takeUnretainedValue()
            app.frames?.isPaused = false
        }, Unmanaged.passUnretained(self).toOpaque())
    }

    private func stopFrames() {
        frames?.invalidate()
        frames = nil
    }

    @objc private func frame() {
        reportInsets()
        if let gpui, !gpui_ios_request_frame(gpui) { frames?.isPaused = true }
    }

    // MARK: Insets

    private var screen: UIWindow? {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).first(where: \.isKeyWindow)
            ?? UIApplication.shared.windows.first
    }

    /// A turned device resizes the window, which draws a frame: the insets are read there.
    private func reportInsets() {
        guard let now = screen?.safeAreaInsets, now != insets || keyboard != reportedKeyboard else { return }
        insets = now
        reportedKeyboard = keyboard
        IosShellKt.reportInsets(top: now.top, right: now.right, bottom: now.bottom, left: now.left, keyboard: keyboard)
    }

    @objc private func keyboardMoved(_ note: Notification) {
        guard let screen, let end = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
        // A floating keyboard on an iPad covers nothing the app could move out of the way.
        let frame = screen.convert(end, from: nil)
        keyboard = frame.maxY >= screen.bounds.maxY ? max(0, screen.bounds.maxY - frame.minY) : 0
        reportInsets()
    }

    // MARK: Lifecycle

    func applicationWillEnterForeground(_ application: UIApplication) {
        gpui_ios_will_enter_foreground(nil)
        startFrames()
    }

    func applicationDidBecomeActive(_ application: UIApplication) {
        gpui_ios_did_become_active(nil)
        startFrames()
        IosShellKt.enteredForeground()
    }

    func applicationWillResignActive(_ application: UIApplication) {
        gpui_ios_will_resign_active(nil)
    }

    func applicationDidEnterBackground(_ application: UIApplication) {
        gpui_ios_did_enter_background(nil)
        stopFrames()
        IosShellKt.enteredBackground()
    }

    func applicationWillTerminate(_ application: UIApplication) {
        stopFrames()
        gpui_ios_will_terminate(nil)
    }

    /// `mothr://pair?link=…`
    func application(_ app: UIApplication, open url: URL, options: [UIApplication.OpenURLOptionsKey: Any] = [:]) -> Bool {
        IosShellKt.openedUrl(url: url)
    }
}

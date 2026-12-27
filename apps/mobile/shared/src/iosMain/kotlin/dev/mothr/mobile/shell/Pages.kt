@file:OptIn(ExperimentalForeignApi::class, BetaInteropApi::class)

package dev.mothr.mobile.shell

import dev.mothr.bridge.SharedFile
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.readValue
import platform.CoreGraphics.CGRectZero
import platform.Foundation.NSURL
import platform.UIKit.NSLayoutConstraint
import platform.UIKit.UIAction
import platform.UIKit.UIApplication
import platform.UIKit.UIBarButtonItem
import platform.UIKit.UIBarButtonSystemItem
import platform.UIKit.UIColor
import platform.UIKit.UINavigationBar
import platform.UIKit.UINavigationItem
import platform.UIKit.UIView
import platform.UIKit.UIViewController
import platform.UIKit.bottomAnchor
import platform.UIKit.leadingAnchor
import platform.UIKit.safeAreaLayoutGuide
import platform.UIKit.systemBackgroundColor
import platform.UIKit.topAnchor
import platform.UIKit.trailingAnchor
import platform.UIKit.translatesAutoresizingMaskIntoConstraints
import platform.WebKit.WKNavigationAction
import platform.WebKit.WKNavigationActionPolicy
import platform.WebKit.WKNavigationDelegateProtocol
import platform.WebKit.WKNavigationTypeLinkActivated
import platform.WebKit.WKNavigationTypeOther
import platform.WebKit.WKWebView
import platform.WebKit.WKWebViewConfiguration
import platform.WebKit.WKWebsiteDataStore
import platform.darwin.NSObject

/** Lays out a screen of its own: a title and a close button, and [content] below them. */
internal fun UIViewController.layOut(heading: String, content: UIView, close: () -> Unit) {
    view.backgroundColor = UIColor.systemBackgroundColor
    val item = UINavigationItem(title = heading)
    item.leftBarButtonItem = UIBarButtonItem(
        barButtonSystemItem = UIBarButtonSystemItem.UIBarButtonSystemItemClose,
        primaryAction = UIAction.actionWithHandler { close() },
    )
    val bar = UINavigationBar()
    bar.setItems(listOf(item))
    for (part in listOf(bar, content)) {
        part.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(part)
    }
    NSLayoutConstraint.activateConstraints(
        listOf(
            bar.topAnchor.constraintEqualToAnchor(view.safeAreaLayoutGuide.topAnchor),
            bar.leadingAnchor.constraintEqualToAnchor(view.leadingAnchor),
            bar.trailingAnchor.constraintEqualToAnchor(view.trailingAnchor),
            content.topAnchor.constraintEqualToAnchor(bar.bottomAnchor),
            content.leadingAnchor.constraintEqualToAnchor(view.leadingAnchor),
            content.trailingAnchor.constraintEqualToAnchor(view.trailingAnchor),
            content.bottomAnchor.constraintEqualToAnchor(view.bottomAnchor),
        ),
    )
}

/**
 * A web page or a PDF an agent made. Its scripts run without an origin and without stored data,
 * and nothing in it can take the view anywhere else.
 */
internal class PageController(private val heading: String, private val file: SharedFile) :
    UIViewController(nibName = null, bundle = null) {
    private val links = Links()
    private val web = WKWebView(
        frame = CGRectZero.readValue(),
        configuration = WKWebViewConfiguration().apply { websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore() },
    )

    override fun viewDidLoad() {
        super.viewDidLoad()
        layOut(heading, web) { dismissViewControllerAnimated(true, null) }
        web.navigationDelegate = links
        web.loadData(file.bytes.toData(), file.mime.substringBefore(';'), "utf-8", NSURL(string = "about:blank"))
    }
}

private class Links : NSObject(), WKNavigationDelegateProtocol {
    private var loaded = false

    override fun webView(
        webView: WKWebView,
        decidePolicyForNavigationAction: WKNavigationAction,
        decisionHandler: (WKNavigationActionPolicy) -> Unit,
    ) {
        val url = decidePolicyForNavigationAction.request.URL
        val type = decidePolicyForNavigationAction.navigationType
        val inFrame = decidePolicyForNavigationAction.targetFrame?.mainFrame == false
        val first = !loaded && type == WKNavigationTypeOther
        if (first) loaded = true
        if (type == WKNavigationTypeLinkActivated && url?.scheme in setOf("http", "https")) {
            UIApplication.sharedApplication.openURL(url!!, emptyMap<Any?, Any>(), null)
        }
        decisionHandler(
            if (first || (inFrame && type == WKNavigationTypeOther)) WKNavigationActionPolicy.WKNavigationActionPolicyAllow
            else WKNavigationActionPolicy.WKNavigationActionPolicyCancel,
        )
    }
}

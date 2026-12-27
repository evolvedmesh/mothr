@file:OptIn(ExperimentalForeignApi::class, BetaInteropApi::class)

package dev.mothr.mobile.shell

import dev.mothr.bridge.SharedFile
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.ExperimentalForeignApi
import platform.AVFoundation.AVCaptureConnection
import platform.AVFoundation.AVCaptureDevice
import platform.AVFoundation.AVCaptureDeviceInput
import platform.AVFoundation.AVCaptureMetadataOutput
import platform.AVFoundation.AVCaptureMetadataOutputObjectsDelegateProtocol
import platform.AVFoundation.AVCaptureOutput
import platform.AVFoundation.AVCaptureSession
import platform.AVFoundation.AVCaptureVideoPreviewLayer
import platform.AVFoundation.AVLayerVideoGravityResizeAspectFill
import platform.AVFoundation.AVMediaTypeVideo
import platform.AVFoundation.AVMetadataMachineReadableCodeObject
import platform.AVFoundation.AVMetadataObjectTypeQRCode
import platform.AVFoundation.requestAccessForMediaType
import platform.Foundation.NSData
import platform.Foundation.NSItemProvider
import platform.Foundation.NSURL
import platform.Foundation.dataWithContentsOfURL
import platform.PhotosUI.PHPickerConfiguration
import platform.PhotosUI.PHPickerConfigurationAssetRepresentationModeCompatible
import platform.PhotosUI.PHPickerFilter
import platform.PhotosUI.PHPickerResult
import platform.PhotosUI.PHPickerViewController
import platform.PhotosUI.PHPickerViewControllerDelegateProtocol
import platform.UIKit.UIDocumentPickerDelegateProtocol
import platform.UIKit.UIDocumentPickerViewController
import platform.UIKit.UIModalPresentationFullScreen
import platform.UIKit.UIView
import platform.UIKit.UIViewController
import platform.UniformTypeIdentifiers.UTType
import platform.UniformTypeIdentifiers.UTTypeItem
import platform.UniformTypeIdentifiers.loadDataRepresentationForContentType
import platform.darwin.NSObject
import platform.darwin.dispatch_get_main_queue

/** UIKit holds its delegates weakly; the one of the picker on screen lives here. */
private var delegate: NSObject? = null

private fun show(controller: UIViewController): Boolean {
    val front = front() ?: return false
    front.presentViewController(controller, animated = true, completion = null)
    return true
}

// Photos: the system's picker, which needs no permission.

internal fun pickPhotos(): List<SharedFile> = ask { answer ->
    val configuration = PHPickerConfiguration()
    configuration.filter = PHPickerFilter.imagesFilter
    configuration.selectionLimit = 10
    // JPEG for what an iPhone keeps as HEIC, which agents don't read.
    configuration.preferredAssetRepresentationMode = PHPickerConfigurationAssetRepresentationModeCompatible
    val picker = PHPickerViewController(configuration)
    val picked = PhotosPicked(answer)
    delegate = picked
    picker.delegate = picked
    if (!show(picker)) answer(emptyList())
} ?: emptyList()

private class PhotosPicked(private val answer: (List<SharedFile>) -> Unit) : NSObject(), PHPickerViewControllerDelegateProtocol {
    override fun picker(picker: PHPickerViewController, didFinishPicking: List<*>) {
        picker.dismissViewControllerAnimated(true, null)
        val items = didFinishPicking.filterIsInstance<PHPickerResult>().map { it.itemProvider }
        val files = arrayOfNulls<SharedFile>(items.size)
        var left = items.size
        if (left == 0) answer(emptyList())
        items.forEachIndexed { i, item ->
            load(item) { file ->
                files[i] = file
                if (--left == 0) answer(files.filterNotNull())
            }
        }
    }

    private fun load(item: NSItemProvider, then: (SharedFile?) -> Unit) {
        val type = item.registeredTypeIdentifiers.filterIsInstance<String>().firstNotNullOfOrNull(UTType::typeWithIdentifier)
            ?: return then(null)
        item.loadDataRepresentationForContentType(type) { data, _ ->
            val file = data?.let {
                val name = item.suggestedName ?: "photo"
                val extension = type.preferredFilenameExtension
                SharedFile(
                    if (extension == null || name.endsWith(".$extension")) name else "$name.$extension",
                    type.preferredMIMEType ?: "image/jpeg",
                    it.toBytes(),
                )
            }
            onMain { then(file) }
        }
    }
}

// Files

internal fun pickDocuments(): List<SharedFile> = ask { answer ->
    val picker = UIDocumentPickerViewController(forOpeningContentTypes = listOf(UTTypeItem), asCopy = true)
    picker.allowsMultipleSelection = true
    val picked = DocumentsPicked(answer)
    delegate = picked
    picker.delegate = picked
    if (!show(picker)) answer(emptyList())
} ?: emptyList()

private class DocumentsPicked(private val answer: (List<SharedFile>) -> Unit) : NSObject(), UIDocumentPickerDelegateProtocol {
    override fun documentPicker(controller: UIDocumentPickerViewController, didPickDocumentsAtURLs: List<*>) =
        answer(didPickDocumentsAtURLs.filterIsInstance<NSURL>().mapNotNull(::read))

    override fun documentPickerWasCancelled(controller: UIDocumentPickerViewController) = answer(emptyList())

    private fun read(url: NSURL): SharedFile? {
        val data = NSData.dataWithContentsOfURL(url) ?: return null
        val mime = url.pathExtension?.let { UTType.typeWithFilenameExtension(it) }?.preferredMIMEType
        return SharedFile(url.lastPathComponent ?: "file", mime ?: "application/octet-stream", data.toBytes())
    }
}

// The camera

internal fun scanCode(): String? {
    // Waits for the system's question, and answers at once when it was asked before.
    val allowed = ask { answer -> AVCaptureDevice.requestAccessForMediaType(AVMediaTypeVideo, answer) }
    if (allowed != true) return null
    return ask { answer ->
        val scanner = ScanController(answer)
        scanner.modalPresentationStyle = UIModalPresentationFullScreen
        if (!show(scanner)) answer(null)
    }
}

/** The camera with a close button; answers once. */
private class ScanController(private val answer: (String?) -> Unit) : UIViewController(nibName = null, bundle = null) {
    private val content = UIView()
    private val session = AVCaptureSession()
    private val preview = AVCaptureVideoPreviewLayer(session = session)
    private val found = Codes(::finish)
    private var finished = false

    override fun viewDidLoad() {
        super.viewDidLoad()
        layOut("Scan the code in Mothr", content) { finish(null) }
        val camera = AVCaptureDevice.defaultDeviceWithMediaType(AVMediaTypeVideo) ?: return
        val input = AVCaptureDeviceInput.deviceInputWithDevice(camera, null) ?: return
        val output = AVCaptureMetadataOutput()
        if (!session.canAddInput(input) || !session.canAddOutput(output)) return
        session.addInput(input)
        session.addOutput(output)
        output.setMetadataObjectsDelegate(found, dispatch_get_main_queue())
        output.metadataObjectTypes = listOf(AVMetadataObjectTypeQRCode)
        preview.videoGravity = AVLayerVideoGravityResizeAspectFill
        content.layer.addSublayer(preview)
        // Starting blocks until the camera runs.
        background { session.startRunning() }
    }

    override fun viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        preview.frame = content.bounds
    }

    private fun finish(code: String?) {
        if (finished) return
        finished = true
        background { session.stopRunning() }
        dismissViewControllerAnimated(true) { answer(code) }
    }
}

private class Codes(private val found: (String) -> Unit) : NSObject(), AVCaptureMetadataOutputObjectsDelegateProtocol {
    override fun captureOutput(output: AVCaptureOutput, didOutputMetadataObjects: List<*>, fromConnection: AVCaptureConnection) {
        didOutputMetadataObjects.firstNotNullOfOrNull { (it as? AVMetadataMachineReadableCodeObject)?.stringValue }?.let(found)
    }
}

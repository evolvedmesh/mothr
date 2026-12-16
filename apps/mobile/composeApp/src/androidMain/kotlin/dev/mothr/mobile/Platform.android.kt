package dev.mothr.mobile

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import android.graphics.Color
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.window.DialogWindowProvider
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import java.io.File

/** The share sheet: the file goes to the cache folder and is handed over through a FileProvider. */
@Composable
actual fun rememberShareFile(): (name: String, mime: String, bytes: ByteArray) -> Unit {
    val context = LocalContext.current
    return remember(context) {
        { name, mime, bytes ->
            val dir = File(context.cacheDir, "shared").apply { mkdirs() }
            // A name from the computer can't leave the folder.
            val file = File(dir, name.substringAfterLast('/').substringAfterLast('\\').ifBlank { "artifact" })
            file.writeBytes(bytes)
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
            val send = Intent(Intent.ACTION_SEND).apply {
                type = mime.substringBefore(';')
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            context.startActivity(Intent.createChooser(send, file.name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
    }
}

@Composable
actual fun rememberShareText(): (text: String) -> Unit {
    val context = LocalContext.current
    return remember(context) {
        { text ->
            val send = Intent(Intent.ACTION_SEND).apply {
                type = "text/plain"
                putExtra(Intent.EXTRA_TEXT, text)
            }
            context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
    }
}

/** The system's "save as" picker: no storage permission, and the person picks the folder. */
@Composable
actual fun rememberSaveFile(): (name: String, mime: String, bytes: ByteArray) -> Unit {
    val context = LocalContext.current
    // The bytes wait here while the picker is open; the contract's MIME type is fixed, so it is
    // the generic one and the name's extension says the rest.
    val pending = remember { arrayOfNulls<ByteArray>(1) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("*/*")) { uri ->
        val bytes = pending[0]
        pending[0] = null
        if (uri == null || bytes == null) return@rememberLauncherForActivityResult
        val saved = runCatching { context.contentResolver.openOutputStream(uri)?.use { it.write(bytes) } != null }.getOrDefault(false)
        Mothr.model.toast = if (saved) "Saved" else "Couldn't save the file"
    }
    return remember(launcher) {
        { name, _, bytes ->
            pending[0] = bytes
            launcher.launch(name.substringAfterLast('/').substringAfterLast('\\').ifBlank { "image" })
        }
    }
}

@Composable
actual fun rememberOpenUrl(): (url: String) -> Unit {
    val context = LocalContext.current
    return remember(context) {
        { url ->
            // Only web addresses: the address comes from the computer's chat.
            if (url.startsWith("https://")) {
                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            }
        }
    }
}

@Composable
actual fun DialogSystemBars(lightBackground: Boolean) {
    val view = LocalView.current
    SideEffect {
        val window = (view.parent as? DialogWindowProvider)?.window ?: return@SideEffect
        val bars = WindowCompat.getInsetsController(window, view)
        bars.isAppearanceLightStatusBars = lightBackground
        bars.isAppearanceLightNavigationBars = lightBackground
    }
}

@Composable
actual fun ArtifactWebView(html: String, modifier: Modifier) {
    AndroidView(
        modifier = modifier,
        factory = { context ->
            WebView(context).apply {
                // Compose puts a view in with wrap-content params; a WebView so laid out resolves the
                // page's own percent and vh heights to zero (a design page showed only its first bar).
                layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
                // Drawn through a layer of its own, so it stays inside its bounds (without one it
                // first covers the whole dialog, header and status bar included).
                setLayerType(View.LAYER_TYPE_HARDWARE, null)
                setBackgroundColor(Color.WHITE)
                settings.javaScriptEnabled = true
                // The page is the agent's: no files, no content providers.
                settings.allowFileAccess = false
                settings.allowContentAccess = false
            }
        },
        update = { web ->
            if (web.tag != html) {
                web.tag = html
                web.loadDataWithBaseURL(null, html, "text/html", "utf-8", null)
            }
        },
    )
}

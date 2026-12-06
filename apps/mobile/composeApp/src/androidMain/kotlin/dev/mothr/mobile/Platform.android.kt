package dev.mothr.mobile

import android.content.Intent
import android.graphics.Color
import android.webkit.WebView
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.FileProvider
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
actual fun ArtifactWebView(html: String, modifier: Modifier) {
    AndroidView(
        modifier = modifier,
        factory = { context ->
            WebView(context).apply {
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

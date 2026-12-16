package dev.mothr.mobile

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** Sharing and web pages aren't wired up on iOS yet. */
@Composable
actual fun rememberShareFile(): (name: String, mime: String, bytes: ByteArray) -> Unit = { _, _, _ -> }

@Composable
actual fun rememberShareText(): (text: String) -> Unit = { _ -> }

@Composable
actual fun rememberSaveFile(): (name: String, mime: String, bytes: ByteArray) -> Unit = { _, _, _ -> }

@Composable
actual fun rememberOpenUrl(): (url: String) -> Unit = { _ -> }

@Composable
actual fun DialogSystemBars(lightBackground: Boolean) {}

@Composable
actual fun ArtifactWebView(html: String, modifier: Modifier) {
    Text("Open this page on the computer to see it.", style = type.body.copy(color = pal.textMuted), modifier = modifier.padding(20.dp))
}

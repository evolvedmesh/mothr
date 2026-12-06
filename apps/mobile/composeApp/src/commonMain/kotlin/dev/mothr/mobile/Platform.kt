package dev.mothr.mobile

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier

/** Hands a file to the system's share sheet: its name, MIME type and bytes. */
@Composable
expect fun rememberShareFile(): (name: String, mime: String, bytes: ByteArray) -> Unit

/** A web page the agent made, shown in the platform's web view (scripts run, nothing else is reachable). */
@Composable
expect fun ArtifactWebView(html: String, modifier: Modifier)

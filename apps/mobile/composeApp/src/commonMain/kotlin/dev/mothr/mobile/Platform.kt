package dev.mothr.mobile

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier

/** Hands a file to the system's share sheet: its name, MIME type and bytes. */
@Composable
expect fun rememberShareFile(): (name: String, mime: String, bytes: ByteArray) -> Unit

/** Hands text (a message, a link) to the system's share sheet. */
@Composable
expect fun rememberShareText(): (text: String) -> Unit

/** Asks where to save a file (the system's file picker) and writes it there; says how it went. */
@Composable
expect fun rememberSaveFile(): (name: String, mime: String, bytes: ByteArray) -> Unit

/** Opens an address in the phone's browser (claude.ai pages need their own sign-in). */
@Composable
expect fun rememberOpenUrl(): (url: String) -> Unit

/**
 * In a dialog's content: the system bars' icons for a page that is light ([lightBackground]) or
 * dark. A dialog is a window of its own and doesn't follow the app's setting. Nothing outside one.
 */
@Composable
expect fun DialogSystemBars(lightBackground: Boolean)

/** A web page the agent made, shown in the platform's web view (scripts run, nothing else is reachable). */
@Composable
expect fun ArtifactWebView(html: String, modifier: Modifier)

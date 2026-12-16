package dev.mothr.mobile

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.mothr.client.ChatSummary
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_check_check
import dev.mothr.mobile.resources.ic_copy
import dev.mothr.mobile.resources.ic_download
import dev.mothr.mobile.resources.ic_external_link
import dev.mothr.mobile.resources.ic_eye
import dev.mothr.mobile.resources.ic_folder
import dev.mothr.mobile.resources.ic_pin
import dev.mothr.mobile.resources.ic_pin_off
import dev.mothr.mobile.resources.ic_share_2
import dev.mothr.mobile.resources.ic_text_cursor
import dev.mothr.mobile.resources.ic_text_quote
import org.jetbrains.compose.resources.DrawableResource

// What holding something offers: a message, a picture, a tool call, a chat in the list.

/** A link in a message: its text, when the Markdown gives it one, and where it goes. */
data class MessageLink(val label: String?, val url: String)

private val markdownLink = Regex("""\[([^\]\n]+)]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)""")
private val angleLink = Regex("""<((?:https?://|mailto:)[^>\s]+)>""")
private val bareLink = Regex("""https?://[^\s<>()\[\]"'`]+""")

/** The web and mail links in [text], in order, each once. */
fun linksIn(text: String): List<MessageLink> {
    val found = LinkedHashMap<String, MessageLink>()
    val taken = mutableListOf<IntRange>()
    fun web(url: String) = url.startsWith("https://") || url.startsWith("http://") || url.startsWith("mailto:")
    markdownLink.findAll(text).forEach { m ->
        val url = m.groupValues[2]
        if (web(url)) found.getOrPut(url) { MessageLink(m.groupValues[1].trim(), url) }
        taken += m.range
    }
    angleLink.findAll(text).forEach { m ->
        found.getOrPut(m.groupValues[1]) { MessageLink(null, m.groupValues[1]) }
        taken += m.range
    }
    bareLink.findAll(text).forEach { m ->
        if (taken.any { m.range.first in it }) return@forEach
        // Sentence punctuation after an address isn't part of it.
        val url = m.value.trimEnd('.', ',', ';', ':', '!', '?', '*', '_')
        found.getOrPut(url) { MessageLink(null, url) }
    }
    return found.values.toList()
}

/** The first line of [text] (past a quote it opens with) as it reads: link text instead of the link, no markup. */
fun preview(text: String): String {
    val lines = text.lineSequence().map { it.trim() }.filter { it.isNotEmpty() && !it.startsWith("```") }
    // A reply that opens with a quote reads better by what it says than by what it quotes.
    val line = lines.firstOrNull { !it.startsWith(">") } ?: lines.firstOrNull() ?: return ""
    return line.replace(markdownLink) { it.groupValues[1] }
        .trimStart('#', '>', ' ')
        .replace("**", "").replace("__", "").replace("`", "")
}

/** [text] as a Markdown quote, ready to answer under. */
fun quoted(text: String): String =
    text.trim().lineSequence().joinToString("\n") { if (it.isBlank()) ">" else "> $it" } + "\n\n"

/** Puts [text] on the clipboard and says so. */
@Suppress("DEPRECATION") // LocalClipboardManager: the replacement is suspend-only and platform-typed.
@Composable
internal fun rememberCopier(): (String) -> Unit {
    val clipboard = LocalClipboardManager.current
    return remember(clipboard) {
        { text ->
            clipboard.setText(AnnotatedString(text))
            Mothr.model.toast = "Copied"
        }
    }
}

/** Tap to [onClick], hold for [onHold] (with the system's buzz), with a ripple. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Modifier.tapOrHold(enabled: Boolean = true, shape: Shape = Radius.md, onHold: () -> Unit, onClick: () -> Unit): Modifier =
    this.clip(shape).combinedClickable(
        interactionSource = remember { MutableInteractionSource() },
        indication = ripple(),
        enabled = enabled,
        onLongClick = onHold,
        onClick = onClick,
    )

/** A sheet of actions: what it is about first, quietly, then a row per action. */
@Composable
internal fun ActionSheet(onDismiss: () -> Unit, about: String? = null, content: @Composable ColumnScope.() -> Unit) {
    Sheet(onDismiss) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 12.dp).padding(bottom = 24.dp)) {
            about?.takeIf { it.isNotBlank() }?.let {
                Text(it, style = type.body.copy(color = pal.textMuted), maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 12.dp, end = 12.dp, top = 2.dp, bottom = 8.dp))
            }
            content()
        }
    }
}

@Composable
internal fun ActionRow(icon: DrawableResource, label: String, detail: String? = null, tint: Color = pal.text, trailing: (@Composable () -> Unit)? = null, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().tap(onClick = onClick).padding(start = 12.dp, end = if (trailing != null) 0.dp else 12.dp, top = 12.dp, bottom = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Ico(icon, tint = if (tint == pal.text) pal.textMuted else tint, size = 19.dp)
        Column(Modifier.weight(1f)) {
            Text(label, style = type.body.copy(color = tint), maxLines = 2, overflow = TextOverflow.Ellipsis)
            detail?.let { Text(it, style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        trailing?.invoke()
    }
}

@Composable
internal fun SheetSection(title: String) {
    Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).height(1.dp).background(pal.border))
    Text(title, style = type.caption.copy(color = pal.textFaint), modifier = Modifier.padding(start = 12.dp, top = 6.dp, bottom = 2.dp))
}

/**
 * Holding a message: copy it, pick out a part, share it, answer under a quote of it, and its links
 * (open or copy each). [onQuote] is null when the chat can't be written to.
 */
@Composable
internal fun MessageSheet(text: String, onDismiss: () -> Unit, onSelect: () -> Unit, onQuote: (() -> Unit)?) {
    val copy = rememberCopier()
    val share = rememberShareText()
    val uri = LocalUriHandler.current
    val links = remember(text) { linksIn(text) }
    ActionSheet(onDismiss, about = remember(text) { preview(text) }) {
        ActionRow(Res.drawable.ic_copy, "Copy") { copy(text); onDismiss() }
        ActionRow(Res.drawable.ic_text_cursor, "Select text", onClick = onSelect)
        ActionRow(Res.drawable.ic_share_2, "Share") { onDismiss(); share(text) }
        onQuote?.let { ActionRow(Res.drawable.ic_text_quote, "Quote in reply") { onDismiss(); it() } }
        if (links.isNotEmpty()) {
            SheetSection(if (links.size == 1) "Link" else "Links")
            links.forEach { l ->
                ActionRow(
                    Res.drawable.ic_external_link,
                    l.label ?: l.url,
                    detail = l.url.takeIf { l.label != null },
                    trailing = { IconBtn(Res.drawable.ic_copy) { copy(l.url); onDismiss() } },
                ) {
                    onDismiss()
                    runCatching { uri.openUri(l.url) }.onFailure { Mothr.model.toast = "Couldn't open the link" }
                }
            }
        }
    }
}

/** Holding a picture: look at it, share it, save it to the phone. */
@Composable
internal fun ImageSheet(label: String, onDismiss: () -> Unit, onView: () -> Unit, onShare: () -> Unit, onSave: () -> Unit) {
    ActionSheet(onDismiss, about = label) {
        ActionRow(Res.drawable.ic_eye, "View") { onDismiss(); onView() }
        ActionRow(Res.drawable.ic_share_2, "Share") { onDismiss(); onShare() }
        ActionRow(Res.drawable.ic_download, "Save to phone") { onDismiss(); onSave() }
    }
}

/** The MIME type a picture's name says. */
fun imageMime(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
    "jpg", "jpeg" -> "image/jpeg"
    "gif" -> "image/gif"
    "webp" -> "image/webp"
    else -> "image/png"
}

/** Holding a chat in the list: pin it, mark it read, copy its title or folder. */
@Composable
internal fun ChatSheet(model: AppModel, chat: ChatSummary, onDismiss: () -> Unit) {
    val copy = rememberCopier()
    ActionSheet(onDismiss, about = chat.title) {
        ActionRow(if (chat.pinned) Res.drawable.ic_pin_off else Res.drawable.ic_pin, if (chat.pinned) "Unpin" else "Pin") {
            onDismiss()
            model.act { pinChat(chat.id, !chat.pinned) }
        }
        if (chat.unread) {
            ActionRow(Res.drawable.ic_check_check, "Mark as read") {
                onDismiss()
                model.act { markRead(chat.id) }
            }
        }
        ActionRow(Res.drawable.ic_copy, "Copy title") { copy(chat.title); onDismiss() }
        if (!chat.general && chat.projectPath.isNotEmpty()) {
            ActionRow(Res.drawable.ic_folder, "Copy folder", detail = chat.projectPath) { copy(chat.projectPath); onDismiss() }
        }
    }
}

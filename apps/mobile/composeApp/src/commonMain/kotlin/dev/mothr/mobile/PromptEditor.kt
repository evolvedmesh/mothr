package dev.mothr.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.mothr.client.AgentRef
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_arrow_left
import dev.mothr.mobile.resources.ic_arrow_up
import dev.mothr.mobile.resources.ic_trash
import kotlinx.coroutines.delay

/**
 * A prompt, full screen: room to write a long Markdown message, and a preview set like the chat
 * will show it. For a new chat it edits the same text and draft as the new-chat screen; for a
 * running chat ([draft] false) it edits the composer's text, which isn't saved, and [actions]
 * adds that chat's other ways to send.
 */
@Composable
fun PromptEditor(
    model: AppModel,
    field: TextFieldValue,
    onChange: (TextFieldValue) -> Unit,
    agent: AgentRef?,
    place: String,
    attachments: Int,
    canSend: Boolean,
    sending: Boolean,
    autoFocus: Boolean,
    onClose: () -> Unit,
    onSend: () -> Unit,
    draft: Boolean = true,
    title: String? = null,
    actions: @Composable RowScope.() -> Unit = {},
) {
    var preview by remember { mutableStateOf(false) }
    // Opened while typing: keep typing. Opened from the list: read first, the keyboard waits.
    var wantFocus by remember { mutableStateOf(autoFocus) }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(preview, wantFocus) {
        if (!preview && wantFocus) {
            delay(120)
            focus.requestFocus()
            keyboard?.show()
        }
    }

    val insets = WindowInsets.statusBars.union(WindowInsets.ime.union(WindowInsets.navigationBars))
    Column(Modifier.fillMaxSize().background(pal.bg).windowInsetsPadding(insets)) {
        Row(
            Modifier.fillMaxWidth().padding(start = 6.dp, end = 12.dp, top = 6.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            IconBtn(Res.drawable.ic_arrow_left, tint = pal.text, onClick = onClose)
            agent?.let { AgentAvatar(it, 28.dp) }
            Column(Modifier.weight(1f)) {
                Text(title ?: agent?.shortName ?: "Draft", style = type.heading, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (place.isNotEmpty()) {
                    Text(place, style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (draft) {
                IconBtn(Res.drawable.ic_trash) {
                    focusManager.clearFocus()
                    val id = model.draftId
                    if (id != null) model.deleteDraft(id) else model.showNewChat = false
                }
            }
            actions()
            Box(
                Modifier.size(40.dp).clip(Radius.full).background(if (canSend) pal.text else pal.surfaceHover)
                    .tap(enabled = canSend, shape = Radius.full, onClick = onSend),
                contentAlignment = Alignment.Center,
            ) {
                if (sending) {
                    CircularProgressIndicator(Modifier.size(16.dp), color = pal.textMuted, strokeWidth = 2.dp)
                } else {
                    Ico(Res.drawable.ic_arrow_up, tint = if (canSend) pal.bg else pal.textFaint, size = 19.dp)
                }
            }
        }

        Row(Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 4.dp)) {
            Segmented(listOf("Write", "Preview"), if (preview) 1 else 0) {
                preview = it == 1
                if (preview) focusManager.clearFocus() else wantFocus = true
            }
        }

        val reading = type.reading.copy(fontSize = 17.sp, lineHeight = 27.sp)
        Box(Modifier.weight(1f).fillMaxWidth()) {
            if (preview) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp, vertical = 16.dp)) {
                    if (field.text.isBlank()) {
                        Text("Nothing to preview yet", style = reading.copy(color = pal.textFaint))
                    } else {
                        MarkdownText(field.text, Modifier.fillMaxWidth())
                    }
                    Spacer(Modifier.height(24.dp))
                }
            } else {
                BasicTextField(
                    value = field,
                    onValueChange = onChange,
                    textStyle = reading,
                    cursorBrush = SolidColor(pal.brand),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                    modifier = Modifier.fillMaxSize().focusRequester(focus),
                    decorationBox = { inner ->
                        // The padding is part of the field, so a tap anywhere starts writing.
                        Box(Modifier.fillMaxSize().padding(horizontal = 24.dp, vertical = 16.dp)) {
                            if (field.text.isEmpty()) {
                                Text("Write the prompt. Markdown works.", style = reading.copy(color = pal.textFaint))
                            }
                            inner()
                        }
                    },
                )
            }
        }

        Box(Modifier.fillMaxWidth().height(1.dp).background(pal.border))
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column {
                Text(counts(field.text), style = type.caption.copy(color = pal.textFaint), maxLines = 1)
                if (attachments > 0) Text(attachmentsLabel(attachments), style = type.caption.copy(color = pal.textFaint), maxLines = 1)
            }
            if (draft) {
                Spacer(Modifier.width(16.dp))
                val (status, failed) = saveStatus(model, field.text)
                Text(
                    status,
                    style = type.caption.copy(color = if (failed) pal.warning else pal.textFaint),
                    textAlign = TextAlign.End,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

private fun counts(text: String): String {
    val words = text.split(Regex("\\s+")).count { w -> w.any { it.isLetterOrDigit() } }
    val chars = text.length
    return "${words} ${if (words == 1) "word" else "words"} · ${chars} ${if (chars == 1) "character" else "characters"}"
}

/** The save status line, and whether it's a failure. */
private fun saveStatus(model: AppModel, text: String): Pair<String, Boolean> = when (val s = model.draftSave) {
    is DraftSave.Failed -> "Couldn't save: ${s.message}" to true
    DraftSave.Saving -> "Saving…" to false
    DraftSave.Saved -> (if (text.isEmpty()) "" else "Saved") to false
    DraftSave.Idle -> (if (model.draftId != null && text.isNotEmpty()) "Saved" else "") to false
}

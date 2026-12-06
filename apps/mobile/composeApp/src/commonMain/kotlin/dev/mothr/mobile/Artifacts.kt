package dev.mothr.mobile

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.mothr.client.EntryView
import dev.mothr.client.splitSlides
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_chevron_down
import dev.mothr.mobile.resources.ic_chevron_left
import dev.mothr.mobile.resources.ic_chevron_right
import dev.mothr.mobile.resources.ic_file
import dev.mothr.mobile.resources.ic_file_text
import dev.mothr.mobile.resources.ic_globe
import dev.mothr.mobile.resources.ic_image
import dev.mothr.mobile.resources.ic_palette
import dev.mothr.mobile.resources.ic_presentation
import dev.mothr.mobile.resources.ic_share_2
import dev.mothr.mobile.resources.ic_x
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.DrawableResource
import org.jetbrains.compose.resources.decodeToImageBitmap

private fun kindIcon(kind: String): DrawableResource = when (kind) {
    "document" -> Res.drawable.ic_file_text
    "slides" -> Res.drawable.ic_presentation
    "html" -> Res.drawable.ic_globe
    "image" -> Res.drawable.ic_image
    "link" -> Res.drawable.ic_palette
    else -> Res.drawable.ic_file
}

private fun kindLabel(kind: String): String = when (kind) {
    "document" -> "Document"
    "slides" -> "Slides"
    "html" -> "Web page"
    "image" -> "Image"
    "link" -> "On claude.ai"
    else -> "File"
}

/** What the agent made, as a card in the chat; tapping it opens the viewer. */
@Composable
fun ArtifactCard(chatId: String, e: EntryView.Artifact, model: AppModel) {
    var open by remember { mutableStateOf(false) }
    val openUrl = rememberOpenUrl()
    Row(
        Modifier.fillMaxWidth().clip(Radius.lg).border(1.dp, pal.border, Radius.lg).background(pal.surface)
            .tap(shape = Radius.lg) { if (e.url != null) openUrl(e.url!!) else open = true }.padding(12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(36.dp).clip(Radius.md).background(pal.brandSoft), contentAlignment = Alignment.Center) {
            Ico(kindIcon(e.kind), tint = pal.brand, size = 18.dp)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Text(e.title, style = type.label, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                if (e.url != null) "Opens in the browser · sign in to Claude there" else kindLabel(e.kind) + if (e.versions > 1u) " · ${e.versions} versions" else "",
                style = type.caption.copy(color = pal.textMuted),
            )
        }
        Ico(Res.drawable.ic_chevron_right, tint = pal.textFaint, size = 16.dp)
    }
    if (open) ArtifactViewer(chatId, e, model) { open = false }
}

/** The artifact full screen: Markdown read natively, slides paged, pages in a web view; share an export. */
@Composable
private fun ArtifactViewer(chatId: String, e: EntryView.Artifact, model: AppModel, onDismiss: () -> Unit) {
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        var version by remember { mutableStateOf<UInt?>(null) }
        var menu by remember { mutableStateOf(false) }
        var versions by remember { mutableStateOf(false) }
        val scope = rememberCoroutineScope()
        val share = rememberShareFile()
        // Markdown and web pages are read as text, a picture as bytes; `e.versions` changing means
        // the agent showed it again, so it is read again.
        val loaded by produceState<Loaded>(Loaded.Loading, chatId, e.id, version, e.versions) {
            value = when (e.kind) {
                "document", "slides", "html" -> model.artifactFile(chatId, e.id, null, version)?.let { Loaded.Text(it.bytes.decodeToString()) } ?: Loaded.Missing
                "image" -> model.artifactFile(chatId, e.id, null, version)?.let { f -> runCatching { f.bytes.decodeToImageBitmap() }.getOrNull() }?.let { Loaded.Picture(it) } ?: Loaded.Missing
                else -> Loaded.Nothing
            }
        }
        Column(Modifier.fillMaxSize().background(pal.bg).statusBarsPadding().navigationBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 4.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                IconBtn(Res.drawable.ic_x) { onDismiss() }
                Column(Modifier.weight(1f).padding(start = 6.dp)) {
                    Text(e.title, style = type.heading, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(kindLabel(e.kind), style = type.caption.copy(color = pal.textFaint))
                }
                if (e.versions > 1u) Box {
                    IconBtn(Res.drawable.ic_chevron_down) { versions = true }
                    DropdownMenu(expanded = versions, onDismissRequest = { versions = false }, containerColor = pal.raised) {
                        DropdownMenuItem(text = { Text("Latest", style = type.body) }, onClick = { version = null; versions = false })
                        for (v in e.versions downTo 1u) {
                            DropdownMenuItem(text = { Text("Version $v", style = type.body) }, onClick = { version = v; versions = false })
                        }
                    }
                }
                Box {
                    IconBtn(Res.drawable.ic_share_2) { menu = true }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, containerColor = pal.raised) {
                        e.formats.forEach { f ->
                            DropdownMenuItem(
                                text = { Text(f.label, style = type.body) },
                                onClick = {
                                    menu = false
                                    // The computer makes the file; the phone hands it to the share sheet.
                                    scope.launch { model.artifactFile(chatId, e.id, f.id, version)?.let { share(it.name, it.mime, it.bytes) } }
                                },
                            )
                        }
                    }
                }
            }
            Box(Modifier.fillMaxSize()) {
                when (val l = loaded) {
                    Loaded.Loading -> Text("Loading…", style = type.body.copy(color = pal.textMuted), modifier = Modifier.padding(20.dp))
                    Loaded.Missing -> Text("That file isn't on the computer any more.", style = type.body.copy(color = pal.textMuted), modifier = Modifier.padding(20.dp))
                    Loaded.Nothing -> Text("There's no preview for this file. Use the share button to get a copy.", style = type.body.copy(color = pal.textMuted), modifier = Modifier.padding(20.dp))
                    is Loaded.Picture -> Image(l.bitmap, contentDescription = e.title, contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize().padding(12.dp))
                    is Loaded.Text -> when (e.kind) {
                        "html" -> ArtifactWebView(l.text, Modifier.fillMaxSize())
                        "slides" -> Slides(l.text)
                        else -> Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 16.dp)) { MarkdownText(l.text) }
                    }
                }
            }
        }
    }
}

private sealed interface Loaded {
    data object Loading : Loaded
    data object Missing : Loaded
    data object Nothing : Loaded
    class Text(val text: String) : Loaded
    class Picture(val bitmap: ImageBitmap) : Loaded
}

/** A deck: one slide at a time on a 16:9 card, swipe or tap the arrows, with a strip of numbers. */
@Composable
private fun Slides(text: String) {
    val slides = remember(text) { splitSlides(text) }
    var at by remember { mutableIntStateOf(0) }
    val last = (slides.size - 1).coerceAtLeast(0)
    if (at > last) at = last
    if (slides.isEmpty()) {
        Text("No slides yet.", style = type.body.copy(color = pal.textMuted), modifier = Modifier.padding(20.dp))
        return
    }
    val slide = slides[at]
    Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(
            Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(Radius.lg).border(1.dp, pal.border, Radius.lg).background(pal.surface)
                .pointerInput(slides.size) {
                    var drag = 0f
                    detectHorizontalDragGestures(
                        onDragStart = { drag = 0f },
                        onDragEnd = { if (drag < -60f) at = (at + 1).coerceAtMost(last) else if (drag > 60f) at = (at - 1).coerceAtLeast(0) },
                    ) { _, d -> drag += d }
                },
        ) {
            Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp)) { MarkdownText(slide.markdown) }
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
            IconBtn(Res.drawable.ic_chevron_left) { at = (at - 1).coerceAtLeast(0) }
            Text("${at + 1} / ${slides.size}", style = type.label.copy(color = pal.textMuted), modifier = Modifier.width(72.dp))
            IconBtn(Res.drawable.ic_chevron_right) { at = (at + 1).coerceAtMost(last) }
        }
        if (slide.notes.isNotEmpty()) Text("Notes: ${slide.notes}", style = type.caption.copy(color = pal.textMuted), maxLines = 3, overflow = TextOverflow.Ellipsis)
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            slides.forEachIndexed { i, s ->
                val title = s.markdown.lineSequence().firstOrNull { it.isNotBlank() }?.trimStart('#', ' ')?.take(18) ?: "${i + 1}"
                Box(
                    Modifier.clip(Radius.md).border(1.dp, if (i == at) pal.brand else pal.border, Radius.md).tap(shape = Radius.md) { at = i }
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                ) { Text("${i + 1}  $title", style = type.caption.copy(color = if (i == at) pal.text else pal.textMuted), maxLines = 1) }
            }
        }
    }
}

/** A design made as Mothr design files, as the computer's one-page export in a web view. */
@Composable
fun DesignPreviewCard(chatId: String, model: AppModel) {
    var open by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().clip(Radius.lg).border(1.dp, pal.border, Radius.lg).background(pal.surface)
            .tap(shape = Radius.lg) { open = true }.padding(12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(36.dp).clip(Radius.md).background(pal.brandSoft), contentAlignment = Alignment.Center) {
            Ico(Res.drawable.ic_palette, tint = pal.brand, size = 18.dp)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Text("Design preview", style = type.label, maxLines = 1)
            Text("Tokens, components and screens on one page", style = type.caption.copy(color = pal.textMuted), maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Ico(Res.drawable.ic_chevron_right, tint = pal.textFaint, size = 16.dp)
    }
    if (open) Dialog(onDismissRequest = { open = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        DialogSystemBars(lightBackground = !pal.dark)
        val html by produceState<String?>(null, chatId) { value = model.designPage(chatId)?.bytes?.decodeToString() ?: "" }
        Column(Modifier.fillMaxSize().background(pal.bg).statusBarsPadding().navigationBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconBtn(Res.drawable.ic_x) { open = false }
                Text("Design preview", style = type.heading, modifier = Modifier.padding(start = 6.dp))
            }
            when (val h = html) {
                null -> Text("Loading…", style = type.body.copy(color = pal.textMuted), modifier = Modifier.padding(20.dp))
                "" -> Text("The design has no content yet.", style = type.body.copy(color = pal.textMuted), modifier = Modifier.padding(20.dp))
                else -> ArtifactWebView(h, Modifier.fillMaxSize())
            }
        }
    }
}

package dev.mothr.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.mothr.client.ChangeKindView
import dev.mothr.client.ChangedFileView
import dev.mothr.client.ChangesView
import dev.mothr.client.PatchView
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_refresh_cw
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** A file's patch while it is open in the list. */
private sealed interface Patch {
    data object Loading : Patch
    data class Ready(val patch: PatchView) : Patch
    data class Failed(val reason: String) : Patch
}

/** "unchanged since" style notes under a file name: where it came from, whether git tracks it. */
internal fun ChangedFileView.note(): String? = listOfNotNull(
    oldPath?.let { "from $it" },
    if (untracked) "untracked" else null,
    if (binary) "binary" else null,
    modeChange?.let { "mode ${it.replace("100", "")}" },
    if (clipped) "too large to show in full" else null,
).joinToString(" · ").ifEmpty { null }

/** The letter that stands for what happened to a file, and its color. */
@Composable
internal fun ChangeBadge(kind: ChangeKindView) {
    val (letter, tint) = when (kind) {
        ChangeKindView.ADDED -> "A" to pal.success
        ChangeKindView.DELETED -> "D" to pal.danger
        ChangeKindView.RENAMED -> "R" to pal.textMuted
        ChangeKindView.MODIFIED -> "M" to pal.textMuted
    }
    Box(Modifier.size(22.dp).clip(Radius.sm).background(pal.surfaceHover), contentAlignment = Alignment.Center) {
        Text(letter, style = type.caption.copy(color = tint, fontFamily = type.mono.fontFamily))
    }
}

/** `+3 −1`, colored like the diff. */
@Composable
internal fun ChangeCounts(added: UInt, removed: UInt) {
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (added > 0u) Text("+$added", style = type.caption.copy(color = pal.success, fontFamily = type.mono.fontFamily))
        if (removed > 0u) Text("−$removed", style = type.caption.copy(color = pal.danger, fontFamily = type.mono.fontFamily))
    }
}

/**
 * What changed in a chat's checkout, as the desktop's git reports it: edits a script or a formatter
 * made show up here too, not only the agent's edit tool. Read on demand: the list when the sheet opens
 * and when the chat's state moves, a file's patch when it is tapped.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChangesSheet(model: AppModel) {
    val id = model.changesFor ?: return
    val scope = rememberCoroutineScope()
    var changes by remember(id) { mutableStateOf<ChangesView?>(null) }
    var error by remember(id) { mutableStateOf<String?>(null) }
    var reads by remember(id) { mutableStateOf(0) }
    val open = remember(id) { mutableStateMapOf<String, Patch>() }
    val status = model.openChat?.summary?.statusLabel

    // Read it when the sheet opens, on the refresh button, when the chat starts or finishes a turn,
    // and now and then while it is open.
    LaunchedEffect(id) {
        while (true) {
            delay(20_000)
            reads++
        }
    }
    LaunchedEffect(id, reads, status) {
        model.chatChanges(id).onSuccess { list ->
            changes = list
            error = null
            // Patches already open follow their files.
            open.keys.toList().forEach { path ->
                if (list.files.none { it.path == path }) open.remove(path)
                else model.changePatch(id, path).onSuccess { open[path] = Patch.Ready(it) }
            }
        }.onFailure { error = it.message }
    }

    ModalBottomSheet(
        onDismissRequest = { model.hideChanges() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = pal.raised,
        scrimColor = Color.Black.copy(alpha = if (pal.dark) 0.55f else 0.3f),
        dragHandle = {
            Box(Modifier.padding(top = 10.dp, bottom = 6.dp).size(width = 36.dp, height = 4.dp).clip(Radius.full).background(pal.borderStrong))
        },
    ) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Changes", style = type.title)
                changes?.let { Text("vs ${it.against}", style = type.caption.copy(color = pal.textFaint), modifier = Modifier.weight(1f)) }
                    ?: Box(Modifier.weight(1f))
                IconBtn(Res.drawable.ic_refresh_cw) { reads++ }
            }
            val list = changes
            when {
                error != null -> Text(error.orEmpty(), style = type.body.copy(color = pal.warning))
                list == null -> Text("Reading the checkout…", style = type.body.copy(color = pal.textMuted))
                list.files.isEmpty() -> Text(
                    "Nothing differs from ${if (list.against == "HEAD") "the last commit" else list.against} in this checkout.",
                    style = type.body.copy(color = pal.textMuted),
                )
                else -> {
                    val count = list.files.size + list.omitted.toInt()
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("$count file${if (count == 1) "" else "s"}", style = type.caption.copy(color = pal.textFaint))
                        ChangeCounts(list.added, list.removed)
                    }
                    list.files.forEach { f ->
                        val state = open[f.path]
                        Column {
                            Row(
                                Modifier.fillMaxWidth().tap {
                                    if (state != null) open.remove(f.path)
                                    else {
                                        open[f.path] = Patch.Loading
                                        scope.launch {
                                            model.changePatch(id, f.path)
                                                .onSuccess { if (f.path in open) open[f.path] = Patch.Ready(it) }
                                                .onFailure { if (f.path in open) open[f.path] = Patch.Failed(it.message.orEmpty()) }
                                        }
                                    }
                                }.padding(vertical = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                ChangeBadge(f.kind)
                                Column(Modifier.weight(1f)) {
                                    Text(f.name, style = type.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    // A file at the top of the repo has neither: one line, not an empty second.
                                    listOfNotNull(f.folder.ifEmpty { null }, f.note()).joinToString(" · ").takeIf { it.isNotEmpty() }?.let {
                                        Text(it, style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                                ChangeCounts(f.added, f.removed)
                            }
                            when (state) {
                                null -> {}
                                Patch.Loading -> Text("Loading…", style = type.caption.copy(color = pal.textMuted), modifier = Modifier.padding(bottom = 6.dp))
                                is Patch.Failed -> Text(state.reason, style = type.caption.copy(color = pal.warning), modifier = Modifier.padding(bottom = 6.dp))
                                is Patch.Ready ->
                                    if (state.patch.patch.isEmpty()) {
                                        Text(
                                            if (f.binary) "A binary file: no lines to show." else if (f.clipped) "Too large to show." else "No lines changed.",
                                            style = type.caption.copy(color = pal.textMuted),
                                            modifier = Modifier.padding(bottom = 6.dp),
                                        )
                                    } else {
                                        Box(Modifier.clip(Radius.md).padding(bottom = 6.dp)) { DiffBlock(state.patch.patch, Dp.Infinity) }
                                    }
                            }
                        }
                    }
                    if (list.omitted > 0u) Text("${list.omitted} more changed files aren't listed.", style = type.caption.copy(color = pal.textFaint))
                }
            }
        }
    }
}

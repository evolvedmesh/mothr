package dev.mothr.mobile

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.mothr.client.ChatStatus
import dev.mothr.client.ChatSummary
import dev.mothr.client.ConnectionState
import dev.mothr.client.DraftView
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_bell
import dev.mothr.mobile.resources.ic_check
import dev.mothr.mobile.resources.ic_folder_git_2
import dev.mothr.mobile.resources.ic_chevron_down
import dev.mothr.mobile.resources.ic_layers
import dev.mothr.mobile.resources.ic_monitor
import dev.mothr.mobile.resources.ic_palette
import dev.mothr.mobile.resources.ic_pencil
import dev.mothr.mobile.resources.ic_trash
import dev.mothr.mobile.resources.ic_plus
import dev.mothr.mobile.resources.ic_search
import dev.mothr.mobile.resources.ic_settings_2
import dev.mothr.mobile.resources.ic_wifi_off
import dev.mothr.mobile.resources.ic_x
import dev.mothr.mobile.resources.ic_circle_alert
import dev.mothr.mobile.resources.ic_arrow_down
import dev.mothr.mobile.resources.ic_refresh_cw

@Composable
fun ChatsScreen(model: AppModel) {
    Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars)) {
        Header(model)
        ConnectionBanner(model)
        UpdateBanner(model)
        SearchField(model)
        val groups = model.groups
        // The chat being held: its menu shows until it is dismissed.
        var held by remember { mutableStateOf<ChatSummary?>(null) }
        held?.let { chat -> ChatSheet(model, chat) { held = null } }
        // Drafts sit above the chats; a search looks through their text too.
        val q = model.query.trim()
        val drafts = model.drafts.filter { q.isEmpty() || it.text.contains(q, ignoreCase = true) }
        if (groups.isEmpty() && drafts.isEmpty()) {
            EmptyState(model)
        } else {
            val list = rememberLazyListState()
            Box(Modifier.fillMaxSize()) {
                LazyColumn(
                    Modifier.fillMaxSize(),
                    state = list,
                    contentPadding = PaddingValues(bottom = 96.dp + navBottom()),
                ) {
                    if (drafts.isNotEmpty()) {
                        item(key = "h-drafts") {
                            Text(
                                "Drafts",
                                style = type.label.copy(color = pal.textMuted),
                                modifier = Modifier.animateItem().padding(start = 20.dp, top = 20.dp, bottom = 4.dp),
                            )
                        }
                        items(drafts, key = { "draft-" + it.id }) { d ->
                            Box(Modifier.animateItem()) { DraftRow(d, onOpen = { model.openDraft(d) }, onDelete = { model.deleteDraft(d.id) }) }
                        }
                    }
                    groups.forEach { g ->
                        item(key = "h-" + g.title) {
                            Text(
                                g.title,
                                style = type.label.copy(color = if (g.title == "Needs you") pal.warning else pal.textMuted),
                                modifier = Modifier.animateItem().padding(start = 20.dp, top = 20.dp, bottom = 4.dp),
                            )
                        }
                        // A chat that changes place (it starts working, or finishes) glides there.
                        items(g.chats, key = { g.title + it.id }) { chat ->
                            Box(Modifier.animateItem()) { ChatRow(chat, onHold = { held = chat }) { model.open(chat.id) } }
                        }
                    }
                }
                NewChatButton(
                    expanded = list.firstVisibleItemIndex == 0,
                    modifier = Modifier.align(Alignment.BottomEnd).padding(end = 16.dp, bottom = 16.dp + navBottom()),
                ) { model.startNewChat() }
            }
        }
    }
}

/** The main action: always in reach, and folds to its icon while reading down the list. */
@Composable
private fun NewChatButton(expanded: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Row(
        modifier.shadow(10.dp, Radius.full).clip(Radius.full).background(pal.text).tap(shape = Radius.full, onClick = onClick)
            .animateContentSize(tween(200)).height(54.dp).padding(horizontal = 17.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(Res.drawable.ic_plus, tint = pal.bg, size = 20.dp)
        if (expanded) Text("New chat", style = type.label.copy(color = pal.bg, fontSize = 15.sp), maxLines = 1)
    }
}

@Composable
fun navBottom() = androidx.compose.foundation.layout.WindowInsets.navigationBars.let {
    with(androidx.compose.ui.platform.LocalDensity.current) { it.getBottom(this).toDp() }
}

@Composable
private fun Header(model: AppModel) {
    var menu by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 10.dp, top = 10.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text("Chats", style = type.display)
            ComputerSwitcher(model)
        }
        IconBtn(Res.drawable.ic_folder_git_2) { model.showProjects = true }
        UsageButton(model)
        Box {
            IconBtn(Res.drawable.ic_settings_2) { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, containerColor = pal.raised) {
                DropdownMenuItem(
                    text = {
                        Column {
                            Text("Run in background", style = type.body)
                            Text("Notifies you when an agent needs you", style = type.caption.copy(color = pal.textFaint))
                        }
                    },
                    leadingIcon = { Ico(Res.drawable.ic_bell) },
                    trailingIcon = { if (model.runInBackground) Ico(Res.drawable.ic_check, tint = pal.brand) },
                    onClick = { model.toggleBackground(!model.runInBackground) },
                )
                if (Mothr.updates != null) {
                    DropdownMenuItem(
                        text = {
                            Column {
                                Text("Check for updates", style = type.body)
                                Text(updateCaption(model), style = type.caption.copy(color = pal.textFaint))
                            }
                        },
                        leadingIcon = { Ico(Res.drawable.ic_refresh_cw) },
                        onClick = { model.checkForUpdate() },
                    )
                    DropdownMenuItem(
                        text = {
                            Column {
                                Text("Download updates", style = type.body)
                                Text("In the background, ready to install", style = type.caption.copy(color = pal.textFaint))
                            }
                        },
                        leadingIcon = { Ico(Res.drawable.ic_arrow_down) },
                        trailingIcon = { if (model.autoUpdate) Ico(Res.drawable.ic_check, tint = pal.brand) },
                        onClick = { model.toggleAutoUpdate(!model.autoUpdate) },
                    )
                }
                DropdownMenuItem(
                    text = { Text("Computers", style = type.body) },
                    leadingIcon = { Ico(Res.drawable.ic_monitor) },
                    onClick = { menu = false; model.showComputers = true },
                )
                DropdownMenuItem(
                    text = { Text("Appearance", style = type.body) },
                    leadingIcon = { Ico(Res.drawable.ic_palette) },
                    onClick = { menu = false; model.showAppearance = true },
                )
            }
        }
    }
}

/** Which computer is on screen and how it's doing; tap to switch, add or unpair. */
@Composable
private fun ComputerSwitcher(model: AppModel) {
    val computer = model.current ?: return
    val (color, state) = connectionLook(computer)
    val waiting = model.computers.filter { it !== computer && it.needsYou > 0 }
    Column(Modifier.padding(top = 2.dp).clip(Radius.md).tap { model.showComputers = true }.padding(end = 6.dp, top = 3.dp, bottom = 3.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.size(6.dp).clip(Radius.full).background(color))
            Text(
                model.nameOf(computer).let { name -> if (state == null) name else "$name · $state" },
                style = type.caption.copy(color = pal.textMuted),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Ico(Res.drawable.ic_chevron_down, size = 12.dp)
        }
        if (waiting.isNotEmpty()) {
            val where = waiting.singleOrNull()?.let { model.nameOf(it) } ?: "other computers"
            Text(
                "${waiting.sumOf { it.needsYou }} waiting on $where",
                style = type.caption.copy(color = pal.warning),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** The status dot's color, and words for anything other than connected. */
@Composable
fun connectionLook(computer: Computer) = when (computer.connection?.state) {
    ConnectionState.CONNECTED -> pal.success to null
    ConnectionState.UNAUTHORIZED -> pal.danger to "Not paired"
    ConnectionState.RECONNECTING -> pal.warning to "Reconnecting…"
    ConnectionState.IDLE -> pal.textFaint to "Disconnected"
    else -> pal.textFaint to "Connecting…"
}

/** The single usage control: one ring per agent with limits, tap for details. */
@Composable
fun UsageButton(model: AppModel) {
    val usage = model.usage.filter { it.windows.isNotEmpty() }
    if (usage.isEmpty()) return
    Row(
        Modifier.clip(Radius.full).tap(shape = Radius.full) { model.showUsage = true }.padding(horizontal = 8.dp, vertical = 9.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        usage.take(4).forEach { u -> Ring(u.worstFraction, levelColor(u.level, pal), size = 20.dp, stroke = 2.5.dp) }
    }
}

@Composable
private fun ConnectionBanner(model: AppModel) {
    val conn = model.connection ?: return
    val (show, text) = when (conn.state) {
        ConnectionState.RECONNECTING -> true to (conn.message ?: "Lost the connection. Retrying…")
        ConnectionState.UNAUTHORIZED -> true to (conn.message ?: "Pair again")
        else -> false to ""
    }
    if (!show) return
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().clip(Radius.md)
            .background(pal.warning.copy(alpha = 0.12f)).padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(Res.drawable.ic_wifi_off, tint = pal.warning, size = 16.dp)
        Text(text, style = type.body.copy(color = pal.text), modifier = Modifier.weight(1f))
        if (conn.state == ConnectionState.UNAUTHORIZED) Btn("Pair", tone = Tone.Warning) { model.startAdding() }
    }
}

private fun updateCaption(model: AppModel): String {
    val version = "Mothr ${Mothr.updates?.currentVersion ?: ""}".trim()
    return when (val u = model.update) {
        UpdateStatus.Idle -> version
        UpdateStatus.Checking -> "Checking…"
        UpdateStatus.UpToDate -> "$version · up to date"
        is UpdateStatus.Available -> "Mothr ${u.offer.version} is available"
        is UpdateStatus.Downloading -> "Downloading Mothr ${u.offer.version}…"
        is UpdateStatus.Ready -> "Mothr ${u.offer.version} is ready to install"
        is UpdateStatus.Failed -> u.message
    }
}

/** A new version: download it, install it, or why that didn't work. */
@Composable
private fun UpdateBanner(model: AppModel) {
    val u = model.update
    val text = when (u) {
        is UpdateStatus.Available -> "Mothr ${u.offer.version} is available"
        is UpdateStatus.Downloading -> "Downloading Mothr ${u.offer.version}…"
        is UpdateStatus.Ready -> "Mothr ${u.offer.version} is ready"
        is UpdateStatus.Failed -> if (u.offer != null) "Couldn't update: ${u.message}" else return
        else -> return
    }
    val warn = u is UpdateStatus.Failed
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().clip(Radius.md)
            .background(if (warn) pal.warning.copy(alpha = 0.12f) else pal.surfaceHover).padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(if (warn) Res.drawable.ic_circle_alert else Res.drawable.ic_arrow_down, tint = if (warn) pal.warning else pal.textMuted, size = 16.dp)
        Text(text, style = type.body.copy(color = pal.text), modifier = Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis)
        when (u) {
            is UpdateStatus.Available -> Btn("Update", tone = Tone.Primary) { model.updateNow() }
            is UpdateStatus.Ready -> Btn("Install", tone = Tone.Primary) { model.updateNow() }
            is UpdateStatus.Failed -> Btn("Try again", tone = Tone.Warning) { model.retryUpdate() }
            else -> {}
        }
    }
}

@Composable
private fun SearchField(model: AppModel) {
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 8.dp).fillMaxWidth().clip(Radius.lg).background(pal.surfaceHover)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Ico(Res.drawable.ic_search, tint = pal.textFaint, size = 17.dp)
        Spacer(Modifier.width(10.dp))
        Box(Modifier.weight(1f)) {
            if (model.query.isEmpty()) Text("Search chats", style = type.body.copy(color = pal.textFaint))
            BasicTextField(
                value = model.query,
                onValueChange = { model.search(it) },
                singleLine = true,
                textStyle = type.body,
                cursorBrush = SolidColor(pal.brand),
                modifier = Modifier.fillMaxWidth(),
            )
        }
        if (model.query.isNotEmpty()) Ico(Res.drawable.ic_x, size = 16.dp, modifier = Modifier.tap { model.search("") })
    }
}

@Composable
fun ChatRow(chat: ChatSummary, onHold: (() -> Unit)? = null, onClick: () -> Unit) {
    val press = if (onHold != null) Modifier.tapOrHold(shape = Radius.md, onHold = onHold, onClick = onClick) else Modifier.tap(shape = Radius.md, onClick = onClick)
    Row(
        Modifier.fillMaxWidth().then(press).padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        AgentAvatar(chat.agent, 44.dp, status = chat.status)
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (chat.design) {
                    Ico(Res.drawable.ic_palette, size = 14.dp)
                    Spacer(Modifier.width(5.dp))
                }
                Text(
                    chat.title,
                    style = type.label.copy(fontSize = 16.sp, fontWeight = if (chat.unread) FontWeight.SemiBold else FontWeight.Medium),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                Text(chat.updatedLabel, style = type.caption.copy(color = pal.textFaint))
            }
            Spacer(Modifier.height(3.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    buildString {
                        append(chat.projectName)
                        // A chat in its own worktree says which branch, quietly.
                        chat.worktree?.takeIf { !it.removed }?.let { append(" · ").append(it.branch.removePrefix("mothr/")) }
                        if (chat.preview.isNotEmpty()) append(" · ").append(chat.preview)
                    },
                    style = type.body.copy(color = if (chat.status == ChatStatus.NEEDS_YOU) pal.warning else pal.textMuted, fontSize = 14.sp),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (chat.unread) {
                    Spacer(Modifier.width(8.dp))
                    Box(Modifier.size(8.dp).clip(Radius.full).background(pal.brand))
                }
            }
            if (chat.subagentsTotal > 0u || chat.queued > 0u) {
                Spacer(Modifier.height(6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (chat.subagentsTotal > 0u) {
                        Pill(
                            "${chat.subagentsRunning}/${chat.subagentsTotal} subagents",
                            color = if (chat.subagentsRunning > 0u) pal.brand else pal.textMuted,
                            bg = if (chat.subagentsRunning > 0u) pal.brandSoft else pal.surfaceHover,
                            icon = Res.drawable.ic_layers,
                        )
                    }
                    if (chat.queued > 0u) Pill("${chat.queued} queued")
                }
            }
        }
    }
}

/** An unsent new chat: what it says, where it goes, when it was last written. */
@Composable
private fun DraftRow(draft: DraftView, onOpen: () -> Unit, onDelete: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().tap(shape = Radius.md, onClick = onOpen).padding(start = 20.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        val agent = draft.agent
        if (agent != null) {
            AgentAvatar(agent, 44.dp)
        } else {
            Box(Modifier.size(44.dp).clip(Radius.lg).background(pal.surfaceHover), contentAlignment = Alignment.Center) {
                Ico(Res.drawable.ic_pencil, size = 18.dp)
            }
        }
        Column(Modifier.weight(1f)) {
            Text(
                draft.preview.ifEmpty { "Empty draft" },
                style = type.label.copy(fontSize = 16.sp),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.height(3.dp))
            Text(
                listOf(draft.place, draft.updatedLabel).filter { it.isNotEmpty() }.joinToString(" · "),
                style = type.body.copy(color = pal.textMuted, fontSize = 14.sp),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        IconBtn(Res.drawable.ic_trash, tint = pal.textFaint, onClick = onDelete)
    }
}

@Composable
private fun EmptyState(model: AppModel) {
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        val loaded = model.connection?.loaded == true
        val fresh = loaded && model.query.isEmpty()
        if (fresh) {
            Logo(52)
            Spacer(Modifier.height(20.dp))
        }
        Text(if (loaded) (if (model.query.isEmpty()) "Start your first chat" else "Nothing matches") else "Loading chats…", style = type.title)
        Spacer(Modifier.height(6.dp))
        if (fresh) {
            Text("Ask an agent to do something. It runs on ${model.current?.name}.", style = type.body.copy(color = pal.textMuted), textAlign = TextAlign.Center)
            Spacer(Modifier.height(24.dp))
            Btn("New chat", tone = Tone.Primary, icon = Res.drawable.ic_plus) { model.startNewChat() }
        }
    }
}

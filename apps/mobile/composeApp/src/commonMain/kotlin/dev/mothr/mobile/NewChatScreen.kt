package dev.mothr.mobile

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.mothr.client.ProjectView
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_arrow_up
import dev.mothr.mobile.resources.ic_circle_user
import dev.mothr.mobile.resources.ic_folder
import dev.mothr.mobile.resources.ic_git_branch
import dev.mothr.mobile.resources.ic_globe
import dev.mothr.mobile.resources.ic_maximize_2
import dev.mothr.mobile.resources.ic_shield_alert
import dev.mothr.mobile.resources.ic_sparkles
import dev.mothr.mobile.resources.ic_x
import kotlinx.coroutines.delay
import org.jetbrains.compose.resources.DrawableResource

private enum class Picker { Agent, Account, Project, Mode, Model }

/** A project choice; a null [project] means General, not tied to any project. */
private data class ProjectPick(val project: ProjectView?)

/** A choice that may be Default: a null [id] is a real answer, unlike no pick at all. */
private data class Choice(val id: String?)

private data class Starter(val label: String, val text: String)

private val chatStarters = listOf(
    Starter("Fix a bug", "Find and fix the bug where "),
    Starter("Explain this repo", "Explain how this repo is structured."),
    Starter("Write tests", "Write tests for "),
    Starter("Review my changes", "Review my uncommitted changes."),
)

private val designStarters = listOf(
    Starter("Landing page", "Design a landing page for "),
    Starter("App screen", "Design a mobile app screen for "),
    Starter("Design system", "Create a design system for "),
)

/**
 * Starting a chat: write first, like any messaging app. The large field has the keyboard from
 * the start, and the agent, project and permissions sit in chips with sensible defaults.
 */
@Composable
fun NewChatScreen(model: AppModel) {
    // A draft picked from the list, or null for a blank chat.
    val loaded = remember { model.takeDraftToLoad() }
    val agents = model.agents.filter { it.available }
    var agentId by remember { mutableStateOf(loaded?.agent?.id) }
    val agent = agents.firstOrNull { it.agent.id == agentId }
        ?: agents.firstOrNull { it.agent.id == model.lastAgent }
        ?: agents.firstOrNull()

    // Model, reasoning and context: what the person picked this time, else what this agent last
    // started with. Whatever the agent (or the picked model) no longer offers falls back to Default.
    // A draft with an agent says what it runs with (null there is Default).
    val fromDraft = loaded?.takeIf { it.agent != null }
    var modelChoice by remember { mutableStateOf(fromDraft?.let { Choice(it.model) }) }
    var effortChoice by remember { mutableStateOf(fromDraft?.let { Choice(it.effort) }) }
    var contextChoice by remember { mutableStateOf(fromDraft?.let { Choice(it.context) }) }
    val agentKey = agent?.agent?.id
    // Which of the agent's accounts it runs on: the one picked here, else the workspace's.
    var accountChoice by remember { mutableStateOf(fromDraft?.account) }
    val account = agent?.accounts?.let { list -> list.firstOrNull { it.id == accountChoice } ?: list.firstOrNull { it.id == agent.defaultAccount } }
    val pickedAccount = accountChoice?.takeIf { it == account?.id }
    val models = account?.models ?: agent?.models
    val modelOption = models?.firstOrNull { it.id == (modelChoice ?: Choice(agentKey?.let(model::lastModel))).id }
    // What the model takes beside it; Default uses the agent's own default entry.
    val settings = remember(agentKey, modelOption?.id, models) {
        agentKey?.let { model.modelSettings(it, modelOption?.id, account?.id) }
    }
    val effort = settings?.efforts?.firstOrNull { it.id == (effortChoice ?: Choice(agentKey?.let(model::lastEffort))).id }
    val context = settings?.contexts?.firstOrNull { it.id == (contextChoice ?: Choice(agentKey?.let(model::lastContext))).id }

    // The mode list is the agent's own and depends on the model (Default: the agent's "default" entry);
    // fall back to its closest supported mode.
    var modeId by remember(agentKey) { mutableStateOf<String?>(null) }
    val unsupported = (modelOption ?: models?.firstOrNull { it.id == "default" })?.unsupportedModes.orEmpty()
    val modes = agent?.modes.orEmpty().filter { it.id !in unsupported }
    val wantedMode = modeId ?: agent?.defaultMode
    val mode = modes.firstOrNull { it.id == wantedMode } ?: modes.firstOrNull { it.id == "ask" } ?: modes.firstOrNull()

    var picked by remember {
        mutableStateOf(model.takeNewChatProject()?.let { ProjectPick(it) } ?: loaded?.projectPath?.let { path -> draftProject(model, path) })
    }
    val last = model.lastProject
    val project = when {
        picked != null -> picked?.project
        last == "" -> null
        else -> model.projects.firstOrNull { it.path == last } ?: model.projects.firstOrNull()
    }

    var design by remember { mutableStateOf(false) }
    // A repo's chats can run in a worktree of their own (a branch and folder beside its checkout).
    // The choice is remembered per repo; a repo with no branch isn't a git repo.
    val worktreePath = project?.takeIf { it.branch != null }?.path
    var worktreeChoice by remember(worktreePath) { mutableStateOf(worktreePath?.let(model::lastWorktree) ?: false) }
    val useWorktree = worktreePath != null && worktreeChoice && !design
    val initial = loaded?.text.orEmpty()
    var field by remember { mutableStateOf(TextFieldValue(initial, TextRange(initial.length))) }
    fun setText(value: TextFieldValue) {
        field = value
    }

    // Every change is saved as a draft (debounced in the model); opening the screen isn't one.
    val fields = DraftFields(field.text, agent?.agent?.id, project?.path.orEmpty(), modelOption?.id, effort?.id, context?.id, pickedAccount)
    var first by remember { mutableStateOf(true) }
    LaunchedEffect(fields) {
        if (first) first = false else model.editDraft(fields)
    }
    val attachments = model.draftId?.let { id -> model.drafts.firstOrNull { it.id == id } }?.attachments?.toInt() ?: 0
    var editorFocus by remember { mutableStateOf(false) }

    var picker by remember { mutableStateOf<Picker?>(null) }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(picker, model.showPromptEditor) {
        if (picker == null && !model.showPromptEditor) {
            delay(120)
            focus.requestFocus()
            keyboard?.show()
        }
    }
    fun open(p: Picker) {
        focusManager.clearFocus()
        picker = p
    }

    val computer = model.current?.name.orEmpty()
    val connected = model.connection?.loaded == true
    val problem = when {
        !connected -> "Connecting to $computer…"
        agents.isEmpty() -> "No agents are installed on $computer."
        else -> (model.draftSave as? DraftSave.Failed)?.let { "Couldn't save the draft: ${it.message}" }
    }
    val canSend = agent != null && mode != null && field.text.isNotBlank() && !model.creatingChat
    val send = {
        if (canSend) {
            model.newChat(agent.agent.id, project?.path.orEmpty(), mode.id, modelOption?.id, effort?.id, context?.id, field.text.trim(), design, useWorktree, pickedAccount)
        }
    }

    AnimatedContent(
        targetState = model.showPromptEditor,
        transitionSpec = { fadeIn(tween(200)) togetherWith fadeOut(tween(160)) },
        label = "editor",
    ) { editing ->
        if (editing) {
            PromptEditor(
                model = model,
                field = field,
                onChange = ::setText,
                agent = agent?.agent,
                place = project?.name ?: "General",
                attachments = attachments,
                canSend = canSend,
                sending = model.creatingChat,
                autoFocus = editorFocus,
                onClose = { model.showPromptEditor = false },
                onSend = send,
            )
            return@AnimatedContent
        }
        val insets = WindowInsets.statusBars.union(WindowInsets.ime.union(WindowInsets.navigationBars))
        Column(Modifier.fillMaxSize().background(pal.bg).windowInsetsPadding(insets)) {
            Row(
                Modifier.fillMaxWidth().padding(start = 6.dp, end = 14.dp, top = 6.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                IconBtn(Res.drawable.ic_x, tint = pal.text) { model.showNewChat = false }
                Column(Modifier.weight(1f)) {
                    Text("New chat", style = type.heading, maxLines = 1)
                    val saved = when {
                        model.draftId == null -> ""
                        model.draftSave == DraftSave.Saving -> " · Saving…"
                        model.draftSave == DraftSave.Saved -> " · Draft saved"
                        model.draftSave is DraftSave.Failed -> " · Kept on this phone"
                        else -> ""
                    }
                    Text("on $computer$saved", style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Segmented(listOf("Chat", "Design"), if (design) 1 else 0) { design = it == 1 }
            }

            Box(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp)) {
                if (field.text.isEmpty()) {
                    val who = agent?.agent?.shortName ?: "the agent"
                    Text(
                        if (design) "What should $who design?" else "What should $who work on?",
                        style = type.prompt.copy(color = pal.textFaint),
                    )
                }
                BasicTextField(
                    value = field,
                    onValueChange = ::setText,
                    textStyle = type.prompt,
                    cursorBrush = SolidColor(pal.brand),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                    modifier = Modifier.fillMaxSize().focusRequester(focus),
                )
            }

            if (field.text.isEmpty()) {
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    (if (design) designStarters else chatStarters).forEach { s ->
                        Text(
                            s.label,
                            style = type.label.copy(color = pal.textMuted),
                            maxLines = 1,
                            modifier = Modifier.clip(Radius.full).border(1.dp, pal.border, Radius.full)
                                .tap(shape = Radius.full) { setText(TextFieldValue(s.text, TextRange(s.text.length))) }
                                .padding(horizontal = 14.dp, vertical = 9.dp),
                        )
                    }
                }
            }

            if (field.text.isNotEmpty()) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, bottom = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        if (attachments > 0) attachmentsLabel(attachments) else "",
                        style = type.caption.copy(color = pal.textFaint),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    // Room to write: the same draft, full screen.
                    IconBtn(Res.drawable.ic_maximize_2, size = 40.dp, bg = pal.surfaceHover) {
                        focusManager.clearFocus()
                        editorFocus = true
                        model.showPromptEditor = true
                    }
                }
            }

            problem?.let {
                val failed = model.draftSave is DraftSave.Failed && connected && agents.isNotEmpty()
                Text(
                    it,
                    style = type.caption.copy(color = if (failed) pal.warning else pal.textMuted),
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, bottom = 6.dp),
                )
            }

            Row(
                Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 2.dp, bottom = 10.dp).clip(Radius.xl).background(pal.surface)
                    .border(1.dp, pal.borderStrong, Radius.xl).padding(start = 6.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    agent?.let { a ->
                        Chip(a.agent.shortName, onClick = { open(Picker.Agent) }) { AgentAvatar(a.agent, 20.dp) }
                    }
                    account?.let { a ->
                        Chip(a.label, color = if (a.signedIn) pal.text else pal.warning, onClick = { open(Picker.Account) }) {
                            ChipIcon(Res.drawable.ic_circle_user, pal.textMuted)
                        }
                    }
                    Chip(project?.name ?: "General", onClick = { open(Picker.Project) }) {
                        ChipIcon(if (project == null) Res.drawable.ic_globe else Res.drawable.ic_folder, pal.textMuted)
                    }
                    if (worktreePath != null && !design) {
                        Chip(
                            if (worktreeChoice) "New worktree" else "This checkout",
                            color = if (worktreeChoice) pal.text else pal.textMuted,
                            maxWidth = 150.dp,
                            onClick = {
                                worktreeChoice = !worktreeChoice
                                model.rememberWorktree(worktreePath, worktreeChoice)
                            },
                        ) { ChipIcon(if (worktreeChoice) Res.drawable.ic_git_branch else Res.drawable.ic_folder, pal.textMuted) }
                    }
                    if (agent != null) {
                        val label = listOfNotNull(modelOption?.name ?: "Default model", effort?.label, context?.label).joinToString(" · ")
                        Chip(label, maxWidth = 190.dp, onClick = { open(Picker.Model) }) {
                            ChipIcon(Res.drawable.ic_sparkles, pal.textMuted)
                        }
                    }
                    mode?.let { m ->
                        val color = if (m.dangerous) pal.danger else pal.textMuted
                        Chip(m.label, color = if (m.dangerous) pal.danger else pal.text, onClick = { open(Picker.Mode) }) {
                            ChipIcon(Res.drawable.ic_shield_alert, color)
                        }
                    }
                }
                Box(
                    Modifier.size(44.dp).clip(Radius.full).background(if (canSend) pal.text else pal.surfaceHover)
                        .tap(enabled = canSend, shape = Radius.full, onClick = { send() }),
                    contentAlignment = Alignment.Center,
                ) {
                    if (model.creatingChat) {
                        CircularProgressIndicator(Modifier.size(18.dp), color = pal.textMuted, strokeWidth = 2.dp)
                    } else {
                        Ico(Res.drawable.ic_arrow_up, tint = if (canSend) pal.bg else pal.textFaint, size = 20.dp)
                    }
                }
            }
        }
    }

    when (picker) {
        Picker.Agent -> AgentPickerSheet(agents, agent?.agent?.id, onDismiss = { picker = null }) {
            if (it != agent?.agent?.id) {
                // Each agent has its own models; start from what it last used.
                modelChoice = null
                effortChoice = null
                contextChoice = null
                accountChoice = null
            }
            agentId = it
            picker = null
        }
        Picker.Account -> AccountPickerSheet(agent?.accounts.orEmpty(), account?.id, onDismiss = { picker = null }) {
            accountChoice = it
            picker = null
        }
        Picker.Project -> ProjectPickerSheet(model, project, onDismiss = { picker = null }) {
            picked = ProjectPick(it)
            picker = null
        }
        Picker.Mode -> ModePickerSheet(modes, mode?.id, onDismiss = { picker = null }) {
            modeId = it
            picker = null
        }
        Picker.Model -> RunSettingsSheet(
            models = models.orEmpty(),
            model = modelOption?.id,
            efforts = settings?.efforts.orEmpty(),
            effort = effort?.id,
            contexts = settings?.contexts.orEmpty(),
            context = context?.id,
            allowDefault = true,
            onDismiss = { picker = null },
            onModel = { modelChoice = Choice(it) },
            onEffort = { effortChoice = Choice(it) },
            onContext = { contextChoice = Choice(it) },
        )
        null -> {}
    }
}

/** A draft's project: "" is General; a repo the phone doesn't list yet is made from its path. */
private fun draftProject(model: AppModel, path: String): ProjectPick =
    if (path.isEmpty()) ProjectPick(null)
    else ProjectPick(
        model.projects.firstOrNull { it.path == path }
            ?: ProjectView(path, path.trimEnd('/').substringAfterLast('/'), path, false, null, emptyList(), emptyList()),
    )

fun attachmentsLabel(n: Int) = if (n == 1) "1 attachment from the desktop" else "$n attachments from the desktop"

@Composable
private fun ChipIcon(icon: DrawableResource, tint: Color) {
    Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) { Ico(icon, tint = tint, size = 16.dp) }
}

/** A filled pill, so it reads as a button and as cut off when the row scrolls past the edge. */
@Composable
private fun Chip(label: String, color: Color = pal.text, maxWidth: Dp = 120.dp, onClick: () -> Unit, leading: @Composable () -> Unit) {
    Row(
        Modifier.clip(Radius.full).background(pal.surfaceHover).tap(shape = Radius.full, onClick = onClick)
            .padding(start = 7.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        leading()
        Text(label, style = type.label.copy(color = color), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = maxWidth))
    }
}

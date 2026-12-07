package dev.mothr.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.mothr.client.ChangedFileView
import dev.mothr.client.PrChecksView
import dev.mothr.client.PrDetailsView
import dev.mothr.client.PrDraftKindView
import dev.mothr.client.PrPanelView
import dev.mothr.client.PrStateView
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_check
import dev.mothr.mobile.resources.ic_circle_alert
import dev.mothr.mobile.resources.ic_clock
import dev.mothr.mobile.resources.ic_link
import dev.mothr.mobile.resources.ic_refresh_cw
import dev.mothr.mobile.resources.ic_x
import kotlinx.coroutines.delay

/**
 * A chat's way out, as the phone shows it: what stands between its edits and a merge, its checks and
 * review comments, and the buttons that send them back to the agent. The desktop does the work (git and
 * `gh` on that computer); this asks.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PrSheet(model: AppModel) {
    val id = model.prFor ?: return
    // The desktop watches a chat's pull request while something asks about it.
    LaunchedEffect(id) {
        while (true) {
            delay(45_000)
            model.act { refreshPr(id) }
        }
    }
    ModalBottomSheet(
        onDismissRequest = { model.hidePr() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = pal.raised,
        scrimColor = Color.Black.copy(alpha = if (pal.dark) 0.55f else 0.3f),
        dragHandle = {
            Box(Modifier.padding(top = 10.dp, bottom = 6.dp).size(width = 36.dp, height = 4.dp).clip(Radius.full).background(pal.borderStrong))
        },
    ) {
        val panel = model.prPanel
        val uri = LocalUriHandler.current
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).imePadding().padding(horizontal = 20.dp).padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                val pr = panel?.pr
                Text(
                    pr?.let { "#${it.chip.number} ${it.title}" } ?: "Pull request",
                    style = type.title,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                IconBtn(Res.drawable.ic_refresh_cw) { model.act { refreshPr(id) } }
                pr?.let { d -> IconBtn(Res.drawable.ic_link) { runCatching { uri.openUri(d.chip.url) } } }
            }
            if (panel == null) {
                Text("Reading the checkout…", style = type.body.copy(color = pal.textMuted))
            } else {
                panel.error?.let { Text(it, style = type.caption.copy(color = pal.warning)) }
                val pr = panel.pr
                if (pr == null) ShipSteps(model, id, panel, withOpen = true)
                else if (pr.chip.state == PrStateView.OPEN || pr.chip.state == PrStateView.DRAFT) {
                    LivePr(model, id, pr)
                    ShipSteps(model, id, panel, withOpen = false)
                } else {
                    Text(
                        if (pr.chip.state == PrStateView.MERGED) "Merged into ${pr.base}." else "Closed without merging.",
                        style = type.body.copy(color = pal.textMuted),
                    )
                }
            }
        }
    }
}

@Composable
private fun SectionLabel(text: String, detail: String? = null) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(text.uppercase(), style = type.caption.copy(color = pal.textFaint))
        detail?.let { Text(it, style = type.caption.copy(color = pal.textFaint)) }
    }
}

/** Checks, review comments and the merge of an open pull request. */
@Composable
private fun LivePr(model: AppModel, id: String, pr: PrDetailsView) {
    val uri = LocalUriHandler.current
    Text(
        listOfNotNull("${pr.head} → ${pr.base}", pr.review, if (pr.conflicts) "has conflicts" else null).joinToString(" · "),
        style = type.caption.copy(color = if (pr.conflicts) pal.warning else pal.textFaint),
    )

    // Checks
    val failing = pr.checks.count { it.state == PrChecksView.FAILING }
    val running = pr.checks.count { it.state == PrChecksView.PENDING }
    val passed = pr.checks.count { it.state == PrChecksView.PASSING }
    SectionLabel("Checks", listOfNotNull(failing.takeIf { it > 0 }?.let { "$it failing" }, running.takeIf { it > 0 }?.let { "$it running" }, passed.takeIf { it > 0 }?.let { "$it passed" }).joinToString(" · "))
    if (pr.checks.isEmpty()) Text("No checks reported", style = type.body.copy(color = pal.textMuted))
    pr.checks.forEach { c ->
        val (icon, tint) = when (c.state) {
            PrChecksView.PASSING -> Res.drawable.ic_check to pal.success
            PrChecksView.FAILING -> Res.drawable.ic_x to pal.danger
            PrChecksView.PENDING -> Res.drawable.ic_clock to pal.warning
            PrChecksView.NONE -> Res.drawable.ic_circle_alert to pal.textFaint
        }
        Row(
            Modifier.fillMaxWidth().tap(enabled = c.url.isNotEmpty()) { runCatching { uri.openUri(c.url) } }.padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Ico(icon, tint = tint, size = 17.dp)
            Text(if (c.workflow.isEmpty() || c.workflow == c.name) c.name else "${c.workflow} / ${c.name}", style = type.body, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        }
    }
    if (failing > 0) Btn("Fix failing checks", modifier = Modifier.fillMaxWidth()) { model.act { fixFailingChecks(id) } }

    // Review comments: the open ones are ticked until something is ticked by hand.
    var ticked by remember(id) { mutableStateOf<Set<String>?>(null) }
    val open = pr.threads.filter { !it.resolved }
    val picked = (ticked ?: open.map { it.id }.toSet()).filter { t -> pr.threads.any { it.id == t } }.toSet()
    SectionLabel("Review comments", "${open.size} open")
    if (pr.threads.isEmpty()) Text("No comments yet", style = type.body.copy(color = pal.textMuted))
    pr.threads.forEach { t ->
        val on = t.id in picked
        Row(
            Modifier.fillMaxWidth().tap { ticked = if (on) picked - t.id else picked + t.id }.padding(vertical = 4.dp),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                Modifier.padding(top = 2.dp).size(18.dp).clip(Radius.sm).background(if (on) pal.text else pal.surfaceHover),
                contentAlignment = Alignment.Center,
            ) { if (on) Ico(Res.drawable.ic_check, tint = pal.bg, size = 14.dp) }
            Column(Modifier.weight(1f)) {
                Text(
                    listOfNotNull(t.place, if (t.resolved) "resolved" else if (t.outdated) "outdated" else null).joinToString(" · "),
                    style = type.caption.copy(color = pal.textMuted, fontFamily = FontFamily.Monospace),
                )
                Text(t.comments.firstOrNull()?.body?.trim().orEmpty(), style = type.body, maxLines = 3, overflow = TextOverflow.Ellipsis)
                Text(t.comments.map { it.author }.distinct().joinToString(", "), style = type.caption.copy(color = pal.textFaint))
            }
        }
    }
    if (pr.threads.isNotEmpty()) {
        Btn("Send ${picked.size.takeIf { it > 0 } ?: ""} to the agent".replace("  ", " "), enabled = picked.isNotEmpty(), modifier = Modifier.fillMaxWidth()) {
            model.act { sendReviewComments(id, picked.toList()) }
        }
    }

    // Merge: only what the repo allows, and asked about first.
    val methods = pr.mergeMethods.ifEmpty { listOf(dev.mothr.client.MergeMethodView("squash", "Squash and merge"), dev.mothr.client.MergeMethodView("merge", "Create a merge commit"), dev.mothr.client.MergeMethodView("rebase", "Rebase and merge")) }
    var method by remember(id, methods) { mutableStateOf(methods.first().id) }
    var confirming by remember(id) { mutableStateOf(false) }
    SectionLabel("Merge")
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        methods.forEach { m ->
            val active = m.id == method
            Pill(m.label, color = if (active) pal.text else pal.textMuted, bg = if (active) pal.surfaceHover else Color.Transparent) { method = m.id; confirming = false }
        }
    }
    val blocked = pr.conflicts || pr.chip.state == PrStateView.DRAFT
    if (!confirming) {
        Btn(if (blocked) (if (pr.conflicts) "Resolve the conflicts first" else "Still a draft") else "Merge…", tone = Tone.Primary, enabled = !blocked, modifier = Modifier.fillMaxWidth()) { confirming = true }
    } else {
        val label = methods.firstOrNull { it.id == method }?.label?.lowercase() ?: method
        Text("Merge #${pr.chip.number} into ${pr.base} ($label)? Mothr can't undo it.", style = type.body)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Btn("Cancel", tone = Tone.Ghost) { confirming = false }
            Btn("Merge", tone = Tone.Primary) {
                confirming = false
                model.act { mergePr(id, method) }
            }
        }
    }
}

/** Commit, branch, push and open: the steps before there is a pull request (and after it, for more work). */
@Composable
private fun ShipSteps(model: AppModel, id: String, p: PrPanelView, withOpen: Boolean) {
    var form by remember(id) { mutableStateOf<String?>(null) }
    var message by remember(id) { mutableStateOf("") }
    var branch by remember(id, p.suggestedBranch) { mutableStateOf(p.suggestedBranch) }
    var title by remember(id) { mutableStateOf("") }
    var body by remember(id) { mutableStateOf("") }
    var base by remember(id, p.base) { mutableStateOf(p.base.orEmpty()) }
    var draftPr by remember(id) { mutableStateOf(false) }
    var writing by remember(id) { mutableStateOf<PrDraftKindView?>(null) }

    // A text the desktop drafted lands in the form that asked for it.
    val drafted = model.prDraft
    LaunchedEffect(drafted?.seq) {
        val d = drafted ?: return@LaunchedEffect
        val asked = writing == d.kind
        writing = null
        if (d.error != null) {
            model.toast = d.error
            return@LaunchedEffect
        }
        when (d.kind) {
            PrDraftKindView.COMMIT -> message = if (d.body.isEmpty()) d.title else "${d.title}\n\n${d.body}"
            PrDraftKindView.PULL_REQUEST -> if (d.title.isNotEmpty() && (asked || title.isEmpty() || body.isEmpty())) {
                title = d.title
                body = d.body
            }
        }
    }

    SectionLabel(if (withOpen) "Open a pull request" else "More work")
    if (!p.hasRemote || !p.onGithub) {
        Text(if (!p.hasRemote) "This checkout has no origin to push to" else "The origin isn't a GitHub repo", style = type.caption.copy(color = pal.textMuted))
    }
    val pushed = p.pushed && p.unpushed == 0u
    StepRow(
        done = p.uncommitted == 0u,
        title = if (p.uncommitted == 0u) "Everything is committed" else "${p.uncommitted} file${if (p.uncommitted == 1u) "" else "s"} changed",
        detail = p.branch?.let { "on $it" },
        action = if (p.uncommitted > 0u) "Commit…" else null,
    ) { form = if (form == "commit") null else "commit" }
    // The files the commit takes, all ticked until something is unticked by hand.
    var files by remember(id) { mutableStateOf<List<ChangedFileView>>(emptyList()) }
    var skipped by remember(id) { mutableStateOf<Set<String>>(emptySet()) }
    if (form == "commit") {
        LaunchedEffect(id, p.uncommitted) {
            model.uncommittedChanges(id).onSuccess { files = it.files }
        }
        if (files.size > 1) {
            files.forEach { f ->
                val on = f.path !in skipped
                Row(
                    Modifier.fillMaxWidth().tap { skipped = if (on) skipped + f.path else skipped - f.path }.padding(vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Box(
                        Modifier.size(18.dp).clip(Radius.sm).background(if (on) pal.text else pal.surfaceHover),
                        contentAlignment = Alignment.Center,
                    ) { if (on) Ico(Res.drawable.ic_check, tint = pal.bg, size = 14.dp) }
                    ChangeBadge(f.kind)
                    Column(Modifier.weight(1f)) {
                        Text(f.name, style = type.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (f.folder.isNotEmpty()) Text(f.folder, style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    ChangeCounts(f.added, f.removed)
                }
            }
        }
        Field(message, "Commit message") { message = it }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Btn(if (writing == PrDraftKindView.COMMIT) "Writing…" else "Write it for me", enabled = writing == null) {
                writing = PrDraftKindView.COMMIT
                model.act { draftPrText(id, PrDraftKindView.COMMIT, true) }
            }
            val ticked = files.filter { it.path !in skipped }
            Btn("Commit", tone = Tone.Primary, enabled = message.isNotBlank() && (files.size < 2 || ticked.isNotEmpty())) {
                val m = message
                // Everything goes in unless some files were left out; a rename goes in under both names.
                val paths = if (skipped.none { s -> files.any { it.path == s } }) null else ticked.flatMap { listOfNotNull(it.oldPath, it.path) }
                message = ""
                form = null
                skipped = emptySet()
                model.act { commitChanges(id, m, paths) }
            }
        }
    }
    if (p.onDefaultBranch) {
        StepRow(done = false, title = "On ${p.branch ?: "the main branch"}, the main branch", detail = "Start a branch for this work before pushing", action = "Start a branch…") {
            form = if (form == "branch") null else "branch"
        }
        if (form == "branch") {
            Field(branch, "Branch name", singleLine = true) { branch = it }
            Btn("Start branch", tone = Tone.Primary, enabled = branch.isNotBlank()) {
                val b = branch
                form = null
                model.act { startBranch(id, b) }
            }
        }
        return
    }
    val can = p.hasRemote && p.onGithub && p.branch != null
    StepRow(
        done = pushed,
        title = when {
            pushed -> "Pushed"
            p.pushed -> "${p.unpushed} commit${if (p.unpushed == 1u) "" else "s"} not pushed"
            p.unpushed > 0u -> "${p.unpushed} commit${if (p.unpushed == 1u) "" else "s"} to publish"
            else -> "Not pushed yet"
        },
        detail = p.branch.takeIf { !pushed }?.let { "to origin/$it" },
        action = if (can && !pushed) "Push" else null,
    ) { model.act { pushBranch(id) } }
    if (withOpen) {
        StepRow(done = false, title = "No pull request yet", detail = p.base?.let { "into $it" }, action = if (can && pushed) "Create pull request…" else null) {
            form = if (form == "create") null else "create"
            if (form == "create") model.act { draftPrText(id, PrDraftKindView.PULL_REQUEST, false) }
        }
        if (form == "create") {
            Field(title, "Title", singleLine = true) { title = it }
            Field(body, "Description") { body = it }
            Field(base, "Merge into", singleLine = true) { base = it }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Pill("Draft", color = if (draftPr) pal.text else pal.textMuted, bg = if (draftPr) pal.surfaceHover else Color.Transparent) { draftPr = !draftPr }
                Spacer(Modifier.weight(1f))
                Btn(if (writing == PrDraftKindView.PULL_REQUEST) "Writing…" else "Write it for me", enabled = writing == null) {
                    writing = PrDraftKindView.PULL_REQUEST
                    model.act { draftPrText(id, PrDraftKindView.PULL_REQUEST, true) }
                }
            }
            Btn("Create", tone = Tone.Primary, enabled = title.isNotBlank(), modifier = Modifier.fillMaxWidth()) {
                val t = title
                val b = body
                val ba = base.ifBlank { null }
                val d = draftPr
                form = null
                model.act { createPr(id, t, b, ba, d) }
            }
        }
    }
    Spacer(Modifier.height(1.dp))
}

@Composable
private fun StepRow(done: Boolean, title: String, detail: String?, action: String?, onAction: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Ico(if (done) Res.drawable.ic_check else Res.drawable.ic_circle_alert, tint = if (done) pal.success else pal.textFaint, size = 17.dp)
        Column(Modifier.weight(1f)) {
            Text(title, style = type.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
            detail?.let { Text(it, style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        action?.let { Btn(it, onClick = onAction) }
    }
}

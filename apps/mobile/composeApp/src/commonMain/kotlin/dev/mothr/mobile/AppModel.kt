package dev.mothr.mobile

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import com.russhwolf.settings.Settings
import dev.mothr.client.AgentView
import dev.mothr.client.Attention
import dev.mothr.client.AttentionKind
import dev.mothr.client.ChatDetail
import dev.mothr.client.ChatGroup
import dev.mothr.client.ClientException
import dev.mothr.client.ConnectionInfo
import dev.mothr.client.ConnectionState
import dev.mothr.client.DirView
import dev.mothr.client.DraftView
import dev.mothr.client.FileHitView
import dev.mothr.client.FileView
import dev.mothr.client.ModelSettings
import dev.mothr.client.MothrClient
import dev.mothr.client.ProjectView
import dev.mothr.client.PrDraftView
import dev.mothr.client.PrPanelView
import dev.mothr.client.TerminalView
import dev.mothr.client.UsageView
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.IO
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlin.random.Random
import kotlin.uuid.ExperimentalUuidApi
import kotlin.uuid.Uuid
import org.jetbrains.compose.resources.decodeToImageBitmap

/** One paired desktop. It stays connected while paired, whichever computer is on screen. */
class Computer internal constructor(
    val id: String,
    client: MothrClient,
    customName: String?,
    hostName: String?,
) {
    var client: MothrClient by mutableStateOf(client)
        internal set
    var connection: ConnectionInfo? by mutableStateOf(null)
        internal set

    /** The name given on this phone. */
    var customName: String? by mutableStateOf(customName)
        internal set

    /** The name the desktop reports; remembered so it still shows while offline. */
    var hostName: String? by mutableStateOf(hostName)
        internal set

    val address: String get() = client.server().removePrefix("https://").removePrefix("http://")
    val name: String get() = customName ?: hostName ?: address
    val needsYou: Int get() = connection?.needsYou?.toInt() ?: 0

    internal var loop: Job? = null

    /** Requests already notified about; each notifies at most once. */
    internal val seen = mutableSetOf<String>()

    /** Requests with a notification up. */
    internal val shown = mutableSetOf<String>()

    /** Requests are numbered per desktop, so notifications need the computer in their key. */
    internal fun notificationKey(key: String) = "$id/$key"

    /** Connected with the snapshot in: drafts saved while offline go out when this turns on. */
    internal var online = false
    internal var retrying = false
    internal var retryWanted = false
}

/** What the new-chat screen holds, as a draft. A null [projectPath] means no repo picked yet. */
data class DraftFields(
    val text: String,
    val agentId: String?,
    val projectPath: String?,
    val model: String?,
    val effort: String?,
    val context: String?,
    val account: String?,
)

/** Where saving the open draft stands. */
sealed interface DraftSave {
    data object Idle : DraftSave
    data object Saving : DraftSave
    data object Saved : DraftSave
    data class Failed(val message: String) : DraftSave
}

/** A toast with one action, such as Undo. */
class Snack(val text: String, val action: String, val onAction: () -> Unit)

/** A message open for picking out a part of it ([markdown]: an agent's reply, shown as it reads). */
data class SelectText(val text: String, val markdown: Boolean)

/**
 * The app's state. All data comes from the Rust client (the desktop's own session model and
 * reducer); this class only turns its change notifications into Compose state.
 *
 * One instance per process ([Mothr.model]). Every paired computer keeps its connection, and any
 * of them can notify; the chat screens show the [current] one. While the app is off screen the
 * connections stay up (if [runInBackground]).
 */
class AppModel(private val scope: CoroutineScope) {
    private val prefs = Settings()

    var computers: List<Computer> by mutableStateOf(emptyList())
        private set
    var current: Computer? by mutableStateOf(null)
        private set
    val client: MothrClient? get() = current?.client
    val connection: ConnectionInfo? get() = current?.connection

    var groups: List<ChatGroup> by mutableStateOf(emptyList())
        private set
    var usage: List<UsageView> by mutableStateOf(emptyList())
        private set
    var agents: List<AgentView> by mutableStateOf(emptyList())
        private set
    var projects: List<ProjectView> by mutableStateOf(emptyList())
        private set

    /** Chat stack: the last id is on screen (subagents push on top of their orchestrator). */
    var stack: List<String> by mutableStateOf(emptyList())
        private set
    var openChat: ChatDetail? by mutableStateOf(null)
        private set

    /** The chat whose terminal is on screen, and its live screen (null until the shell is up). */
    var terminalFor: String? by mutableStateOf(null)
        private set
    var terminal: TerminalView? by mutableStateOf(null)
        private set

    /** The chat whose pull request sheet is open, what the desktop says about it, and the last text it drafted. */
    var prFor: String? by mutableStateOf(null)
        private set
    var prPanel: PrPanelView? by mutableStateOf(null)
        private set
    var prDraft: PrDraftView? by mutableStateOf(null)
        private set

    /** The chat whose changes sheet is open (what git says changed in its checkout). */
    var changesFor: String? by mutableStateOf(null)
        private set

    var query by mutableStateOf("")
    var pairError: String? by mutableStateOf(null)
        private set
    var toast: String? by mutableStateOf(null)

    /** A toast with an action; it stays a little longer than [toast]. */
    var snack: Snack? by mutableStateOf(null)

    /** The message open on the "Select text" page, over everything else. */
    var selectingText: SelectText? by mutableStateOf(null)

    /** A message to quote in a chat's composer, as (chat id, text): that composer takes it in and clears it. */
    var quoting: Pair<String, String>? by mutableStateOf(null)

    private var newChatOpen by mutableStateOf(false)

    /** The new-chat screen is open. Closing it saves its draft at once. */
    var showNewChat: Boolean
        get() = newChatOpen
        set(on) {
            if (!on) {
                flushDraft()
                showPromptEditor = false
            }
            newChatOpen = on
        }

    /** The full-screen prompt editor is open over the new-chat screen. */
    var showPromptEditor by mutableStateOf(false)
    var showUsage by mutableStateOf(false)
    var showComputers by mutableStateOf(false)

    /** Unsent new chats on the current computer, shared with the desktop, newest first. */
    var drafts: List<DraftView> by mutableStateOf(emptyList())
        private set

    /** The draft the new-chat screen edits; null until its first save. */
    var draftId: String? by mutableStateOf(null)
        private set
    var draftSave: DraftSave by mutableStateOf(DraftSave.Idle)
        private set

    /** The draft the new-chat screen opens with; taken once by the screen. */
    private var draftToLoad: DraftView? = null
    private var draftComputer: Computer? = null
    private var pendingDraft: DraftFields? = null
    private var draftJob: Job? = null

    /** Draft saves, deletes and the chat that sends a draft go out one at a time, in order. */
    private val draftLock = Mutex()

    var creatingChat by mutableStateOf(false)
        private set

    /** The Projects list is open. */
    var showProjects by mutableStateOf(false)

    /** The project being browsed, the folder on screen ("" is its root) and the open file. */
    var openProject: ProjectView? by mutableStateOf(null)
        private set
    var projectDir by mutableStateOf("")
        private set
    var projectFile: String? by mutableStateOf(null)
        private set

    /** The project a "New chat here" starts in; taken once by the new-chat screen. */
    private var newChatProject: ProjectView? = null

    /** The pairing screen is open on top of an already paired phone. */
    var addingComputer by mutableStateOf(false)
        private set

    /** Keep the connections and notifications going while the app is closed. */
    var runInBackground: Boolean by mutableStateOf(prefs.getBoolean(KEY_BACKGROUND, true))
        private set

    /** Where updating the app stands (see [Mothr.updates]). */
    var update: UpdateStatus by mutableStateOf(UpdateStatus.Idle)
        private set

    /** Download new versions in the background, ready to install with one tap. Off, a new
     *  version is offered above the chats and downloads when tapped. */
    var autoUpdate: Boolean by mutableStateOf(prefs.getBoolean(KEY_AUTO_UPDATE, false))
        private set

    /** Fold each run of finished tool calls into one line ("Ran 3 commands · Edited 2 files"). */
    var compactChats: Boolean by mutableStateOf(prefs.getBoolean(KEY_COMPACT_CHATS, true))
        private set

    fun toggleCompactChats(on: Boolean) {
        compactChats = on
        prefs.putBoolean(KEY_COMPACT_CHATS, on)
    }

    /** How the app looks on this phone. */
    var themeMode: ThemeMode by mutableStateOf(ThemeMode.of(prefs.getString(KEY_THEME, "system")))
        private set
    var accent: AccentPreset by mutableStateOf(AccentPreset.of(prefs.getString(KEY_ACCENT, "violet")))
        private set
    var tone: TonePreset by mutableStateOf(TonePreset.of(prefs.getString(KEY_TONE, "graphite")))
        private set
    var showAppearance by mutableStateOf(false)

    fun setLook(mode: ThemeMode = themeMode, accent: AccentPreset = this.accent, tone: TonePreset = this.tone) {
        themeMode = mode
        this.accent = accent
        this.tone = tone
        prefs.putString(KEY_THEME, mode.id)
        prefs.putString(KEY_ACCENT, accent.id)
        prefs.putString(KEY_TONE, tone.id)
    }

    private val background get() = Mothr.background

    /** The UI is on screen. Off screen, only the connection and [Attention] are tracked. */
    private var foreground = false

    /** Disconnected from the notification; reconnects when the app is opened. */
    private var paused = false
    private var lastStatus = ""

    init {
        restore()
        Mothr.updates?.let { updates ->
            scope.launch {
                delay(5_000)
                while (isActive) {
                    checkForUpdate(updates, manual = false)
                    delay(12 * 60 * 60 * 1000L)
                }
            }
        }
    }

    /** "Check for updates" in the settings menu. */
    fun checkForUpdate() {
        val updates = Mothr.updates ?: return
        scope.launch { checkForUpdate(updates, manual = true) }
    }

    private suspend fun checkForUpdate(updates: AppUpdates, manual: Boolean) {
        val now = update
        if (now is UpdateStatus.Checking || now is UpdateStatus.Downloading) return
        if (!manual && now is UpdateStatus.Ready) return
        update = UpdateStatus.Checking
        val offer = try {
            updates.check()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            // A failed background check keeps quiet; asking explicitly says why.
            update = if (manual) UpdateStatus.Failed(e.message ?: "Couldn't check for updates") else now.takeUnless { it is UpdateStatus.Checking } ?: UpdateStatus.Idle
            return
        }
        update = when {
            offer == null -> UpdateStatus.UpToDate
            updates.isDownloaded(offer) -> UpdateStatus.Ready(offer)
            else -> UpdateStatus.Available(offer)
        }
        if (offer != null && autoUpdate && update is UpdateStatus.Available) downloadUpdate(updates, offer)
    }

    /** "Update" on the banner: download if needed, then hand it to the installer. */
    fun updateNow() {
        val updates = Mothr.updates ?: return
        when (val u = update) {
            is UpdateStatus.Ready -> installUpdate()
            is UpdateStatus.Available -> scope.launch {
                downloadUpdate(updates, u.offer)
                installUpdate()
            }
            is UpdateStatus.Failed -> retryUpdate()
            else -> {}
        }
    }

    private fun downloadUpdate() {
        val updates = Mothr.updates ?: return
        val offer = (update as? UpdateStatus.Available)?.offer ?: (update as? UpdateStatus.Failed)?.offer ?: return
        scope.launch { downloadUpdate(updates, offer) }
    }

    private suspend fun downloadUpdate(updates: AppUpdates, offer: UpdateOffer) {
        update = UpdateStatus.Downloading(offer)
        update = try {
            updates.download(offer)
            UpdateStatus.Ready(offer)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            UpdateStatus.Failed(e.message ?: "Couldn't download the update", offer)
        }
    }

    /** "Install" on the update banner. */
    fun installUpdate() {
        val offer = (update as? UpdateStatus.Ready)?.offer ?: return
        Mothr.updates?.install(offer)
    }

    /** The system installer reported back (Android). */
    fun updateFailed(message: String?, cancelled: Boolean) {
        val offer = (update as? UpdateStatus.Ready)?.offer ?: return
        if (!cancelled) update = UpdateStatus.Failed(message ?: "Couldn't install the update", offer, installFailed = true)
    }

    /** "Try again" after a failed download or install. */
    fun retryUpdate() {
        val failed = update as? UpdateStatus.Failed ?: return
        val offer = failed.offer ?: return checkForUpdate()
        if (failed.installFailed) {
            update = UpdateStatus.Ready(offer)
            installUpdate()
        } else {
            update = UpdateStatus.Available(offer)
            downloadUpdate()
        }
    }

    fun toggleAutoUpdate(on: Boolean) {
        autoUpdate = on
        prefs.putBoolean(KEY_AUTO_UPDATE, on)
        val offer = (update as? UpdateStatus.Available)?.offer
        val updates = Mothr.updates
        if (on && offer != null && updates != null) scope.launch { downloadUpdate(updates, offer) }
    }

    private fun restore() {
        // Before several computers were supported there was a single saved link.
        prefs.getStringOrNull(KEY_LINK)?.let { link ->
            prefs.putString(linkKey(newId().also { saveIds(listOf(it)) }), link)
            prefs.remove(KEY_LINK)
        }
        val saved = savedIds().mapNotNull { id ->
            val link = prefs.getStringOrNull(linkKey(id)) ?: return@mapNotNull null
            val client = try {
                MothrClient(link)
            } catch (e: Throwable) {
                return@mapNotNull null
            }
            Computer(id, client, prefs.getStringOrNull(nameKey(id)), prefs.getStringOrNull(hostKey(id)))
        }
        if (saved.isEmpty()) return
        computers = saved
        current = saved.firstOrNull { it.id == prefs.getStringOrNull(KEY_CURRENT) } ?: saved.first()
        saved.forEach(::start)
        background.keepAlive(runInBackground)
    }

    private fun savedIds() = prefs.getString(KEY_COMPUTERS, "").split(',').filter { it.isNotEmpty() }
    private fun saveIds(ids: List<String>) = prefs.putString(KEY_COMPUTERS, ids.joinToString(","))
    private fun newId() = Random.nextLong().toULong().toString(16)

    private fun start(computer: Computer) {
        computer.client.connect()
        startLoop(computer)
        // Drafts that didn't reach the desktop last time: into the list now, to the desktop
        // as soon as it answers.
        retryPending(computer)
    }

    /** Called by the platform when the UI appears or goes away. */
    fun setForeground(on: Boolean) {
        if (foreground == on) return
        foreground = on
        if (computers.isEmpty()) return
        if (on) {
            resume()
            computers.forEach { c -> scope.launch { refresh(c) } }
            return
        }
        // Leaving the app: whatever is typed gets saved now, not after the debounce.
        flushDraft()
        // A request that came while the app was on screen and is still open notifies now.
        computers.forEach { c -> scope.launch { refresh(c) } }
        if (!runInBackground) {
            disconnectAll()
            paused = true
        }
    }

    private fun resume() {
        if (!paused) return
        paused = false
        computers.forEach { it.client.connect() }
        background.keepAlive(runInBackground)
    }

    private fun disconnectAll() {
        val clients = computers.map { it.client }
        scope.launch(Dispatchers.IO) { clients.forEach { it.disconnect() } }
    }

    fun toggleBackground(on: Boolean) {
        runInBackground = on
        prefs.putBoolean(KEY_BACKGROUND, on)
        if (computers.isNotEmpty() && !paused) background.keepAlive(on)
    }

    /** "Disconnect" on the ongoing notification: stop until the app is opened again. */
    fun pauseUntilOpened() {
        if (computers.isEmpty()) return
        paused = true
        background.keepAlive(false)
        disconnectAll()
        computers.forEach(::clearNotifications)
    }

    /** Open a chat from a notification: [path] is the orchestrator then the subagent. */
    fun openPath(computerId: String, path: List<String>) {
        val computer = computers.firstOrNull { it.id == computerId } ?: return
        if (path.isEmpty()) return
        select(computer)
        addingComputer = false
        showNewChat = false
        showUsage = false
        stack = path
        hideTerminal()
        openChat = computer.client.chat(path.last())
        withdrawChat(computer, path.last())
        act { markRead(path.last()) }
    }

    /**
     * Answer from a notification without opening the app. Returns an error message, or null
     * when the desktop took the answer. The answer only ever goes to the computer that asked.
     */
    suspend fun quickReply(computerId: String, chatId: String, entryId: String, kind: AttentionKind, replyId: String): String? {
        val computer = computers.firstOrNull { it.id == computerId }
            ?: return "That computer isn't paired anymore".also { background.failed(it) }
        val c = computer.client
        return try {
            withContext(Dispatchers.IO) {
                when (kind) {
                    AttentionKind.PERMISSION -> c.respondPermission(chatId, entryId, replyId)
                    AttentionKind.QUESTION -> c.answerQuestion(chatId, entryId, listOf(listOf(replyId)))
                }
            }
            val key = "$chatId/$entryId"
            if (computer.shown.remove(key)) background.withdraw(computer.notificationKey(key))
            null
        } catch (e: Throwable) {
            e.friendly().also { background.failed(it) }
        }
    }

    /**
     * One background check (iOS background refresh): connect, wait for each desktop's state,
     * post notifications, and drop the connections again if the app is still off screen.
     * Computers are checked side by side, so an unreachable one can't use up the time.
     */
    suspend fun checkOnce(timeoutMs: Long) {
        coroutineScope {
            computers.forEach { computer ->
                launch {
                    val c = computer.client
                    c.connect()
                    var rev = 0uL
                    val start = kotlin.time.TimeSource.Monotonic.markNow()
                    while (start.elapsedNow().inWholeMilliseconds < timeoutMs) {
                        val conn = c.connection()
                        if (conn.loaded && conn.state == ConnectionState.CONNECTED) break
                        if (conn.state == ConnectionState.UNAUTHORIZED) break
                        rev = withContext(Dispatchers.IO) { c.waitForChange(rev, 1_000u) }
                    }
                    refresh(computer)
                    if (!foreground && !runInBackground) withContext(Dispatchers.IO) { c.disconnect() }
                }
            }
        }
    }

    fun startAdding() {
        pairError = null
        showComputers = false
        addingComputer = true
    }

    fun cancelAdding() {
        pairError = null
        addingComputer = false
    }

    /**
     * Pair from a link. A link for a computer that's already here (same token, or same address
     * with a new token) updates that entry, so re-pairing never creates a duplicate.
     */
    fun pair(link: String) {
        pairError = null
        val client = try {
            MothrClient(link)
        } catch (e: Throwable) {
            pairError = e.friendly()
            return
        }
        val existing = computers.firstOrNull { token(it.client) == token(client) || it.client.server() == client.server() }
        val computer = when {
            existing == null -> Computer(newId(), client, null, null).also {
                computers = computers + it
                saveIds(computers.map { c -> c.id })
                start(it)
            }
            existing.client.link() == client.link() -> {
                client.close()
                toast = "Already paired with ${existing.name}"
                existing
            }
            else -> existing.also { replaceClient(it, client) }
        }
        prefs.putString(linkKey(computer.id), computer.client.link())
        addingComputer = false
        select(computer)
        resume()
        background.keepAlive(runInBackground)
    }

    private fun token(client: MothrClient) = client.link().substringAfter("?token=")

    private fun replaceClient(computer: Computer, client: MothrClient) {
        shutDown(computer)
        computer.client = client
        computer.connection = null
        start(computer)
    }

    /** Stop a computer's connection and take down what it had on the phone. */
    private fun shutDown(computer: Computer) {
        computer.loop?.cancel()
        clearNotifications(computer)
        computer.seen.clear()
        val old = computer.client
        scope.launch(Dispatchers.IO) { old.disconnect(); old.close() }
    }

    /** Show this computer's chats. */
    fun select(computer: Computer) {
        showComputers = false
        if (current === computer) return
        current = computer
        prefs.putString(KEY_CURRENT, computer.id)
        clearView()
        scope.launch { refresh(computer) }
    }

    private fun clearView() {
        stack = emptyList()
        openChat = null
        hideTerminal()
        groups = emptyList()
        usage = emptyList()
        agents = emptyList()
        projects = emptyList()
        query = ""
        drafts = emptyList()
        showNewChat = false
        showUsage = false
        showProjects = false
        closeProject()
    }

    /** Give a computer a name on this phone; a blank name goes back to the desktop's own. */
    fun rename(computer: Computer, name: String) {
        val clean = name.trim().ifEmpty { null }
        computer.customName = clean
        if (clean != null) prefs.putString(nameKey(computer.id), clean) else prefs.remove(nameKey(computer.id))
        updateStatus()
    }

    fun unpair(computer: Computer) {
        shutDown(computer)
        computers = computers - computer
        saveIds(computers.map { it.id })
        listOf(linkKey(computer.id), nameKey(computer.id), hostKey(computer.id), projectKey(computer.id)).forEach(prefs::remove)
        pendingIds(computer).forEach { clearPending(computer, it) }
        if (current === computer) {
            current = computers.firstOrNull()
            clearView()
            val next = current
            if (next != null) {
                prefs.putString(KEY_CURRENT, next.id)
                scope.launch { refresh(next) }
            } else {
                prefs.remove(KEY_CURRENT)
            }
        }
        if (computers.isEmpty()) {
            showComputers = false
            addingComputer = false
            background.keepAlive(false)
        }
        updateStatus()
    }

    private fun startLoop(computer: Computer) {
        computer.loop?.cancel()
        val c = computer.client
        computer.loop = scope.launch {
            var rev = 0uL
            refresh(computer)
            while (isActive) {
                rev = withContext(Dispatchers.IO) { c.waitForChange(rev, 15_000u) }
                refresh(computer)
                // Streaming produces many tiny changes; ~30 updates/s is plenty.
                delay(33)
            }
        }
    }

    private suspend fun refresh(computer: Computer) {
        val c = computer.client
        if (!foreground || computer !== current) {
            // Not on screen: just the connection and what needs the user.
            val (conn, items) = withContext(Dispatchers.Default) { c.connection() to c.attention() }
            if (computer.client === c) update(computer, conn, items)
            return
        }
        val id = stack.lastOrNull()
        val termId = terminalFor
        val prId = prFor
        val q = query
        val snapshot = withContext(Dispatchers.Default) {
            Snapshot(
                c.connection(), c.chatGroups(q), c.usage(), c.agents(), c.projects(), id?.let { c.chat(it) },
                termId?.let { c.terminal(it) }, c.takeToasts(), c.attention(), c.drafts(),
                prId?.let { c.prPanel(it) }, prId?.let { c.prDraft(it) },
            )
        }
        if (computer.client !== c) return
        update(computer, snapshot.connection, snapshot.attention)
        // The user may have switched computers while this was loading.
        if (computer !== current) return
        groups = snapshot.groups
        usage = snapshot.usage
        agents = snapshot.agents
        projects = snapshot.projects
        drafts = snapshot.drafts
        if (id == stack.lastOrNull()) openChat = snapshot.chat
        if (termId != null && termId == terminalFor) terminal = snapshot.terminal
        if (prId != null && prId == prFor) {
            prPanel = snapshot.prPanel
            prDraft = snapshot.prDraft
        }
        snapshot.toasts.lastOrNull()?.let { toast = it.text }
    }

    private data class Snapshot(
        val connection: ConnectionInfo,
        val groups: List<ChatGroup>,
        val usage: List<UsageView>,
        val agents: List<AgentView>,
        val projects: List<ProjectView>,
        val chat: ChatDetail?,
        val terminal: TerminalView?,
        val toasts: List<dev.mothr.client.Toast>,
        val attention: List<Attention>,
        val drafts: List<DraftView>,
        val prPanel: PrPanelView?,
        val prDraft: PrDraftView?,
    )

    /** Another paired computer has the same name as [computer] (two machines with one hostname). */
    fun sharesName(computer: Computer): Boolean = computers.any { it !== computer && it.name.equals(computer.name, ignoreCase = true) }

    /**
     * What to call [computer] where only its name shows: with its address when [sharesName], first,
     * since the name is the part they have in common and a long label is cut at its end.
     */
    fun nameOf(computer: Computer): String = if (sharesName(computer)) "${computer.address} · ${computer.name}" else computer.name

    private fun update(computer: Computer, conn: ConnectionInfo, items: List<Attention>) {
        computer.connection = conn
        conn.computer?.takeIf { it != computer.hostName }?.let {
            computer.hostName = it
            prefs.putString(hostKey(computer.id), it)
        }
        track(computer, conn, items)
        updateStatus()
        val online = conn.state == ConnectionState.CONNECTED && conn.loaded
        if (online && !computer.online) retryPending(computer)
        computer.online = online
    }

    /** Notify about new requests that aren't on screen, and withdraw answered ones. */
    private fun track(computer: Computer, conn: ConnectionInfo, items: List<Attention>) {
        // The list is only meaningful once the desktop's snapshot is in.
        if (!conn.loaded) return
        val onScreen = foreground && computer === current
        val keys = items.mapTo(HashSet()) { it.key }
        for (a in items) {
            // A request on screen is not "seen": if it is still open when the app goes away, it notifies then.
            if (!onScreen && computer.seen.add(a.key)) {
                val source = NotificationSource(computer.id, nameOf(computer).takeIf { computers.size > 1 })
                background.show(a.copy(key = computer.notificationKey(a.key)), source)
                computer.shown += a.key
            }
        }
        computer.seen.retainAll(keys)
        (computer.shown - keys).forEach {
            computer.shown -= it
            background.withdraw(computer.notificationKey(it))
        }
    }

    /** The one line on the ongoing "connected" notification. */
    private fun updateStatus() {
        val waiting = computers.sumOf { it.needsYou }
        val connected = computers.filter { it.connection?.state == ConnectionState.CONNECTED }
        val only = computers.singleOrNull()
        val text = when {
            computers.isEmpty() -> "Disconnected"
            waiting == 1 -> "1 chat needs you"
            waiting > 1 -> "$waiting chats need you"
            only != null -> when (only.connection?.state) {
                ConnectionState.CONNECTED -> "Connected to ${only.name}"
                ConnectionState.UNAUTHORIZED -> "Not paired anymore. Open Mothr to pair again."
                ConnectionState.IDLE -> "Disconnected"
                else -> "Reconnecting…"
            }
            connected.size == computers.size -> "Connected to ${computers.size} computers"
            connected.isEmpty() -> "Reconnecting…"
            else -> "Connected to ${connected.size} of ${computers.size} computers"
        }
        if (text != lastStatus) {
            lastStatus = text
            background.status(text)
        }
    }

    private fun withdrawChat(computer: Computer, chatId: String) {
        computer.shown.filter { it.startsWith("$chatId/") }.forEach {
            computer.shown -= it
            background.withdraw(computer.notificationKey(it))
        }
    }

    private fun clearNotifications(computer: Computer) {
        computer.shown.forEach { background.withdraw(computer.notificationKey(it)) }
        computer.shown.clear()
    }

    fun search(q: String) {
        query = q
        val computer = current ?: return
        scope.launch {
            val found = withContext(Dispatchers.Default) { computer.client.chatGroups(q) }
            if (computer === current) groups = found
        }
    }

    /** Fetch the messages above those a chat shows; they arrive as a change to it. */
    fun loadEarlier(chatId: String) {
        client?.loadEarlier(chatId)
    }

    fun open(id: String) {
        val computer = current ?: return
        stack = stack + id
        openChat = computer.client.chat(id)
        withdrawChat(computer, id)
        act { markRead(id) }
    }

    fun back() {
        hideTerminal()
        stack = stack.dropLast(1)
        openChat = stack.lastOrNull()?.let { client?.chat(it) }
    }

    // Pull request: the desktop commits, pushes, opens and merges; the phone asks and shows.

    /** Open the pull request sheet of a chat and have the desktop read it now. */
    fun showPr(chatId: String) {
        prFor = chatId
        prPanel = client?.prPanel(chatId)
        prDraft = client?.prDraft(chatId)
        act { refreshPr(chatId) }
    }

    fun hidePr() {
        prFor = null
        prPanel = null
    }

    // Changes: the files git says differ in a chat's checkout, read on demand.

    fun showChanges(chatId: String) {
        changesFor = chatId
    }

    fun hideChanges() {
        changesFor = null
    }

    suspend fun chatChanges(chatId: String): Result<dev.mothr.client.ChangesView> = load { chatChanges(chatId) }

    /** The files a commit would take: what isn't committed, even in a worktree. */
    suspend fun uncommittedChanges(chatId: String): Result<dev.mothr.client.ChangesView> = load { chatUncommitted(chatId) }

    suspend fun changePatch(chatId: String, path: String): Result<dev.mothr.client.PatchView> = load { chatChangePatch(chatId, path) }

    /** What removing the chat's worktree would lose, as a sentence; empty when nothing would be lost. */
    suspend fun worktreeRisk(chatId: String): Result<String> = load { worktreeRisk(chatId) }

    /** Remove the chat's worktree folder, and its branch too with [deleteBranch]. */
    fun removeWorktree(chatId: String, deleteBranch: Boolean, force: Boolean) = act { removeWorktree(chatId, deleteBranch, force) }

    /** Run a client command off the main thread; failures become a toast. */
    fun act(onDone: (() -> Unit)? = null, block: MothrClient.() -> Unit) {
        val c = client ?: return
        scope.launch {
            try {
                withContext(Dispatchers.IO) { c.block() }
                onDone?.invoke()
            } catch (e: Throwable) {
                toast = e.friendly()
            }
        }
    }

    // ---------------------------------------------------------------------------------------
    // Terminal: the chat's shell runs on the desktop; the phone shows its screen and types.

    /** Open the chat's terminal (starting the shell if it isn't running) and show it. */
    fun showTerminal(chatId: String) {
        val c = client ?: return
        terminalFor = chatId
        terminal = c.terminal(chatId)
        act { openTerminal(chatId) }
    }

    /** Leave the terminal screen; the shell keeps running on the desktop. */
    fun hideTerminal() {
        terminalFor = null
        terminal = null
    }

    fun restartShell() {
        val id = terminalFor ?: return
        act { restartTerminal(id) }
    }

    /** End the shell and leave the screen. */
    fun endShell() {
        val id = terminalFor ?: return
        act { closeTerminal(id) }
        hideTerminal()
    }

    /** Size the shell to what fits on the phone. */
    fun fitTerminal(cols: Int, rows: Int) {
        val id = terminalFor ?: return
        act { resizeTerminal(id, cols.toUShort(), rows.toUShort()) }
    }

    /** Type into the terminal. Keys pressed while the last batch is on its way go out together. */
    fun typeInTerminal(data: String) {
        val c = client ?: return
        val id = terminalFor ?: return
        // Full-screen programs (vim, less) ask for application cursor keys: ESC O A, not ESC [ A.
        val keys = if (terminal?.appCursor == true && data.length == 3 && data.startsWith("\u001b[") && data[2] in "ABCDHF") {
            "\u001bO${data[2]}"
        } else {
            data
        }
        termKeys.trySend(TermKeys(c, id, keys))
    }

    private class TermKeys(val client: MothrClient, val chatId: String, val data: String)

    private val termKeys = Channel<TermKeys>(Channel.UNLIMITED)

    init {
        scope.launch {
            var next: TermKeys? = null
            while (isActive) {
                val first = next ?: termKeys.receive()
                next = null
                val batch = StringBuilder(first.data)
                while (true) {
                    val more = termKeys.tryReceive().getOrNull() ?: break
                    if (more.client !== first.client || more.chatId != first.chatId) {
                        next = more
                        break
                    }
                    batch.append(more.data)
                }
                try {
                    withContext(Dispatchers.IO) { first.client.terminalInput(first.chatId, batch.toString()) }
                } catch (e: Throwable) {
                    if (e is CancellationException) throw e
                    toast = e.friendly()
                }
            }
        }
    }

    // ---------------------------------------------------------------------------------------
    // Images in chats: fetched from the desktop by name, decoded once, the latest few kept.

    private val images = LinkedHashMap<String, ImageBitmap>()

    /** A picture's own bytes, to share or save it; [toast] says so when it can't be fetched. */
    fun withImageBytes(name: String, then: (ByteArray) -> Unit) {
        val computer = current ?: return
        scope.launch {
            val bytes = try {
                withContext(Dispatchers.IO) { computer.client.image(name) }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Throwable) {
                null
            }
            if (bytes == null) toast = "Couldn't get the picture" else then(bytes)
        }
    }

    /** A picture from a chat on the current computer, or null when it can't be fetched or read. */
    suspend fun image(name: String): ImageBitmap? {
        val computer = current ?: return null
        val key = "${computer.id}/$name"
        images[key]?.let { return it }
        return try {
            val bytes = withContext(Dispatchers.IO) { computer.client.image(name) }
            val bitmap = withContext(Dispatchers.Default) { bytes.decodeToImageBitmap() }
            images[key] = bitmap
            while (images.size > MAX_IMAGES) images.remove(images.keys.first())
            bitmap
        } catch (e: CancellationException) {
            throw e
        } catch (_: Throwable) {
            null
        }
    }

    /**
     * What the agent made in a chat: the file itself, or an export of it ([format] one of the
     * ids the card lists). Null, with a message in [toast], when the computer can't give it.
     */
    suspend fun artifactFile(chatId: String, entryId: String, format: String?, version: UInt?): dev.mothr.client.ArtifactFile? {
        val c = client ?: return null
        return try {
            withContext(Dispatchers.IO) { c.artifact(chatId, entryId, format, version) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            toast = e.friendly()
            null
        }
    }

    /** A design made as Mothr design files, as one web page. Null, with a message in [toast], when the computer can't give it. */
    suspend fun designPage(chatId: String): dev.mothr.client.ArtifactFile? {
        val c = client ?: return null
        return try {
            withContext(Dispatchers.IO) { c.designPage(chatId) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            toast = e.friendly()
            null
        }
    }

    /** Reasoning levels and context sizes a new chat with [agentId] on [modelId] can pick. */
    fun modelSettings(agentId: String, modelId: String?, accountId: String?): ModelSettings =
        client?.modelSettings(agentId, modelId, accountId) ?: ModelSettings(emptyList(), emptyList())

    suspend fun searchProjects(q: String): List<ProjectView> {
        val c = client ?: return emptyList()
        return try {
            withContext(Dispatchers.IO) { c.searchProjects(q) }
        } catch (e: Throwable) {
            toast = e.friendly()
            emptyList()
        }
    }

    // ---------------------------------------------------------------------------------------
    // Projects

    fun openProject(project: ProjectView) {
        openProject = project
        projectDir = ""
        projectFile = null
    }

    fun closeProject() {
        openProject = null
        projectDir = ""
        projectFile = null
    }

    /** Show a folder of the open project. */
    fun browse(dir: String) {
        projectDir = dir
        projectFile = null
    }

    fun openFile(path: String) {
        projectDir = path.substringBeforeLast('/', "")
        projectFile = path
    }

    /** One step back: file → its folder → the parent folder → the project list → chats. */
    fun projectBack() {
        when {
            projectFile != null -> projectFile = null
            projectDir.isNotEmpty() -> projectDir = projectDir.substringBeforeLast('/', "")
            openProject != null -> closeProject()
            else -> showProjects = false
        }
    }

    /** Start a chat in [project] from its page. */
    fun newChatIn(project: ProjectView) = startNewChat(project)

    /** Open a blank new-chat screen; it becomes a draft once something is typed. */
    fun startNewChat(project: ProjectView? = null) {
        showNewChat = false
        draftToLoad = null
        draftId = null
        draftSave = DraftSave.Idle
        newChatProject = project
        showNewChat = true
    }

    /** Pick up a draft where it was left. A long one opens in the prompt editor. */
    fun openDraft(draft: DraftView) {
        showNewChat = false
        newChatProject = null
        draftToLoad = draft
        draftId = draft.id
        draftComputer = current
        draftSave = DraftSave.Idle
        showNewChat = true
        showPromptEditor = draft.text.length > LONG_DRAFT_CHARS || draft.text.count { it == '\n' } >= LONG_DRAFT_LINES
    }

    fun takeDraftToLoad(): DraftView? = draftToLoad.also { draftToLoad = null }

    /** The draft's text or settings changed on screen; save it shortly. */
    @OptIn(ExperimentalUuidApi::class)
    fun editDraft(fields: DraftFields) {
        val computer = current ?: return
        // The chat is being started from it; it's about to go away.
        if (creatingChat) return
        // Nothing typed yet: not a draft.
        if (draftId == null && fields.text.isBlank()) return
        if (draftId == null) {
            // The id is made here, so a save that fails still names the same draft when retried.
            draftId = Uuid.random().toString()
            draftComputer = computer
        }
        if (draftComputer == null) draftComputer = computer
        pendingDraft = fields
        draftSave = DraftSave.Saving
        draftJob?.cancel()
        draftJob = scope.launch {
            delay(DRAFT_DEBOUNCE_MS)
            draftJob = null
            flushDraft()
        }
    }

    /** Save the open draft now if it has unsaved changes. */
    fun flushDraft() {
        draftJob?.cancel()
        draftJob = null
        val fields = pendingDraft ?: return
        pendingDraft = null
        val id = draftId ?: return
        val computer = draftComputer ?: return
        // Kept on the phone first, so a killed app or an unreachable desktop loses nothing.
        storePending(computer, id, fields)
        scope.launch { saveDraftNow(computer, id, fields) }
    }

    private suspend fun saveDraftNow(computer: Computer, id: String, fields: DraftFields) {
        draftLock.withLock {
            val c = computer.client
            try {
                withContext(Dispatchers.IO) {
                    c.saveDraft(id, fields.text, fields.agentId, fields.projectPath, fields.model, fields.effort, fields.context, fields.account)
                }
                // A newer edit may have been stored since; that one is still on its way.
                if (readPending(computer, id) == fields) clearPending(computer, id)
                if (draftId == id && pendingDraft == null && draftJob == null) draftSave = DraftSave.Saved
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                if (draftId == id) draftSave = DraftSave.Failed(e.friendly())
            }
        }
        if (computer === current) drafts = withContext(Dispatchers.Default) { computer.client.drafts() }
    }

    /** Send what didn't reach the desktop. */
    private fun retryPending(computer: Computer) {
        computer.retryWanted = true
        if (computer.retrying) return
        computer.retrying = true
        scope.launch {
            try {
                while (computer.retryWanted) {
                    computer.retryWanted = false
                    for (id in pendingIds(computer)) {
                        // Being typed: the screen saves it with its next change.
                        if (id == draftId && (pendingDraft != null || draftJob != null)) continue
                        val fields = readPending(computer, id) ?: continue
                        saveDraftNow(computer, id, fields)
                    }
                }
            } finally {
                computer.retrying = false
            }
        }
    }

    /** Delete a draft, with Undo for a few seconds. */
    fun deleteDraft(id: String) {
        val computer = current ?: return
        if (id == draftId) {
            draftJob?.cancel()
            draftJob = null
            pendingDraft = null
            draftId = null
            draftSave = DraftSave.Idle
            showNewChat = false
        }
        clearPending(computer, id)
        drafts = drafts.filter { it.id != id }
        val c = computer.client
        scope.launch {
            try {
                draftLock.withLock { withContext(Dispatchers.IO) { c.deleteDraft(id) } }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                toast = e.friendly()
            }
        }
        snack = Snack("Draft deleted", "Undo") {
            snack = null
            scope.launch {
                try {
                    draftLock.withLock { withContext(Dispatchers.IO) { c.undoDeleteDraft(id) } }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Throwable) {
                    toast = e.friendly()
                }
                if (computer === current) drafts = withContext(Dispatchers.Default) { c.drafts() }
            }
        }
    }

    // Drafts not yet on the desktop, kept on the phone: an id list per computer, a key per field.
    private fun pendingIds(computer: Computer) =
        prefs.getString(pendingKey(computer.id), "").split(',').filter { it.isNotEmpty() }

    private fun storePending(computer: Computer, id: String, f: DraftFields) {
        val base = pendingKey(computer.id, id)
        prefs.putString("$base.text", f.text)
        listOf("agent" to f.agentId, "project" to f.projectPath, "model" to f.model, "effort" to f.effort, "context" to f.context, "account" to f.account)
            .forEach { (k, v) -> if (v != null) prefs.putString("$base.$k", v) else prefs.remove("$base.$k") }
        val ids = pendingIds(computer)
        if (id !in ids) prefs.putString(pendingKey(computer.id), (ids + id).joinToString(","))
    }

    private fun readPending(computer: Computer, id: String): DraftFields? {
        val base = pendingKey(computer.id, id)
        val text = prefs.getStringOrNull("$base.text") ?: return null
        return DraftFields(
            text,
            prefs.getStringOrNull("$base.agent"),
            prefs.getStringOrNull("$base.project"),
            prefs.getStringOrNull("$base.model"),
            prefs.getStringOrNull("$base.effort"),
            prefs.getStringOrNull("$base.context"),
            prefs.getStringOrNull("$base.account"),
        )
    }

    private fun clearPending(computer: Computer, id: String) {
        val base = pendingKey(computer.id, id)
        listOf("text", "agent", "project", "model", "effort", "context", "account").forEach { prefs.remove("$base.$it") }
        val ids = pendingIds(computer)
        if (id in ids) prefs.putString(pendingKey(computer.id), (ids - id).joinToString(","))
    }

    fun takeNewChatProject(): ProjectView? = newChatProject.also { newChatProject = null }

    /** Every indexed project, best matches first. */
    suspend fun findProjects(query: String): Result<List<ProjectView>> = load { findProjects(query, 2000u) }

    suspend fun listDir(project: ProjectView, dir: String): Result<DirView> = load { listDir(project.path, dir) }

    suspend fun readFile(project: ProjectView, path: String): Result<FileView> = load { readFile(project.path, path) }

    suspend fun findFiles(project: ProjectView, query: String): List<FileHitView> =
        load { findFiles(project.path, query) }.getOrDefault(emptyList())

    /** A blocking client call off the main thread; the error reads well on screen. */
    private suspend fun <T> load(block: MothrClient.() -> T): Result<T> {
        val c = client ?: return Result.failure(IllegalStateException("Not connected"))
        return try {
            Result.success(withContext(Dispatchers.IO) { c.block() })
        } catch (e: Throwable) {
            Result.failure(IllegalStateException(e.friendly()))
        }
    }

    fun newChat(
        agentId: String,
        projectPath: String,
        modeId: String,
        modelId: String?,
        effort: String?,
        context: String?,
        prompt: String,
        design: Boolean,
        worktree: Boolean,
        accountId: String?,
    ) {
        val computer = current ?: return
        if (creatingChat) return
        // The draft is saved as it is first, so it survives if the chat can't start.
        flushDraft()
        val draft = draftId
        creatingChat = true
        val c = computer.client
        scope.launch {
            try {
                val id = try {
                    draftLock.withLock {
                        withContext(Dispatchers.IO) { c.newChat(agentId, projectPath, modeId, modelId, effort, context, prompt, design, draft, worktree, accountId) }
                    }
                } finally {
                    creatingChat = false
                }
                if (draft != null) {
                    clearPending(computer, draft)
                    if (draftId == draft) {
                        draftId = null
                        draftSave = DraftSave.Idle
                    }
                }
                prefs.putString(KEY_AGENT, agentId)
                // Default (null) is remembered too, by dropping the key.
                saveChoice(modelKey(agentId), modelId)
                saveChoice(effortKey(agentId), effort)
                saveChoice(contextKey(agentId), context)
                prefs.putString(projectKey(computer.id), projectPath)
                if (computer !== current) return@launch
                showNewChat = false
                stack = listOf(id)
                // The chat arrives over the socket a moment later.
                repeat(20) {
                    openChat = c.chat(id)
                    if (openChat != null) return@launch
                    delay(100)
                }
            } catch (e: Throwable) {
                toast = e.friendly()
            }
        }
    }

    private fun saveChoice(key: String, value: String?) {
        if (value != null) prefs.putString(key, value) else prefs.remove(key)
    }

    /** What new chats with [agentId] last started with; null means the agent's default. */
    fun lastModel(agentId: String): String? = prefs.getStringOrNull(modelKey(agentId))
    fun lastEffort(agentId: String): String? = prefs.getStringOrNull(effortKey(agentId))
    fun lastContext(agentId: String): String? = prefs.getStringOrNull(contextKey(agentId))

    val lastAgent: String? get() = prefs.getStringOrNull(KEY_AGENT)

    /** Whether new chats in the repo at [path] last asked for a worktree of their own. */
    fun lastWorktree(path: String): Boolean = current?.let { prefs.getStringOrNull(worktreeKey(it.id, path)) == "1" } ?: false

    fun rememberWorktree(path: String, on: Boolean) {
        val id = current?.id ?: return
        saveChoice(worktreeKey(id, path), if (on) "1" else null)
    }

    /** The project last used on this computer; empty means General. */
    val lastProject: String? get() = current?.let { prefs.getStringOrNull(projectKey(it.id)) }

    companion object {
        private const val MAX_IMAGES = 24
        private const val DRAFT_DEBOUNCE_MS = 400L
        private const val LONG_DRAFT_CHARS = 400
        private const val LONG_DRAFT_LINES = 8
        private const val KEY_LINK = "pairing_link"
        private const val KEY_COMPUTERS = "computers"
        private const val KEY_CURRENT = "current_computer"
        private const val KEY_AGENT = "last_agent"
        private const val KEY_BACKGROUND = "run_in_background"
        private const val KEY_THEME = "theme_mode"
        private const val KEY_COMPACT_CHATS = "compact_chats"
        private const val KEY_ACCENT = "accent"
        private const val KEY_TONE = "tone"
        private const val KEY_AUTO_UPDATE = "auto_update"

        private fun linkKey(id: String) = "computer.$id.link"
        private fun nameKey(id: String) = "computer.$id.name"
        private fun hostKey(id: String) = "computer.$id.host"
        private fun projectKey(id: String) = "computer.$id.project"
        private fun worktreeKey(id: String, path: String) = "computer.$id.worktree.$path"
        private fun pendingKey(id: String) = "computer.$id.drafts"
        private fun pendingKey(id: String, draft: String) = "computer.$id.draft.$draft"
        private fun modelKey(agentId: String) = "model.$agentId"
        private fun effortKey(agentId: String) = "effort.$agentId"
        private fun contextKey(agentId: String) = "context.$agentId"
    }
}

/** A message a person can act on. */
fun Throwable.friendly(): String = when (this) {
    is ClientException.InvalidLink -> reason
    is ClientException.Network -> reason
    is ClientException.Rejected -> reason
    is ClientException.Invalid -> reason
    is ClientException.Unauthorized -> "This phone isn't paired anymore. Pair again from Mothr → Settings → Remote."
    else -> message ?: toString()
}

/** Where updating the app stands. */
sealed interface UpdateStatus {
    data object Idle : UpdateStatus
    data object Checking : UpdateStatus
    data object UpToDate : UpdateStatus
    data class Available(val offer: UpdateOffer) : UpdateStatus
    data class Downloading(val offer: UpdateOffer) : UpdateStatus
    /** Downloaded and verified; one tap installs it. */
    data class Ready(val offer: UpdateOffer) : UpdateStatus
    data class Failed(val message: String, val offer: UpdateOffer? = null, val installFailed: Boolean = false) : UpdateStatus
}

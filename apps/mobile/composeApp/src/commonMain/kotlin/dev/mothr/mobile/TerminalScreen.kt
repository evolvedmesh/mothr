package dev.mothr.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import org.jetbrains.compose.resources.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.mothr.client.TermLineView
import dev.mothr.client.TermSpanView
import dev.mothr.client.TerminalView
import dev.mothr.mobile.resources.Res
import dev.mothr.mobile.resources.ic_arrow_left
import dev.mothr.mobile.resources.ic_circle_alert
import dev.mothr.mobile.resources.ic_refresh_cw
import dev.mothr.mobile.resources.geist_mono
import dev.mothr.mobile.resources.geist_mono_semibold
import dev.mothr.mobile.resources.jetbrains_mono_regular
import dev.mothr.mobile.resources.symbols_nerd_font_mono
import kotlinx.coroutines.delay

/**
 * A chat's terminal: the shell runs on the desktop, in the chat's repo; the phone shows its live
 * screen and types into it. Leaving the screen keeps the shell running.
 */
@Composable
fun TerminalScreen(model: AppModel) {
    val chatId = model.terminalFor ?: return
    val term = model.terminal
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var ctrl by remember(chatId) { mutableStateOf(false) }

    // A key from the key row; an armed Ctrl applies to it.
    val press: (String) -> Unit = { data ->
        model.typeInTerminal(if (ctrl) withCtrl(data) else data)
        ctrl = false
    }
    val insets = WindowInsets.statusBars.union(WindowInsets.ime.union(WindowInsets.navigationBars))
    Column(Modifier.fillMaxSize().background(pal.bg).windowInsetsPadding(insets)) {
        TerminalHeader(model, term)
        Box(Modifier.fillMaxWidth().height(1.dp).background(pal.border))
        term?.exited?.let { ExitedBanner(it) { model.restartShell() } }
        TerminalGrid(
            term,
            Modifier.weight(1f).fillMaxWidth(),
            onTap = {
                focus.requestFocus()
                keyboard?.show()
            },
            onFit = { cols, rows -> model.fitTerminal(cols, rows) },
        )
        Box(Modifier.fillMaxWidth().height(1.dp).background(pal.border))
        KeyRow(ctrl, onCtrl = { ctrl = !ctrl }, onKey = press)
        TerminalInput(
            focus,
            ctrl = ctrl,
            onCtrlUsed = { ctrl = false },
            onSend = model::typeInTerminal,
        )
    }
    // Typing is what this screen is for: bring the keyboard up.
    LaunchedEffect(chatId) { focus.requestFocus() }
}

@Composable
private fun TerminalHeader(model: AppModel, term: TerminalView?) {
    Row(
        Modifier.fillMaxWidth().padding(start = 4.dp, end = 8.dp, top = 4.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconBtn(Res.drawable.ic_arrow_left, tint = pal.text) { model.hideTerminal() }
        Spacer(Modifier.width(6.dp))
        Column(Modifier.weight(1f)) {
            val title = term?.title?.takeIf { it.isNotBlank() }
            Text(title ?: term?.cwd ?: "Terminal", style = type.heading, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val detail = when {
                term == null -> "Starting…"
                term.exited != null -> "Ended"
                else -> listOfNotNull(if (title != null) term.cwd else null, "${term.cols}×${term.rows}").joinToString(" · ")
            }
            Text(detail, style = type.caption.copy(color = pal.textFaint), maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        IconBtn(Res.drawable.ic_refresh_cw) { model.restartShell() }
        Text(
            "End shell",
            style = type.label.copy(color = pal.textMuted),
            modifier = Modifier.tap { model.endShell() }.padding(horizontal = 10.dp, vertical = 10.dp),
        )
    }
}

@Composable
private fun ExitedBanner(reason: String, onRestart: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(pal.surface).padding(start = 16.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(Res.drawable.ic_circle_alert, tint = pal.textMuted, size = 16.dp)
        Column(Modifier.weight(1f)) {
            Text("The shell ended", style = type.label)
            if (reason.isNotBlank()) Text(reason, style = type.caption, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Btn("Restart", tone = Tone.Primary, icon = Res.drawable.ic_refresh_cw, onClick = onRestart)
    }
    Box(Modifier.fillMaxWidth().height(1.dp).background(pal.border))
}

/** The live screen. Its size decides how many cols and rows the shell gets. */
@Composable
private fun TerminalGrid(term: TerminalView?, modifier: Modifier, onTap: () -> Unit, onFit: (Int, Int) -> Unit) {
    val p = pal
    val screenBg = p.codeBg
    // Set like the desktop terminal: Geist Mono (bold is its semibold), 12sp on a 1.35 line.
    // What Geist Mono lacks comes from JetBrains Mono (box drawing, blocks, arrows) and the Nerd
    // Fonts symbols (prompt icons); the rest from the system fonts (emoji, braille, CJK).
    val regular = Font(Res.font.geist_mono, FontWeight.Normal)
    val semibold = Font(Res.font.geist_mono_semibold, FontWeight.Bold)
    val jetbrains = Font(Res.font.jetbrains_mono_regular, FontWeight.Normal)
    val symbols = Font(Res.font.symbols_nerd_font_mono, FontWeight.Normal)
    val fonts = remember(regular, semibold, jetbrains, symbols) {
        TermFonts(FontFamily(regular, semibold), FontFamily(jetbrains), FontFamily(symbols))
    }
    // No ligatures: a cell is a cell.
    val style = remember(fonts, p) {
        TextStyle(fontFamily = fonts.text, fontSize = 12.sp, lineHeight = 16.2.sp, color = p.text, fontFeatureSettings = "calt 0, liga 0")
    }
    val measurer = rememberTextMeasurer(cacheSize = 256)
    // One cell: the advance of a monospace char and the distance between rows.
    val cell = remember(style, measurer) {
        val ten = measurer.measure("MMMMMMMMMM", style, softWrap = false)
        val one = measurer.measure("M", style, softWrap = false)
        val two = measurer.measure("M\nM", style, softWrap = false)
        Pair(ten.size.width / 10f, (two.size.height - one.size.height).toFloat().coerceAtLeast(1f))
    }
    val density = LocalDensity.current
    val padX = 8.dp
    val padY = 6.dp
    BoxWithConstraints(
        modifier.background(screenBg).clickable(remember { MutableInteractionSource() }, indication = null, onClick = onTap),
    ) {
        val (cellW, cellH) = cell
        val padXPx = with(density) { padX.toPx() }
        val padYPx = with(density) { padY.toPx() }
        val cols = ((constraints.maxWidth - 2 * padXPx) / cellW).toInt().coerceIn(20, 500)
        val rows = ((constraints.maxHeight - 2 * padYPx) / cellH).toInt().coerceIn(4, 300)
        val alive = term != null && term.exited == null
        // Fit the shell to the phone; the keyboard coming and going changes the size, so wait
        // for it to settle.
        LaunchedEffect(cols, rows, alive) {
            if (!alive) return@LaunchedEffect
            delay(250)
            onFit(cols, rows)
        }
        if (term == null) {
            Text("Starting shell…", style = type.body.copy(color = p.textMuted), modifier = Modifier.align(Alignment.Center))
            return@BoxWithConstraints
        }
        val h = rememberScrollState()
        val v = rememberScrollState()
        // A screen bigger than the phone (sized by the desktop): keep the cursor in view.
        val viewW = constraints.maxWidth - 2 * padXPx
        val viewH = constraints.maxHeight - 2 * padYPx
        LaunchedEffect(term.cursorRow, term.cursorCol, term.rows, term.cols) {
            keepInView(v, term.cursorRow?.toInt(), cellH, viewH)
            keepInView(h, term.cursorCol?.toInt(), cellW, viewW)
        }
        val screenRows = maxOf(term.rows.toInt(), term.lines.size)
        val screenCols = term.cols.toInt()
        // Rows are laid out once and replayed while they stay the same: a screen update that
        // changes a line or two costs a line or two, not the whole screen.
        val painter = remember(style, fonts, p, cellW, cellH) { ScreenPainter(measurer, style, fonts, p, cellW, cellH, density) }
        Box(Modifier.fillMaxSize().verticalScroll(v).horizontalScroll(h).padding(horizontal = padX, vertical = padY)) {
            Canvas(Modifier.size(with(density) { (cellW * screenCols).toDp() }, with(density) { (cellH * screenRows).toDp() })) {
                painter.draw(this, term, alive, screenRows)
            }
        }
    }
}

private class TermFonts(val text: FontFamily, val box: FontFamily, val symbols: FontFamily)

private suspend fun keepInView(scroll: ScrollState, index: Int?, size: Float, view: Float) {
    if (index == null || scroll.maxValue == 0) return
    val start = index * size
    val end = start + size
    when {
        end > scroll.value + view -> scroll.scrollTo((end - view).toInt())
        start < scroll.value -> scroll.scrollTo(start.toInt())
    }
}

/** The key row: what a phone keyboard lacks. */
@Composable
private fun KeyRow(ctrl: Boolean, onCtrl: () -> Unit, onKey: (String) -> Unit) {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KeyCap("Esc") { onKey(ESC) }
        KeyCap("Tab") { onKey("\t") }
        KeyCap("Ctrl", active = ctrl, onClick = onCtrl)
        KeyCap("↑") { onKey("$ESC[A") }
        KeyCap("↓") { onKey("$ESC[B") }
        KeyCap("←") { onKey("$ESC[D") }
        KeyCap("→") { onKey("$ESC[C") }
        KeyCap("^C") { onKey("\u0003") }
        KeyCap("|") { onKey("|") }
        KeyCap("~") { onKey("~") }
        KeyCap("/") { onKey("/") }
        KeyCap("-") { onKey("-") }
    }
}

@Composable
private fun KeyCap(label: String, active: Boolean = false, onClick: () -> Unit) {
    val p = pal
    Box(
        Modifier.heightIn(min = 36.dp).widthIn(min = 40.dp).clip(Radius.sm)
            .background(if (active) p.brandSoft else p.surfaceHover)
            .border(1.dp, if (active) p.brand else Color.Transparent, Radius.sm)
            .tap(shape = Radius.sm, onClick = onClick)
            .padding(horizontal = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(label, style = type.mono.copy(fontSize = 14.sp, color = if (active) p.brand else p.text, fontWeight = FontWeight.Medium))
    }
}

/**
 * The field the keyboard types into. Each change is sent as it happens (the shell echoes it on
 * the screen above); the field only keeps the current line so the keyboard can compose words.
 * It always starts with an invisible marker, so Backspace on an "empty" line still reaches the
 * shell.
 */
@Composable
private fun TerminalInput(focus: FocusRequester, ctrl: Boolean, onCtrlUsed: () -> Unit, onSend: (String) -> Unit) {
    var value by remember { mutableStateOf(TextFieldValue(MARK, TextRange(MARK.length))) }
    val style = type.mono.copy(fontSize = 15.sp, lineHeight = 21.sp, color = pal.text)
    Box(
        Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, bottom = 8.dp).clip(Radius.md)
            .background(pal.surface).border(1.dp, pal.borderStrong, Radius.md)
            .padding(horizontal = 12.dp, vertical = 10.dp),
    ) {
        if (value.text.length <= MARK.length) Text("Type to the shell", style = style.copy(color = pal.textFaint))
        BasicTextField(
            value = value,
            onValueChange = { next ->
                val old = value.text
                val new = next.text
                if (new == old) {
                    value = next
                    return@BasicTextField
                }
                val kept = new.startsWith(MARK)
                var data = typedChange(old.removePrefix(MARK), new.removePrefix(MARK))
                // The marker itself went: one more Backspace.
                if (!kept && new.isEmpty()) data += DEL
                data = data.replace("\r\n", "\r").replace('\n', '\r')
                var reset = !kept || '\n' in new || '\r' in new || (next.composition == null && new.length > 120)
                if (ctrl && data.isNotEmpty() && !data.startsWith(DEL)) {
                    data = withCtrl(data.take(1)) + data.drop(1)
                    onCtrlUsed()
                    reset = true
                }
                if (data.isNotEmpty()) onSend(data)
                value = if (reset) TextFieldValue(MARK, TextRange(MARK.length)) else next
            },
            textStyle = style,
            cursorBrush = SolidColor(pal.brand),
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Ascii,
            ),
            maxLines = 3,
            modifier = Modifier.fillMaxWidth().focusRequester(focus).onPreviewKeyEvent { e ->
                // A hardware keyboard's keys that the field would otherwise keep for itself.
                if (e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                val seq = when (e.key) {
                    Key.DirectionUp -> "$ESC[A"
                    Key.DirectionDown -> "$ESC[B"
                    Key.DirectionRight -> "$ESC[C"
                    Key.DirectionLeft -> "$ESC[D"
                    Key.Escape -> ESC
                    Key.Tab -> "\t"
                    else -> null
                } ?: return@onPreviewKeyEvent false
                onSend(seq)
                true
            },
        )
    }
}

private const val ESC = "\u001b"
private const val DEL = "\u007f"

/** Zero-width marker at the start of the input field (see [TerminalInput]). */
private const val MARK = "​"

/** What to send to turn [old] into [new]: a Backspace per removed char, then what was added. */
internal fun typedChange(old: String, new: String): String {
    val common = old.commonPrefixWith(new).length
    val removed = codePoints(old.substring(common))
    return DEL.repeat(removed) + new.substring(common)
}

private fun codePoints(s: String): Int {
    var n = 0
    var i = 0
    while (i < s.length) {
        i += if (s[i].isHighSurrogate() && i + 1 < s.length && s[i + 1].isLowSurrogate()) 2 else 1
        n++
    }
    return n
}

/** A key with Ctrl held: a letter becomes its control code; arrows get the Ctrl modifier. */
internal fun withCtrl(data: String): String {
    if (data.length == 3 && data.startsWith("$ESC[") && data[2] in "ABCD") return "$ESC[1;5${data[2]}"
    if (data.length != 1) return data
    val c = data[0]
    return when (c) {
        in 'a'..'z', in 'A'..'Z', in '@'..'_' -> (c.uppercaseChar().code and 0x1f).toChar().toString()
        ' ' -> "\u0000"
        '?' -> DEL
        else -> data
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering

/** The 16 theme colors, the desktop terminal's (black, red, green, yellow, blue, magenta, cyan, white, then bright). */
private val AnsiDark = longArrayOf(
    0x2B2C35, 0xF2555A, 0x3DD68C, 0xF5B544, 0x5AA9FF, 0xB48CF6, 0x4CC9D8, 0xC9CAD3,
    0x60626E, 0xFF7A7E, 0x6BE6A9, 0xFFCB6B, 0x84C0FF, 0xC9A8FF, 0x7ADDE8, 0xECECF1,
)
private val AnsiLight = longArrayOf(
    0x15161A, 0xC8323A, 0x0E8A52, 0xA36D00, 0x2364C7, 0x7C4DDB, 0x0B8494, 0xB9BAC4,
    0x5F6170, 0xDC3B40, 0x14A363, 0xC7860A, 0x2F7FE0, 0x9466F0, 0x1499AB, 0x9698A4,
)

/** A terminal color: 0–255 from the xterm table, or 0xRRGGBB with bit 24 set. */
internal fun termColor(value: UInt, dark: Boolean): Color {
    if (value >= 0x1000000u) return rgb((value and 0xFFFFFFu).toLong())
    val i = value.toInt()
    return when {
        i < 16 -> rgb((if (dark) AnsiDark else AnsiLight)[i])
        i < 232 -> {
            val n = i - 16
            fun level(x: Int) = if (x == 0) 0 else 55 + 40 * x
            rgb(((level(n / 36) shl 16) or (level(n / 6 % 6) shl 8) or level(n % 6)).toLong())
        }
        i < 256 -> {
            val g = 8 + 10 * (i - 232)
            rgb(((g shl 16) or (g shl 8) or g).toLong())
        }
        else -> Color.Unspecified
    }
}

private fun rgb(hex: Long) = Color(0xFF000000 or hex)

/** One styled piece of a row, in cells from the row's start. */
private class Piece(val text: String, val fg: Color, val bg: Color?, val bold: Boolean, val italic: Boolean, val underline: Boolean)

private fun pieceOf(s: TermSpanView, p: Palette, text: String = s.text): Piece {
    var fg = s.fg?.let { termColor(it, p.dark) } ?: p.text
    var bg = s.bg?.let { termColor(it, p.dark) }
    if (s.inverse) {
        val f = fg
        fg = bg ?: p.codeBg
        bg = f
    }
    if (s.dim) fg = fg.copy(alpha = fg.alpha * 0.66f)
    return Piece(text, fg, bg, s.bold, s.italic, s.underline)
}

/** A row as pieces, with the cursor cell cut out of it and drawn in the cursor's colors. */
private fun rowPieces(line: TermLineView?, p: Palette, cursorCol: Int?): List<Piece> {
    val cursor = { text: String -> Piece(text, p.onBrand, p.brand, false, false, false) }
    val out = ArrayList<Piece>()
    var drawn = cursorCol == null
    var col = 0
    for (s in line?.spans.orEmpty()) {
        val at = if (drawn) null else charAtCell(s.text, cursorCol!! - col)
        if (at != null) {
            if (at.first > 0) out.add(pieceOf(s, p, s.text.substring(0, at.first)))
            out.add(cursor(s.text.substring(at.first, at.last + 1)))
            if (at.last + 1 < s.text.length) out.add(pieceOf(s, p, s.text.substring(at.last + 1)))
            drawn = true
        } else {
            out.add(pieceOf(s, p))
        }
        col += cells(s.text)
    }
    // The cursor past the end of the line (trailing blanks are left out).
    if (!drawn && cursorCol != null) {
        val gap = (cursorCol - col).coerceAtLeast(0)
        if (gap > 0) out.add(Piece(" ".repeat(gap), p.text, null, false, false, false))
        out.add(cursor(" "))
    }
    return out
}

/** Which font a char is drawn in. */
private enum class Face { Text, Box, Icon, Powerline, Other }

private fun faceOf(cp: Int): Face = when {
    cp in 0xE0B0..0xE0D7 -> Face.Powerline
    cp in 0xE000..0xF8FF || cp in 0xF0000..0xFFFFD -> Face.Icon
    inGeistMono(cp) -> Face.Text
    inTerminalFont(cp) -> Face.Box
    else -> Face.Other
}

/** A laid-out piece of text; the Powerline separators are stretched over their cell. */
private class TextOp(val layout: TextLayoutResult, val at: Offset, val scaleX: Float = 1f)

/** One row ready to paint: its backgrounds and text, and what it was made from. */
private class RowOps(val key: Any, val rects: List<Pair<Rect, Color>>, val texts: List<TextOp>)

/**
 * Paints the screen cell by cell. Chars Geist Mono and JetBrains Mono have are laid out in
 * runs; the rest (icons, emoji, braille, symbols) one at a time, centered in their cells, so a
 * glyph from a fallback font with another width can't push the rest of the row out of its
 * columns. A row is laid out when it changes and replayed until then.
 */
private class ScreenPainter(
    private val measurer: TextMeasurer,
    private val style: TextStyle,
    private val fonts: TermFonts,
    private val p: Palette,
    private val cellW: Float,
    private val cellH: Float,
    density: Density,
) {
    // Nerd Font icons are as wide as they are tall: one em per cell. Powerline separators are
    // an em tall (a row) and stretched to a cell's width.
    private val icon = style.copy(fontFamily = fonts.symbols, fontSize = with(density) { cellW.toSp() }, lineHeight = TextUnit.Unspecified)
    private val separator = style.copy(fontFamily = fonts.symbols, fontSize = with(density) { cellH.toSp() }, lineHeight = TextUnit.Unspecified)
    private val rows = ArrayList<RowOps?>()

    fun draw(scope: DrawScope, term: TerminalView, showCursor: Boolean, screenRows: Int) {
        val cursorRow = term.cursorRow?.toInt()
        while (rows.size < screenRows) rows.add(null)
        for (r in 0 until screenRows) {
            val line = term.lines.getOrNull(r)
            val cursorCol = if (showCursor && r == cursorRow) term.cursorCol?.toInt() else null
            val key = Pair(line, cursorCol)
            val ops = rows[r]?.takeIf { it.key == key } ?: layout(r, line, cursorCol, key).also { rows[r] = it }
            for ((rect, color) in ops.rects) scope.drawRect(color, rect.topLeft, rect.size)
            for (t in ops.texts) {
                if (t.scaleX == 1f) scope.drawText(t.layout, topLeft = t.at)
                else scope.withTransform({ scale(t.scaleX, 1f, pivot = t.at) }) { drawText(t.layout, topLeft = t.at) }
            }
        }
    }

    private fun layout(r: Int, line: TermLineView?, cursorCol: Int?, key: Any): RowOps {
        val y = r * cellH
        val rects = ArrayList<Pair<Rect, Color>>()
        val texts = ArrayList<TextOp>()
        var col = 0
        for (piece in rowPieces(line, p, cursorCol)) {
            val width = cells(piece.text)
            piece.bg?.let { rects.add(Rect(Offset(col * cellW, y), Size(width * cellW, cellH)) to it) }
            val base = style.copy(
                color = piece.fg,
                fontWeight = if (piece.bold) FontWeight.Bold else null,
                fontStyle = if (piece.italic) FontStyle.Italic else null,
                textDecoration = if (piece.underline) TextDecoration.Underline else null,
            )
            val run = StringBuilder()
            var runCol = col
            var runFace = Face.Text
            var c = col
            // Drawn where it started; a run ends where the font changes or a special char begins.
            fun flush() {
                val text = run.toString()
                run.setLength(0)
                if (text.isBlank() && !piece.underline) return
                val st = if (runFace == Face.Box) base.copy(fontFamily = fonts.box) else base
                texts.add(TextOp(measurer.measure(text, st, softWrap = false), Offset(runCol * cellW, y)))
            }
            var i = 0
            while (i < piece.text.length) {
                val (cp, len) = codePointAt(piece.text, i)
                val w = cellWidth(cp)
                val chars = piece.text.substring(i, i + len)
                val face = if (cp == ' '.code) null else faceOf(cp)
                when {
                    // A mark rides on the char before it.
                    w == 0 -> if (run.isNotEmpty()) run.append(chars) else if (c > col) glyph(texts, chars, base.copy(lineHeight = TextUnit.Unspecified), (c - 1) * cellW, y, 1)
                    face == null -> {
                        if (run.isEmpty()) runCol = c
                        run.append(chars)
                    }
                    face == Face.Text || face == Face.Box -> {
                        if (run.isNotEmpty() && face != runFace && run.isNotBlank()) flush()
                        if (run.isEmpty()) runCol = c
                        runFace = face
                        run.append(chars)
                    }
                    else -> {
                        flush()
                        when (face) {
                            Face.Powerline -> separator(texts, chars, base, c * cellW, y)
                            Face.Icon -> glyph(texts, chars, base.copy(fontFamily = icon.fontFamily, fontSize = icon.fontSize, lineHeight = TextUnit.Unspecified), c * cellW, y, w)
                            else -> glyph(texts, chars, base.copy(fontFamily = FontFamily.Default, lineHeight = TextUnit.Unspecified), c * cellW, y, w)
                        }
                    }
                }
                c += w
                i += len
            }
            flush()
            col += width
        }
        return RowOps(key, rects, texts)
    }

    /** One char (and its marks) centered in [cells] cells, and vertically in the row. */
    private fun glyph(out: MutableList<TextOp>, text: String, st: TextStyle, x: Float, y: Float, cells: Int) {
        val layout = measurer.measure(text, st, softWrap = false)
        out.add(TextOp(layout, Offset(x + (cells * cellW - layout.size.width) / 2f, y + (cellH - layout.size.height) / 2f)))
    }

    /** A Powerline separator: a row tall, stretched to one cell wide so it joins its neighbors. */
    private fun separator(out: MutableList<TextOp>, text: String, st: TextStyle, x: Float, y: Float) {
        val layout = measurer.measure(text, st.copy(fontFamily = separator.fontFamily, fontSize = separator.fontSize, lineHeight = TextUnit.Unspecified), softWrap = false)
        val w = layout.size.width.toFloat().coerceAtLeast(1f)
        out.add(TextOp(layout, Offset(x, y + (cellH - layout.size.height) / 2f), scaleX = cellW / w))
    }
}

/** The char range (start..end index) covering terminal cell [cell] of [text], or null if past it. */
private fun charAtCell(text: String, cell: Int): IntRange? {
    if (cell < 0) return null
    var col = 0
    var i = 0
    while (i < text.length) {
        val (cp, len) = codePointAt(text, i)
        val w = cellWidth(cp)
        // A mark belongs to the char before it.
        if (w == 0) {
            i += len
            continue
        }
        var end = i + len
        while (end < text.length && cellWidth(codePointAt(text, end).first) == 0) end += codePointAt(text, end).second
        if (cell < col + w) return i until end
        col += w
        i = end
    }
    return null
}

private fun cells(text: String): Int {
    var col = 0
    var i = 0
    while (i < text.length) {
        val (cp, len) = codePointAt(text, i)
        col += cellWidth(cp)
        i += len
    }
    return col
}

private fun codePointAt(s: String, i: Int): Pair<Int, Int> {
    val c = s[i]
    if (c.isHighSurrogate() && i + 1 < s.length && s[i + 1].isLowSurrogate()) {
        return Pair(((c.code - 0xD800) shl 10) + (s[i + 1].code - 0xDC00) + 0x10000, 2)
    }
    return Pair(c.code, 1)
}

/** Cells a char takes: 0 for combining marks, 2 for CJK, Hangul, fullwidth forms and emoji. */
internal fun cellWidth(cp: Int): Int = when (cp) {
    in 0x0300..0x036F, in 0x1AB0..0x1AFF, in 0x1DC0..0x1DFF, in 0x200B..0x200F, in 0x20D0..0x20FF,
    in 0xFE00..0xFE0F, in 0xFE20..0xFE2F, in 0xE0100..0xE01EF -> 0
    in 0x1100..0x115F, in 0x231A..0x231B, in 0x23E9..0x23EC, 0x23F0, 0x23F3, in 0x25FD..0x25FE,
    in 0x2614..0x2615, in 0x2648..0x2653, 0x267F, 0x2693, 0x26A1, in 0x26AA..0x26AB, in 0x26BD..0x26BE,
    in 0x26C4..0x26C5, 0x26CE, 0x26D4, 0x26EA, in 0x26F2..0x26F3, 0x26F5, 0x26FA, 0x26FD, 0x2705,
    in 0x270A..0x270B, 0x2728, 0x274C, 0x274E, in 0x2753..0x2755, 0x2757, in 0x2795..0x2797, 0x27B0, 0x27BF,
    in 0x2B1B..0x2B1C, 0x2B50, 0x2B55,
    in 0x2E80..0x303E, in 0x3041..0x33FF, in 0x3400..0x4DBF, in 0x4E00..0x9FFF,
    in 0xA000..0xA4CF, in 0xAC00..0xD7A3, in 0xF900..0xFAFF, in 0xFE30..0xFE4F, in 0xFF00..0xFF60,
    in 0xFFE0..0xFFE6, in 0x1F300..0x1F64F, in 0x1F680..0x1F6FF, in 0x1F900..0x1F9FF, in 0x1FA70..0x1FAFF,
    in 0x20000..0x3FFFD -> 2
    else -> 1
}

package localretail.phone

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import localretail.core.Path
import localretail.core.Question
import localretail.phone.ui.ClayBadge
import localretail.phone.ui.ClayButton
import localretail.phone.ui.ClayChip
import localretail.phone.ui.ClayIconButton
import localretail.phone.ui.Figures
import localretail.phone.ui.clay
import localretail.phone.ui.clayBackground
import localretail.phone.ui.colours

/** The phone link test: one screen at a time, and the counter's question over them. */
@Composable
fun LinkTestApp(model: LinkModel) {
    val state by model.state.collectAsStateWithLifecycle()
    Box(Modifier.fillMaxSize().background(clayBackground())) {
        AnimatedContent(
            targetState = state.step,
            transitionSpec = { (fadeIn(tween(220)) + scaleIn(tween(220), initialScale = 0.97f)) togetherWith fadeOut(tween(120)) },
            label = "step",
        ) { step ->
            when (step) {
                Step.Start -> StartScreen(state.badCode, onScan = model::scan, onCode = model::useCode)
                Step.Scan -> {
                    BackHandler(onBack = model::closeScan)
                    ScanScreen(onCode = model::useCode, onClose = model::closeScan)
                }
                Step.Connecting -> {
                    BackHandler(onBack = model::startOver)
                    ConnectingScreen(state.shop, onCancel = model::startOver)
                }
                Step.Connected -> ConnectedScreen(state, onPing = model::pingNow, onLeave = model::startOver)
                Step.Lost -> {
                    BackHandler(onBack = model::startOver)
                    LostScreen(state.ended, onTryAgain = model::tryAgain, onNewCode = model::startOver)
                }
            }
        }
        QuestionSheet(state.question, state.answering, onAnswer = model::answer)
    }
}

@Composable
private fun Title(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        style = MaterialTheme.typography.headlineMedium,
        textAlign = TextAlign.Center,
        modifier = modifier.semantics { heading() },
    )
}

@Composable
private fun StartScreen(badCode: Boolean, onScan: () -> Unit, onCode: (String) -> Unit) {
    var code by rememberSaveable { mutableStateOf("") }
    var typing by rememberSaveable { mutableStateOf(false) }
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    FullPage(
        top = {
            ClayBadge(R.drawable.ic_scan_qr_code, colours.surface, colours.accent, size = 168.dp)
            Spacer(Modifier.height(40.dp))
            Title("Connect to your shop")
        },
    ) {
        ClayButton(onScan, colours.accent, colours.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_scan_qr_code) {
            Text("Scan")
        }
        Spacer(Modifier.height(20.dp))
        ClayButton(
            onClick = {
                scope.launch {
                    val pasted = clipboard.getClipEntry()?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                    if (pasted.isNullOrEmpty()) {
                        typing = true
                    } else {
                        code = pasted
                        onCode(pasted)
                    }
                }
            },
            color = colours.surface,
            contentColor = colours.textPrimary,
            modifier = Modifier.fillMaxWidth(),
            icon = R.drawable.ic_clipboard_paste,
            height = 56.dp,
        ) { Text("Paste code") }
        AnimatedVisibility(badCode, enter = expandVertically() + fadeIn(), exit = shrinkVertically() + fadeOut()) {
            ClayChip(R.drawable.ic_circle_alert, "Not a shop code", colours.dangerSoft, colours.danger, Modifier.padding(top = 24.dp))
        }
        AnimatedVisibility(typing || badCode, enter = expandVertically() + fadeIn(), exit = shrinkVertically() + fadeOut()) {
            Row(Modifier.fillMaxWidth().padding(top = 24.dp), verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(
                    value = code,
                    onValueChange = { code = it },
                    placeholder = { Text("LR1.…") },
                    singleLine = true,
                    shape = RoundedCornerShape(20.dp),
                    colors = OutlinedTextFieldDefaults.colors(unfocusedContainerColor = colours.surface, focusedContainerColor = colours.surface),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false, imeAction = ImeAction.Go),
                    keyboardActions = KeyboardActions(onGo = { if (code.isNotBlank()) onCode(code) }),
                    textStyle = MaterialTheme.typography.bodyLarge.merge(Figures),
                    modifier = Modifier.weight(1f).semantics { contentDescription = "Code from the shop PC" },
                )
                Spacer(Modifier.width(12.dp))
                ClayIconButton({ onCode(code) }, R.drawable.ic_check, "Connect", colours.accent, colours.onAccent, enabled = code.isNotBlank())
            }
        }
    }
}

/**
 * A page with its picture and title in the middle and its buttons at the bottom, in reach of
 * the thumb; it scrolls when the phone's text is large.
 */
@Composable
private fun FullPage(top: @Composable () -> Unit, bottom: @Composable () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize().systemBarsPadding().imePadding()) {
        val height = maxHeight
        Column(
            Modifier.verticalScroll(rememberScrollState()).heightIn(min = height).padding(horizontal = 28.dp, vertical = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            Spacer(Modifier.height(8.dp))
            Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.padding(vertical = 32.dp)) { top() }
            Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth()) { bottom() }
        }
    }
}

@Composable
private fun ConnectingScreen(shop: String, onCancel: () -> Unit) {
    Column(
        Modifier.fillMaxSize().systemBarsPadding().padding(28.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            ClayBadge(R.drawable.ic_smartphone, colours.surface, colours.accent, size = 96.dp)
            Dots(Modifier.padding(horizontal = 16.dp))
            ClayBadge(R.drawable.ic_monitor, colours.surface, colours.accent, size = 96.dp)
        }
        Spacer(Modifier.height(48.dp))
        Title("Connecting", Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        Spacer(Modifier.height(8.dp))
        Text(shop, style = MaterialTheme.typography.bodyLarge, color = colours.textSecondary, textAlign = TextAlign.Center)
        Spacer(Modifier.height(56.dp))
        ClayButton(onCancel, colours.surface, colours.textPrimary, height = 56.dp) { Text("Cancel") }
    }
}

/** Three dots that light up in turn: something is on its way. */
@Composable
private fun Dots(modifier: Modifier = Modifier) {
    val t = rememberInfiniteTransition(label = "dots")
    val phase by t.animateFloat(0f, 3f, infiniteRepeatable(tween(1200), RepeatMode.Restart), label = "phase")
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        repeat(3) { i ->
            val lit = phase.toInt() == i
            Box(Modifier.size(12.dp).alpha(if (lit) 1f else 0.3f).background(colours.accent, CircleShape))
        }
    }
}

/** How the link travels, as an icon and a word. */
@Composable
private fun PathChip(path: Path) {
    val c = colours
    when (path) {
        Path.SAME_WIFI -> ClayChip(R.drawable.ic_wifi, "Same Wi-Fi", c.successSoft, c.success)
        Path.INTERNET -> ClayChip(R.drawable.ic_globe, "Internet", c.infoSoft, c.info)
        Path.RELAY -> ClayChip(R.drawable.ic_cloud, "Relay", c.warningSoft, c.warning)
        Path.FINDING -> ClayChip(R.drawable.ic_refresh_cw, "Finding", c.surfaceSunken, c.textSecondary)
    }
}

@Composable
private fun ConnectedScreen(state: LinkState, onPing: () -> Unit, onLeave: () -> Unit) {
    // The link test is watched, not left in a pocket: keep the screen on while it runs.
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    val bars = WindowInsets.systemBars.asPaddingValues()
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = bars.calculateTopPadding() + 16.dp, bottom = bars.calculateBottomPadding() + 32.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item(key = "top") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.size(10.dp).background(colours.success, CircleShape))
                        Spacer(Modifier.width(8.dp))
                        Text("Connected", style = MaterialTheme.typography.labelLarge, color = colours.success)
                    }
                    Text(state.shop, style = MaterialTheme.typography.headlineSmall, modifier = Modifier.semantics { heading() })
                }
                ClayIconButton(onLeave, R.drawable.ic_log_out, "End the test", colours.surface, colours.textSecondary, size = 52.dp)
            }
        }
        item(key = "speed") { SpeedCard(state, onPing) }
        items(state.done, key = { it.id }) { DoneRow(it, state.shop) }
    }
}

@Composable
private fun SpeedCard(state: LinkState, onPing: () -> Unit) {
    val last = state.times.lastOrNull()
    Column(Modifier.fillMaxWidth().clay(colours.surface).padding(24.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            PathChip(state.path)
            Spacer(Modifier.weight(1f))
            ClayIconButton(onPing, R.drawable.ic_refresh_cw, "Send a message now", colours.accent, colours.onAccent, size = 52.dp)
        }
        Spacer(Modifier.height(12.dp))
        Row(
            verticalAlignment = Alignment.Bottom,
            modifier = Modifier.semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
        ) {
            AnimatedContent(last, transitionSpec = { slideInVertically { it / 2 } + fadeIn() togetherWith slideOutVertically { -it / 2 } + fadeOut() }, label = "ms") { ms ->
                Text(ms?.toString() ?: "–", style = MaterialTheme.typography.displayLarge.merge(Figures))
            }
            Text(" ms", style = MaterialTheme.typography.headlineSmall, color = colours.textMuted, modifier = Modifier.padding(bottom = 12.dp))
        }
        Spacer(Modifier.height(16.dp))
        Bars(state.times, Modifier.fillMaxWidth().height(56.dp))
    }
}

/** The last messages there and back as bars, the newest on the right and strongest. */
@Composable
private fun Bars(times: List<Long>, modifier: Modifier) {
    val accent = colours.accent
    val faint = colours.surfaceSunken
    // Scaled to the recent times (at least 5 ms), so their ups and downs show.
    val top = (times.maxOrNull() ?: 0L).coerceAtLeast(5L).toFloat()
    val words = if (times.isEmpty()) "No messages yet" else "Last ${times.size} messages, ${times.min()} to ${times.max()} ms"
    Canvas(modifier.semantics { contentDescription = words }) {
        val slots = 24
        val gap = 6.dp.toPx()
        val w = (size.width - gap * (slots - 1)) / slots
        val r = CornerRadius(w / 2, w / 2)
        for (i in 0 until slots) {
            val x = i * (w + gap)
            drawRoundRect(faint, Offset(x, 0f), Size(w, size.height), r)
        }
        times.forEachIndexed { j, ms ->
            val i = slots - times.size + j
            val h = (size.height * (ms / top)).coerceIn(w, size.height)
            drawRoundRect(if (j == times.lastIndex) accent else accent.copy(alpha = 0.45f), Offset(i * (w + gap), size.height - h), Size(w, h), r)
        }
    }
}

/** One thing that happened: an icon in a soft colour, a word or the amount, and the time. */
@Composable
private fun DoneRow(done: Done, shop: String) {
    val c = colours
    val (icon, tint, soft) = when (done.kind) {
        Done.Kind.Connected -> Triple(R.drawable.ic_monitor_smartphone, c.accent, c.accentSoft)
        Done.Kind.Approved -> Triple(R.drawable.ic_check, c.success, c.successSoft)
        Done.Kind.Refused -> Triple(R.drawable.ic_x, c.danger, c.dangerSoft)
        Done.Kind.Failed -> Triple(R.drawable.ic_circle_alert, c.warning, c.warningSoft)
    }
    val (word, said) = when (done.kind) {
        Done.Kind.Connected -> "Connected" to "Connected to $shop"
        Done.Kind.Approved -> done.title to "Approved ${done.title}"
        Done.Kind.Refused -> done.title to "Refused ${done.title}"
        Done.Kind.Failed -> "Not sent" to "The answer for ${done.title} was not sent"
    }
    Row(
        Modifier.fillMaxWidth().clay(c.surface, RoundedCornerShape(24.dp), lift = 4.dp).padding(14.dp).clearAndSetSemantics { contentDescription = "$said at ${done.time}" },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(40.dp).background(soft, CircleShape), contentAlignment = Alignment.Center) {
            Icon(painterResource(icon), contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
        }
        Spacer(Modifier.width(14.dp))
        Text(word, style = MaterialTheme.typography.titleMedium.merge(Figures), modifier = Modifier.weight(1f))
        Text(done.time, style = MaterialTheme.typography.bodyMedium.merge(Figures), color = c.textMuted)
    }
}

/** The counter's question, rising from the bottom over whatever is on screen. */
@Composable
private fun QuestionSheet(question: Question?, answering: Boolean, onAnswer: (Boolean) -> Unit) {
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(question?.id) {
        if (question != null) haptics.performHapticFeedback(HapticFeedbackType.LongPress)
    }
    // Keeps the last question while the sheet slides away.
    var shown by remember { mutableStateOf(question) }
    if (question != null) shown = question
    AnimatedVisibility(question != null, enter = fadeIn(), exit = fadeOut()) {
        Box(
            Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.4f))
                .clickable(remember { MutableInteractionSource() }, indication = null, onClick = {}),
        )
    }
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.BottomCenter) {
        AnimatedVisibility(
            question != null,
            enter = slideInVertically(spring(dampingRatio = 0.8f, stiffness = 380f)) { it } + fadeIn(),
            exit = slideOutVertically { it } + fadeOut(),
        ) {
            val q = shown ?: return@AnimatedVisibility
            Column(
                Modifier.fillMaxWidth().navigationBarsPadding().padding(12.dp)
                    .clay(colours.surfaceRaised, RoundedCornerShape(40.dp), lift = 16.dp)
                    .padding(horizontal = 24.dp, vertical = 32.dp)
                    .semantics { liveRegion = LiveRegionMode.Assertive },
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                ClayBadge(R.drawable.ic_monitor, colours.accentSoft, colours.accent, size = 64.dp)
                Spacer(Modifier.height(20.dp))
                Text(q.title, style = MaterialTheme.typography.displaySmall.merge(Figures), textAlign = TextAlign.Center)
                Spacer(Modifier.height(4.dp))
                Text(q.detail, style = MaterialTheme.typography.bodyLarge, color = colours.textSecondary, textAlign = TextAlign.Center)
                Spacer(Modifier.height(36.dp))
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                    Answer(R.drawable.ic_x, "Refuse", colours.refuse, !answering) { onAnswer(false) }
                    Answer(R.drawable.ic_check, "Approve", colours.approve, !answering) { onAnswer(true) }
                }
            }
        }
    }
}

@Composable
private fun Answer(icon: Int, word: String, color: Color, enabled: Boolean, size: Dp = 88.dp, onClick: () -> Unit) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        ClayIconButton(onClick, icon, word, color, colours.onColour, size = size, enabled = enabled)
        Spacer(Modifier.height(12.dp))
        Text(word, style = MaterialTheme.typography.labelLarge, modifier = Modifier.clearAndSetSemantics {})
    }
}

@Composable
private fun LostScreen(ended: Ended, onTryAgain: () -> Unit, onNewCode: () -> Unit) {
    FullPage(
        top = {
            ClayBadge(R.drawable.ic_unplug, colours.dangerSoft, colours.danger, size = 152.dp)
            Spacer(Modifier.height(40.dp))
            Title(
                when (ended) {
                    Ended.Closed -> "Disconnected"
                    Ended.NotFound -> "Shop PC not found"
                    Ended.CodeRefused -> "Code not accepted"
                },
            )
        },
    ) {
        if (ended != Ended.CodeRefused) {
            ClayButton(onTryAgain, colours.accent, colours.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_refresh_cw) {
                Text("Reconnect")
            }
            Spacer(Modifier.height(20.dp))
        }
        ClayButton(onNewCode, colours.surface, colours.textPrimary, Modifier.fillMaxWidth(), icon = R.drawable.ic_scan_qr_code, height = 56.dp) {
            Text("New code")
        }
    }
}

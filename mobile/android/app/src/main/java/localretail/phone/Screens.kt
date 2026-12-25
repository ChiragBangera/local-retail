package localretail.phone

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.core.view.WindowCompat
import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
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
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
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
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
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
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import localretail.core.Path
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.IconTile
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

/** Live bills and test questions travel on separate sessions. */
@Composable
fun OwnerApp(model: LinkModel) {
    val state by model.state.collectAsStateWithLifecycle()
    val update by model.update.collectAsStateWithLifecycle()
    var enteringCode by rememberSaveable(state.step) { mutableStateOf(false) }
    Box(Modifier.fillMaxSize().background(colours.canvas)) {
        AnimatedContent(
            targetState = state.step,
            transitionSpec = { (fadeIn(tween(220)) + scaleIn(tween(220), initialScale = 0.97f)) togetherWith fadeOut(tween(120)) },
            label = "step",
        ) { step ->
            when (step) {
                Step.Saved -> SavedScreen(state.notice, state.removing, state.lastContact, update, model::updateApp, model::reconnect, model::forget)
                Step.Start -> StartScreen(update, model::updateApp, onEnter = { enteringCode = true }, onScan = model::scan, onCode = model::useCode)
                Step.Scan -> {
                    BackHandler(onBack = model::closeScan)
                    ScanScreen(onCode = model::useCode, onClose = model::closeScan)
                }
                Step.Connecting -> {
                    BackHandler(onBack = model::startOver)
                    ConnectingScreen(state.shop, onCancel = model::startOver)
                }
                Step.Counter -> {
                    BackHandler(onBack = model::startOver)
                    if (state.step == Step.Counter) CounterScreen(model, state, update, onLeave = model::startOver)
                }
                Step.Connected -> ConnectedScreen(state, onPing = model::pingNow, onLeave = model::startOver)
                Step.Lost -> {
                    BackHandler(onBack = model::startOver)
                    LostScreen(state.ended, state.check == null, onTryAgain = model::tryAgain, onNewCode = model::startOver)
                }
            }
        }
        if (state.step == Step.Start && (enteringCode || state.badCode)) {
            ShopCodeDialog(
                badCode = state.badCode,
                onEdit = { enteringCode = true; model.clearCodeError() },
                onDismiss = { enteringCode = false; model.clearCodeError() },
                onCode = model::useCode,
            )
        }
        AskSheet(
            state.question?.let { Asking(it.id, R.drawable.ic_monitor, it.title, it.detail, "Refuse", "Approve") },
            state.answering, onAnswer = model::answer,
        )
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
private fun SavedScreen(notice: String, removing: Boolean, lastContact: Long, update: AppUpdate, onUpdate: () -> Unit, onConnect: () -> Unit, onForget: () -> Unit) {
    var confirm by remember { mutableStateOf(false) }
    FullPage(
        top = {
            Picture(R.drawable.ic_monitor_smartphone)
            Spacer(Modifier.height(24.dp))
            Title("Your shop")
            Spacer(Modifier.height(12.dp))
            if (lastContact > 0) {
                val context = LocalContext.current
                val flags = DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH
                val time = DateUtils.formatDateTime(context, lastContact, flags)
                Text("Last connected · $time", style = MaterialTheme.typography.bodyMedium, color = colours.onHeroMuted, textAlign = TextAlign.Center)
            }
            if (notice.isNotEmpty()) {
                Spacer(Modifier.height(16.dp))
                Text(notice, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
        },
    ) {
        ActionButton(onConnect, colours.accent, colours.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_refresh_cw, enabled = !removing) {
            Text("Reconnect")
        }
        UpdateButton(update, Modifier.padding(top = 12.dp), onUpdate)
        Spacer(Modifier.height(12.dp))
        TextButton(onClick = { confirm = true }, enabled = !removing) { Text("Forget PC") }
        Version()
    }
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false },
            title = { Text("Forget this PC?") },
            text = { Text("Remove this phone on the PC before linking again.") },
            dismissButton = { TextButton(onClick = { confirm = false }) { Text("Cancel") } },
            confirmButton = {
                TextButton(onClick = { confirm = false; onForget() }) {
                    Text("Forget PC", color = colours.danger)
                }
            },
        )
    }
}

@Composable
private fun StartScreen(update: AppUpdate, onUpdate: () -> Unit, onEnter: () -> Unit, onScan: () -> Unit, onCode: (String) -> Unit) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    FullPage(
        top = {
            Picture(R.drawable.ic_monitor_smartphone)
            Spacer(Modifier.height(24.dp))
            Text("Local Retail", style = MaterialTheme.typography.titleMedium, color = colours.onHeroMuted)
            Spacer(Modifier.height(8.dp))
            Title("Connect to your shop")
        },
    ) {
        ActionButton(onScan, colours.accent, colours.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_scan_qr_code) {
            Text("Scan QR code")
        }
        Spacer(Modifier.height(12.dp))
        ActionButton(
            onClick = {
                scope.launch {
                    val pasted = clipboard.getClipEntry()?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                    if (pasted.isNullOrEmpty()) onEnter() else onCode(pasted)
                }
            },
            color = colours.surface,
            contentColor = colours.textPrimary,
            modifier = Modifier.fillMaxWidth(),
            icon = R.drawable.ic_clipboard_paste,
        ) { Text("Paste code") }
        UpdateButton(update, Modifier.padding(top = 12.dp), onUpdate)
        Spacer(Modifier.height(8.dp))
        TextButton(onClick = onEnter, modifier = Modifier.heightIn(min = 48.dp)) {
            Text("Enter code", style = MaterialTheme.typography.labelLarge)
        }
        Version()
    }
}

@Composable
private fun Version() {
    val context = LocalContext.current
    val version = remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty() }
    Text("Version $version", style = MaterialTheme.typography.bodySmall, color = colours.textSecondary)
}

@Composable
private fun ShopCodeDialog(badCode: Boolean, onEdit: () -> Unit, onDismiss: () -> Unit, onCode: (String) -> Unit) {
    // Keep the invitation out of Android saved state. Dismissal drops the draft.
    var code by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    val c = colours
    val submit = { if (code.isNotBlank()) onCode(code) }
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(
            modifier = Modifier.padding(horizontal = 24.dp).widthIn(max = 420.dp).fillMaxWidth(),
            shape = MaterialTheme.shapes.extraLarge,
            color = c.surfaceRaised,
        ) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 24.dp, end = 12.dp, top = 12.dp, bottom = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Shop code", Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.titleLarge)
                    IconButton(onClick = onDismiss) {
                        Icon(painterResource(R.drawable.ic_x), "Close", tint = c.textSecondary)
                    }
                }
                Column(Modifier.padding(horizontal = 24.dp)) {
                    OutlinedTextField(
                        value = code,
                        onValueChange = {
                            code = it
                            if (badCode) onEdit()
                        },
                        modifier = Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = "Shop code" },
                        placeholder = { Text("LR1.…") },
                        singleLine = true,
                        isError = badCode,
                        shape = MaterialTheme.shapes.medium,
                        colors = OutlinedTextFieldDefaults.colors(unfocusedContainerColor = c.surface, focusedContainerColor = c.surface),
                        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Go),
                        keyboardActions = KeyboardActions(onGo = { submit() }),
                        textStyle = MaterialTheme.typography.bodyLarge.merge(Figures),
                    )
                    if (badCode) {
                        Spacer(Modifier.height(8.dp))
                        Text("Not a shop code", style = MaterialTheme.typography.bodyMedium, color = c.danger,
                            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                    }
                    Spacer(Modifier.height(16.dp))
                    ActionButton(submit, c.accent, c.onAccent, Modifier.fillMaxWidth(), height = 56.dp, enabled = code.isNotBlank()) {
                        Text("Connect")
                    }
                }
            }
        }
        LaunchedEffect(Unit) { focus.requestFocus() }
    }
}

/**
 * A page with its picture and title on the panel at the top and its buttons below, in reach of
 * the thumb; it scrolls when the phone's text is large.
 */
@Composable
private fun FullPage(top: @Composable () -> Unit, bottom: @Composable () -> Unit) {
    WhiteStatusIcons()
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val height = maxHeight
        Column(Modifier.verticalScroll(rememberScrollState()).heightIn(min = height), verticalArrangement = Arrangement.SpaceBetween) {
            CompositionLocalProvider(LocalContentColor provides colours.onColour) {
                Column(
                    Modifier.fillMaxWidth().background(colours.hero, RoundedCornerShape(bottomStart = 40.dp, bottomEnd = 40.dp))
                        .statusBarsPadding().heightIn(min = height * 0.56f).padding(horizontal = 28.dp, vertical = 40.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) { top() }
            }
            Column(
                Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 24.dp, vertical = 24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) { bottom() }
        }
    }
}

/** The clock and signal in white while the panel is behind them, in light mode too. */
@Composable
private fun WhiteStatusIcons() {
    val activity = LocalActivity.current ?: return
    val light = !isSystemInDarkTheme()
    DisposableEffect(activity, light) {
        val bars = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
        bars.isAppearanceLightStatusBars = false
        onDispose { bars.isAppearanceLightStatusBars = light }
    }
}

/** The page's picture, with rings around it that say it is about a link. */
@Composable
private fun Picture(icon: Int) {
    val soft = colours.heroSoft
    Box(Modifier.size(216.dp).drawBehind {
        drawCircle(soft.copy(alpha = 0.28f))
        drawCircle(soft.copy(alpha = 0.55f), radius = size.minDimension * 0.36f)
    }, contentAlignment = Alignment.Center) {
        IconTile(icon, colours.onColour, colours.hero, size = 92.dp)
    }
}

@Composable
private fun ConnectingScreen(shop: String, onCancel: () -> Unit) {
    Column(
        Modifier.fillMaxSize().systemBarsPadding().verticalScroll(rememberScrollState()).padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconTile(R.drawable.ic_smartphone, colours.surface, colours.accent, size = 80.dp)
            Dots(Modifier.padding(horizontal = 16.dp))
            IconTile(R.drawable.ic_monitor, colours.surface, colours.accent, size = 80.dp)
        }
        Spacer(Modifier.height(48.dp))
        Title("Connecting", Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        Spacer(Modifier.height(8.dp))
        Text(shop, style = MaterialTheme.typography.bodyLarge, color = colours.textSecondary, textAlign = TextAlign.Center)
        Spacer(Modifier.height(56.dp))
        ActionButton(onCancel, colours.surface, colours.textPrimary, height = 56.dp) { Text("Cancel") }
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
        Path.SAME_WIFI -> StatusLabel(R.drawable.ic_wifi, "Same Wi-Fi", c.successSoft, c.success)
        Path.INTERNET -> StatusLabel(R.drawable.ic_globe, "Internet", c.infoSoft, c.info)
        Path.RELAY -> StatusLabel(R.drawable.ic_cloud, "Relay", c.warningSoft, c.warning)
        Path.FINDING -> StatusLabel(R.drawable.ic_refresh_cw, "Finding", c.surfaceSunken, c.textSecondary)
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
                ActionIcon(onLeave, R.drawable.ic_log_out, "End the test", colours.surface, colours.textSecondary, size = 52.dp)
            }
        }
        item(key = "speed") { SpeedCard(state, onPing) }
        if (state.done.isNotEmpty()) {
            item(key = "activity") {
                Text("Activity", style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            }
        }
        items(state.done, key = { it.id }) { DoneRow(it, state.shop) }
    }
}

@Composable
private fun SpeedCard(state: LinkState, onPing: () -> Unit) {
    val last = state.times.lastOrNull()
    Column(Modifier.fillMaxWidth().background(colours.surface, MaterialTheme.shapes.large).padding(20.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            PathChip(state.path)
            Spacer(Modifier.weight(1f))
            ActionIcon(onPing, R.drawable.ic_refresh_cw, "Send a message now", colours.accent, colours.onAccent, size = 52.dp)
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
        val gap = minOf(6.dp.toPx(), size.width / (slots * 2))
        val w = (size.width - gap * (slots - 1)) / slots
        val r = CornerRadius(w / 2, w / 2)
        for (i in 0 until slots) {
            val x = i * (w + gap)
            drawRoundRect(faint, Offset(x, 0f), Size(w, size.height), r)
        }
        times.forEachIndexed { j, ms ->
            val i = slots - times.size + j
            val h = (size.height * (ms / top)).coerceIn(minOf(w, size.height), size.height)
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
    val (word, outcome, said) = when (done.kind) {
        Done.Kind.Connected -> Triple("Connected", "", "Connected to $shop")
        Done.Kind.Approved -> Triple(done.title, "Approved", "Approved ${done.title}")
        Done.Kind.Refused -> Triple(done.title, "Refused", "Refused ${done.title}")
        Done.Kind.Failed -> Triple("Not sent", done.title, "The answer for ${done.title} was not sent")
    }
    Row(
        Modifier.fillMaxWidth().padding(vertical = 4.dp).clearAndSetSemantics {
            contentDescription = listOf(said, done.detail, "at ${done.time}").filter { it.isNotBlank() }.joinToString(", ")
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(40.dp).background(soft, MaterialTheme.shapes.small), contentAlignment = Alignment.Center) {
            Icon(painterResource(icon), contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Text(word, style = MaterialTheme.typography.titleMedium.merge(Figures))
            if (done.kind != Done.Kind.Connected) {
                Text(outcome, style = MaterialTheme.typography.bodyMedium, color = tint)
                if (done.detail.isNotBlank()) {
                    Text(done.detail, style = MaterialTheme.typography.bodySmall, color = c.textSecondary)
                }
            }
        }
        Text(done.time, style = MaterialTheme.typography.bodyMedium.merge(Figures), color = c.textMuted)
    }
}

/** A question with two answers: `title` large, `detail` what it is about. */
internal data class Asking(val id: Any, val icon: Int, val title: String, val detail: String, val no: String, val yes: String, val problem: String = "")

/** The question, rising from the bottom over whatever is on screen. Only an answer closes it. */
@Composable
internal fun AskSheet(question: Asking?, answering: Boolean, titleStyle: TextStyle = MaterialTheme.typography.displaySmall, onAnswer: (Boolean) -> Unit) {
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
                Modifier.fillMaxWidth().systemBarsPadding().padding(12.dp)
                    .background(colours.surfaceRaised, MaterialTheme.shapes.extraLarge)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp, vertical = 32.dp)
                    .semantics { liveRegion = LiveRegionMode.Assertive },
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                IconTile(q.icon, colours.accentSoft, colours.accent, size = 64.dp)
                Spacer(Modifier.height(20.dp))
                Text(q.title, style = titleStyle.merge(Figures), textAlign = TextAlign.Center)
                Spacer(Modifier.height(4.dp))
                Text(q.detail, style = MaterialTheme.typography.bodyLarge, color = colours.textSecondary, textAlign = TextAlign.Center)
                if (q.problem.isNotEmpty()) Text(q.problem, Modifier.padding(top = 12.dp), color = colours.danger, textAlign = TextAlign.Center)
                Spacer(Modifier.height(36.dp))
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Answer(R.drawable.ic_x, q.no, colours.refuse, !answering) { onAnswer(false) }
                    Answer(R.drawable.ic_check, q.yes, colours.approve, !answering) { onAnswer(true) }
                }
            }
        }
    }
}

@Composable
private fun RowScope.Answer(icon: Int, word: String, color: Color, enabled: Boolean, size: Dp = 88.dp, onClick: () -> Unit) {
    Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
        ActionIcon(onClick, icon, word, color, colours.onColour, size = size, enabled = enabled)
        Spacer(Modifier.height(12.dp))
        Text(word, style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center, modifier = Modifier.clearAndSetSemantics {})
    }
}

@Composable
private fun LostScreen(ended: Ended, reusable: Boolean, onTryAgain: () -> Unit, onNewCode: () -> Unit) {
    FullPage(
        top = {
            Picture(R.drawable.ic_unplug)
            Spacer(Modifier.height(24.dp))
            Title(
                when (ended) {
                    Ended.Closed -> "Disconnected"
                    Ended.NotFound -> "Shop PC not found"
                    Ended.CodeRefused -> "Code not accepted"
                },
            )
        },
    ) {
        if (reusable && ended != Ended.CodeRefused) {
            ActionButton(onTryAgain, colours.accent, colours.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_refresh_cw) {
                Text("Reconnect")
            }
            Spacer(Modifier.height(20.dp))
        }
        ActionButton(onNewCode, if (reusable && ended != Ended.CodeRefused) colours.surface else colours.accent, if (reusable && ended != Ended.CodeRefused) colours.textPrimary else colours.onAccent, Modifier.fillMaxWidth(), icon = R.drawable.ic_scan_qr_code, height = 56.dp) {
            Text("New code")
        }
    }
}

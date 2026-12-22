package localretail.phone

import android.Manifest
import android.app.Activity
import android.app.KeyguardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import localretail.core.CounterBill
import localretail.core.CounterLine
import localretail.core.Path
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.Hero
import localretail.phone.ui.IconTile
import localretail.phone.ui.PageTitle
import localretail.phone.ui.Piece
import localretail.phone.ui.Pill
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

/** Back from WhatsApp within this long, the app is still unlocked and the bill still open. */
private const val SENDING_MS = 5 * 60_000L

@Composable
internal fun CounterScreen(model: LinkModel, state: LinkState, update: AppUpdate, onLeave: () -> Unit) {
    val activity = LocalActivity.current ?: return
    var unlocked by remember(state.check) { mutableStateOf(state.demo) }
    var home by remember(state.check, state.bill?.state == "Locked") { mutableStateOf(HomeState()) }
    if (!state.demo) {
        DisposableEffect(activity) {
            val flag = WindowManager.LayoutParams.FLAG_SECURE
            activity.window.addFlags(flag)
            onDispose { activity.window.clearFlags(flag) }
        }
        var left by remember { mutableLongStateOf(0L) }
        val lock = { unlocked = false; home = HomeState() }
        LifecycleStartEffect(activity) {
            if (left > 0 && SystemClock.elapsedRealtime() - left > SENDING_MS) lock()
            left = 0
            onStopOrDispose {
                val now = SystemClock.elapsedRealtime()
                // The app itself opened WhatsApp a moment ago; anything else locks at once.
                if (unlocked && model.sentAt > 0 && now - model.sentAt < 5_000) left = now else lock()
            }
        }
        val prompt = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
            unlocked = it.resultCode == Activity.RESULT_OK
        }
        // System device credentials work all the way back to the minimum API (26).
        @Suppress("DEPRECATION")
        val intent = remember(activity) {
            activity.getSystemService(KeyguardManager::class.java)
                .createConfirmDeviceCredentialIntent("Local Retail", "Your shop")
        }
        LaunchedEffect(state.check) { intent?.let { prompt.launch(it) } }
        if (!unlocked) {
            Centered {
                IconTile(R.drawable.ic_smartphone, colours.accentSoft, colours.accent)
                if (intent == null) Text("Set a phone screen lock", style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
                else ActionButton({ prompt.launch(intent) }, colours.accent, colours.onAccent) { Text("Unlock") }
                TextButton(onClick = onLeave) { Text("Disconnect") }
            }
            return
        }
    }
    LaunchedEffect(state.check) { model.unlocked() }
    val bill = state.bill
    val request = bill?.review
    if (bill == null) {
        Centered {
            IconTile(R.drawable.ic_monitor_smartphone, colours.accentSoft, colours.accent)
            if (state.returning) {
                Text("Opening counter…", style = MaterialTheme.typography.headlineSmall)
            } else {
                Text("Match on PC", style = MaterialTheme.typography.headlineSmall)
                Text(state.check.orEmpty(), style = MaterialTheme.typography.displaySmall.merge(Figures), color = colours.accent)
            }
            TextButton(onClick = onLeave) { Text("Cancel") }
        }
    } else if (request != null) {
        ReviewScreen(bill, request, model::review, onLeave)
    } else {
        HomeScreen(model, state, update, home, model::setAlerts, onLeave)
    }
}

@Composable
private fun Centered(content: @Composable () -> Unit) {
    Column(
        Modifier.fillMaxSize().systemBarsPadding().verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) { content() }
}

private enum class Detail { Breakdown, Margins }

@Composable
private fun AlertSwitch(state: LinkState, onAlerts: (AlertMode) -> Unit) {
    val activity = LocalActivity.current ?: return
    val mode = if (state.supportsPush) AlertMode.Always else AlertMode.Connected
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        onAlerts(mode)
    }
    val enabled = state.alerts != AlertMode.Off
    val change: (Boolean) -> Unit = { enable ->
        if (!enable) onAlerts(AlertMode.Off)
        else if (Build.VERSION.SDK_INT >= 33 &&
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) permission.launch(Manifest.permission.POST_NOTIFICATIONS)
        else onAlerts(mode)
    }
    Row(
        Modifier.fillMaxWidth().toggleable(enabled, enabled = !state.registering, role = Role.Switch, onValueChange = change),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text("Approval alerts", style = MaterialTheme.typography.titleMedium)
            if (enabled || state.registering) {
                Text(when {
                    state.registering -> "Setting up…"
                    state.alerts == AlertMode.Always && !state.supportsPush -> "Remote access off"
                    state.alerts == AlertMode.Always -> "Even when closed"
                    else -> "While connected"
                }, style = MaterialTheme.typography.bodyMedium, color = colours.textSecondary)
            }
        }
        Switch(checked = enabled, enabled = !state.registering, onCheckedChange = null, modifier = Modifier.height(48.dp))
    }
    if (state.alertsBlocked) {
        TextButton(onClick = {
            val settings = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
            try {
                activity.startActivity(settings)
            } catch (_: android.content.ActivityNotFoundException) {
                onAlerts(AlertMode.Off)
            }
        }) { Text("Notification settings") }
    }
}

/** What the counter is doing now. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LiveCounter(bill: CounterBill, state: LinkState, update: AppUpdate, onUpdate: () -> Unit, onAlerts: (AlertMode) -> Unit, onLeave: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    var details by remember(bill.state) { mutableStateOf<Detail?>(null) }
    var alerts by remember { mutableStateOf(false) }
    val on = state.alerts != AlertMode.Off
    Column(Modifier.fillMaxSize()) {
        PageTitle(if (state.demo) "Demo counter" else "Counter", back = R.drawable.ic_arrow_left) {
            ActionIcon({ alerts = true }, R.drawable.ic_bell, if (on) "Alerts on" else "Alerts off",
                if (on) c.accentSoft else c.surface, if (state.alertsBlocked) c.danger else if (on) c.accent else c.textPrimary)
            ActionIcon(onLeave, R.drawable.ic_log_out, "Disconnect", c.surface, c.textPrimary)
        }
        LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            if (state.notice.isNotBlank()) item { Text(state.notice, color = c.danger, modifier = Modifier.padding(start = 4.dp, bottom = 12.dp)) }
            if (update != AppUpdate.None) item { UpdateButton(update, Modifier.padding(bottom = 12.dp), onUpdate) }
            item {
                val saved = bill.state == "Saved"
                val empty = bill.lines.isEmpty()
                Hero {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        val icon = when (state.path) {
                            Path.SAME_WIFI -> R.drawable.ic_wifi
                            Path.INTERNET, Path.RELAY -> R.drawable.ic_globe
                            Path.FINDING -> R.drawable.ic_refresh_cw
                        }
                        StatusLabel(icon, if (empty) "Live" else bill.state, c.heroSoft, c.onColour)
                        if (bill.cashier.isNotBlank()) Text(bill.cashier, style = type.bodyMedium, color = c.onHeroMuted, modifier = Modifier.weight(1f), textAlign = TextAlign.End)
                    }
                    Spacer(Modifier.height(12.dp))
                    if (empty && !saved) {
                        Text(when (bill.state) {
                            "Ready" -> "Waiting for items"
                            "Locked" -> "Counter locked"
                            else -> bill.state
                        }, style = type.headlineMedium, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                    } else {
                        Text(if (saved) "Bill saved" else "To pay", style = type.bodyLarge, color = c.onHeroMuted)
                        AnimatedContent(bill.total, transitionSpec = { slideInVertically { it / 3 } + fadeIn() togetherWith slideOutVertically { -it / 3 } + fadeOut() }, label = "total") { total ->
                            Text(total, style = type.displaySmall.merge(Figures), modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                        }
                        if (saved) Text(bill.summary.firstOrNull()?.amount.orEmpty(), style = type.bodyLarge, color = c.onHeroMuted)
                    }
                    if (bill.customer.isNotBlank()) Text(bill.customer, style = type.titleMedium)
                    if (bill.held > 0) Text("${bill.held} on hold", style = type.bodyMedium, color = c.onHeroMuted)
                }
            }
            if (bill.lines.isNotEmpty()) {
                item {
                    Row(Modifier.padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Pill("Breakdown", details == Detail.Breakdown, Modifier.weight(1f)) { details = if (details == Detail.Breakdown) null else Detail.Breakdown }
                        Pill("Margins", details == Detail.Margins, Modifier.weight(1f)) { details = if (details == Detail.Margins) null else Detail.Margins }
                    }
                    AnimatedVisibility(details != null) {
                        Piece(first = true, last = true, modifier = Modifier.padding(top = 12.dp)) {
                            if (details == Detail.Margins) AmountRow("Bill margin", bill.margin.ifBlank { "—" }) else Amounts(bill)
                        }
                    }
                    Heading(if (bill.items == "1") "1 item" else "${bill.items} items")
                }
                itemsIndexed(bill.lines) { i, line ->
                    Piece(i == 0, i == bill.lines.lastIndex) { BillLine(line, details == Detail.Margins) }
                }
            }
        }
    }
    if (alerts) ModalBottomSheet(onDismissRequest = { alerts = false }, containerColor = c.canvas) {
        Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
            Piece(first = true, last = true) { AlertSwitch(state, onAlerts) }
        }
    }
}

@Composable
internal fun AmountRow(label: String, amount: String, colour: Color = colours.textPrimary, strong: Boolean = false) {
    val style = if (strong) MaterialTheme.typography.titleMedium else MaterialTheme.typography.bodyMedium
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(label, Modifier.weight(1f), style = style, color = if (strong) colour else colours.textSecondary)
        Text(amount, style = style.merge(Figures), color = colour, textAlign = TextAlign.End)
    }
}

@Composable
internal fun BillLine(line: CounterLine, margins: Boolean = false) {
    val c = colours
    val type = MaterialTheme.typography
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        SideBySide({ Text(line.name, style = type.titleMedium, modifier = it) }) {
            Text(line.amount, style = type.titleMedium.merge(Figures))
        }
        val what = listOf(line.detail, "${line.qty} × ${line.price}").filter { it.isNotBlank() }.joinToString(" · ")
        Text(what, style = type.bodyMedium.merge(Figures), color = c.textSecondary)
        if (line.discount.isNotBlank()) Text("${line.discount} off", color = c.success, style = type.bodyMedium)
        if (line.note.isNotBlank()) Text(line.note, color = c.warning, style = type.bodyMedium)
        if (line.below) Text("Below safe price", color = c.warning, style = type.bodyMedium)
        if (margins) {
            HorizontalDivider(Modifier.padding(vertical = 8.dp), color = c.border)
            when {
                line.service -> AmountRow("Service margin", "—")
                line.floor.isBlank() -> Text("Cost unavailable", color = c.textSecondary, style = type.bodyMedium)
                else -> {
                    AmountRow("Per unit", line.selling)
                    AmountRow("Safe price", line.floor)
                    AmountRow("Margin", line.margin.ifBlank { "—" }, if (line.below) c.warning else c.textPrimary)
                }
            }
        }
    }
}

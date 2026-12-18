package localretail.phone

import android.Manifest
import android.app.Activity
import android.app.KeyguardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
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
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Switch
import androidx.compose.material3.AlertDialog
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.semantics.Role
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import localretail.core.CounterBill
import localretail.core.CounterLine
import localretail.core.DayBills
import localretail.core.Path
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.IconTile
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

@Composable
fun CounterScreen(
    state: LinkState,
    onAlerts: (AlertMode) -> Unit,
    onUnlock: () -> Unit,
    onLeave: () -> Unit,
    readToday: suspend (String?) -> DayBills?,
    respond: suspend (String, ReviewAction) -> String,
) {
    val activity = LocalActivity.current ?: return
    var unlocked by remember(state.check) { mutableStateOf(state.demo) }
    if (!state.demo) {
        DisposableEffect(activity) {
            val flag = WindowManager.LayoutParams.FLAG_SECURE
            activity.window.addFlags(flag)
            onDispose { activity.window.clearFlags(flag) }
        }
        LifecycleStartEffect(activity) {
            onStopOrDispose { unlocked = false }
        }
        val prompt = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
            unlocked = it.resultCode == Activity.RESULT_OK
        }
        // System device credentials work all the way back to the minimum API (26).
        @Suppress("DEPRECATION")
        val intent = remember(activity) {
            activity.getSystemService(KeyguardManager::class.java)
                .createConfirmDeviceCredentialIntent("Local Retail", "Live bills")
        }
        LaunchedEffect(state.check) { intent?.let { prompt.launch(it) } }
        if (!unlocked) {
            Centered {
                if (intent == null) Text("Set a phone screen lock", style = MaterialTheme.typography.titleLarge)
                else ActionButton({ prompt.launch(intent) }, colours.accent, colours.onAccent) { Text("Unlock") }
                TextButton(onClick = onLeave) { Text("Disconnect") }
            }
            return
        }
    }
    LaunchedEffect(state.check) { onUnlock() }
    val bill = state.bill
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
    } else {
        var today by remember(bill.state == "Locked") { mutableStateOf(false) }
        val request = bill.review
        if (request != null) {
            ReviewScreen(bill, request, respond, onLeave)
        } else if (today) {
            TodayScreen(bill, readToday, onBack = { today = false })
        } else {
            BillView(bill, state, onAlerts, onLeave, onToday = { today = true })
        }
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
    var choices by remember { mutableStateOf(false) }
    fun openNtfy(): Boolean {
        if (PushInbox.openDistributor(activity)) return true
        android.widget.Toast.makeText(activity, "Check ntfy", android.widget.Toast.LENGTH_SHORT).show()
        return false
    }
    var selected by rememberSaveable { mutableStateOf(AlertMode.Connected) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        onAlerts(selected)
    }
    fun select(mode: AlertMode) {
        choices = false
        selected = mode
        if (mode != AlertMode.Off && Build.VERSION.SDK_INT >= 33 &&
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) permission.launch(Manifest.permission.POST_NOTIFICATIONS)
        else onAlerts(mode)
    }
    val enabled = state.alerts != AlertMode.Off
    var needsStart by remember(state.alerts, state.registering, state.supportsPush) {
        mutableStateOf(state.alerts == AlertMode.Always && state.supportsPush &&
            !state.registering && PushInbox.needsStart(activity))
    }
    val change: (Boolean) -> Unit = { enable ->
        when {
            !enable -> select(AlertMode.Off)
            state.supportsPush -> choices = true
            else -> select(AlertMode.Connected)
        }
    }
    if (choices) {
        val installed = remember { PushInbox.installed(activity) }
        var firstLaunch by remember { mutableStateOf(installed && PushInbox.stopped(activity)) }
        AlertDialog(
            onDismissRequest = { choices = false },
            title = { Text("Approval alerts") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (installed && !firstLaunch) {
                        ActionButton({ select(AlertMode.Always) }, colours.accent, colours.onAccent, Modifier.fillMaxWidth()) {
                            Text("Even when closed")
                        }
                        Text("Via ntfy.sh", color = colours.textSecondary, style = MaterialTheme.typography.bodyMedium)
                    } else if (installed) {
                        Text("For alerts when closed", color = colours.textSecondary)
                        ActionButton({
                            if (openNtfy()) firstLaunch = false
                        }, colours.accent, colours.onAccent, Modifier.fillMaxWidth()) { Text("Open ntfy") }
                    } else {
                        Text("For alerts when closed", color = colours.textSecondary)
                        ActionButton({
                            choices = false
                            try {
                                activity.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse("https://ntfy.sh/#subscribe-android")))
                            } catch (_: android.content.ActivityNotFoundException) {
                                android.widget.Toast.makeText(activity, "Install ntfy", android.widget.Toast.LENGTH_SHORT).show()
                            }
                        }, colours.accent, colours.onAccent, Modifier.fillMaxWidth()) { Text("Get ntfy") }
                    }
                    ActionButton({ select(AlertMode.Connected) }, colours.accentSoft, colours.accent, Modifier.fillMaxWidth()) {
                        Text("While connected")
                    }
                }
            },
            confirmButton = { TextButton(onClick = { choices = false }) { Text("Cancel") } },
        )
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
                    needsStart -> "Finish setup"
                    state.alerts == AlertMode.Always -> "Even when closed"
                    else -> "While connected"
                }, style = MaterialTheme.typography.bodyMedium, color = colours.textSecondary)
            }
        }
        Switch(checked = enabled, enabled = !state.registering, onCheckedChange = null, modifier = Modifier.height(48.dp))
    }
    if (needsStart && !state.alertsBlocked) {
        Spacer(Modifier.height(8.dp))
        ActionButton({
            if (openNtfy()) needsStart = false
        }, colours.accent, colours.onAccent, Modifier.fillMaxWidth()) { Text("Open ntfy") }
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

@Composable
private fun BillView(bill: CounterBill, state: LinkState, onAlerts: (AlertMode) -> Unit, onLeave: () -> Unit, onToday: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    var details by remember(bill.state) { mutableStateOf<Detail?>(null) }
    LazyColumn(
        Modifier.fillMaxSize().systemBarsPadding(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp),
    ) {
        item {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Column(Modifier.weight(1f)) {
                    Text(if (state.demo) "Demo counter" else "Counter", style = type.headlineSmall, modifier = Modifier.semantics { heading() })
                    val cashier = if (bill.held > 0) "${bill.cashier} · ${bill.held} held" else bill.cashier
                    if (cashier.isNotBlank()) Text(cashier, style = type.bodyMedium, color = c.textSecondary)
                }
                if (bill.state != "Locked") {
                    ActionButton(onToday, c.accentSoft, c.accent, height = 48.dp) { Text("Today") }
                }
                ActionIcon(onLeave, R.drawable.ic_log_out, "Disconnect", c.surface, c.textPrimary, size = 48.dp)
            }
            if (state.notice.isNotBlank()) Text(state.notice, color = c.danger)
            Spacer(Modifier.height(8.dp))
            AlertSwitch(state, onAlerts)
            Spacer(Modifier.height(20.dp))
        }
        if (bill.lines.isEmpty()) {
            item {
                Column(
                    Modifier.fillMaxWidth().padding(vertical = 40.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    val saved = bill.state == "Saved"
                    IconTile(if (saved) R.drawable.ic_check else R.drawable.ic_monitor, if (saved) c.successSoft else c.accentSoft, if (saved) c.success else c.accent)
                    Text(when (bill.state) {
                        "Ready" -> "Waiting for items"
                        "Locked" -> "Counter locked"
                        "Saved" -> "Bill saved"
                        else -> bill.state
                    }, style = type.headlineSmall, textAlign = TextAlign.Center, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                    if (saved) {
                        Text(bill.total, style = type.displaySmall.merge(Figures))
                        Text(bill.summary.firstOrNull()?.amount.orEmpty(), color = c.textSecondary)
                    }
                }
            }
        } else {
            item {
                Column(Modifier.fillMaxWidth().background(c.accentSoft, MaterialTheme.shapes.large).padding(16.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("To pay", style = type.titleMedium, modifier = Modifier.weight(1f))
                        val icon = when (state.path) {
                            Path.SAME_WIFI -> R.drawable.ic_wifi
                            Path.INTERNET, Path.RELAY -> R.drawable.ic_globe
                            Path.FINDING -> R.drawable.ic_refresh_cw
                        }
                        StatusLabel(icon, bill.state, c.successSoft, c.success)
                    }
                    Text(bill.total, style = type.displaySmall.merge(Figures), modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                    if (bill.customer.isNotBlank()) Text(bill.customer, style = type.bodyLarge)
                    Spacer(Modifier.height(8.dp))
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        for (section in Detail.entries) {
                            val active = details == section
                            TextButton(
                                onClick = { details = if (active) null else section },
                                modifier = Modifier.weight(1f).semantics { selected = active },
                                shape = MaterialTheme.shapes.small,
                                colors = ButtonDefaults.textButtonColors(containerColor = if (active) c.surface else Color.Transparent),
                                contentPadding = PaddingValues(horizontal = 4.dp, vertical = 8.dp),
                            ) {
                                Text(if (section == Detail.Breakdown) "Breakdown" else "Margins",
                                    style = type.labelLarge, textAlign = TextAlign.Center)
                            }
                        }
                    }
                    when (details) {
                        Detail.Breakdown -> bill.summary.forEach { row -> AmountRow(row.label, row.amount) }
                        Detail.Margins -> AmountRow("Bill margin", bill.margin.ifBlank { "—" })
                        null -> Unit
                    }
                }
                Text("Items · ${bill.items}", style = type.titleMedium, modifier = Modifier.padding(vertical = 16.dp).semantics { heading() })
            }
            itemsIndexed(bill.lines) { i, line ->
                BillLine(line, details == Detail.Margins)
                if (i != bill.lines.lastIndex) HorizontalDivider(color = c.border)
            }
        }
    }
}

@Composable
internal fun AmountRow(label: String, amount: String, colour: Color = colours.textPrimary) {
    val style = MaterialTheme.typography.bodyMedium
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(label, Modifier.weight(1f), style = style, color = colours.textSecondary)
        Text(amount, style = style.merge(Figures), color = colour, textAlign = TextAlign.End)
    }
}

@Composable
internal fun BillLine(line: CounterLine, margins: Boolean = false) {
    val c = colours
    val type = MaterialTheme.typography
    Column(Modifier.fillMaxWidth().background(c.surface).padding(16.dp).semantics(mergeDescendants = true) {}) {
        Text(line.name, style = type.titleMedium)
        if (line.detail.isNotBlank()) Text(line.detail, style = type.bodyMedium, color = c.textSecondary)
        Spacer(Modifier.height(8.dp))
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("${line.qty} × ${line.price}", style = type.bodyLarge.merge(Figures), modifier = Modifier.weight(1f))
            Text(line.amount, style = type.titleMedium.merge(Figures))
        }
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

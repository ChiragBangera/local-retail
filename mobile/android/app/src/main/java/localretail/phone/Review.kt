package localretail.phone

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.launch
import localretail.core.BillReview
import localretail.core.CounterBill
import localretail.core.CounterLine
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.colours

sealed interface ReviewAction {
    data class Discount(val line: Int, val value: String) : ReviewAction
    data class Decide(val approve: Boolean, val reason: String) : ReviewAction
}

@Composable
internal fun ReviewScreen(
    bill: CounterBill,
    request: BillReview,
    respond: suspend (String, ReviewAction) -> String,
    disconnect: () -> Unit,
) {
    val c = colours
    val type = MaterialTheme.typography
    val haptic = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val title = if (bill.state == "Held") "Review held bill" else "Review bill"
    val scroll = rememberLazyListState()
    // A replacement quote closes any outstanding confirmation, including on another owner's phone.
    var edit by remember(request.version) { mutableStateOf<Int?>(null) }
    var decision by remember(request.version) { mutableStateOf<Boolean?>(null) }
    var busy by remember(request.version) { mutableStateOf(false) }
    var error by remember(request.version) { mutableStateOf("") }
    val submit: (ReviewAction) -> Unit = { action ->
        if (!busy) {
            busy = true
            error = ""
            scope.launch {
                val problem = respond(request.version, action)
                // Success arrives over the live stream with a different version.
                if (problem.isNotEmpty()) {
                    busy = false
                    error = problem
                }
            }
        }
    }
    LaunchedEffect(Unit) { haptic.performHapticFeedback(HapticFeedbackType.LongPress) }
    LaunchedEffect(request.version) { scroll.scrollToItem(0) }
    var leave by remember { mutableStateOf(false) }
    BackHandler { if (!busy) leave = true }
    LazyColumn(
        Modifier.fillMaxSize().systemBarsPadding().semantics { paneTitle = title },
        state = scroll, contentPadding = PaddingValues(16.dp),
    ) {
        item {
            Text(title, style = type.headlineSmall, modifier = Modifier.semantics {
                heading()
                liveRegion = LiveRegionMode.Assertive
            })
            Text(listOf(bill.cashier, bill.customer).filter(String::isNotBlank).joinToString(" · "),
                style = type.bodyMedium, color = c.textSecondary)
            Spacer(Modifier.height(16.dp))
            Column(
                Modifier.fillMaxWidth().background(c.accentSoft, MaterialTheme.shapes.large).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(bill.total, style = type.displaySmall.merge(Figures),
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                AmountRow("Bill margin", bill.margin.ifBlank { "—" })
                for (alert in request.alerts) {
                    Text(alert, style = type.labelLarge, color = c.warning,
                        modifier = Modifier.background(c.warningSoft, MaterialTheme.shapes.small).padding(horizontal = 8.dp, vertical = 4.dp))
                }
            }
            Text("Items · ${bill.items}", style = type.titleMedium,
                modifier = Modifier.padding(vertical = 12.dp).semantics { heading() })
        }
        itemsIndexed(bill.lines) { i, line ->
            Column(Modifier.fillMaxWidth().background(c.surface)) {
                BillLine(line, margins = true)
                if (i in request.discounts.indices) {
                    val manual = request.discounts[i]
                    val label = when {
                        manual.isEmpty() -> "Discount"
                        manual.endsWith("%") -> "Discount · $manual"
                        else -> "Discount · ₹$manual"
                    }
                    ActionButton(
                        { edit = i }, c.accentSoft, c.accent,
                        Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp).fillMaxWidth(),
                        height = 48.dp, enabled = !busy,
                    ) { Text(label, style = type.labelLarge, textAlign = TextAlign.Center) }
                }
            }
            if (i < bill.lines.lastIndex) HorizontalDivider(color = c.border)
        }
        item {
            Column(Modifier.padding(top = 12.dp).fillMaxWidth().background(c.surface).padding(16.dp)) {
                for (row in bill.summary) {
                    if (row.label == "Total") HorizontalDivider(Modifier.padding(vertical = 8.dp), color = c.border)
                    AmountRow(row.label, row.amount)
                }
            }
            Row(Modifier.fillMaxWidth().padding(top = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                ActionButton({ decision = false }, c.dangerSoft, c.danger, Modifier.weight(1f), enabled = !busy) { Text("Reject") }
                ActionButton({ decision = true }, c.success, c.surface, Modifier.weight(1f), enabled = !busy) { Text("Approve") }
            }
        }
    }
    val close = { if (!busy) { edit = null; decision = null; error = ""; leave = false } }
    edit?.let { index ->
        ApprovalDialog("Discount", close, busy, error) {
            DiscountEditor(bill.lines[index], request.discounts[index], busy) { submit(ReviewAction.Discount(index, it)) }
        }
    }
    decision?.let { approve ->
        val verb = if (approve) "Approve" else "Reject"
        ApprovalDialog("$verb ${bill.total}?", close, busy, error) {
            var reason by remember { mutableStateOf("") }
            val choices = if (approve) listOf("Price match", "Regular customer", "Owner discretion")
                else listOf("Reduce discount", "Check stock", "Check payment")
            for (choice in choices) {
                Choice(choice, reason == choice, !busy, Modifier.fillMaxWidth()) { reason = choice }
            }
            OutlinedTextField(
                value = reason, onValueChange = { if (it.length <= 80) reason = it },
                label = { Text("Reason") }, singleLine = true, enabled = !busy, modifier = Modifier.fillMaxWidth(),
            )
            ActionButton(
                { submit(ReviewAction.Decide(approve, reason.trim())) },
                if (approve) c.success else c.danger, c.surface, Modifier.fillMaxWidth(),
                enabled = !busy && reason.isNotBlank(), height = 56.dp,
            ) { Text(if (busy) "Sending…" else verb) }
        }
    }
    if (leave) ApprovalDialog("Review pending", close, false, "") {
        ActionButton(close, c.accent, c.onAccent, Modifier.fillMaxWidth()) { Text("Continue review") }
        TextButton(onClick = disconnect, modifier = Modifier.fillMaxWidth()) { Text("Disconnect", color = c.danger) }
    }
}

@Composable
private fun ApprovalDialog(title: String, close: () -> Unit, busy: Boolean, error: String, content: @Composable () -> Unit) {
    val c = colours
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(
            modifier = Modifier.padding(horizontal = 24.dp).widthIn(max = 420.dp).fillMaxWidth(),
            color = c.surfaceRaised, shape = MaterialTheme.shapes.extraLarge,
        ) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f).semantics { heading() })
                    ActionIcon(close, R.drawable.ic_x, "Close", c.surfaceSunken, c.textPrimary, size = 48.dp, enabled = !busy)
                }
                if (error.isNotBlank()) Text(error, color = c.danger, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive })
                content()
            }
        }
    }
}

private val discountFormat = Regex("[0-9]+(\\.[0-9]{1,2})?")

@Composable
private fun DiscountEditor(line: CounterLine, initial: String, busy: Boolean, preview: (String) -> Unit) {
    val type = MaterialTheme.typography
    val c = colours
    var percent by remember { mutableStateOf(initial.isEmpty() || initial.endsWith("%")) }
    var amount by remember { mutableStateOf(initial.removeSuffix("%")) }
    Text(line.name, style = type.titleMedium)
    if (line.detail.isNotEmpty()) Text(line.detail, style = type.bodyMedium, color = c.textSecondary)
    AmountRow("${line.qty} × ${line.price}", line.amount)
    if (line.floor.isNotEmpty()) AmountRow("Safe price", line.floor)
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Choice("%", percent, !busy, Modifier.weight(1f)) { if (!percent) { percent = true; amount = "" } }
        Choice("₹", !percent, !busy, Modifier.weight(1f)) { if (percent) { percent = false; amount = "" } }
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        for (value in if (percent) listOf("0", "5", "10", "15") else listOf("0", "50", "100", "200")) {
            Choice(value, amount == value, !busy, Modifier.weight(1f)) { amount = value }
        }
    }
    OutlinedTextField(
        value = amount, onValueChange = { if (it.length <= 12) amount = it },
        label = { Text(if (percent) "Discount %" else "₹ off this line") },
        singleLine = true, enabled = !busy, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
        modifier = Modifier.fillMaxWidth(),
    )
    val valid = discountFormat.matches(amount) && (!percent || amount.toDouble() <= 100)
    ActionButton(
        { preview(if (amount.toDouble() == 0.0) "0" else amount + if (percent) "%" else "") },
        c.accent, c.onAccent, Modifier.fillMaxWidth(), enabled = valid && !busy, height = 56.dp,
    ) { Text(if (busy) "Updating…" else "Preview") }
}

@Composable
private fun Choice(label: String, active: Boolean, enabled: Boolean, modifier: Modifier, tap: () -> Unit) {
    val c = colours
    TextButton(
        onClick = tap, enabled = enabled, modifier = modifier.heightIn(min = 48.dp).semantics { selected = active },
        shape = MaterialTheme.shapes.small, contentPadding = PaddingValues(4.dp),
        colors = ButtonDefaults.textButtonColors(containerColor = if (active) c.accentSoft else c.surfaceSunken,
            contentColor = if (active) c.accent else c.textPrimary),
    ) { Text(label, style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center) }
}

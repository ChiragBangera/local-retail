package localretail.phone

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import localretail.core.BillTicket
import localretail.core.CounterBill
import localretail.core.DayBills
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.IconTile
import localretail.phone.ui.colours

@Composable
internal fun TodayScreen(live: CounterBill, read: suspend (String?) -> DayBills?, onBack: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    val scroll = rememberLazyListState()
    // No receipt, customer or lookup key in saved instance state.
    var pages by remember { mutableStateOf(emptyList<String>()) }
    val cursor = pages.lastOrNull()
    val historyScroll = remember(cursor) { LazyListState() }
    var selected by remember(cursor) { mutableStateOf<BillTicket?>(null) }
    val ticket = selected
    var refresh by remember { mutableIntStateOf(0) }
    var response by remember(cursor, ticket) { mutableStateOf<DayBills?>(null) }
    var loading by remember(cursor, ticket) { mutableStateOf(true) }
    val back: () -> Unit = {
        when {
            ticket != null -> selected = null
            cursor != null -> pages = emptyList()
            else -> onBack()
        }
    }
    BackHandler(onBack = back)
    LaunchedEffect(cursor, ticket, refresh, live.held, live.state == "Saved") {
        loading = true
        response = read(ticket?.key ?: cursor)
        loading = false
    }
    val data = response
    val title = when {
        ticket == null -> if (cursor == null) "Today" else "Approvals"
        ticket.held -> "Held bill"
        else -> ticket.title
    }
    val showHistory = ticket == null && cursor == null && data?.history == true
    val width = LocalWindowInfo.current.containerSize.width
    val stacked = with(LocalDensity.current) { width.toDp() < 360.dp || fontScale > 1.15f }
    val openHistory = { pages = listOf("approvals") }
    Column(Modifier.fillMaxSize().systemBarsPadding().semantics { paneTitle = title }) {
        Row(
            Modifier.fillMaxWidth().padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            ActionIcon(back, R.drawable.ic_arrow_left, "Back", c.surface, c.textPrimary, size = 48.dp)
            Text(title, style = type.headlineSmall, modifier = Modifier.weight(1f).semantics { heading() })
            if (showHistory && !stacked) TextButton(onClick = openHistory) { Text("Approvals") }
            ActionIcon({ refresh++ }, R.drawable.ic_refresh_cw, "Refresh", c.surface, c.textPrimary, size = 48.dp, enabled = !loading)
        }
        if (showHistory && stacked) {
            TextButton(onClick = openHistory, modifier = Modifier.fillMaxWidth()) { Text("Approvals") }
        }
        when {
            loading && data == null -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = c.accent)
            }
            data == null -> Message(if (cursor == null) "Couldn’t load bills" else "Couldn’t load approvals", "Retry") { refresh++ }
            ticket != null && data.bill != null -> Receipt(requireNotNull(data.bill), data.reason)
            ticket != null && cursor != null -> Message("Decision unavailable", "Approvals", back)
            ticket != null -> Message("Bill no longer available", "Back to Today", back)
            cursor != null && data.tickets.isEmpty() && pages.size == 1 -> Message("No decisions yet")
            cursor != null -> DecisionList(
                data, historyScroll, pages.size > 1,
                newer = { pages = pages.dropLast(1) },
                older = { pages = pages + it },
                open = { selected = it },
            )
            data.tickets.isEmpty() -> Message("No bills yet")
            else -> BillList(data.tickets, scroll) { selected = it }
        }
    }
}

@Composable
private fun Message(title: String, action: String? = null, tap: () -> Unit = {}) {
    Column(
        Modifier.fillMaxWidth().padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        IconTile(R.drawable.ic_receipt, colours.accentSoft, colours.accent)
        Text(title, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
        if (action != null) TextButton(onClick = tap) { Text(action) }
    }
}

@Composable
private fun BillList(tickets: List<BillTicket>, scroll: LazyListState, open: (BillTicket) -> Unit) {
    val groups = remember(tickets) { tickets.groupBy { it.held } }
    LazyColumn(state = scroll, contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp)) {
        for ((held, rows) in groups) {
            item(key = if (held) "holds" else "sales") {
                Section(if (held) "Held" else "Completed", rows.size.toString())
            }
            itemsIndexed(rows, key = { _, t -> t.key }) { index, row ->
                TicketRow(row) { open(row) }
                if (index < rows.lastIndex) HorizontalDivider(color = colours.border)
                else Spacer(Modifier.height(16.dp))
            }
        }
    }
}

@Composable
private fun DecisionList(
    data: DayBills,
    scroll: LazyListState,
    hasNewer: Boolean,
    newer: () -> Unit,
    older: (String) -> Unit,
    open: (BillTicket) -> Unit,
) {
    LazyColumn(state = scroll, contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp)) {
        if (hasNewer) item {
            TextButton(onClick = newer, modifier = Modifier.fillMaxWidth()) { Text("Newer") }
        }
        itemsIndexed(data.tickets, key = { _, t -> t.key }) { index, row ->
            TicketRow(row) { open(row) }
            if (index < data.tickets.lastIndex) HorizontalDivider(color = colours.border)
        }
        data.older?.let { cursor ->
            item {
                TextButton(onClick = { older(cursor) }, modifier = Modifier.fillMaxWidth()) { Text("Older") }
            }
        }
    }
}

@Composable
private fun Section(label: String, count: String) {
    Text(
        "$label · $count", style = MaterialTheme.typography.titleMedium.merge(Figures),
        modifier = Modifier.padding(vertical = 12.dp).semantics { heading() },
    )
}

@Composable
private fun TicketRow(ticket: BillTicket, open: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    val stacked = LocalDensity.current.fontScale > 1.3f
    val total = ticket.total.ifBlank { "—" }
    Row(
        Modifier.fillMaxWidth().background(c.surface).clickable(role = Role.Button, onClick = open)
            .heightIn(min = 72.dp).padding(start = 16.dp, end = 12.dp, top = 12.dp, bottom = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(ticket.title, style = type.titleMedium.merge(Figures))
            if (ticket.subtitle.isNotBlank()) Text(ticket.subtitle, style = type.bodyMedium, color = c.textSecondary)
            if (stacked) Text(total, style = type.titleMedium.merge(Figures))
        }
        if (!stacked) Text(total, style = type.titleMedium.merge(Figures), textAlign = TextAlign.End)
        Icon(painterResource(R.drawable.ic_chevron_right), null, tint = c.textSecondary, modifier = Modifier.size(20.dp))
    }
}

@Composable
private fun Receipt(bill: CounterBill, reason: String) {
    val c = colours
    val type = MaterialTheme.typography
    LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
        item {
            Column(
                Modifier.fillMaxWidth().background(c.accentSoft, MaterialTheme.shapes.large).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(listOf(bill.state, bill.cashier).filter { it.isNotBlank() }.joinToString(" · "), style = type.bodyMedium)
                Text(bill.total.ifBlank { "—" }, style = type.displaySmall.merge(Figures))
                Text(bill.customer, style = type.bodyLarge)
                if (reason.isNotBlank()) Text("Reason · $reason", style = type.bodyMedium)
            }
            Section("Items", bill.items)
        }
        itemsIndexed(bill.lines) { i, line ->
            BillLine(line)
            if (i < bill.lines.lastIndex) HorizontalDivider(color = c.border)
        }
        if (bill.summary.isNotEmpty()) item {
            Column(Modifier.fillMaxWidth().padding(top = 12.dp).background(c.surface).padding(16.dp)) {
                for (row in bill.summary) {
                    if (row.label == "Total") HorizontalDivider(Modifier.padding(vertical = 8.dp), color = c.border)
                    AmountRow(row.label, row.amount)
                }
            }
        }
    }
}

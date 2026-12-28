package localretail.phone

import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DatePickerDefaults
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.DateRangePicker
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SelectableDates
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberDateRangePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import localretail.core.BillRow
import localretail.core.BillTicket
import localretail.core.BillsPage
import localretail.core.CounterBill
import localretail.core.DayBills
import localretail.core.Days
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.Hero
import localretail.phone.ui.IconTile
import localretail.phone.ui.Loading
import localretail.phone.ui.Message
import localretail.phone.ui.PageTitle
import localretail.phone.ui.Piece
import localretail.phone.ui.Pill
import localretail.phone.ui.SearchBox
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

/** A bill or a decision opened from a list. */
internal data class Opened(val key: String, val title: String)

/** Which bills were asked for. */
internal data class Asked(val days: Days, val search: String)

@Stable
internal class BillsState {
    var asked by mutableStateOf(Asked(Days.Today, ""))
    var searching by mutableStateOf(false)
    var page by mutableStateOf<BillsPage?>(null)
    var loading by mutableStateOf(false)
    var failed by mutableStateOf(false)
    var refresh by mutableIntStateOf(0)
    /** The question and refresh the page answers, so coming back to the tab does not ask again. */
    var answers: List<Any>? = null
    var list = LazyListState()

    var approvals by mutableStateOf(false)
    var open by mutableStateOf<Opened?>(null)

    fun ask(next: Asked) {
        if (next == asked) {
            refresh++
            return
        }
        asked = next
        page = null
        list = LazyListState()
    }

    fun home() {
        if (open == null && !approvals && !searching) refresh++
        open = null
        approvals = false
        closeSearch()
    }

    fun closeSearch() {
        searching = false
        if (asked.search.isNotEmpty()) ask(asked.copy(search = ""))
    }
}

@Composable
internal fun BillsScreen(model: LinkModel, books: Boolean, home: HomeState, held: Int) {
    val s = home.bills
    BackHandler(enabled = s.open != null || s.approvals || s.searching) {
        when {
            s.open != null -> s.open = null
            s.approvals -> s.approvals = false
            else -> s.closeSearch()
        }
    }
    AnimatedContent(
        s.approvals to s.open,
        transitionSpec = {
            val deeper = (if (targetState.second != null) 2 else 0) + (if (targetState.first) 1 else 0) >
                (if (initialState.second != null) 2 else 0) + (if (initialState.first) 1 else 0)
            val from = if (deeper) 1 else -1
            (slideInHorizontally(tween(240)) { it / 6 * from } + fadeIn(tween(200))) togetherWith
                (slideOutHorizontally(tween(240)) { -it / 6 * from } + fadeOut(tween(100)))
        },
        label = "bills",
    ) { (approvals, open) ->
        when {
            open != null -> OpenBill(model, open) { s.open = null }
            approvals -> Approvals(model, open = { s.open = it }) { s.approvals = false }
            else -> BillList(model, books, s, held, home.saved)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BillList(model: LinkModel, books: Boolean, s: BillsState, held: Int, saved: Int) {
    val c = colours
    val scope = rememberCoroutineScope()
    var dates by remember { mutableStateOf(false) }
    val today = s.asked.days == Days.Today && s.asked.search.isEmpty()
    // Today's list follows the counter; an older one is asked again only when the owner asks.
    val question = if (today) listOf(s.asked, s.refresh, held, saved) else listOf(s.asked, s.refresh)
    LaunchedEffect(question) {
        if (s.answers == question && s.page != null) return@LaunchedEffect
        s.loading = true
        val answer = readBills(model, books, s.asked, null)
        s.loading = false
        s.failed = answer !is Answer.Here
        if (answer is Answer.Here) {
            s.page = answer.value
            s.answers = question
        }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Bills" }) {
        if (s.searching) {
            var words by remember { mutableStateOf(s.asked.search) }
            LaunchedEffect(words) {
                delay(350)
                val text = words.trim()
                if (text != s.asked.search && (text.isEmpty() || text.length > 1)) s.ask(s.asked.copy(search = text))
            }
            Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                ActionIcon(s::closeSearch, R.drawable.ic_arrow_left, "Back", c.surface, c.textPrimary)
                val box = remember { FocusRequester() }
                LaunchedEffect(Unit) { if (words.isEmpty()) box.requestFocus() }
                SearchBox(words, "Bill or customer", R.drawable.ic_search, R.drawable.ic_x, Modifier.focusRequester(box)) { words = it }
            }
        } else {
            PageTitle("Bills", back = R.drawable.ic_arrow_left) {
                if (books) ActionIcon({ s.searching = true }, R.drawable.ic_search, "Search", c.surface, c.textPrimary)
                ActionIcon({ s.approvals = true }, R.drawable.ic_clipboard_check, "Approvals", c.surface, c.textPrimary)
            }
            if (books) DayChips(s) { dates = true }
        }
        PullToRefreshBox(s.loading && s.page != null, onRefresh = { s.refresh++ }, modifier = Modifier.fillMaxSize()) {
            LazyColumn(Modifier.fillMaxSize(), state = s.list, contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 16.dp)) {
                val page = s.page
                when {
                    page == null && s.failed && !s.loading -> item { Message(R.drawable.ic_unplug, "Couldn’t load bills", "Retry") { s.refresh++ } }
                    page == null -> item { Loading() }
                    page.held.isEmpty() && page.bills.isEmpty() -> item {
                        Message(if (s.searching) R.drawable.ic_search else R.drawable.ic_receipt, if (s.searching) "Nothing found" else "No bills")
                    }
                    else -> {
                        bills(page, showTotal = books) { s.open = it }
                        page.older?.let { cursor ->
                            item(key = "more") {
                                More(cursor) {
                                    val asked = s.asked
                                    val next = readBills(model, books, asked, cursor)
                                    // The owner may have tapped another range meanwhile.
                                    if (next is Answer.Here && s.asked == asked && s.page?.older == cursor) {
                                        val now = requireNotNull(s.page)
                                        s.page = next.value.copy(held = now.held, bills = now.bills + next.value.bills)
                                    }
                                    next is Answer.Here
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if (dates) RangeDialog({ dates = false }) { from, to ->
        dates = false
        scope.launch { s.ask(Asked(Days.Range(from.toString(), to.toString()), "")) }
    }
}

/** From a shop PC too old to look up other days: today's, as it always gave them. */
private fun todayOnly(day: DayBills): BillsPage {
    val (held, done) = day.tickets.partition { it.held }
    val rows = done.map { BillRow(it.key, it.title, "Today", "", "", "", it.subtitle, "", due = false, cancelled = false, total = it.total) }
    return BillsPage(held, rows, rows.size.toLong(), "", null)
}

private suspend fun readBills(model: LinkModel, books: Boolean, asked: Asked, older: String?): Answer<BillsPage> =
    model.ask { if (books) bills(asked.days, asked.search, older) else todayOnly(today(null)) }

@Composable
private fun DayChips(s: BillsState, pickDates: () -> Unit) {
    val days = s.asked.days
    LazyRow(contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        item { Pill("Today", days == Days.Today) { s.ask(Asked(Days.Today, "")) } }
        item { Pill("7 days", days == Days.Week) { s.ask(Asked(Days.Week, "")) } }
        item {
            val range = days as? Days.Range
            Pill(range?.let { rangeWords(it) } ?: "Dates", range != null, icon = R.drawable.ic_calendar, onClick = pickDates)
        }
        item { Pill("All", days == Days.All) { s.ask(Asked(Days.All, "")) } }
    }
}

private val SHORT = DateTimeFormatter.ofPattern("d MMM")

internal fun rangeWords(r: Days.Range): String {
    val from = LocalDate.parse(r.from)
    val to = LocalDate.parse(r.to)
    return if (from == to) from.format(SHORT) else "${from.format(SHORT)} – ${to.format(SHORT)}"
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun RangeDialog(close: () -> Unit, pick: (LocalDate, LocalDate) -> Unit) {
    val c = colours
    val picker = rememberDateRangePickerState(yearRange = 2020..LocalDate.now().year, selectableDates = remember {
        object : SelectableDates {
            val last = LocalDate.now()
            override fun isSelectableDate(utcTimeMillis: Long) = !day(utcTimeMillis).isAfter(last)
            override fun isSelectableYear(year: Int) = year <= last.year
        }
    })
    val from = picker.selectedStartDateMillis?.let(::day)
    DatePickerDialog(
        onDismissRequest = close,
        dismissButton = { TextButton(onClick = close) { Text("Cancel") } },
        confirmButton = {
            // One day tapped is that day alone.
            TextButton(enabled = from != null, onClick = { from?.let { pick(it, picker.selectedEndDateMillis?.let(::day) ?: it) } }) { Text("Show") }
        },
        colors = DatePickerDefaults.colors(containerColor = c.surfaceRaised),
    ) {
        DateRangePicker(
            picker, Modifier.weight(1f), title = null, showModeToggle = false,
            headline = {
                val to = picker.selectedEndDateMillis?.let(::day)
                Text(
                    if (from == null) "Pick dates" else rangeWords(Days.Range(from.toString(), (to ?: from).toString())),
                    Modifier.padding(start = 24.dp, top = 20.dp, bottom = 12.dp), style = MaterialTheme.typography.headlineSmall,
                )
            },
            colors = DatePickerDefaults.colors(containerColor = c.surfaceRaised, dayInSelectionRangeContainerColor = c.accentSoft, dayInSelectionRangeContentColor = c.textPrimary),
        )
    }
}

private fun day(utc: Long): LocalDate = Instant.ofEpochMilli(utc).atZone(ZoneOffset.UTC).toLocalDate()

private fun LazyListScope.bills(page: BillsPage, showTotal: Boolean, open: (Opened) -> Unit) {
    if (showTotal) item(key = "total") {
        Hero(Modifier.padding(bottom = 8.dp).semantics(mergeDescendants = true) {}) {
            Text(page.total, style = MaterialTheme.typography.displaySmall.merge(Figures))
            Text(if (page.count == 1L) "1 bill" else "${page.count} bills", style = MaterialTheme.typography.bodyLarge, color = colours.onHeroMuted)
        }
    }
    if (page.held.isNotEmpty()) {
        item(key = "held") { Heading("On hold") }
        itemsIndexed(page.held, key = { _, t -> t.key }) { i, t ->
            TicketRow(t, i == 0, i == page.held.lastIndex) { open(Opened(t.key, "On hold")) }
        }
    }
    for ((day, rows) in page.bills.groupBy { it.day }) {
        item(key = "day $day") { Heading(day) }
        itemsIndexed(rows, key = { _, b -> b.key }) { i, b ->
            BillPiece(b, i == 0, i == rows.lastIndex) { open(Opened(b.key, b.number)) }
        }
    }
}

@Composable
internal fun Heading(text: String) {
    Text(
        text, style = MaterialTheme.typography.titleMedium.merge(Figures), color = colours.textSecondary,
        modifier = Modifier.padding(start = 4.dp, top = 16.dp, bottom = 10.dp).semantics { heading() },
    )
}

/** Words that sit side by side, or one above the other when the phone's text is large. */
@Composable
internal fun SideBySide(words: @Composable (Modifier) -> Unit, amount: @Composable () -> Unit) {
    if (LocalDensity.current.fontScale > 1.3f) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) { words(Modifier); amount() }
    } else {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) { words(Modifier.weight(1f)); amount() }
    }
}

@Composable
private fun BillPiece(b: BillRow, first: Boolean, last: Boolean, open: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    Piece(first, last, onClick = open) {
        SideBySide({ modifier ->
            Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                val icon = when {
                    b.cancelled -> R.drawable.ic_x
                    "UPI" in b.paid -> R.drawable.ic_qr_code
                    "Card" in b.paid -> R.drawable.ic_credit_card
                    "Cash" in b.paid -> R.drawable.ic_banknote
                    else -> R.drawable.ic_receipt
                }
                val (soft, ink) = when {
                    b.cancelled -> c.surfaceSunken to c.textSecondary
                    b.due -> c.warningSoft to c.warning
                    else -> c.successSoft to c.success
                }
                IconTile(icon, soft, ink, size = 44.dp)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(b.customer.ifBlank { b.number }, style = type.titleMedium.merge(Figures))
                    val under = listOf(b.time, if (b.customer.isBlank()) "" else b.number, b.paid).filter { it.isNotBlank() }.joinToString(" · ")
                    if (under.isNotEmpty()) Text(under, style = type.bodySmall.merge(Figures), color = c.textSecondary)
                }
            }
        }) {
            Column(horizontalAlignment = if (LocalDensity.current.fontScale > 1.3f) Alignment.Start else Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    b.total, style = type.titleMedium.merge(Figures), color = if (b.cancelled) c.textMuted else c.textPrimary,
                    textDecoration = if (b.cancelled) TextDecoration.LineThrough else null,
                )
                if (b.tag.isNotBlank()) StatusLabel(null, b.tag, c.surfaceSunken, c.textSecondary)
                if (b.due) StatusLabel(null, "Due", c.warningSoft, c.warning)
            }
        }
    }
}

@Composable
private fun TicketRow(ticket: BillTicket, first: Boolean, last: Boolean, open: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    Piece(first, last, onClick = open) {
        SideBySide({ modifier ->
            Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                when {
                    ticket.held -> IconTile(R.drawable.ic_pause, c.infoSoft, c.info, size = 44.dp)
                    ticket.title == "Approved" -> IconTile(R.drawable.ic_check, c.successSoft, c.success, size = 44.dp)
                    else -> IconTile(R.drawable.ic_x, c.dangerSoft, c.danger, size = 44.dp)
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(ticket.title, style = type.titleMedium.merge(Figures))
                    if (ticket.subtitle.isNotBlank()) Text(ticket.subtitle, style = type.bodySmall.merge(Figures), color = c.textSecondary)
                }
            }
        }) { Text(ticket.total.ifBlank { "—" }, style = type.titleMedium.merge(Figures)) }
    }
}

/** Loads the next page when tapped; says so when it could not. */
@Composable
internal fun More(cursor: Any, load: suspend () -> Boolean) {
    val scope = rememberCoroutineScope()
    var busy by remember(cursor) { mutableStateOf(false) }
    var failed by remember(cursor) { mutableStateOf(false) }
    ActionButton(
        { if (!busy) { busy = true; scope.launch { failed = !load(); busy = false } } },
        colours.accentSoft, colours.accent, Modifier.fillMaxWidth().padding(top = 16.dp), height = 52.dp, enabled = !busy,
    ) { Text(if (busy) "Loading…" else if (failed) "Try again" else "Show more") }
}

/** The owner's own decisions, newest first, read-only. */
@Composable
private fun Approvals(model: LinkModel, open: (Opened) -> Unit, back: () -> Unit) {
    var tickets by remember { mutableStateOf<List<BillTicket>?>(null) }
    var older by remember { mutableStateOf<String?>(null) }
    var failed by remember { mutableStateOf(false) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(retry) {
        failed = false
        when (val a = model.ask { today("approvals") }) {
            is Answer.Here -> { tickets = a.value.tickets; older = a.value.older }
            else -> failed = true
        }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Approvals" }) {
        PageTitle("Approvals", back, R.drawable.ic_arrow_left)
        LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            val rows = tickets
            when {
                failed -> item { Message(R.drawable.ic_unplug, "Couldn’t load approvals", "Retry") { retry++ } }
                rows == null -> item { Loading() }
                rows.isEmpty() -> item { Message(R.drawable.ic_clipboard_check, "No approvals yet") }
                else -> {
                    itemsIndexed(rows, key = { _, t -> t.key }) { i, t ->
                        TicketRow(t, i == 0, i == rows.lastIndex) { open(Opened(t.key, t.title)) }
                    }
                    older?.let { cursor ->
                        item(key = "more") {
                            More(cursor) {
                                val next = model.ask { today(cursor) }
                                if (next is Answer.Here) { tickets = rows + next.value.tickets; older = next.value.older }
                                next is Answer.Here
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun OpenBill(model: LinkModel, open: Opened, back: () -> Unit) {
    var answer by remember(open.key) { mutableStateOf<Answer<DayBills>?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(open.key, retry) {
        answer = null
        answer = model.ask { today(open.key) }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = open.title }) {
        PageTitle(open.title, back, R.drawable.ic_arrow_left)
        val day = (answer as? Answer.Here)?.value
        val bill = day?.bill
        when {
            answer == null -> Column(Modifier.padding(horizontal = 16.dp)) { Loading() }
            bill != null -> {
                Receipt(bill, day.reason, Modifier.weight(1f))
                if (day.share) SendBill(model, open.key)
            }
            day != null -> Message(R.drawable.ic_receipt, "No longer available", "Back", back)
            else -> Message(R.drawable.ic_unplug, "Couldn’t load it", "Retry") { retry++ }
        }
    }
}

@Composable
private fun Receipt(bill: CounterBill, reason: String, modifier: Modifier) {
    val c = colours
    val type = MaterialTheme.typography
    LazyColumn(modifier.fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
        item {
            Hero {
                Text(bill.total.ifBlank { "—" }, style = type.displaySmall.merge(Figures))
                Text(bill.customer, style = type.titleMedium)
                Text(listOf(bill.state, bill.cashier).filter { it.isNotBlank() }.joinToString(" · "), style = type.bodyMedium, color = c.onHeroMuted)
                if (reason.isNotBlank()) Text(reason, style = type.bodyMedium, color = c.onHeroMuted)
            }
            Heading(if (bill.items == "1") "1 item" else "${bill.items} items")
        }
        itemsIndexed(bill.lines) { i, line -> Piece(i == 0, i == bill.lines.lastIndex) { BillLine(line) } }
        if (bill.summary.isNotEmpty()) item {
            Spacer(Modifier.height(16.dp))
            Piece(first = true, last = true) { Amounts(bill) }
        }
    }
}

@Composable
internal fun Amounts(bill: CounterBill) {
    for (row in bill.summary) {
        if (row.label == "Total") HorizontalDivider(Modifier.padding(vertical = 8.dp), color = colours.border)
        AmountRow(row.label, row.amount, strong = row.label == "Total")
    }
}

/** Asks the shop PC for the bill's PDF, then opens WhatsApp with it; the owner presses send there. */
@Composable
internal fun SendBill(model: LinkModel, key: String) {
    val c = colours
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember(key) { mutableStateOf(false) }
    var problem by remember(key) { mutableStateOf("") }
    var choose by remember(key) { mutableStateOf(false) }
    val send: (WhatsApp?) -> Unit = { app ->
        busy = true
        problem = ""
        scope.launch {
            problem = when (val bill = model.ask { share(key) }) {
                is Answer.Here -> {
                    val file = withContext(Dispatchers.IO) { runCatching { BillFile.save(context.cacheDir, bill.value) }.getOrNull() }
                    model.sending()
                    if (file != null && openBill(context, bill.value, file, app)) "" else "Couldn’t open WhatsApp"
                }
                Answer.Gone -> "Bill no longer available"
                Answer.Failed -> "Couldn’t get the bill"
            }
            busy = false
        }
    }
    Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        if (problem.isNotEmpty()) Text(problem, color = c.danger, textAlign = TextAlign.Center,
            modifier = Modifier.padding(bottom = 8.dp).semantics { liveRegion = LiveRegionMode.Polite })
        ActionButton(
            {
                val apps = installed(context)
                if (apps.size > 1) choose = true else send(apps.firstOrNull())
            },
            c.send, c.onColour, Modifier.fillMaxWidth().semantics { contentDescription = "Send on WhatsApp" }, icon = R.drawable.ic_send, enabled = !busy,
        ) { Text(if (busy) "Getting bill…" else "WhatsApp") }
    }
    if (choose) SendWith({ choose = false }) { choose = false; send(it) }
}

/** Both WhatsApp and WhatsApp Business are on the phone: which one to send with. */
@Composable
internal fun SendWith(close: () -> Unit, send: (WhatsApp) -> Unit) {
    val c = colours
    AlertDialog(
        onDismissRequest = close,
        containerColor = c.surfaceRaised,
        title = { Text("Send with") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                for (app in WhatsApp.entries) {
                    ActionButton({ send(app) }, c.accentSoft, c.accent, Modifier.fillMaxWidth(), height = 56.dp) { Text(app.label, textAlign = TextAlign.Center) }
                }
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("Cancel") } },
    )
}

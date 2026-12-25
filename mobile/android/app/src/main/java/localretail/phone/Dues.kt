package localretail.phone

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
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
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
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import localretail.core.DueBill
import localretail.core.DueRow
import localretail.core.DuesPage
import localretail.core.OwesSheet
import localretail.phone.ui.ActionButton
import localretail.phone.ui.Figures
import localretail.phone.ui.Hero
import localretail.phone.ui.IconTile
import localretail.phone.ui.Loading
import localretail.phone.ui.Message
import localretail.phone.ui.Monogram
import localretail.phone.ui.PageTitle
import localretail.phone.ui.Piece
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

@Stable
internal class DuesState {
    var page by mutableStateOf<DuesPage?>(null)
    var loading by mutableStateOf(false)
    var failed by mutableStateOf(false)
    var refresh by mutableIntStateOf(0)
    /** What the page answers, so coming back to the list does not ask again. */
    var answers: List<Any>? = null
    val list = LazyListState()

    /** The customer that is open. */
    var open by mutableStateOf<String?>(null)
    var sheet by mutableStateOf<Answer<OwesSheet>?>(null)
    var reload by mutableIntStateOf(0)
    /** One of their unpaid bills. */
    var bill by mutableStateOf<Opened?>(null)

    val customer get() = (sheet as? Answer.Here)?.value?.takeIf { it.row.key == open }
    val row get() = customer?.row ?: page?.rows?.find { it.key == open }

    fun show(key: String?) {
        if (key != open) sheet = null
        bill = null
        open = key
    }

    fun home() {
        if (open == null) refresh++
        show(null)
    }

    /** Something was paid or recorded: both are read again where they stand. */
    fun changed() {
        refresh++
        reload++
    }
}

@Composable
internal fun DuesScreen(model: LinkModel, supported: Boolean, s: DuesState, saved: Int, asking: Boolean) {
    if (!supported) {
        Column(Modifier.fillMaxSize()) {
            PageTitle("Dues", back = R.drawable.ic_arrow_left)
            Message(R.drawable.ic_monitor, "Update the shop PC")
        }
        return
    }
    // "Reminder sent?" is over the page: only an answer closes it.
    BackHandler(enabled = s.open != null && !asking) { if (s.bill != null) s.bill = null else s.show(null) }
    AnimatedContent(
        s.open to s.bill,
        transitionSpec = {
            val deeper = listOfNotNull(targetState.first, targetState.second).size > listOfNotNull(initialState.first, initialState.second).size
            val from = if (deeper) 1 else -1
            (slideInHorizontally(tween(240)) { it / 6 * from } + fadeIn(tween(200))) togetherWith
                (slideOutHorizontally(tween(240)) { -it / 6 * from } + fadeOut(tween(100)))
        },
        label = "dues",
    ) { (open, bill) ->
        when {
            bill != null -> OpenBill(model, bill) { s.bill = null }
            open != null -> Customer(model, s, open)
            else -> WhoOwes(model, s, saved)
        }
    }
}

/**
 * Who owes, from the first and down to at least `shown` customers, a page of the shop PC's at a
 * time. Always from the first: someone who pays meanwhile moves the pages along, and the next
 * page alone would miss a customer.
 */
internal suspend fun duesDownTo(shown: Int, read: suspend (UInt) -> DuesPage): DuesPage {
    var page = read(0u)
    while (page.rows.size < minOf(shown.toLong(), page.count)) {
        val next = read(page.rows.size.toUInt())
        val seen = page.rows.map { it.key }.toSet()
        val more = next.rows.filter { it.key !in seen }
        if (more.isEmpty()) break
        page = DuesPage(next.total, next.count, page.rows + more)
    }
    return page
}

private fun customers(n: Long) = if (n == 1L) "1 customer" else "$n customers"

private fun reminded(r: DueRow) = "Reminded " + if (r.reminded == "Today") "today" else r.reminded

/** Everyone who owes, the longest unpaid first. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WhoOwes(model: LinkModel, s: DuesState, saved: Int) {
    val question = listOf(s.refresh, saved)
    LaunchedEffect(question) {
        if (s.answers == question && s.page != null) return@LaunchedEffect
        s.loading = true
        // As far down as it was: a reminder to the 60th customer comes back to the 60th.
        val shown = s.page?.rows?.size ?: 0
        val answer = model.ask { duesDownTo(shown) { dues(it) } }
        s.loading = false
        s.failed = answer !is Answer.Here
        if (answer is Answer.Here) {
            s.page = answer.value
            s.answers = question
        }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Dues" }) {
        PageTitle("Dues", back = R.drawable.ic_arrow_left)
        PullToRefreshBox(s.loading && s.page != null, onRefresh = { s.refresh++ }, modifier = Modifier.fillMaxSize()) {
            LazyColumn(Modifier.fillMaxSize(), state = s.list, contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
                val page = s.page
                when {
                    page == null && s.failed && !s.loading -> item { Message(R.drawable.ic_unplug, "Couldn’t load dues", "Retry") { s.refresh++ } }
                    page == null -> item { Loading() }
                    page.rows.isEmpty() -> item { Message(R.drawable.ic_check, "Nothing to come") }
                    else -> {
                        item(key = "total") {
                            Hero(Modifier.padding(bottom = 16.dp).semantics(mergeDescendants = true) {}) {
                                Text(page.total, style = MaterialTheme.typography.displaySmall.merge(Figures))
                                Text(customers(page.count), style = MaterialTheme.typography.bodyLarge, color = colours.onHeroMuted)
                            }
                        }
                        itemsIndexed(page.rows, key = { _, r -> r.key }) { i, r ->
                            OwingPiece(r, i == 0, i == page.rows.lastIndex) { s.show(r.key) }
                        }
                        if (page.rows.size < page.count) item(key = "more") {
                            val shown = page.rows.size
                            More(shown) {
                                val next = model.ask { duesDownTo(shown + 1) { dues(it) } }
                                if (next is Answer.Here && s.page === page) s.page = next.value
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
private fun OwingPiece(r: DueRow, first: Boolean, last: Boolean, open: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    Piece(first, last, onClick = open) {
        SideBySide({ modifier ->
            Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Monogram(r.name, 44.dp)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(r.name, style = type.titleMedium)
                    if (r.reminded.isNotEmpty()) Text(reminded(r), style = type.bodySmall.merge(Figures), color = c.textSecondary)
                }
            }
        }) {
            Column(horizontalAlignment = if (LocalDensity.current.fontScale > 1.3f) Alignment.Start else Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(r.amount, style = type.titleMedium.merge(Figures))
                if (r.late) StatusLabel(null, r.since, c.warningSoft, c.warning) else StatusLabel(null, r.since, c.surfaceSunken, c.textSecondary)
            }
        }
    }
}

@Composable
private fun Customer(model: LinkModel, s: DuesState, key: String) {
    val type = MaterialTheme.typography
    val c = colours
    LaunchedEffect(key, s.reload) {
        val answer = model.ask { owes(key) }
        if (s.open != key) return@LaunchedEffect
        s.sheet = answer
        // The list still has what was owed before: it is read again.
        val listed = s.page?.rows?.find { it.key == key }
        if (answer == Answer.Gone || (answer is Answer.Here && listed != null && listed != answer.value.row)) s.refresh++
    }
    val row = s.row
    Column(Modifier.fillMaxSize().semantics { paneTitle = row?.name ?: "Customer" }) {
        PageTitle(row?.name ?: "Customer", { s.show(null) }, R.drawable.ic_arrow_left)
        val now = s.customer
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            when (s.sheet) {
                Answer.Gone -> item { Message(R.drawable.ic_check, "All paid", "Back") { s.show(null) } }
                Answer.Failed -> item { Message(R.drawable.ic_unplug, "Couldn’t load it", "Retry") { s.sheet = null; s.reload++ } }
                else -> {
                    if (row != null) item {
                        Hero {
                            Text(row.amount, style = type.displaySmall.merge(Figures))
                            Text(row.since, style = type.bodyLarge.merge(Figures), color = c.onHeroMuted)
                            if (row.reminded.isNotEmpty()) StatusLabel(R.drawable.ic_check, reminded(row), c.heroSoft, c.onColour, Modifier.padding(top = 8.dp))
                        }
                    }
                    if (now == null) item { Column(Modifier.padding(top = 16.dp)) { Loading(3) } }
                    else {
                        item { Heading("Left to pay") }
                        itemsIndexed(now.bills) { i, b ->
                            UnpaidPiece(b, i == 0, i == now.bills.lastIndex, if (b.key.isEmpty()) null else ({ s.bill = Opened(b.key, b.title) }))
                        }
                    }
                }
            }
        }
        if (now != null) Column(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp), horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (now.canMessage) Remind(model, s, now)
            else StatusLabel(R.drawable.ic_smartphone, now.whyNot, c.surface, c.textSecondary, Modifier.padding(vertical = 12.dp))
        }
    }
}

@Composable
private fun UnpaidPiece(b: DueBill, first: Boolean, last: Boolean, open: (() -> Unit)?) {
    val c = colours
    val type = MaterialTheme.typography
    Piece(first, last, onClick = open) {
        SideBySide({ modifier ->
            Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                IconTile(if (open == null) R.drawable.ic_hand_coins else R.drawable.ic_receipt, c.warningSoft, c.warning, size = 44.dp)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(b.title, style = type.titleMedium.merge(Figures))
                    Text(b.day, style = type.bodySmall.merge(Figures), color = c.textSecondary)
                }
            }
        }) {
            Column(horizontalAlignment = if (LocalDensity.current.fontScale > 1.3f) Alignment.Start else Alignment.End, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(b.left, style = type.titleMedium.merge(Figures))
                if (b.total.isNotEmpty()) Text("of ${b.total}", style = type.bodySmall.merge(Figures), color = c.textSecondary)
            }
        }
    }
}

/**
 * Asks the shop PC for the words and the number, then opens the customer's chat; the owner
 * presses send there. Whether it went is asked on the way back ([LinkModel.asking]).
 */
@Composable
private fun Remind(model: LinkModel, s: DuesState, customer: OwesSheet) {
    val c = colours
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val key = customer.row.key
    var busy by remember(key) { mutableStateOf(false) }
    var problem by remember(key) { mutableStateOf("") }
    var again by remember(key) { mutableStateOf(false) }
    var choose by remember(key) { mutableStateOf(false) }
    val send: (WhatsApp) -> Unit = { app ->
        busy = true
        problem = ""
        scope.launch {
            when (val r = model.ask { reminder(key) }) {
                is Answer.Here -> {
                    model.sending()
                    if (openChat(context, r.value, app)) model.reminding(key) else problem = "Couldn’t open WhatsApp"
                }
                // Paid, or asked for no messages, a moment ago: the page says which.
                Answer.Gone -> s.changed()
                Answer.Failed -> problem = "Couldn’t get the message"
            }
            busy = false
        }
    }
    val start = {
        val apps = installed(context)
        when (apps.size) {
            0 -> problem = "WhatsApp isn’t on this phone"
            1 -> send(apps[0])
            else -> choose = true
        }
    }
    if (problem.isNotEmpty()) Text(problem, color = c.danger, textAlign = TextAlign.Center,
        modifier = Modifier.padding(bottom = 8.dp).semantics { liveRegion = LiveRegionMode.Polite })
    ActionButton(
        { if (customer.remindedToday) again = true else start() },
        c.send, c.onColour, Modifier.fillMaxWidth().semantics { contentDescription = "Remind on WhatsApp" }, icon = R.drawable.ic_send, enabled = !busy,
    ) { Text(if (busy) "Opening…" else "WhatsApp") }
    if (again) AlertDialog(
        onDismissRequest = { again = false },
        containerColor = c.surfaceRaised,
        title = { Text("Reminded today") },
        confirmButton = { TextButton(onClick = { again = false; start() }) { Text("Send again") } },
        dismissButton = { TextButton(onClick = { again = false }) { Text("Cancel") } },
    )
    if (choose) SendWith({ choose = false }) { choose = false; send(it) }
}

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
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import localretail.core.Garment
import localretail.core.OrderJob
import localretail.core.OrderList
import localretail.core.OrderRow
import localretail.core.OrderSheet
import localretail.core.StitchingPage
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.Figures
import localretail.phone.ui.Hero
import localretail.phone.ui.Loading
import localretail.phone.ui.Message
import localretail.phone.ui.Monogram
import localretail.phone.ui.PageTitle
import localretail.phone.ui.Piece
import localretail.phone.ui.Pill
import localretail.phone.ui.SearchBox
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

@Stable
internal class TailoringState {
    var list by mutableStateOf(OrderList.TO_STITCH)
    var search by mutableStateOf("")
    var searching by mutableStateOf(false)
    var page by mutableStateOf<StitchingPage?>(null)
    var loading by mutableStateOf(false)
    var failed by mutableStateOf(false)
    var refresh by mutableIntStateOf(0)
    var answers: List<Any>? = null
    var rows = LazyListState()

    /** The order that is open. */
    var open by mutableStateOf<String?>(null)
    var sheet by mutableStateOf<Answer<OrderSheet>?>(null)
    var reload by mutableIntStateOf(0)

    /** The garments and what is measured for each. */
    var garments by mutableStateOf(false)

    fun show(next: OrderList) {
        if (next == list) return
        list = next
        page = null
        rows = LazyListState()
    }

    fun show(key: String?) {
        if (key != open) sheet = null
        open = key
    }

    fun closeSearch() {
        searching = false
        search = ""
    }

    fun home() {
        if (open == null && !garments && !searching) refresh++
        show(null)
        garments = false
        closeSearch()
    }

    /** Something was saved: what is on screen is read again. */
    fun changed() {
        refresh++
        reload++
    }
}

/** What fills the Tailoring place, the deeper pages later. */
private sealed interface Place {
    val depth: Int

    data object Orders : Place { override val depth = 0 }
    data class Order(val key: String) : Place { override val depth = 1 }
    data object Garments : Place { override val depth = 1 }
    data class Measure(val m: Measuring, val step: Measuring.Step) : Place { override val depth = 2 + step.ordinal }
    data class Points(val draft: GarmentDraft) : Place { override val depth = 9 }
}

@Composable
internal fun TailoringScreen(model: LinkModel, supported: Boolean, s: TailoringState) {
    if (!supported) {
        Column(Modifier.fillMaxSize()) {
            PageTitle("Tailoring", back = R.drawable.ic_arrow_left)
            Message(R.drawable.ic_monitor, "Update the shop PC")
        }
        return
    }
    val drafts = model.drafts
    val points = drafts.points
    val measure = drafts.measure
    val open = s.open
    val place = when {
        points != null -> Place.Points(points)
        measure != null -> Place.Measure(measure, measure.step)
        s.garments -> Place.Garments
        open != null -> Place.Order(open)
        else -> Place.Orders
    }
    BackHandler(enabled = place is Place.Order || place == Place.Garments || (place == Place.Orders && s.searching)) {
        when (place) {
            is Place.Order -> s.show(null)
            Place.Garments -> s.garments = false
            else -> s.closeSearch()
        }
    }
    AnimatedContent(
        place,
        transitionSpec = {
            val from = if (targetState.depth > initialState.depth) 1 else -1
            (slideInHorizontally(tween(240)) { it / 6 * from } + fadeIn(tween(200))) togetherWith
                (slideOutHorizontally(tween(240)) { -it / 6 * from } + fadeOut(tween(100)))
        },
        label = "tailoring",
    ) { now ->
        when (now) {
            Place.Orders -> Orders(model, s)
            is Place.Order -> OpenOrder(model, s, now.key)
            Place.Garments -> Garments(model, s)
            is Place.Measure -> MeasurePage(model, now.m, now.step, s::changed)
            is Place.Points -> PointsPage(model, now.draft, s::changed)
        }
    }
}

private fun label(list: OrderList) = when (list) {
    OrderList.TO_STITCH -> "To stitch"
    OrderList.READY -> "Ready"
    OrderList.MONEY_LEFT -> "Money left"
    OrderList.ALL -> "All"
}

private fun StitchingPage.waiting(list: OrderList): Long = when (list) {
    OrderList.TO_STITCH -> toStitch
    OrderList.READY -> ready
    OrderList.MONEY_LEFT -> moneyLeft
    OrderList.ALL -> 0
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Orders(model: LinkModel, s: TailoringState) {
    val c = colours
    val question = listOf(s.list, s.search, s.refresh)
    LaunchedEffect(question) {
        if (s.answers == question && s.page != null) return@LaunchedEffect
        s.loading = true
        val (list, search) = s.list to s.search
        val answer = model.ask { stitching(list, search, (s.page?.rows?.size ?: 0).toUInt()) }
        s.loading = false
        s.failed = answer !is Answer.Here
        if (answer is Answer.Here) {
            s.page = answer.value
            s.answers = question
        }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Tailoring" }) {
        if (s.searching) {
            var words by remember { mutableStateOf(s.search) }
            LaunchedEffect(words) {
                delay(350)
                val text = words.trim()
                if (text != s.search && (text.isEmpty() || text.length > 1)) { s.search = text; s.page = null }
            }
            Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                ActionIcon(s::closeSearch, R.drawable.ic_arrow_left, "Back", c.surface, c.textPrimary)
                val box = remember { FocusRequester() }
                LaunchedEffect(Unit) { if (words.isEmpty()) box.requestFocus() }
                SearchBox(words, "Customer or order", R.drawable.ic_search, R.drawable.ic_x, Modifier.focusRequester(box)) { words = it }
            }
        } else {
            PageTitle("Tailoring", back = R.drawable.ic_arrow_left) {
                ActionIcon({ s.searching = true }, R.drawable.ic_search, "Search", c.surface, c.textPrimary)
            }
            LazyRow(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(OrderList.entries) { list ->
                    val waiting = s.page?.waiting(list) ?: 0
                    Pill(if (waiting > 0) "${label(list)} $waiting" else label(list), s.list == list) { s.show(list) }
                }
            }
        }
        PullToRefreshBox(s.loading && s.page != null, onRefresh = { s.refresh++ }, modifier = Modifier.weight(1f).fillMaxWidth()) {
            LazyColumn(Modifier.fillMaxSize(), state = s.rows, contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 16.dp)) {
                val page = s.page
                when {
                    page == null && s.failed && !s.loading -> item { Message(R.drawable.ic_unplug, "Couldn’t load orders", "Retry") { s.refresh++ } }
                    page == null -> item { Loading() }
                    page.rows.isEmpty() -> item {
                        Message(if (s.search.isNotEmpty()) R.drawable.ic_search else R.drawable.ic_check, if (s.search.isNotEmpty()) "Nothing found" else "No orders")
                    }
                    else -> {
                        itemsIndexed(page.rows, key = { _, r -> r.key }) { i, r -> OrderPiece(r, i == 0, i == page.rows.lastIndex) { s.show(r.key) } }
                        if (page.rows.size < page.count) item(key = "more") {
                            val shown = page.rows.size
                            More(shown) {
                                val (list, search) = s.list to s.search
                                val next = model.ask { stitching(list, search, (shown + 1).toUInt()) }
                                if (next is Answer.Here && s.page === page) s.page = next.value
                                next is Answer.Here
                            }
                        }
                    }
                }
            }
        }
        if (!s.searching) FlowRow(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            // Side by side, or one over the other at the largest text.
            ActionButton({ s.garments = true }, c.accentSoft, c.accent, Modifier.weight(1f), icon = R.drawable.ic_shirt) { Text("Garments", softWrap = false) }
            ActionButton({ model.drafts.measure = Measuring() }, c.accent, c.onAccent, Modifier.weight(1f), icon = R.drawable.ic_ruler) { Text("Measure", softWrap = false) }
        }
    }
}

/** When it is due, or where it is, in the colour of the answer. */
@Composable
private fun When(r: OrderRow) {
    val c = colours
    val (fill, ink) = when (r.tone) {
        "late" -> c.dangerSoft to c.danger
        "soon" -> c.warningSoft to c.warning
        "good" -> c.successSoft to c.success
        else -> c.surfaceSunken to c.textSecondary
    }
    StatusLabel(null, r.day, fill, ink)
}

@Composable
private fun OrderPiece(r: OrderRow, first: Boolean, last: Boolean, open: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    Piece(first, last, onClick = open) {
        SideBySide({ modifier ->
            Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Monogram(r.customer, 44.dp)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(r.customer, style = type.titleMedium)
                    Text(r.garments, style = type.bodySmall.merge(Figures), color = c.textSecondary)
                }
            }
        }) {
            Column(horizontalAlignment = if (LocalDensity.current.fontScale > 1.3f) Alignment.Start else Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(r.left, style = type.titleMedium.merge(Figures), color = if (r.left == "Paid") c.success else c.textPrimary)
                When(r)
            }
        }
    }
}

@Composable
private fun OpenOrder(model: LinkModel, s: TailoringState, key: String) {
    val c = colours
    val type = MaterialTheme.typography
    LaunchedEffect(key, s.reload) {
        val answer = model.ask { order(key) }
        if (s.open == key) s.sheet = answer
    }
    val now = (s.sheet as? Answer.Here)?.value
    val row = now?.row ?: s.page?.rows?.find { it.key == key }
    Column(Modifier.fillMaxSize().semantics { paneTitle = row?.customer ?: "Order" }) {
        PageTitle(row?.customer ?: "Order", { s.show(null) }, R.drawable.ic_arrow_left)
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            when (s.sheet) {
                Answer.Gone -> item { Message(R.drawable.ic_scissors, "No longer available", "Back") { s.show(null) } }
                Answer.Failed -> item { Message(R.drawable.ic_unplug, "Couldn’t load it", "Retry") { s.sheet = null; s.reload++ } }
                else -> {
                    if (row != null) item {
                        Hero {
                            Text(row.left, style = type.displaySmall.merge(Figures))
                            if (row.left.startsWith("₹")) Text("Left to pay", style = type.bodyLarge, color = c.onHeroMuted)
                            StatusLabel(null, listOf(row.number, row.state).joinToString(" · "), c.heroSoft, c.onColour, Modifier.padding(top = 8.dp))
                        }
                    }
                    if (now == null) item { Column(Modifier.padding(top = 16.dp)) { Loading(3) } }
                    else {
                        itemsIndexed(now.jobs) { _, j ->
                            Heading(j.title)
                            JobPiece(j) { model.drafts.measure = Measuring(now, j) }
                        }
                        if (now.dates.isNotEmpty()) item {
                            Heading("Dates")
                            Piece(first = true, last = true) { for (d in now.dates) AmountRow(d.label, d.amount) }
                        }
                        if (now.money.isNotEmpty()) item {
                            Heading("Money")
                            Piece(first = true, last = true) { for (m in now.money) AmountRow(m.label, m.amount, strong = m.label == "Left to pay") }
                        }
                        if (now.notes.isNotBlank()) item {
                            Heading("Notes")
                            Piece(first = true, last = true) { Text(now.notes, style = type.bodyLarge) }
                        }
                    }
                }
            }
        }
        if (now != null && now.bill.isNotEmpty()) SendBill(model, now.bill)
    }
}

/** A garment on an order: what was measured, and a way to correct it. */
@Composable
private fun JobPiece(j: OrderJob, change: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    Piece(first = true, last = true) {
        if (j.detail.isNotBlank()) Text(j.detail, style = type.bodyMedium, color = c.textSecondary, modifier = Modifier.padding(bottom = 8.dp))
        for (m in j.measured) AmountRow(m.point, m.value)
        if (j.canMeasure) ActionButton(
            change, c.accentSoft, c.accent, Modifier.fillMaxWidth().padding(top = if (j.measured.isEmpty()) 0.dp else 12.dp),
            icon = R.drawable.ic_ruler, height = 48.dp,
        ) { Text(if (j.measured.isEmpty()) "Measure" else "Change") }
    }
}

/** Everything he stitches; one opens what is measured for it. */
@Composable
private fun Garments(model: LinkModel, s: TailoringState) {
    val c = colours
    val type = MaterialTheme.typography
    var answer by remember { mutableStateOf<Answer<List<Garment>>?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(retry, s.reload) { answer = model.ask { garments("") } }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Garments" }) {
        PageTitle("Garments", { s.garments = false }, R.drawable.ic_arrow_left)
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            when (val a = answer) {
                null -> item { Loading() }
                is Answer.Here -> itemsIndexed(a.value, key = { _, g -> g.key }) { i, g ->
                    Piece(i == 0, i == a.value.lastIndex, onClick = { model.drafts.points = GarmentDraft(g, a.value.size > 1) }) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Monogram(g.name, 44.dp)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(g.name, style = type.titleMedium)
                                Text(g.points.joinToString(", ").ifEmpty { "Nothing to measure" }, style = type.bodySmall, color = c.textSecondary, maxLines = 2)
                            }
                        }
                    }
                }
                else -> item { Message(R.drawable.ic_unplug, "Couldn’t load garments", "Retry") { answer = null; retry++ } }
            }
        }
        ActionButton(
            { model.drafts.points = GarmentDraft(null, false) }, c.accentSoft, c.accent,
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp), icon = R.drawable.ic_plus,
        ) { Text("New garment") }
    }
}

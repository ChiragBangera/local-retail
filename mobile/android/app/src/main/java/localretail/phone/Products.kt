package localretail.phone

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import localretail.core.Choice
import localretail.core.Choices
import localretail.core.Facet
import localretail.core.Pick
import localretail.core.ProductRow
import localretail.core.ProductSheet
import localretail.core.ProductsPage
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

private val ANY = Pick("", "", "", "")

@Stable
internal class ProductsState {
    var pick by mutableStateOf(ANY)
    /** The first page lists brands or items. */
    var by by mutableStateOf(Facet.ITEM)
    /** The shop's own words for brand, item and sub-item. */
    var names by mutableStateOf(listOf("Brand", "Item", "Sub-item"))
    var choices by mutableStateOf<List<Choice>?>(null)
    var kinds by mutableStateOf(emptyList<Choice>())
    var page by mutableStateOf<ProductsPage?>(null)
    var loading by mutableStateOf(false)
    var failed by mutableStateOf(false)
    var refresh by mutableIntStateOf(0)
    var open by mutableStateOf<ProductRow?>(null)
    var words by mutableStateOf("")
    var answers: List<Any>? = null
    val grid = LazyGridState()
    var list = LazyListState()

    val browsing get() = pick == ANY

    fun choose(next: Pick) {
        if (next == pick) return
        pick = next
        page = null
        list = LazyListState()
        if (next.item.isEmpty()) kinds = emptyList()
    }

    fun home() {
        if (browsing && open == null) refresh++
        open = null
        words = ""
        choose(ANY)
    }
}

private fun Pick.with(by: Facet, value: String): Pick = when (by) {
    Facet.BRAND -> copy(brand = value)
    // A sub-item belongs to its item.
    Facet.ITEM -> copy(item = value, subItem = "")
    Facet.SUB_ITEM -> copy(subItem = value)
}

private fun Pick.value(by: Facet): String = when (by) {
    Facet.BRAND -> brand
    Facet.ITEM -> item
    Facet.SUB_ITEM -> subItem
}

@Composable
internal fun ProductsScreen(model: LinkModel, supported: Boolean, s: ProductsState) {
    if (!supported) {
        Column(Modifier.fillMaxSize()) {
            PageTitle("Products", back = R.drawable.ic_arrow_left)
            Message(R.drawable.ic_monitor, "Update the shop PC")
        }
        return
    }
    BackHandler(enabled = s.open != null || !s.browsing || s.words.isNotEmpty()) {
        if (s.open != null) s.open = null
        else {
            s.words = ""
            s.choose(ANY)
        }
    }
    AnimatedContent(
        s.open,
        transitionSpec = {
            val from = if (targetState != null) 1 else -1
            (slideInHorizontally(tween(240)) { it / 6 * from } + fadeIn(tween(200))) togetherWith
                (slideOutHorizontally(tween(240)) { -it / 6 * from } + fadeOut(tween(100)))
        },
        label = "products",
    ) { open -> if (open != null) OpenProduct(model, open) { s.open = null } else Shelf(model, s) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Shelf(model: LinkModel, s: ProductsState) {
    var sheet by remember { mutableStateOf<Facet?>(null) }
    LaunchedEffect(s.words) {
        val text = s.words.trim()
        if (text.length == 1) return@LaunchedEffect
        delay(if (text.isEmpty()) 0 else 350)
        s.choose(s.pick.copy(search = text))
    }
    val question = if (s.browsing) listOf(s.by, s.refresh) else listOf(s.pick, s.refresh)
    LaunchedEffect(question) {
        if (s.answers == question) return@LaunchedEffect
        s.loading = true
        val ok = if (s.browsing) {
            val a = model.ask { choices(s.by, ANY) }
            if (a is Answer.Here) { s.names = a.value.names; s.choices = a.value.choices }
            a is Answer.Here
        } else {
            val a = model.ask { products(s.pick, 0u) }
            if (a is Answer.Here) s.page = a.value
            a is Answer.Here
        }
        s.loading = false
        s.failed = !ok
        if (ok) s.answers = question
    }
    LaunchedEffect(s.pick.item, s.pick.brand) {
        s.kinds = emptyList()
        if (s.pick.item.isNotEmpty()) {
            val a = model.ask { choices(Facet.SUB_ITEM, s.pick.copy(search = "")) }
            if (a is Answer.Here) s.kinds = a.value.choices
        }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = "Products" }) {
        PageTitle("Products", if (s.browsing) null else ({ s.words = ""; s.choose(ANY) }), R.drawable.ic_arrow_left)
        SearchBox(s.words, "Name or code", R.drawable.ic_search, R.drawable.ic_x, Modifier.padding(horizontal = 16.dp)) { s.words = it }
        if (s.browsing) {
            Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (by in listOf(Facet.ITEM, Facet.BRAND)) {
                    Pill(s.names[by.ordinal], s.by == by) {
                        if (s.by != by) { s.by = by; s.choices = null }
                    }
                }
            }
        } else {
            LazyRow(contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (by in listOf(Facet.ITEM, Facet.BRAND)) item {
                    val value = s.pick.value(by)
                    Pill(value.ifEmpty { s.names[by.ordinal] }, value.isNotEmpty(), icon = R.drawable.ic_chevron_down) { sheet = by }
                }
            }
            if (s.kinds.isNotEmpty()) {
                LazyRow(Modifier.padding(bottom = 12.dp), contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item { Pill("All", s.pick.subItem.isEmpty()) { s.choose(s.pick.copy(subItem = "")) } }
                    items(s.kinds) { k -> Pill(k.name, s.pick.subItem == k.name) { s.choose(s.pick.copy(subItem = k.name)) } }
                }
            }
        }
        PullToRefreshBox(s.loading && (if (s.browsing) s.choices != null else s.page != null), onRefresh = { s.refresh++ }, modifier = Modifier.fillMaxSize()) {
            if (s.browsing) Tiles(s) else Rows(model, s)
        }
    }
    sheet?.let { by -> ChoiceSheet(model, s, by) { sheet = null } }
}

@Composable
private fun Tiles(s: ProductsState) {
    val c = colours
    val type = MaterialTheme.typography
    val scale = LocalDensity.current.fontScale.coerceAtLeast(1f)
    LazyVerticalGrid(
        GridCells.Adaptive(150.dp * scale), Modifier.fillMaxSize(), state = s.grid,
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        val choices = s.choices
        when {
            choices == null && s.failed && !s.loading -> item(span = { GridItemSpan(maxLineSpan) }) { Message(R.drawable.ic_unplug, "Couldn’t load products", "Retry") { s.refresh++ } }
            choices == null -> item(span = { GridItemSpan(maxLineSpan) }) { Loading() }
            choices.isEmpty() -> item(span = { GridItemSpan(maxLineSpan) }) { Message(R.drawable.ic_shirt, "No products") }
            else -> items(choices, key = { it.name }) { choice ->
                Column(
                    Modifier.fillMaxWidth().clip(MaterialTheme.shapes.large).background(c.surface)
                        .clickable(role = Role.Button) { s.choose(ANY.with(s.by, choice.name)) }.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Monogram(choice.name, 52.dp)
                    Column {
                        Text(choice.name, style = type.titleMedium, minLines = 1, maxLines = 2)
                        Text(count(choice.count), style = type.bodyMedium.merge(Figures), color = c.textSecondary)
                    }
                }
            }
        }
    }
}

private fun count(n: Long) = if (n == 1L) "1 product" else "$n products"

@Composable
private fun Rows(model: LinkModel, s: ProductsState) {
    val c = colours
    val type = MaterialTheme.typography
    LazyColumn(Modifier.fillMaxSize(), state = s.list, contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
        val page = s.page
        when {
            page == null && s.failed && !s.loading -> item { Message(R.drawable.ic_unplug, "Couldn’t load products", "Retry") { s.refresh++ } }
            page == null -> item { Loading() }
            page.products.isEmpty() -> item { Message(R.drawable.ic_search, "Nothing found") }
            else -> {
                item(key = "count") { Heading(count(page.count)) }
                itemsIndexed(page.products, key = { _, p -> p.key }) { i, p ->
                    Piece(i == 0, i == page.products.lastIndex, onClick = { s.open = p }) {
                        SideBySide({ modifier ->
                            Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Monogram(p.brand.ifBlank { p.name }, 44.dp)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(p.name, style = type.titleMedium)
                                    if (p.brand.isNotBlank()) Text(p.brand, style = type.bodySmall, color = c.textSecondary)
                                    Text(p.price, style = type.bodyMedium.merge(Figures))
                                }
                            }
                        }) { Left(p.stock, p.noneLeft) }
                    }
                }
                if (page.products.size < page.count) item(key = "more") {
                    val shown = page.products.size
                    More(shown) {
                        val pick = s.pick
                        val next = model.ask { products(pick, shown.toUInt()) }
                        if (next is Answer.Here && s.pick == pick && s.page?.products?.size == shown) {
                            // A product added meanwhile may move the pages along by one.
                            val seen = page.products.map { it.key }.toSet()
                            val rows = next.value.products.filter { it.key !in seen }
                            s.page = ProductsPage(page.products + rows, if (rows.isEmpty()) shown.toLong() else next.value.count)
                        }
                        next is Answer.Here
                    }
                }
            }
        }
    }
}

/** How many are left, in the colour of the answer. */
@Composable
private fun Left(stock: String, none: Boolean) {
    val c = colours
    if (none) StatusLabel(null, if (stock.startsWith("0")) "None left" else stock, c.dangerSoft, c.danger)
    else StatusLabel(null, stock, c.successSoft, c.success)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChoiceSheet(model: LinkModel, s: ProductsState, by: Facet, close: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    var answer by remember { mutableStateOf<Answer<Choices>?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(retry) {
        answer = null
        // Any sub-item goes with the item it belongs to, so it does not narrow the items.
        answer = model.ask { choices(by, if (by == Facet.ITEM) s.pick.copy(subItem = "") else s.pick) }
    }
    val now = s.pick.value(by)
    val pick: (String) -> Unit = { s.choose(s.pick.with(by, it)); close() }
    ModalBottomSheet(onDismissRequest = close, containerColor = c.canvas) {
        LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
            item { Text(s.names[by.ordinal], style = type.headlineSmall, modifier = Modifier.padding(start = 4.dp, bottom = 16.dp).semantics { heading() }) }
            when (val a = answer) {
                null -> item { Loading(4) }
                is Answer.Here -> {
                    val rows = a.value.choices
                    item { Option("All", "", now.isEmpty(), first = true, last = rows.isEmpty()) { pick("") } }
                    itemsIndexed(rows) { i, r -> Option(r.name, r.count.toString(), r.name == now, first = false, last = i == rows.lastIndex) { pick(r.name) } }
                }
                else -> item { Message(R.drawable.ic_unplug, "Couldn’t load the list", "Retry") { retry++ } }
            }
        }
    }
}

@Composable
private fun Option(name: String, count: String, chosen: Boolean, first: Boolean, last: Boolean, tap: () -> Unit) {
    val c = colours
    Piece(first, last, onClick = tap) {
        Row(Modifier.heightIn(min = 28.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, color = if (chosen) c.accent else c.textPrimary)
            if (count.isNotEmpty()) Text(count, style = MaterialTheme.typography.bodyMedium.merge(Figures), color = c.textSecondary)
            if (chosen) Icon(painterResource(R.drawable.ic_check), "Chosen", tint = c.accent)
        }
    }
}

@Composable
private fun OpenProduct(model: LinkModel, row: ProductRow, back: () -> Unit) {
    val c = colours
    val type = MaterialTheme.typography
    var answer by remember(row.key) { mutableStateOf<Answer<ProductSheet>?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(row.key, retry) {
        answer = null
        answer = model.ask { product(row.key) }
    }
    Column(Modifier.fillMaxSize().semantics { paneTitle = row.name }) {
        PageTitle(row.brand.ifBlank { "Product" }, back, R.drawable.ic_arrow_left)
        val a = answer
        val now = (a as? Answer.Here)?.value
        LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
            if (a == Answer.Gone) {
                item { Message(R.drawable.ic_shirt, "No longer available", "Back", back) }
                return@LazyColumn
            }
            if (a == Answer.Failed) {
                item { Message(R.drawable.ic_unplug, "Couldn’t load it", "Retry") { retry++ } }
                return@LazyColumn
            }
            val head = now?.row ?: row
            item {
                Hero {
                    Text(head.name, style = type.headlineSmall)
                    Text(head.price, style = type.titleLarge.merge(Figures))
                    Text(head.stock, style = type.bodyLarge.merge(Figures), color = c.onHeroMuted)
                }
            }
            if (now == null) {
                item { Column(Modifier.padding(top = 16.dp)) { Loading(4) } }
                return@LazyColumn
            }
            for ((colour, sizes) in now.sizes.groupBy { it.colour }) {
                item { Heading(colour.ifBlank { "Sizes" }) }
                itemsIndexed(sizes) { i, z ->
                    Piece(i == 0, i == sizes.lastIndex) {
                        Row(Modifier.semantics(mergeDescendants = true) {}, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Column(Modifier.weight(1f)) {
                                Text(z.size.ifBlank { "One size" }, style = type.titleMedium)
                                Text(if (z.older) "${z.price} · older price" else z.price, style = type.bodyMedium.merge(Figures), color = c.textSecondary)
                            }
                            Left(z.stock, z.noneLeft)
                        }
                    }
                }
            }
            if (now.details.isNotEmpty()) {
                item { Heading("Details") }
                item { Piece(first = true, last = true) { for (d in now.details) AmountRow(d.label, d.amount) } }
            }
        }
    }
}

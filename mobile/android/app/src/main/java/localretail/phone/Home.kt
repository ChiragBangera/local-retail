package localretail.phone

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import localretail.phone.ui.colours

internal enum class Tab(val label: String, val icon: Int) {
    Counter("Counter", R.drawable.ic_monitor),
    Bills("Bills", R.drawable.ic_receipt),
    Dues("Dues", R.drawable.ic_hand_coins),
    Tailoring("Tailoring", R.drawable.ic_scissors),
    Products("Products", R.drawable.ic_shirt),
}

/**
 * Where the owner is in the app and what is on screen. In memory only, never in Android's saved
 * state, and dropped when the app locks: it holds customers' names and sales.
 */
@Stable
internal class HomeState {
    var tab by mutableStateOf(Tab.Counter)
    val bills = BillsState()
    val products = ProductsState()
    val dues = DuesState()
    val tailoring = TailoringState()

    /** Bills saved at the counter since this opened, so today's list follows. */
    var saved by mutableIntStateOf(0)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun HomeScreen(model: LinkModel, state: LinkState, update: AppUpdate, home: HomeState, onAlerts: (AlertMode) -> Unit, onLeave: () -> Unit) {
    val bill = state.bill ?: return
    LaunchedEffect(bill.state) { if (bill.state == "Saved") home.saved++ }
    val locked = bill.state == "Locked"
    val asking by model.asking.collectAsStateWithLifecycle()
    BackHandler(enabled = !locked && home.tab != Tab.Counter && asking == null) { home.tab = Tab.Counter }
    // Unlocked again in the middle of measuring: straight back to it.
    LaunchedEffect(home) { if (model.drafts.measure != null || model.drafts.points != null) home.tab = Tab.Tailoring }
    // Back from WhatsApp, after a lock too: the customer the question is about is open under it.
    LaunchedEffect(asking, home, locked) {
        val key = asking
        if (key != null && !locked) {
            home.tab = Tab.Dues
            if (home.dues.open != key) home.dues.show(key)
        }
    }
    Column(Modifier.fillMaxSize().statusBarsPadding().imePadding()) {
        Box(Modifier.weight(1f)) {
            AnimatedContent(
                if (locked) Tab.Counter else home.tab,
                transitionSpec = { fadeIn(tween(180)) togetherWith fadeOut(tween(90)) },
                label = "tab",
            ) { tab ->
                when (tab) {
                    Tab.Counter -> LiveCounter(bill, state, update, model::updateApp, onAlerts, onLeave)
                    Tab.Bills -> BillsScreen(model, state.supportsBooks, home, bill.held)
                    Tab.Dues -> DuesScreen(model, state.supportsDues, home.dues, home.saved, asking != null)
                    Tab.Tailoring -> TailoringScreen(model, state.supportsStitching, home.tailoring)
                    Tab.Products -> ProductsScreen(model, state.supportsBooks, home.products)
                }
            }
        }
        AnimatedVisibility(!locked && !WindowInsets.isImeVisible) {
            BottomBar(home.tab) { tab ->
                // Tapping the open tab again goes back to its first page.
                if (tab == home.tab) when (tab) {
                    Tab.Counter -> Unit
                    Tab.Bills -> home.bills.home()
                    Tab.Dues -> home.dues.home()
                    Tab.Tailoring -> if (model.drafts.measure == null && model.drafts.points == null) home.tailoring.home()
                    Tab.Products -> home.products.home()
                }
                home.tab = tab
            }
        }
    }
    SentSheet(model, asking.takeIf { !locked }, home.dues)
}

/** "Reminder sent?": the app cannot see it, so the owner says. Only Sent is recorded. */
@Composable
private fun SentSheet(model: LinkModel, key: String?, dues: DuesState) {
    val scope = rememberCoroutineScope()
    var busy by remember(key) { mutableStateOf(false) }
    var problem by remember(key) { mutableStateOf("") }
    val name = dues.row?.takeIf { it.key == key }?.name.orEmpty()
    AskSheet(
        key?.let { Asking(it, R.drawable.ic_send, "Reminder sent?", name, "Not sent", "Sent", problem) },
        busy, MaterialTheme.typography.headlineMedium,
    ) { sent ->
        if (key == null) return@AskSheet
        if (!sent) model.answered()
        else {
            busy = true
            scope.launch {
                if (model.reminded(key)) {
                    model.answered()
                    dues.changed()
                } else problem = "Couldn’t save · Try again"
                busy = false
            }
        }
    }
    BackHandler(enabled = key != null) {}
}

/** The places' names at the phone's text size, or the largest at which the longest one fits. */
@Composable
private fun tabLabel(): TextStyle {
    val style = MaterialTheme.typography.labelMedium
    val measurer = rememberTextMeasurer()
    val screen = LocalWindowInfo.current.containerSize.width
    // The bar's own margins, the gaps between places, and a place's own.
    val around = with(LocalDensity.current) { (44.dp + 4.dp * (Tab.entries.size - 1)).toPx() + 4.dp.toPx() * Tab.entries.size }
    val room = (screen - around) / Tab.entries.size
    return remember(style, measurer, room) {
        val widest = Tab.entries.maxOf { measurer.measure(it.label, style, softWrap = false, maxLines = 1).size.width }
        val fits = (room / widest * 0.98f).coerceAtMost(1f)
        style.copy(fontSize = style.fontSize * fits, lineHeight = style.lineHeight * fits, letterSpacing = style.letterSpacing * fits)
    }
}

@Composable
private fun BottomBar(tab: Tab, onTab: (Tab) -> Unit) {
    val c = colours
    val label = tabLabel()
    Row(
        Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp)
            .background(c.surfaceRaised, RoundedCornerShape(32.dp)).padding(6.dp).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (t in Tab.entries) {
            val here = t == tab
            val fill by animateColorAsState(if (here) c.accentSoft else c.surfaceRaised, label = "tab")
            val ink by animateColorAsState(if (here) c.accent else c.textSecondary, label = "tab words")
            Column(
                Modifier.weight(1f).clip(RoundedCornerShape(26.dp)).background(fill)
                    .selectable(here, role = Role.Tab) { onTab(t) }.heightIn(min = 56.dp).padding(horizontal = 2.dp, vertical = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
            ) {
                Icon(painterResource(t.icon), null, tint = ink, modifier = Modifier.size(24.dp))
                Text(t.label, style = label, color = ink, textAlign = TextAlign.Center, maxLines = 1, softWrap = false)
            }
        }
    }
}

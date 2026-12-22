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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import localretail.phone.ui.colours

internal enum class Tab(val label: String, val icon: Int) {
    Counter("Counter", R.drawable.ic_monitor),
    Bills("Bills", R.drawable.ic_receipt),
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

    /** Bills saved at the counter since this opened, so today's list follows. */
    var saved by mutableIntStateOf(0)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun HomeScreen(model: LinkModel, state: LinkState, update: AppUpdate, home: HomeState, onAlerts: (AlertMode) -> Unit, onLeave: () -> Unit) {
    val bill = state.bill ?: return
    LaunchedEffect(bill.state) { if (bill.state == "Saved") home.saved++ }
    val locked = bill.state == "Locked"
    BackHandler(enabled = !locked && home.tab != Tab.Counter) { home.tab = Tab.Counter }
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
                    Tab.Products -> home.products.home()
                }
                home.tab = tab
            }
        }
    }
}

@Composable
private fun BottomBar(tab: Tab, onTab: (Tab) -> Unit) {
    val c = colours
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
                    .selectable(here, role = Role.Tab) { onTab(t) }.heightIn(min = 56.dp).padding(horizontal = 4.dp, vertical = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
            ) {
                Icon(painterResource(t.icon), null, tint = ink, modifier = Modifier.size(24.dp))
                Text(t.label, style = MaterialTheme.typography.labelMedium, color = ink, textAlign = TextAlign.Center, maxLines = 1)
            }
        }
    }
}

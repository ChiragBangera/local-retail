package localretail.phone.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ProvideTextStyle
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A touch control: a ripple in its shape, and a small give under the finger. */
@Composable
private fun Modifier.pressable(color: Color, shape: Shape, contentColor: Color, label: String?, onClick: () -> Unit, enabled: Boolean): Modifier {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val scale by animateFloatAsState(if (pressed) 0.96f else 1f, spring(Spring.DampingRatioMediumBouncy, Spring.StiffnessMedium), label = "press")
    return this
        .graphicsLayer { scaleX = scale; scaleY = scale }
        .clip(shape)
        .background(if (enabled) color else colours.surfaceSunken)
        .clickable(source, ripple(color = contentColor), enabled = enabled, role = Role.Button, onClick = onClick)
        .then(if (label != null) Modifier.semantics { contentDescription = label } else Modifier)
}

@Composable
fun ActionButton(
    onClick: () -> Unit,
    color: Color,
    contentColor: Color,
    modifier: Modifier = Modifier,
    icon: Int? = null,
    enabled: Boolean = true,
    height: Dp = 60.dp,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier.pressable(color, RoundedCornerShape(30.dp), contentColor, null, onClick, enabled).heightIn(min = height).padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CompositionLocalProvider(LocalContentColor provides (if (enabled) contentColor else colours.textMuted)) {
            if (icon != null) Icon(painterResource(icon), contentDescription = null, modifier = Modifier.size(22.dp))
            ProvideTextStyle(MaterialTheme.typography.labelLarge.copy(fontSize = 18.sp)) { content() }
        }
    }
}

@Composable
fun ActionIcon(onClick: () -> Unit, icon: Int, label: String, color: Color, contentColor: Color, size: Dp = 48.dp, enabled: Boolean = true) {
    Box(
        Modifier.size(size).pressable(color, CircleShape, contentColor, label, onClick, enabled),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(icon), contentDescription = null, tint = if (enabled) contentColor else colours.textMuted, modifier = Modifier.size(size * 0.45f))
    }
}

@Composable
fun IconTile(icon: Int, color: Color, tint: Color, modifier: Modifier = Modifier, size: Dp = 88.dp) {
    Box(modifier.size(size).background(color, RoundedCornerShape(size * 0.32f)), contentAlignment = Alignment.Center) {
        Icon(painterResource(icon), contentDescription = null, tint = tint, modifier = Modifier.size(size * 0.48f))
    }
}

/** The first letters of a brand or an item on a soft colour that stays the same for the same name. */
@Composable
fun Monogram(name: String, size: Dp = 48.dp) {
    val c = colours
    val words = name.split(Regex("[^\\p{L}\\p{M}\\p{N}]+")).filter { it.isNotEmpty() }
    val letters = if (words.size > 1) "${words[0].first()}${words[1].first()}" else words.firstOrNull()?.take(2).orEmpty()
    val (soft, ink) = when (Math.floorMod(name.lowercase().hashCode(), 5)) {
        0 -> c.violetSoft to c.violet
        1 -> c.tealSoft to c.teal
        2 -> c.roseSoft to c.rose
        3 -> c.amberSoft to c.amber
        else -> c.accentSoft to c.accent
    }
    Box(Modifier.size(size).background(soft, RoundedCornerShape(size * 0.32f)).clearAndSetSemantics {}, contentAlignment = Alignment.Center) {
        // A picture made of letters: it keeps its size when the phone's text grows.
        Text(letters.uppercase(), color = ink, style = MaterialTheme.typography.titleMedium, fontSize = with(androidx.compose.ui.platform.LocalDensity.current) { (size * 0.36f).toSp() }, maxLines = 1)
    }
}

@Composable
fun StatusLabel(icon: Int?, text: String, color: Color, contentColor: Color, modifier: Modifier = Modifier) {
    Row(
        modifier.background(color, RoundedCornerShape(16.dp)).padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon != null) Icon(painterResource(icon), contentDescription = null, tint = contentColor, modifier = Modifier.size(16.dp))
        Text(text, style = MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp, lineHeight = 18.sp), color = contentColor)
    }
}

/** The panel with the screen's main figure. */
@Composable
fun Hero(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    CompositionLocalProvider(LocalContentColor provides colours.onColour) {
        Column(
            modifier.fillMaxWidth().background(colours.hero, MaterialTheme.shapes.large).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
            content = content,
        )
    }
}

/** The corners of one row in a list drawn as a stack of rounded pieces, 3 dp apart. */
fun pieceShape(first: Boolean, last: Boolean): Shape {
    val top = if (first) 24.dp else 6.dp
    val bottom = if (last) 24.dp else 6.dp
    return RoundedCornerShape(top, top, bottom, bottom)
}

/** One piece of such a list; tappable when `onClick` is given. */
@Composable
fun Piece(first: Boolean, last: Boolean, modifier: Modifier = Modifier, onClick: (() -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) {
    val shape = pieceShape(first, last)
    Column(
        modifier.fillMaxWidth().padding(top = if (first) 0.dp else 3.dp).clip(shape).background(colours.surface)
            .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        content = content,
    )
}

/** A choice in a row of choices. */
@Composable
fun Pill(label: String, active: Boolean, modifier: Modifier = Modifier, icon: Int? = null, enabled: Boolean = true, onClick: () -> Unit) {
    val c = colours
    val fill by animateColorAsState(if (active) c.accent else c.surface, label = "pill")
    val ink by animateColorAsState(if (active) c.onAccent else c.textPrimary, label = "pill words")
    Row(
        modifier.clip(RoundedCornerShape(24.dp)).background(fill).clickable(enabled = enabled, role = Role.Tab, onClick = onClick)
            .semantics { selected = active }.heightIn(min = 48.dp).padding(horizontal = 18.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        Text(label, style = MaterialTheme.typography.labelLarge, color = ink, textAlign = TextAlign.Center)
        if (icon != null) Icon(painterResource(icon), null, tint = ink, modifier = Modifier.size(18.dp))
    }
}

/** A page's name with its actions on the right. */
@Composable
fun PageTitle(title: String, onBack: (() -> Unit)? = null, back: Int, actions: @Composable RowScope.() -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp).heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (onBack != null) ActionIcon(onBack, back, "Back", colours.surface, colours.textPrimary)
        Text(
            title,
            style = if (onBack == null) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.titleLarge,
            modifier = Modifier.weight(1f).padding(start = if (onBack == null) 4.dp else 0.dp).semantics { heading() },
        )
        actions()
    }
}

@Composable
fun SearchBox(value: String, hint: String, search: Int, clear: Int, modifier: Modifier = Modifier, onChange: (String) -> Unit) {
    val c = colours
    val focus = LocalFocusManager.current
    val style = MaterialTheme.typography.bodyLarge.copy(color = c.textPrimary)
    BasicTextField(
        value, { if (it.length <= 60) onChange(it) }, modifier.fillMaxWidth().semantics { contentDescription = hint },
        textStyle = style, singleLine = true, cursorBrush = SolidColor(c.accent),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }),
    ) { field ->
        Row(
            Modifier.background(c.surface, RoundedCornerShape(28.dp)).heightIn(min = 56.dp).padding(start = 18.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(painterResource(search), null, tint = c.textSecondary, modifier = Modifier.size(22.dp))
            Box(Modifier.weight(1f)) {
                if (value.isEmpty()) Text(hint, style = style, color = c.textMuted, maxLines = 1, modifier = Modifier.clearAndSetSemantics {})
                field()
            }
            if (value.isNotEmpty()) ActionIcon({ onChange("") }, clear, "Clear", c.surface, c.textSecondary)
        }
    }
}

/** Nothing here, or it could not be read: a picture, two or three words, and what to do. */
@Composable
fun Message(icon: Int, title: String, action: String? = null, tap: () -> Unit = {}) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 48.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        IconTile(icon, colours.accentSoft, colours.accent)
        Text(title, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
        if (action != null) ActionButton(tap, colours.accentSoft, colours.accent, height = 48.dp) { Text(action) }
    }
}

/** Where rows are about to be. */
@Composable
fun Loading(rows: Int = 6) {
    val pulse by rememberInfiniteTransition(label = "loading").animateFloat(0.45f, 1f, infiniteRepeatable(tween(700), RepeatMode.Reverse), label = "pulse")
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { contentDescription = "Loading" }.graphicsLayer { alpha = pulse }) {
        repeat(rows) { i ->
            Box(Modifier.fillMaxWidth().padding(top = if (i == 0) 0.dp else 3.dp).height(76.dp).background(colours.surface, pieceShape(i == 0, i == rows - 1)))
        }
    }
}

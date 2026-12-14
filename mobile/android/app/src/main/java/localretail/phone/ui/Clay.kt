package localretail.phone.ui

import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.dropShadow
import androidx.compose.ui.draw.innerShadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.shadow.Shadow
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Clay (UI/UX foundation §18.2): soft, thick shapes that seem pressed out of the page. Each has
// a soft shadow below it in its own colour, a light edge at the top left and a shaded one at
// the bottom right, so it reads as something to press without a word.

/** The radius of cards and sheets. */
val ClayCorner = RoundedCornerShape(32.dp)

/** The page behind everything: the canvas, with a little of the accent at the top. */
@Composable
fun clayBackground(): Brush {
    val c = colours
    return Brush.verticalGradient(0f to lerp(c.canvas, c.accentSoft, if (LocalDark.current) 0.55f else 0.9f), 0.55f to c.canvas)
}

/**
 * A clay surface in `color`. `lift` is how far it stands off the page; pressing sinks it.
 * White or dark surfaces take a shadow tinted with the accent, coloured ones their own colour.
 */
@Composable
fun Modifier.clay(color: Color, shape: Shape = ClayCorner, lift: Dp = 10.dp, pressed: Boolean = false): Modifier {
    val dark = LocalDark.current
    val c = colours
    val l by animateDpAsState(if (pressed) lift / 4 else lift, spring(stiffness = Spring.StiffnessMedium), label = "lift")
    val plain = color == c.surface || color == c.surfaceRaised || color == c.canvas
    val shade = when {
        dark -> Color.Black.copy(alpha = 0.55f)
        plain -> lerp(c.accent, c.textPrimary, 0.5f).copy(alpha = 0.16f)
        else -> lerp(color, Color.Black, 0.25f).copy(alpha = 0.38f)
    }
    return this
        .dropShadow(shape, Shadow(radius = l * 2.4f, color = shade, offset = DpOffset(0.dp, l)))
        .background(color, shape)
        .innerShadow(shape, Shadow(radius = 10.dp, color = Color.White, alpha = if (dark) 0.08f else if (plain) 0.9f else 0.38f, offset = DpOffset(3.dp, 4.dp)))
        .innerShadow(shape, Shadow(radius = 14.dp, color = Color.Black, alpha = if (dark) 0.4f else if (plain) 0.06f else 0.16f, offset = DpOffset((-4).dp, (-6).dp)))
}

/** Something to press: it sinks a little and springs back. */
@Composable
private fun Modifier.pressable(color: Color, shape: Shape, contentColor: Color, label: String?, onClick: () -> Unit, enabled: Boolean): Modifier {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val scale by animateFloatAsState(if (pressed) 0.95f else 1f, spring(dampingRatio = 0.55f, stiffness = 700f), label = "press")
    return this
        .graphicsLayer {
            scaleX = scale
            scaleY = scale
            alpha = if (enabled) 1f else 0.45f
        }
        .clay(color, shape, pressed = pressed)
        .clip(shape)
        .clickable(source, ripple(color = contentColor), enabled = enabled, role = Role.Button, onClick = onClick)
        .then(if (label != null) Modifier.semantics { contentDescription = label } else Modifier)
}

/** A wide clay button with an icon and a word or two. */
@Composable
fun ClayButton(
    onClick: () -> Unit,
    color: Color,
    contentColor: Color,
    modifier: Modifier = Modifier,
    icon: Int? = null,
    enabled: Boolean = true,
    height: Dp = 64.dp,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier.pressable(color, RoundedCornerShape(height / 2), contentColor, null, onClick, enabled).heightIn(min = height).padding(horizontal = 28.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CompositionLocalProvider(LocalContentColor provides contentColor) {
            if (icon != null) {
                Icon(painterResource(icon), contentDescription = null, modifier = Modifier.size(24.dp))
                Box(Modifier.width(12.dp))
            }
            androidx.compose.material3.ProvideTextStyle(MaterialTheme.typography.labelLarge.copy(fontSize = 18.sp)) { content() }
        }
    }
}

/** A round clay button with only an icon; `label` is what a screen reader says. */
@Composable
fun ClayIconButton(onClick: () -> Unit, icon: Int, label: String, color: Color, contentColor: Color, size: Dp = 56.dp, enabled: Boolean = true) {
    Box(
        Modifier.size(size).pressable(color, CircleShape, contentColor, label, onClick, enabled),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(icon), contentDescription = null, tint = contentColor, modifier = Modifier.size(size * 0.42f))
    }
}

/** A clay disc that holds an icon, not pressable: the big picture at the top of a screen. */
@Composable
fun ClayBadge(icon: Int, color: Color, tint: Color, size: Dp = 152.dp, modifier: Modifier = Modifier) {
    Box(modifier.size(size).clay(color, RoundedCornerShape(size * 0.32f), lift = 14.dp), contentAlignment = Alignment.Center) {
        Icon(painterResource(icon), contentDescription = null, tint = tint, modifier = Modifier.size(size * 0.44f))
    }
}

/** A small clay pill with an icon and a word: how the link travels, what happened. */
@Composable
fun ClayChip(icon: Int, text: String, color: Color, contentColor: Color, modifier: Modifier = Modifier) {
    Row(
        modifier.clay(color, CircleShape, lift = 4.dp).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(painterResource(icon), contentDescription = null, tint = contentColor, modifier = Modifier.size(18.dp))
        Box(Modifier.width(8.dp))
        androidx.compose.material3.Text(text, style = MaterialTheme.typography.labelLarge.copy(fontSize = 15.sp), color = contentColor)
    }
}

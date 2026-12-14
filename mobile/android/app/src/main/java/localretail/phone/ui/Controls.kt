package localretail.phone.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Use the same shape scale for touch controls and informational surfaces.
// A bounded ripple gives immediate feedback without resizing the target.
@Composable
private fun Modifier.pressable(color: Color, shape: Shape, contentColor: Color, label: String?, onClick: () -> Unit, enabled: Boolean): Modifier {
    val source = remember { MutableInteractionSource() }
    return this
        .clip(shape)
        .background(if (enabled) color else colours.surfaceSunken)
        .then(if (color == colours.surface) Modifier.border(1.dp, colours.borderStrong, shape) else Modifier)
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
    height: Dp = 64.dp,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier.pressable(color, MaterialTheme.shapes.medium, contentColor, null, onClick, enabled).heightIn(min = height).padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CompositionLocalProvider(LocalContentColor provides (if (enabled) contentColor else colours.textMuted)) {
            if (icon != null) {
                Icon(painterResource(icon), contentDescription = null, modifier = Modifier.size(24.dp))
                Box(Modifier.width(12.dp))
            }
            androidx.compose.material3.ProvideTextStyle(MaterialTheme.typography.labelLarge.copy(fontSize = 18.sp)) { content() }
        }
    }
}

@Composable
fun ActionIcon(onClick: () -> Unit, icon: Int, label: String, color: Color, contentColor: Color, size: Dp = 56.dp, enabled: Boolean = true) {
    Box(
        Modifier.size(size).pressable(color, MaterialTheme.shapes.medium, contentColor, label, onClick, enabled),
        contentAlignment = Alignment.Center,
    ) {
        Icon(painterResource(icon), contentDescription = null, tint = if (enabled) contentColor else colours.textMuted, modifier = Modifier.size(size * 0.42f))
    }
}

@Composable
fun IconTile(icon: Int, color: Color, tint: Color, modifier: Modifier = Modifier, size: Dp = 112.dp) {
    Box(modifier.size(size).background(color, MaterialTheme.shapes.large), contentAlignment = Alignment.Center) {
        Icon(painterResource(icon), contentDescription = null, tint = tint, modifier = Modifier.size(size * 0.52f))
    }
}

@Composable
fun StatusLabel(icon: Int, text: String, color: Color, contentColor: Color, modifier: Modifier = Modifier) {
    Row(
        modifier.background(color, MaterialTheme.shapes.small).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(painterResource(icon), contentDescription = null, tint = contentColor, modifier = Modifier.size(18.dp))
        Box(Modifier.width(8.dp))
        androidx.compose.material3.Text(text, style = MaterialTheme.typography.labelLarge.copy(fontSize = 15.sp), color = contentColor)
    }
}

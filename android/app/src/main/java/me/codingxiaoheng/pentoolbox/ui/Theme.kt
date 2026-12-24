package me.codingxiaoheng.pentoolbox.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val LightColors = lightColorScheme(
    primary = Color(0xFF0F62FE),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFD9E6FF),
    onPrimaryContainer = Color(0xFF001D5C),
    secondary = Color(0xFF198038),
    secondaryContainer = Color(0xFFD7F2DF),
    onSecondaryContainer = Color(0xFF073B17),
    error = Color(0xFFDA1E28),
    background = Color(0xFFF6F7F9),
    surface = Color.White,
    surfaceVariant = Color(0xFFECEFF4),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFF6EA6FF),
    onPrimary = Color(0xFF002D7A),
    primaryContainer = Color(0xFF0043B8),
    onPrimaryContainer = Color(0xFFD9E6FF),
    secondary = Color(0xFF6FDC8C),
    secondaryContainer = Color(0xFF0E6027),
    onSecondaryContainer = Color(0xFFD7F2DF),
    error = Color(0xFFFF8389),
    background = Color(0xFF101318),
    surface = Color(0xFF171B22),
    surfaceVariant = Color(0xFF232934),
)

@Composable
fun RKRescueTheme(content: @Composable () -> Unit) {
    val colors = if (isSystemInDarkTheme()) DarkColors else LightColors
    MaterialTheme(
        colorScheme = colors,
        content = content,
    )
}

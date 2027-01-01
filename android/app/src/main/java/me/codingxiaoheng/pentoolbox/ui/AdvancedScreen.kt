package me.codingxiaoheng.pentoolbox.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

@Composable
fun AdvancedScreen(vm: MainViewModel) {
    var subTab by remember { mutableIntStateOf(0) } // 0=Explorer, 1=Terminal

    Column(modifier = Modifier.fillMaxSize()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilterChip(
                selected = subTab == 0,
                onClick = { subTab = 0 },
                label = { Text("分区文件管理") },
            )
            FilterChip(
                selected = subTab == 1,
                onClick = { subTab = 1 },
                label = { Text("Root 终端") },
            )
        }
        SeriousRiskWarningCard(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            compact = true,
            extraNote = "高级模式直接读写词典笔分区，误删改 system 或 userdata 关键文件极易导致严重变砖与数据永久丢失！",
        )
        Box(modifier = Modifier.weight(1f)) {
            if (subTab == 0) {
                ExplorerScreen(vm)
            } else {
                TerminalScreen(vm)
            }
        }
    }
}

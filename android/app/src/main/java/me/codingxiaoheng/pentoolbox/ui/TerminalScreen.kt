package me.codingxiaoheng.pentoolbox.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode

private val QUICK_COMMANDS = listOf(
    "miniapp_cli list",
    "miniapp_cli blacklist",
    "rescue-ctl slot-info",
    "lsblk",
    "df -h",
    "mount",
    "dmesg | tail -n 50",
    "cat /run/rescue_device.json",
)

@Composable
fun TerminalScreen(vm: MainViewModel) {
    val context = LocalContext.current
    val device by vm.device.collectAsState()
    val cwd by vm.terminalCwd.collectAsState()
    val busy by vm.terminalBusy.collectAsState()
    val history by vm.terminalHistory.collectAsState()

    var input by remember { mutableStateOf("") }
    val listState = rememberLazyListState()
    val rescueReady = device?.mode == UsbDeviceMode.RescueMtpAdb

    LaunchedEffect(history.size) {
        if (history.isNotEmpty()) {
            listState.animateScrollToItem(history.lastIndex)
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                "Root 终端 (uid=0, cwd=$cwd)",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            Row {
                TextButton(onClick = {
                    val dump = history.joinToString("\n\n") { "${it.prompt} ${it.command}\n${it.output}" }
                    copyText(context, "RK Rescue Terminal", dump)
                }) { Text("复制") }
                TextButton(onClick = { vm.clearTerminal() }) { Text("清屏") }
            }
        }

        // Quick command chips
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            QUICK_COMMANDS.forEach { cmd ->
                AssistChip(
                    onClick = { vm.runTerminalCommand(cmd) },
                    enabled = rescueReady && !busy,
                    label = { Text(cmd, fontFamily = FontFamily.Monospace, fontSize = 11.sp) },
                )
            }
        }

        // Terminal output area
        LazyColumn(
            state = listState,
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .background(Color(0xFF11151C), RoundedCornerShape(8.dp))
                .padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (history.isEmpty()) {
                item {
                    Text(
                        if (rescueReady) "免授权 Root Shell 已就绪，请输入命令或点击上方快捷指令。" else "等待进入救援模式 (2207:0011)...",
                        fontFamily = FontFamily.Monospace,
                        fontSize = 12.sp,
                        color = Color(0xFF8C98A9),
                    )
                }
            } else {
                items(history) { line ->
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            "${line.prompt} ${line.command}",
                            fontFamily = FontFamily.Monospace,
                            fontSize = 12.sp,
                            color = Color(0xFF6FDC8C),
                            fontWeight = FontWeight.SemiBold,
                        )
                        if (line.output.isNotEmpty()) {
                            Text(
                                line.output,
                                fontFamily = FontFamily.Monospace,
                                fontSize = 11.sp,
                                lineHeight = 15.sp,
                                color = if (line.isError) Color(0xFFFF8389) else Color(0xFFE6EDF3),
                            )
                        }
                    }
                }
            }
        }

        // Command input bar
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = input,
                onValueChange = { input = it },
                placeholder = { Text("输入 shell 命令...") },
                singleLine = true,
                enabled = rescueReady && !busy,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = {
                    val toRun = input
                    input = ""
                    vm.runTerminalCommand(toRun)
                }),
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = {
                    val toRun = input
                    input = ""
                    vm.runTerminalCommand(toRun)
                },
                enabled = rescueReady && !busy && input.isNotBlank(),
            ) {
                Text(if (busy) "..." else "执行")
            }
        }
    }
}

package me.codingxiaoheng.pentoolbox.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MainScreen(vm: MainViewModel) {
    val context = LocalContext.current
    val device by vm.device.collectAsState()
    val banner by vm.statusBanner.collectAsState()
    val textModal by vm.textModal.collectAsState()
    var tab by remember { mutableIntStateOf(0) }
    val snackbarHostState = remember { SnackbarHostState() }

    LaunchedEffect(banner) {
        if (banner != null) {
            snackbarHostState.showSnackbar(banner!!)
            vm.clearBanner()
        }
    }

    val tabs = listOf("连接救援", "应用管理", "备份救砖", "高级工具")

    Scaffold(
        topBar = {
            Column {
                TopAppBar(
                    title = {
                        Column {
                            Text(
                                "有道词典笔工具箱",
                                fontWeight = FontWeight.Bold,
                            )
                            Text(
                                "第三方开源救援工具 (MIT) · 非有道官方",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    },
                    actions = {
                        TextButton(
                            onClick = {
                                vm.openBundledLegalDoc(
                                    "THIRD_PARTY_NOTICES.md",
                                    "免责声明与二进制组件开源溯源",
                                )
                            },
                        ) {
                            Text("声明/许可")
                        }
                        val badge = when (device?.mode) {
                            UsbDeviceMode.RescueMtpAdb -> "● 救援就绪"
                            null -> "○ 未连接"
                            else -> "◐ ${device!!.vidPidHex}"
                        }
                        val color = when (device?.mode) {
                            UsbDeviceMode.RescueMtpAdb -> MaterialTheme.colorScheme.secondary
                            null -> MaterialTheme.colorScheme.onSurfaceVariant
                            else -> MaterialTheme.colorScheme.primary
                        }
                        Surface(
                            color = MaterialTheme.colorScheme.surfaceVariant,
                            shape = MaterialTheme.shapes.small,
                            modifier = Modifier.padding(end = 12.dp),
                        ) {
                            Text(
                                badge,
                                color = color,
                                style = MaterialTheme.typography.labelMedium,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                            )
                        }
                    },
                )
            }
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
        bottomBar = {
            NavigationBar {
                tabs.forEachIndexed { idx, label ->
                    NavigationBarItem(
                        selected = tab == idx,
                        onClick = { tab = idx },
                        icon = { Text(label.take(1), fontWeight = FontWeight.Bold) },
                        label = { Text(label) },
                    )
                }
            }
        },
    ) { padding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding),
        ) {
            when (tab) {
                0 -> BootScreen(vm)
                1 -> AppManagerScreen(vm)
                2 -> BackupScreen(vm)
                3 -> AdvancedScreen(vm)
            }
        }
    }

    if (textModal != null) {
        val modal = textModal!!
        var edited by remember(modal.title, modal.content) { mutableStateOf(modal.content) }
        AlertDialog(
            onDismissRequest = { vm.dismissTextModal() },
            title = { Text(modal.title, style = MaterialTheme.typography.titleMedium) },
            text = {
                if (modal.editable) {
                    OutlinedTextField(
                        value = edited,
                        onValueChange = { edited = it },
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 240.dp, max = 420.dp),
                        textStyle = MaterialTheme.typography.bodySmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontSize = 11.sp,
                        ),
                    )
                } else {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 180.dp, max = 420.dp)
                            .verticalScroll(rememberScrollState()),
                    ) {
                        Text(
                            modal.content.ifEmpty { "(空文件)" },
                            fontFamily = FontFamily.Monospace,
                            fontSize = 11.sp,
                            lineHeight = 15.sp,
                        )
                    }
                }
            },
            confirmButton = {
                if (modal.editable) {
                    Button(onClick = { vm.saveTextModal(edited) }) { Text("保存") }
                } else {
                    Button(onClick = {
                        copyText(context, modal.title, modal.content)
                        vm.dismissTextModal()
                    }) { Text("复制并关闭") }
                }
            },
            dismissButton = {
                TextButton(onClick = { vm.dismissTextModal() }) { Text("关闭") }
            },
        )
    }
}

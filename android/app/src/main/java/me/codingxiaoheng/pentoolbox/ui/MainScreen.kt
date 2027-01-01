package me.codingxiaoheng.pentoolbox.ui

import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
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
                                "第三方开源工具 · 非有道官方 · 存在变砖与保修风险",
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

@Composable
fun SeriousRiskWarningCard(
    modifier: Modifier = Modifier,
    compact: Boolean = false,
    extraNote: String? = null,
) {
    Card(
        modifier = modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer),
    ) {
        Column(
            modifier = Modifier.padding(if (compact) 10.dp else 14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                "⚠️ 严肃风险警告：变砖、数据丢失与官方保修影响",
                style = if (compact) MaterialTheme.typography.labelLarge else MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.Bold,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            Text(
                "非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发异常或影响官方保修，请确认由设备所有权人知情自愿操作。",
                style = MaterialTheme.typography.bodySmall,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            if (compact) {
                Text(
                    "第三方应用安装与分区操作存在系统损坏（变砖）、数据丢失及丧失官方保修风险，请先在「备份救砖」导出关键分区镜像。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                )
            } else {
                Text(
                    "进行救援引导、安装第三方 .amr 应用、读写系统分区或切换 A/B 槽位均存在系统损坏（变砖）、数据丢失及丧失原厂官方保修的严肃风险！操作前请务必先在「备份救砖」导出关键分区镜像，一切后果由操作者自行承担。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                )
            }
            if (!extraNote.isNullOrBlank()) {
                Text(
                    extraNote,
                    style = MaterialTheme.typography.bodySmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.error,
                )
            }
        }
    }
}

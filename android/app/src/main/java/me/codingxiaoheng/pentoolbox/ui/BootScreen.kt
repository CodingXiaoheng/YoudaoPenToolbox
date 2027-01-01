package me.codingxiaoheng.pentoolbox.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MenuAnchorType
import androidx.compose.material3.OutlinedButton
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode
import me.codingxiaoheng.pentoolbox.usb.OtgHelper

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun BootScreen(vm: MainViewModel) {
    val context = LocalContext.current
    val device by vm.device.collectAsState()
    val otgSwitchDisabled by vm.otgSwitchDisabled.collectAsState()
    val otherUsbSummary by vm.otherUsbSummary.collectAsState()
    val profiles by vm.profiles.collectAsState()
    val selectedProfileId by vm.selectedProfileId.collectAsState()
    val busy by vm.bootBusy.collectAsState()
    val progress by vm.bootProgress.collectAsState()
    val logs by vm.bootLogs.collectAsState()
    val slotDialogText by vm.slotDialogText.collectAsState()

    var profileExpanded by remember { mutableStateOf(false) }
    var rebootMenuOpen by remember { mutableStateOf(false) }
    val logListState = rememberLazyListState()

    val importZipLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) vm.importProfileZip(uri)
    }

    LaunchedEffect(logs.size) {
        if (logs.isNotEmpty()) {
            logListState.animateScrollToItem(logs.lastIndex)
        }
    }

    LaunchedEffect(busy) {
        while (!busy) {
            vm.refreshUsb()
            delay(1500)
        }
    }

    val rescueReady = device?.mode == UsbDeviceMode.RescueMtpAdb

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        SeriousRiskWarningCard(compact = false)

        // Prominent Legal Disclaimer, License & Open-Source Provenance Card
        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
        ) {
            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    "免责声明与开源溯源说明 (MIT License)",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    "独立第三方开源项目，与网易 / 网易有道及瑞芯微无任何隶属、合作或官方授权关系（产品名称与型号仅作硬件兼容性说明）。基于芯片标准 USB 内存引导，零固件漏洞利用、零改写 eMMC 引导、内置付费黑名单（退出码 52）且不含任何有道闭源二进制；仅供本人合法所有设备离线维护与救砖，操作风险自担。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    OutlinedButton(
                        onClick = {
                            vm.openBundledLegalDoc(
                                "THIRD_PARTY_NOTICES.md",
                                "免责声明与二进制组件开源溯源",
                            )
                        },
                    ) {
                        Text("免责与开源溯源全文")
                    }
                    TextButton(
                        onClick = {
                            vm.openBundledLegalDoc(
                                "LICENSE",
                                "MIT License",
                            )
                        },
                    ) {
                        Text("MIT LICENSE")
                    }
                }
            }
        }

        // Dictionary Pen Rescue Guide Card
        if (!rescueReady) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer),
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        "有道词典笔进入救援模式指引",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                    )
                    Text(
                        "1. 将词典笔彻底关机；\n2. 按住词典笔【功能键】不放，通过 OTG 数据线连接手机（页面应显示 Rockusb Loader / Maskrom）；\n3. 点击下方「一键启动内存救援环境」（纯内存运行，不改写 eMMC 引导）。",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                    )
                    if (device?.mode == UsbDeviceMode.StockAdb) {
                        Text(
                            "提示：当前检测到系统态 ADB。原厂词典笔固件 ADB 协议可能非标准，若直接引导失败，请关机后按住【功能键】插线进入 Loader 模式。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
        } else {
            Button(
                onClick = { vm.rebootRescue("normal") },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(46.dp),
            ) {
                Text("安全重启回词典笔原系统")
            }
        }

        // USB Device Card
        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(
                containerColor = if (rescueReady) {
                    MaterialTheme.colorScheme.secondaryContainer
                } else {
                    MaterialTheme.colorScheme.surface
                }
            ),
        ) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = if (device == null) "未检测到设备" else device!!.mode.label,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    TextButton(onClick = { vm.refreshUsb() }) {
                        Text("刷新")
                    }
                }
                if (device == null) {
                    if (otgSwitchDisabled) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(
                                    MaterialTheme.colorScheme.errorContainer,
                                    RoundedCornerShape(8.dp),
                                )
                                .padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                "系统「OTG 连接」开关当前处于关闭状态（一加 / OPPO / ColorOS 默认关闭 OTG 供电，闲置 10 分钟也会自动关闭）。",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onErrorContainer,
                            )
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Button(onClick = { vm.enableOtgWithRoot() }) {
                                    Text("Root 一键开启 OTG")
                                }
                                OutlinedButton(onClick = { OtgHelper.openSystemOtgSettings(context) }) {
                                    Text("去系统设置开启")
                                }
                            }
                        }
                    } else if (otherUsbSummary != null) {
                        Text(
                            "已检测到 USB 设备: $otherUsbSummary，但未发现 ADB / Rockusb / Fastboot 接口（请在目标机开启 USB 调试，或按键进入 Loader / Maskrom 模式）。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        Text(
                            "请通过 OTG 数据线连接 Rockchip 设备（注：刚开启 OTG 开关后需重新插拔一次数据线；若使用双头 C-to-C 线连接无 CC 下拉电阻的开发板，请改用 Type-C 转 USB-A OTG 转接头 + A-to-C 数据线）。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    val d = device!!
                    Text(
                        "VID:PID = ${d.vidPidHex}   bcdUSB = ${d.bcdUsbHex}   权限 = ${if (d.hasPermission) "已授权" else "未授权"}",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                    if (!d.product.isNullOrBlank() || !d.serial.isNullOrBlank()) {
                        Text(
                            "产品: ${d.product ?: "-"}   序列号: ${d.serial ?: "-"}",
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    if (!d.hasPermission) {
                        OutlinedButton(onClick = { vm.requestUsbPermission() }) {
                            Text("请求 USB 权限")
                        }
                    }
                }
            }
        }

        // Profile & One-Click Boot Card
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("机型配置 (Profile)", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                    TextButton(onClick = { importZipLauncher.launch(arrayOf("application/zip", "application/octet-stream")) }) {
                        Text("导入 Profile (.zip)")
                    }
                }

                val selectedLabel = selectedProfileId?.let { id ->
                    profiles.firstOrNull { it.id == id }?.let { "${it.displayName} [$id]" } ?: id
                } ?: "自动智能探测 (RK3566 / RK3562)"

                ExposedDropdownMenuBox(
                    expanded = profileExpanded,
                    onExpandedChange = { profileExpanded = !profileExpanded },
                ) {
                    OutlinedTextField(
                        value = selectedLabel,
                        onValueChange = {},
                        readOnly = true,
                        trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = profileExpanded) },
                        modifier = Modifier
                            .menuAnchor(MenuAnchorType.PrimaryNotEditable)
                            .fillMaxWidth(),
                        textStyle = MaterialTheme.typography.bodyMedium,
                    )
                    ExposedDropdownMenu(
                        expanded = profileExpanded,
                        onDismissRequest = { profileExpanded = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text("自动智能探测 (RK3566 / RK3562)") },
                            onClick = {
                                vm.selectProfile(null)
                                profileExpanded = false
                            },
                        )
                        profiles.forEach { p ->
                            DropdownMenuItem(
                                text = { Text("${p.displayName} [${p.id}]") },
                                onClick = {
                                    vm.selectProfile(p.id)
                                    profileExpanded = false
                                },
                            )
                        }
                    }
                }

                Button(
                    onClick = { vm.startBoot() },
                    enabled = !busy,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(48.dp),
                ) {
                    Text(if (busy) "正在引导 ($progress%)..." else "一键启动内存救援环境")
                }

                if (busy || progress > 0) {
                    LinearProgressIndicator(
                        progress = { (progress / 100f).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }

        // Rescue Quick Controls
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("救援态快捷操作", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    AssistChip(
                        onClick = { vm.fetchSlotInfo() },
                        enabled = rescueReady && !busy,
                        label = { Text("A/B 槽位") },
                    )
                    AssistChip(
                        onClick = { vm.remountAll("rw") },
                        enabled = rescueReady && !busy,
                        label = { Text("全部挂载 RW") },
                    )
                    AssistChip(
                        onClick = { vm.remountAll("ro") },
                        enabled = rescueReady && !busy,
                        label = { Text("全部挂载 RO") },
                    )
                    AssistChip(
                        onClick = { rebootMenuOpen = true },
                        enabled = rescueReady && !busy,
                        label = { Text("安全重启…") },
                    )
                }
                if (!rescueReady) {
                    Text(
                        "进入救援模式 (2207:0019) 后可用。",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }

        // Boot Log Card
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("引导日志", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                    Row {
                        TextButton(onClick = { copyText(context, "RK Rescue Log", logs.joinToString("\n")) }) {
                            Text("复制")
                        }
                        TextButton(onClick = { vm.clearBootLogs() }) {
                            Text("清空")
                        }
                    }
                }
                LazyColumn(
                    state = logListState,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 140.dp, max = 260.dp)
                        .background(MaterialTheme.colorScheme.surfaceVariant, RoundedCornerShape(8.dp))
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    if (logs.isEmpty()) {
                        item {
                            Text(
                                "等待操作...",
                                fontFamily = FontFamily.Monospace,
                                fontSize = 12.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    } else {
                        items(logs) { line ->
                            Text(
                                text = line,
                                fontFamily = FontFamily.Monospace,
                                fontSize = 11.sp,
                                lineHeight = 15.sp,
                            )
                        }
                    }
                }
            }
        }

        Spacer(Modifier.height(16.dp))
    }

    if (slotDialogText != null) {
        val info = slotDialogText!!
        AlertDialog(
            onDismissRequest = { vm.dismissSlotDialog() },
            title = { Text("A/B 槽位信息") },
            text = {
                Text(
                    info,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                )
            },
            confirmButton = {
                Button(onClick = {
                    val target = if (info.contains("active slot: a")) "b" else "a"
                    vm.switchSlot(target)
                }) {
                    Text(if (info.contains("active slot: a")) "切换到槽位 B" else "切换到槽位 A")
                }
            },
            dismissButton = {
                TextButton(onClick = { vm.dismissSlotDialog() }) {
                    Text("关闭")
                }
            },
        )
    }

    if (rebootMenuOpen) {
        AlertDialog(
            onDismissRequest = { rebootMenuOpen = false },
            title = { Text("选择重启目标模式") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = {
                            rebootMenuOpen = false
                            vm.rebootRescue("normal")
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("正常系统 (normal)") }
                    OutlinedButton(
                        onClick = {
                            rebootMenuOpen = false
                            vm.rebootRescue("loader")
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("Rockusb Loader (loader)") }
                    OutlinedButton(
                        onClick = {
                            rebootMenuOpen = false
                            vm.rebootRescue("recovery")
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("Recovery (recovery)") }
                    OutlinedButton(
                        onClick = {
                            rebootMenuOpen = false
                            vm.rebootRescue("fastboot")
                        },
                        colors = ButtonDefaults.outlinedButtonColors(),
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("Fastboot (fastboot)") }
                }
            },
            confirmButton = {},
            dismissButton = {
                TextButton(onClick = { rebootMenuOpen = false }) { Text("取消") }
            },
        )
    }
}

internal fun copyText(context: Context, label: String, text: String) {
    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    cm.setPrimaryClip(ClipData.newPlainText(label, text))
}

package me.codingxiaoheng.pentoolbox.ui

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import me.codingxiaoheng.pentoolbox.core.AmrPackagePreview
import me.codingxiaoheng.pentoolbox.core.InstalledPenApp
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode
import me.codingxiaoheng.pentoolbox.core.formatByteSize

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AppManagerScreen(vm: MainViewModel) {
    val device by vm.device.collectAsState()
    val loading by vm.appsLoading.collectAsState()
    val appsState by vm.installedAppsState.collectAsState()
    val previews by vm.amrPreviews.collectAsState()
    val busy by vm.appActionBusy.collectAsState()
    val transfer by vm.transferState.collectAsState()

    var filterMode by remember { mutableIntStateOf(0) } // 0=第三方, 1=全部, 2=原厂系统
    var searchText by remember { mutableStateOf("") }
    var uninstallTarget by remember { mutableStateOf<InstalledPenApp?>(null) }
    var purgeDataChecked by remember { mutableStateOf(false) }

    val amrPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) {
            vm.inspectSelectedAmrs(uris)
        }
    }

    val rescueReady = device?.mode == UsbDeviceMode.RescueMtpAdb

    LaunchedEffect(rescueReady) {
        if (rescueReady && appsState == null) {
            vm.refreshInstalledApps()
        }
    }

    val filteredApps = remember(appsState, filterMode, searchText) {
        val all = appsState?.apps.orEmpty()
        val q = searchText.trim().lowercase()
        all.filter { app ->
            val matchFilter = when (filterMode) {
                0 -> !app.isSystem
                2 -> app.isSystem
                else -> true
            }
            val matchQuery = q.isEmpty()
                || app.name.lowercase().contains(q)
                || app.appid.lowercase().contains(q)
            matchFilter && matchQuery
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    "应用管理 (离线 miniapp_cli)",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                appsState?.let { st ->
                    Text(
                        "${st.deviceModel} · ${if (st.isTwoTier) "双层存储" else "单层存储"} · 共 ${st.apps.size} 个应用",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                TextButton(
                    onClick = { vm.refreshInstalledApps() },
                    enabled = rescueReady && !loading && !busy,
                ) {
                    Text(if (loading) "刷新中" else "刷新")
                }
                Button(
                    onClick = { amrPicker.launch(arrayOf("*/*")) },
                    enabled = rescueReady && !busy,
                ) {
                    Text("安装 AMR")
                }
            }
        }

        SeriousRiskWarningCard(compact = true)

        if (transfer != null) {
            val t = transfer!!
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer),
            ) {
                Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(t.title, style = MaterialTheme.typography.labelLarge)
                    LinearProgressIndicator(progress = { t.fraction }, modifier = Modifier.fillMaxWidth())
                    Text(
                        "${formatByteSize(t.transferred)} / ${formatByteSize(t.total)}" +
                            if (t.speedBytesPerSec > 0) " (${formatByteSize(t.speedBytesPerSec)}/s)" else "",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }
        }

        if (!rescueReady) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
            ) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("未进入内存救援模式", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                    Text(
                        "请先在「连接救援」页面将词典笔关机、按住【功能键】连接手机 OTG，启动内存救援模式 (2207:0019) 后再管理应用。",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    OutlinedButton(onClick = { amrPicker.launch(arrayOf("*/*")) }) {
                        Text("仅预检本地 AMR 包（无需连笔）")
                    }
                }
            }
        } else {
            OutlinedTextField(
                value = searchText,
                onValueChange = { searchText = it },
                placeholder = { Text("搜索应用名或 appid...") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val thirdCount = appsState?.apps?.count { !it.isSystem } ?: 0
                val allCount = appsState?.apps?.size ?: 0
                val sysCount = appsState?.apps?.count { it.isSystem } ?: 0
                FilterChip(
                    selected = filterMode == 0,
                    onClick = { filterMode = 0 },
                    label = { Text("第三方 ($thirdCount)") },
                )
                FilterChip(
                    selected = filterMode == 1,
                    onClick = { filterMode = 1 },
                    label = { Text("全部 ($allCount)") },
                )
                FilterChip(
                    selected = filterMode == 2,
                    onClick = { filterMode = 2 },
                    label = { Text("原厂系统 ($sysCount)") },
                )
            }

            if (loading && appsState == null) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }

            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (filteredApps.isEmpty() && !loading) {
                    item {
                        Text(
                            "当前筛选条件下没有应用",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(12.dp),
                        )
                    }
                } else {
                    items(filteredApps, key = { it.appid }) { item ->
                        InstalledAppCard(
                            app = item,
                            busy = busy,
                            onToggleDesktop = { show -> vm.toggleAppDesktop(item, show) },
                            onUninstallClick = {
                                purgeDataChecked = false
                                uninstallTarget = item
                            },
                        )
                    }
                }
            }
        }
    }

    // Install Preview & Paid Blacklist Intercept Dialog
    if (previews != null) {
        AmrPreviewDialog(
            previews = previews!!,
            rescueReady = rescueReady,
            onToggle = { uri -> vm.toggleAmrPreviewSelection(uri) },
            onConfirm = { vm.confirmInstallAmrs() },
            onDismiss = { vm.dismissInstallPreview() },
        )
    }

    // Uninstall confirmation dialog
    if (uninstallTarget != null) {
        val target = uninstallTarget!!
        AlertDialog(
            onDismissRequest = { uninstallTarget = null },
            title = { Text("确认卸载「${target.name}」") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "appid: ${target.appid}\n版本: v${target.version}",
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(
                            checked = purgeDataChecked,
                            onCheckedChange = { purgeDataChecked = it },
                        )
                        Text("同时清除应用数据 (--purge-data)", style = MaterialTheme.typography.bodyMedium)
                    }
                    if (target.isBlacklisted) {
                        Text(
                            "提示：该应用属于付费应用黑名单，卸载后无法通过本工具箱一键重装。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        uninstallTarget = null
                        vm.uninstallPenApp(target, purgeDataChecked)
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                ) {
                    Text("确认卸载")
                }
            },
            dismissButton = {
                TextButton(onClick = { uninstallTarget = null }) { Text("取消") }
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun InstalledAppCard(
    app: InstalledPenApp,
    busy: Boolean,
    onToggleDesktop: (Boolean) -> Unit,
    onUninstallClick: () -> Unit,
) {
    Card(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Base64AppIcon(app.iconBase64, app.name)
                Spacer(Modifier.width(12.dp))
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            app.name,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                        if (app.isBlacklisted) {
                            BadgePill("付费黑名单", MaterialTheme.colorScheme.errorContainer, MaterialTheme.colorScheme.onErrorContainer)
                        } else if (app.isSystem) {
                            BadgePill("系统预置", MaterialTheme.colorScheme.surfaceVariant, MaterialTheme.colorScheme.onSurfaceVariant)
                        } else {
                            BadgePill("第三方", MaterialTheme.colorScheme.secondaryContainer, MaterialTheme.colorScheme.onSecondaryContainer)
                        }
                    }
                    Text(
                        "v${app.version} · 槽位 ${app.activeSlot}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        app.appid,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 11.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (app.canToggleDesktop) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("桌面显示", style = MaterialTheme.typography.bodySmall)
                        Spacer(Modifier.width(6.dp))
                        Switch(
                            checked = app.showOnDesktop,
                            onCheckedChange = onToggleDesktop,
                            enabled = !busy,
                        )
                    }
                } else {
                    Text(
                        if (app.isSystem) "系统受保护（禁止卸载）" else "桌面状态由系统管理",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                if (app.canUninstall) {
                    OutlinedButton(
                        onClick = onUninstallClick,
                        enabled = !busy,
                    ) {
                        Text("卸载")
                    }
                } else {
                    TextButton(onClick = {}, enabled = false) {
                        Text("已锁定")
                    }
                }
            }
        }
    }
}

@Composable
private fun AmrPreviewDialog(
    previews: List<AmrPackagePreview>,
    rescueReady: Boolean,
    onToggle: (String) -> Unit,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val selectedCount = previews.count { it.selectedForInstall && !it.blacklisted && !it.coreProtected && it.error == null }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("安装包预检 (${previews.size})") },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 420.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                SeriousRiskWarningCard(compact = true)
                previews.forEach { p ->
                    val blocked = p.blacklisted || p.coreProtected || p.error != null
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        colors = CardDefaults.cardColors(
                            containerColor = if (blocked) {
                                MaterialTheme.colorScheme.errorContainer
                            } else {
                                MaterialTheme.colorScheme.surfaceVariant
                            }
                        ),
                    ) {
                        Row(
                            modifier = Modifier.padding(10.dp),
                            verticalAlignment = Alignment.Top,
                        ) {
                            if (previews.size > 1) {
                                Checkbox(
                                    checked = p.selectedForInstall && !blocked,
                                    onCheckedChange = { onToggle(p.uriString) },
                                    enabled = !blocked,
                                )
                            }
                            Base64AppIcon(p.iconBase64, p.appName)
                            Spacer(Modifier.width(10.dp))
                            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(p.appName, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyMedium)
                                if (p.appid.isNotEmpty()) {
                                    Text(
                                        "${p.appid} · v${p.version} · ${formatByteSize(p.fileSize)}",
                                        fontFamily = FontFamily.Monospace,
                                        fontSize = 10.sp,
                                    )
                                }
                                if (p.existingVersion != null && !blocked) {
                                    BadgePill(
                                        "升级: v${p.existingVersion} → v${p.version}",
                                        MaterialTheme.colorScheme.primaryContainer,
                                        MaterialTheme.colorScheme.onPrimaryContainer,
                                    )
                                }
                                if (p.detectedAbis.isNotEmpty()) {
                                    Text(
                                        "原生库架构: ${p.detectedAbis.joinToString(", ")}" +
                                            if (p.certFileCount > 0) " · 含 cert(${p.certFileCount})" else "",
                                        style = MaterialTheme.typography.bodySmall,
                                        fontSize = 11.sp,
                                    )
                                }
                                when {
                                    p.blacklisted -> Text(
                                        "已拦截：${p.blacklistReason ?: "付费应用黑名单，禁止一键安装"}",
                                        color = MaterialTheme.colorScheme.error,
                                        style = MaterialTheme.typography.bodySmall,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                    p.coreProtected -> Text(
                                        "已拦截：${p.coreProtectedReason ?: "核心系统应用受保护"}",
                                        color = MaterialTheme.colorScheme.error,
                                        style = MaterialTheme.typography.bodySmall,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                    p.error != null -> Text(
                                        "解析失败：${p.error}",
                                        color = MaterialTheme.colorScheme.error,
                                        style = MaterialTheme.typography.bodySmall,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = rescueReady && selectedCount > 0,
            ) {
                Text(if (rescueReady) "确认安装 ($selectedCount)" else "请先进入救援模式")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("取消") }
        },
    )
}

@Composable
private fun Base64AppIcon(iconBase64: String?, fallbackLabel: String) {
    val bmp: ImageBitmap? = remember(iconBase64) {
        if (iconBase64.isNullOrBlank()) null
        else try {
            val bytes = Base64.decode(iconBase64, Base64.DEFAULT)
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
        } catch (_: Throwable) {
            null
        }
    }
    if (bmp != null) {
        Image(
            bitmap = bmp,
            contentDescription = fallbackLabel,
            contentScale = ContentScale.Crop,
            modifier = Modifier
                .size(44.dp)
                .clip(RoundedCornerShape(10.dp)),
        )
    } else {
        Box(
            modifier = Modifier
                .size(44.dp)
                .background(MaterialTheme.colorScheme.primaryContainer, RoundedCornerShape(10.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                fallbackLabel.take(1).uppercase(),
                fontWeight = FontWeight.Bold,
                color = MaterialTheme.colorScheme.onPrimaryContainer,
            )
        }
    }
}

@Composable
private fun BadgePill(text: String, bg: Color, fg: Color) {
    Surface(color = bg, shape = RoundedCornerShape(4.dp)) {
        Text(
            text = text,
            color = fg,
            fontSize = 10.sp,
            fontWeight = FontWeight.Medium,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
        )
    }
}

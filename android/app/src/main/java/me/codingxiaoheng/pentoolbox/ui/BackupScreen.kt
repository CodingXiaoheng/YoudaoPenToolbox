package me.codingxiaoheng.pentoolbox.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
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
import me.codingxiaoheng.pentoolbox.core.MtpEntryItem
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode
import me.codingxiaoheng.pentoolbox.core.formatByteSize

@Composable
fun BackupScreen(vm: MainViewModel) {
    val context = LocalContext.current
    val device by vm.device.collectAsState()
    val loading by vm.backupLoading.collectAsState()
    val logs by vm.backupLogs.collectAsState()
    val wholeImages by vm.backupWholeImages.collectAsState()
    val partImages by vm.backupPartImages.collectAsState()
    val transfer by vm.transferState.collectAsState()
    val lastChecksum by vm.lastChecksum.collectAsState()

    val selectedHandles = remember { mutableStateListOf<Long>() }
    var pendingSaveItem by remember { mutableStateOf<MtpEntryItem?>(null) }

    val saveSingleLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/octet-stream")
    ) { uri ->
        val item = pendingSaveItem
        pendingSaveItem = null
        if (uri != null && item != null) {
            vm.pullSingleToUri(item, uri)
        }
    }

    val saveBatchLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocumentTree()
    ) { treeUri ->
        if (treeUri != null) {
            val targets = partImages.filter { selectedHandles.contains(it.handle) }
            vm.pullBatchToTree(targets, treeUri)
        }
    }

    val rescueReady = device?.mode == UsbDeviceMode.RescueMtpAdb

    LaunchedEffect(rescueReady) {
        if (rescueReady && wholeImages.isEmpty() && partImages.isEmpty() && logs.isEmpty()) {
            vm.refreshBackupList()
        }
    }

    LazyColumn(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("固件备份与诊断日志 (Storage 2)", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                TextButton(
                    onClick = { vm.refreshBackupList() },
                    enabled = rescueReady && !loading,
                ) {
                    Text(if (loading) "加载中..." else "刷新")
                }
            }
        }

        if (transfer != null) {
            item {
                val t = transfer!!
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer),
                ) {
                    Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(t.title, fontWeight = FontWeight.SemiBold)
                        LinearProgressIndicator(
                            progress = { t.fraction },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                "${formatByteSize(t.transferred)} / ${formatByteSize(t.total)}  (${formatByteSize(t.speedBytesPerSec)}/s)",
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                            )
                            TextButton(onClick = { vm.cancelTransfer() }) {
                                Text("取消")
                            }
                        }
                    }
                }
            }
        }

        if (lastChecksum != null) {
            item {
                val (fname, sha) = lastChecksum!!
                Card(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("最近完成: $fname", style = MaterialTheme.typography.labelLarge)
                            Text(
                                "SHA-256: $sha",
                                fontFamily = FontFamily.Monospace,
                                fontSize = 10.sp,
                                lineHeight = 13.sp,
                            )
                        }
                        TextButton(onClick = { copyText(context, "SHA-256", sha) }) {
                            Text("复制")
                        }
                    }
                }
            }
        }

        if (!rescueReady) {
            item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        "请先在“救援引导”页面启动进入救援模式 (2207:0011)，然后即可浏览并流式备份固件镜像与日志。",
                        modifier = Modifier.padding(16.dp),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
        } else {
            // Diagnostic Logs
            item {
                Text("设备诊断日志", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
            }
            if (logs.isEmpty() && !loading) {
                item { Text("暂无日志文件", style = MaterialTheme.typography.bodySmall) }
            } else {
                items(logs, key = { "log-${it.handle}" }) { item ->
                    Card(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { vm.openTextPreview(item, editable = false) },
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 14.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(item.fullPath.ifEmpty { item.name }, style = MaterialTheme.typography.bodyMedium)
                                Text(formatByteSize(item.size), style = MaterialTheme.typography.bodySmall)
                            }
                            Row {
                                TextButton(onClick = { vm.openTextPreview(item, editable = false) }) {
                                    Text("查看")
                                }
                                TextButton(
                                    onClick = {
                                        pendingSaveItem = item
                                        saveSingleLauncher.launch(item.name)
                                    },
                                    enabled = transfer == null,
                                ) {
                                    Text("导出")
                                }
                            }
                        }
                    }
                }
            }

            // Whole-disk & Bootchain Images
            item {
                Spacer(Modifier.height(4.dp))
                Text("整盘与引导链镜像（流式 >4 GiB 安全）", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
            }
            items(wholeImages, key = { "whole-${it.handle}" }) { item ->
                Card(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(item.name, fontWeight = FontWeight.Medium, fontFamily = FontFamily.Monospace, fontSize = 13.sp)
                            Text(formatByteSize(item.size), style = MaterialTheme.typography.bodySmall)
                        }
                        Button(
                            onClick = {
                                pendingSaveItem = item
                                saveSingleLauncher.launch(item.name)
                            },
                            enabled = transfer == null,
                        ) {
                            Text("导出")
                        }
                    }
                }
            }

            // Per-partition Images
            item {
                Spacer(Modifier.height(4.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("单分区镜像 (${partImages.size})", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                    if (selectedHandles.isNotEmpty()) {
                        Button(
                            onClick = { saveBatchLauncher.launch(null) },
                            enabled = transfer == null,
                        ) {
                            Text("批量导出 (${selectedHandles.size})")
                        }
                    }
                }
            }
            items(partImages, key = { "part-${it.handle}" }) { item ->
                val checked = selectedHandles.contains(item.handle)
                Card(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 8.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(
                            checked = checked,
                            onCheckedChange = { now ->
                                if (now) selectedHandles.add(item.handle) else selectedHandles.remove(item.handle)
                            },
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(item.name, fontFamily = FontFamily.Monospace, fontSize = 13.sp)
                            Text(formatByteSize(item.size), style = MaterialTheme.typography.bodySmall)
                        }
                        OutlinedButton(
                            onClick = {
                                pendingSaveItem = item
                                saveSingleLauncher.launch(item.name)
                            },
                            enabled = transfer == null,
                        ) {
                            Text("导出")
                        }
                    }
                }
            }
        }
    }
}

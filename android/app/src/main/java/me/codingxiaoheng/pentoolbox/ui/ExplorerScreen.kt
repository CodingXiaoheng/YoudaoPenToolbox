package me.codingxiaoheng.pentoolbox.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import me.codingxiaoheng.pentoolbox.core.MtpEntryItem
import me.codingxiaoheng.pentoolbox.core.NativeBridge
import me.codingxiaoheng.pentoolbox.core.UsbDeviceMode
import me.codingxiaoheng.pentoolbox.core.formatByteSize

@Composable
fun ExplorerScreen(vm: MainViewModel) {
    val device by vm.device.collectAsState()
    val loading by vm.explorerLoading.collectAsState()
    val breadcrumbs by vm.breadcrumbs.collectAsState()
    val entries by vm.explorerEntries.collectAsState()
    val transfer by vm.transferState.collectAsState()

    var showMkdirDialog by remember { mutableStateOf(false) }
    var newDirName by remember { mutableStateOf("") }
    var renameTarget by remember { mutableStateOf<MtpEntryItem?>(null) }
    var renameValue by remember { mutableStateOf("") }
    var deleteTarget by remember { mutableStateOf<MtpEntryItem?>(null) }
    var pendingDownload by remember { mutableStateOf<MtpEntryItem?>(null) }

    val downloadLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("*/*")
    ) { uri ->
        val item = pendingDownload
        pendingDownload = null
        if (uri != null && item != null) {
            vm.pullSingleToUri(item, uri)
        }
    }

    val uploadLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) {
            vm.uploadFileFromUri(uri)
        }
    }

    val rescueReady = device?.mode == UsbDeviceMode.RescueMtpAdb
    val inPartitionRoot = breadcrumbs.last().parentHandle == NativeBridge.ROOT_PARENT_HANDLE

    LaunchedEffect(rescueReady) {
        if (rescueReady && entries.isEmpty()) {
            vm.refreshExplorer()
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
            Text("分区文件管理 (Storage 1)", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Row {
                if (!inPartitionRoot) {
                    TextButton(onClick = { vm.navigateUpExplorer() }) { Text("上级") }
                }
                TextButton(
                    onClick = { vm.refreshExplorer() },
                    enabled = rescueReady && !loading,
                ) {
                    Text(if (loading) "刷新中..." else "刷新")
                }
            }
        }

        // Breadcrumbs
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            breadcrumbs.forEachIndexed { idx, node ->
                AssistChip(
                    onClick = { vm.navigateBreadcrumb(idx) },
                    label = { Text(node.label) },
                )
            }
        }

        if (!inPartitionRoot && rescueReady) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { uploadLauncher.launch(arrayOf("*/*")) },
                    enabled = transfer == null,
                ) { Text("上传文件") }
                OutlinedButton(
                    onClick = {
                        newDirName = ""
                        showMkdirDialog = true
                    },
                    enabled = transfer == null,
                ) { Text("新建文件夹") }
            }
        }

        if (transfer != null) {
            val t = transfer!!
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("${t.title}: ${formatByteSize(t.transferred)} / ${formatByteSize(t.total)}", style = MaterialTheme.typography.bodySmall)
                LinearProgressIndicator(progress = { t.fraction }, modifier = Modifier.fillMaxWidth())
            }
        }

        if (!rescueReady) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Text(
                    "请先进入救援模式 (2207:0011) 后浏览和编辑设备分区文件。",
                    modifier = Modifier.padding(16.dp),
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(entries, key = { "fs-${it.handle}" }) { entry ->
                    var menuOpen by remember { mutableStateOf(false) }
                    Card(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable {
                                if (entry.isDir) {
                                    vm.enterExplorerDir(entry)
                                } else {
                                    vm.openTextPreview(entry, editable = !entry.readOnly)
                                }
                            },
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = if (entry.isDir) "[DIR] ${entry.name}" else entry.name,
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = if (entry.isDir) FontWeight.SemiBold else FontWeight.Normal,
                                    fontSize = 13.sp,
                                )
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    if (!entry.isDir) {
                                        Text(formatByteSize(entry.size), style = MaterialTheme.typography.bodySmall)
                                    }
                                    Text(
                                        if (entry.readOnly) "RO" else "RW",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (entry.readOnly) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.secondary,
                                    )
                                }
                            }
                            Spacer(Modifier.width(4.dp))
                            Column {
                                TextButton(onClick = { menuOpen = true }) { Text("操作") }
                                DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                                    if (!entry.isDir) {
                                        DropdownMenuItem(
                                            text = { Text(if (entry.readOnly) "查看文本" else "查看 / 编辑") },
                                            onClick = {
                                                menuOpen = false
                                                vm.openTextPreview(entry, editable = !entry.readOnly)
                                            },
                                        )
                                        DropdownMenuItem(
                                            text = { Text("下载到手机") },
                                            onClick = {
                                                menuOpen = false
                                                pendingDownload = entry
                                                downloadLauncher.launch(entry.name)
                                            },
                                        )
                                    }
                                    if (!inPartitionRoot && !entry.readOnly) {
                                        DropdownMenuItem(
                                            text = { Text("重命名") },
                                            onClick = {
                                                menuOpen = false
                                                renameTarget = entry
                                                renameValue = entry.name
                                            },
                                        )
                                        DropdownMenuItem(
                                            text = { Text("删除") },
                                            onClick = {
                                                menuOpen = false
                                                deleteTarget = entry
                                            },
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (showMkdirDialog) {
        AlertDialog(
            onDismissRequest = { showMkdirDialog = false },
            title = { Text("新建文件夹") },
            text = {
                OutlinedTextField(
                    value = newDirName,
                    onValueChange = { newDirName = it },
                    label = { Text("文件夹名称") },
                    singleLine = true,
                )
            },
            confirmButton = {
                Button(onClick = {
                    showMkdirDialog = false
                    vm.createDirectory(newDirName)
                }) { Text("创建") }
            },
            dismissButton = {
                TextButton(onClick = { showMkdirDialog = false }) { Text("取消") }
            },
        )
    }

    if (renameTarget != null) {
        val target = renameTarget!!
        AlertDialog(
            onDismissRequest = { renameTarget = null },
            title = { Text("重命名 ${target.name}") },
            text = {
                OutlinedTextField(
                    value = renameValue,
                    onValueChange = { renameValue = it },
                    label = { Text("新名称") },
                    singleLine = true,
                )
            },
            confirmButton = {
                Button(onClick = {
                    renameTarget = null
                    vm.renameEntry(target, renameValue)
                }) { Text("确定") }
            },
            dismissButton = {
                TextButton(onClick = { renameTarget = null }) { Text("取消") }
            },
        )
    }

    if (deleteTarget != null) {
        val target = deleteTarget!!
        AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text("确认删除") },
            text = { Text("确定要删除 ${target.name} 吗？此操作会直接修改设备分区。") },
            confirmButton = {
                Button(onClick = {
                    deleteTarget = null
                    vm.deleteEntry(target)
                }) { Text("删除") }
            },
            dismissButton = {
                TextButton(onClick = { deleteTarget = null }) { Text("取消") }
            },
        )
    }
}

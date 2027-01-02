package com.routerxray.panel

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.core.content.ContextCompat
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import java.io.File
import java.util.UUID

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SshClient.init(applicationContext)
        AppUpdater.scheduleBackgroundChecks(applicationContext)
        enableEdgeToEdge()
        setContent {
            var darkModeOverride by remember { mutableStateOf<Boolean?>(null) }
            val darkTheme = darkModeOverride ?: isSystemInDarkTheme()
            PixelMaterial3Theme(darkTheme = darkTheme) {
                RouterPanelApp(
                    darkTheme = darkTheme,
                    onToggleTheme = { darkModeOverride = !darkTheme }
                )
            }
        }
    }
}

@Composable
fun PixelMaterial3Theme(
    darkTheme: Boolean,
    content: @Composable () -> Unit
) {
    val context = LocalContext.current
    val colorScheme = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        }
        darkTheme -> darkColorScheme()
        else -> lightColorScheme()
    }
    MaterialTheme(colorScheme = colorScheme, content = content)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RouterPanelApp(
    darkTheme: Boolean,
    onToggleTheme: () -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val snackbarHostState = remember { SnackbarHostState() }

    var state by remember { mutableStateOf(StateStore.load(context)) }
    var routerStatus by remember { mutableStateOf<RouterStatus?>(null) }
    var diagReport by remember { mutableStateOf<DiagReport?>(null) }
    var pingMap by remember { mutableStateOf<Map<String, Long?>>(emptyMap()) }
    var busyMessage by remember { mutableStateOf<String?>(null) }
    var selectedTab by remember { mutableIntStateOf(0) }
    var lastLog by remember { mutableStateOf("Готово к работе. Введите SSH-данные роутера и нажмите «Проверить».") }
    var mtgLink by remember { mutableStateOf("") }

    var updateInfo by remember { mutableStateOf<UpdateInfo?>(null) }
    var updateDismissed by remember { mutableStateOf(false) }
    var updateChecking by remember { mutableStateOf(false) }
    var updateDownloading by remember { mutableStateOf(false) }
    var updateDownloadedBytes by remember { mutableLongStateOf(0L) }
    var updateTotalBytes by remember { mutableLongStateOf(0L) }
    var downloadedApkFile by remember { mutableStateOf<File?>(null) }

    var showBugDialog by remember { mutableStateOf(false) }
    var showChangelogDialog by remember { mutableStateOf(false) }
    var wizardResult by remember { mutableStateOf<RouterWizardResult?>(null) }
    var bugText by remember { mutableStateOf("") }
    var bugContact by remember { mutableStateOf("") }
    var bugIncludeLogs by remember { mutableStateOf(true) }
    var bugMediaUris by remember { mutableStateOf<List<Uri>>(emptyList()) }
    var bugSending by remember { mutableStateOf(false) }

    val mediaPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) {
            bugMediaUris = (bugMediaUris + uris).distinct().take(5)
        }
    }

    val notifPermLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) { granted ->
        if (granted) {
            updateInfo?.let { if (it.hasUpdate) AppUpdater.showUpdateNotification(context, it) }
        }
    }

    fun updateState(transform: (AppState) -> AppState) {
        val next = transform(state)
        state = next
        StateStore.save(context, next)
    }

    fun showMsg(msg: String) {
        val ts = java.text.SimpleDateFormat("HH:mm:ss", java.util.Locale.getDefault()).format(java.util.Date())
        lastLog = "[$ts] $msg\n\n$lastLog".take(16000)
        scope.launch { snackbarHostState.showSnackbar(msg, duration = SnackbarDuration.Short) }
    }

    fun checkUpdates(manual: Boolean) {
        if (updateChecking || updateDownloading) return
        scope.launch {
            updateChecking = true
            try {
                val info = AppUpdater.checkForUpdate()
                updateInfo = info
                if (info.hasUpdate) {
                    updateDismissed = false
                    AppUpdater.showUpdateNotification(context, info)
                    if (manual) showMsg("Доступно обновление v${info.latestVersion}!")
                } else if (manual) {
                    showMsg("Установлена последняя версия v${info.currentVersion}")
                }
            } catch (e: Exception) {
                if (manual) showMsg("Не удалось проверить обновления: ${e.message}")
            } finally {
                updateChecking = false
            }
        }
    }

    fun downloadAndInstallUpdate() {
        val info = updateInfo ?: return
        val existing = downloadedApkFile
        if (existing != null && existing.exists()) {
            val launched = AppUpdater.installApk(context, existing)
            if (!launched) {
                showMsg("Разрешите установку из этого источника в настройках и нажмите «Установить APK» снова.")
            }
            return
        }
        val url = info.apkUrl
        if (url.isNullOrBlank()) {
            showMsg("В релизе v${info.latestVersion} не найден APK-файл.")
            return
        }
        scope.launch {
            updateDownloading = true
            updateDownloadedBytes = 0L
            updateTotalBytes = 0L
            try {
                val apk = AppUpdater.downloadApk(context, url) { dl, total ->
                    updateDownloadedBytes = dl
                    updateTotalBytes = total
                }
                downloadedApkFile = apk
                val launched = AppUpdater.installApk(context, apk)
                if (launched) {
                    showMsg("APK v${info.latestVersion} скачан — подтвердите установку.")
                } else {
                    showMsg("Разрешите установку из этого источника и нажмите «Установить APK» снова.")
                }
            } catch (e: Exception) {
                showMsg("Ошибка загрузки APK: ${e.message}")
            } finally {
                updateDownloading = false
            }
        }
    }

    LaunchedEffect(Unit) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notifPermLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
        if (state.servers.isEmpty() && state.router.host == "192.168.50.1") {
            val gw = SshClient.detectWifiGateway()
            if (!gw.isNullOrBlank() && gw != state.router.host) {
                updateState { it.copy(router = it.router.copy(host = gw)) }
                showMsg("Автоматически найден IP роутера: $gw")
            }
        }
        checkUpdates(manual = false)
    }

    fun runTask(label: String, block: suspend () -> String) {
        scope.launch {
            busyMessage = label
            try {
                val res = block()
                showMsg(res)
            } catch (e: Exception) {
                showMsg("Ошибка: ${e.message ?: e.javaClass.simpleName}")
            } finally {
                busyMessage = null
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(
                            text = when (selectedTab) {
                                0 -> "Router Xray Panel"
                                1 -> "Серверы VLESS"
                                2 -> "Zapret · Вся сеть"
                                else -> "Диагностика"
                            },
                            fontWeight = FontWeight.SemiBold
                        )
                        routerStatus?.let {
                            val mdl = if (it.routerModel.isNotBlank()) "${it.routerModel} · " else ""
                            Text(
                                text = "$mdl${it.platform} (${it.arch}) · ${if (it.xrayRunning) "VPN активен" else "VPN выкл"}",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                },
                actions = {
                    IconButton(onClick = { showChangelogDialog = true }) {
                        Icon(
                            imageVector = Icons.Rounded.History,
                            contentDescription = "История изменений"
                        )
                    }
                    IconButton(onClick = { showBugDialog = true }) {
                        Icon(
                            imageVector = Icons.Rounded.BugReport,
                            contentDescription = "Сообщить о баге"
                        )
                    }
                    IconButton(
                        onClick = { checkUpdates(manual = true) },
                        enabled = !updateChecking && !updateDownloading
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.SystemUpdate,
                            contentDescription = "Проверить обновления",
                            tint = if (updateInfo?.hasUpdate == true) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                LocalContentColor.current
                            }
                        )
                    }
                    IconButton(onClick = onToggleTheme) {
                        Icon(
                            imageVector = if (darkTheme) Icons.Rounded.LightMode else Icons.Rounded.DarkMode,
                            contentDescription = "Тема"
                        )
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = MaterialTheme.colorScheme.surface
                )
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
        bottomBar = {
            NavigationBar {
                NavigationBarItem(
                    selected = selectedTab == 0,
                    onClick = { selectedTab = 0 },
                    icon = { Icon(Icons.Rounded.Router, contentDescription = null) },
                    label = { Text("Роутер") }
                )
                NavigationBarItem(
                    selected = selectedTab == 1,
                    onClick = { selectedTab = 1 },
                    icon = { Icon(Icons.Rounded.Dns, contentDescription = null) },
                    label = { Text("Серверы") }
                )
                NavigationBarItem(
                    selected = selectedTab == 2,
                    onClick = { selectedTab = 2 },
                    icon = { Icon(Icons.Rounded.Shield, contentDescription = null) },
                    label = { Text("Zapret") }
                )
                NavigationBarItem(
                    selected = selectedTab == 3,
                    onClick = { selectedTab = 3 },
                    icon = { Icon(Icons.Rounded.HealthAndSafety, contentDescription = null) },
                    label = { Text("Диагн.") }
                )
            }
        }
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
        ) {
            if (busyMessage != null) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                Surface(
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(
                        text = busyMessage ?: "",
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSecondaryContainer
                    )
                }
            }

            val upd = updateInfo
            if (upd != null && upd.hasUpdate && !updateDismissed) {
                ElevatedCard(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                    shape = RoundedCornerShape(20.dp),
                    colors = CardDefaults.elevatedCardColors(
                        containerColor = MaterialTheme.colorScheme.primaryContainer
                    )
                ) {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.weight(1f)
                            ) {
                                Icon(
                                    Icons.Rounded.SystemUpdate,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onPrimaryContainer
                                )
                                Column {
                                    Text(
                                        text = "Доступно обновление v${upd.latestVersion}",
                                        style = MaterialTheme.typography.titleSmall,
                                        fontWeight = FontWeight.SemiBold,
                                        color = MaterialTheme.colorScheme.onPrimaryContainer
                                    )
                                    Text(
                                        text = "Текущая версия: v${upd.currentVersion}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.8f)
                                    )
                                }
                            }
                            if (!updateDownloading) {
                                IconButton(
                                    onClick = { updateDismissed = true },
                                    modifier = Modifier.size(32.dp)
                                ) {
                                    Icon(
                                        Icons.Rounded.Close,
                                        contentDescription = "Скрыть",
                                        tint = MaterialTheme.colorScheme.onPrimaryContainer
                                    )
                                }
                            }
                        }

                        if (upd.notes.isNotBlank() && !updateDownloading) {
                            Text(
                                text = upd.notes,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.9f)
                            )
                        }

                        if (updateDownloading) {
                            val progress = if (updateTotalBytes > 0L) {
                                (updateDownloadedBytes.toFloat() / updateTotalBytes.toFloat()).coerceIn(0f, 1f)
                            } else null
                            if (progress != null) {
                                LinearProgressIndicator(
                                    progress = { progress },
                                    modifier = Modifier.fillMaxWidth()
                                )
                                val dlMb = updateDownloadedBytes / (1024.0 * 1024.0)
                                val totMb = updateTotalBytes / (1024.0 * 1024.0)
                                Text(
                                    text = "Скачивание APK: %.1f / %.1f МБ (%d%%)".format(dlMb, totMb, (progress * 100).toInt()),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onPrimaryContainer
                                )
                            } else {
                                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                                val dlMb = updateDownloadedBytes / (1024.0 * 1024.0)
                                Text(
                                    text = "Скачивание APK: %.1f МБ...".format(dlMb),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onPrimaryContainer
                                )
                            }
                        } else {
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Button(
                                    onClick = { downloadAndInstallUpdate() },
                                    modifier = Modifier.weight(1f)
                                ) {
                                    Icon(Icons.Rounded.Download, contentDescription = null, modifier = Modifier.size(18.dp))
                                    Spacer(Modifier.width(6.dp))
                                    Text(if (downloadedApkFile != null) "Установить APK" else "Скачать и установить")
                                }
                            }
                        }
                    }
                }
            }

            when (selectedTab) {
                0 -> RouterTab(
                    state = state,
                    status = routerStatus,
                    lastLog = lastLog,
                    onRouterChange = { cfg -> updateState { it.copy(router = cfg) } },
                    onProbe = {
                        runTask("Подключение к роутеру по SSH...") {
                            val st = RouterEngine.probeRouter(state.router)
                            routerStatus = st
                            if (st.wifiInterfaces.isNotEmpty() && st.wifiInterfaces.none { it.iface == state.router.wifiInterface }) {
                                val iot = st.wifiInterfaces.firstOrNull { it.ssid.contains("iot", ignoreCase = true) }
                                    ?: st.wifiInterfaces.first()
                                updateState { it.copy(router = it.router.copy(wifiInterface = iot.iface)) }
                            }
                            var syncMsg = ""
                            if (state.servers.isEmpty()) {
                                try {
                                    val (synced, sm) = RouterEngine.pullSyncFromRouter(state)
                                    if (synced.servers.isNotEmpty()) {
                                        updateState { synced }
                                        syncMsg = "\n$sm"
                                    }
                                } catch (_: Exception) {}
                            }
                            "Роутер проверен: ${st.platform} (${st.arch}), свободно ${st.storageFree}$syncMsg"
                        }
                    },
                    onSyncPull = {
                        runTask("Подтягиваю подписки и подключения с роутера...") {
                            val (synced, msg) = RouterEngine.pullSyncFromRouter(state)
                            updateState { synced }
                            msg
                        }
                    },
                    onSyncPush = {
                        runTask("Сохраняю подписки и серверы на роутер...") {
                            RouterEngine.pushSyncToRouter(state)
                        }
                    },
                    onInstallXray = {
                        runTask("Скачиваю Xray-core с GitHub и загружаю на роутер...") {
                            val msg = RouterEngine.installXray(state.router)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onStartVpn = {
                        runTask("Запускаю Xray VPN...") {
                            val msg = RouterEngine.startVpn(state.router)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onStopVpn = {
                        runTask("Останавливаю Xray VPN...") {
                            val msg = RouterEngine.stopVpn(state.router)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onAutostart = { enable ->
                        runTask(if (enable) "Настраиваю автозапуск..." else "Отключаю автозапуск...") {
                            RouterEngine.configureAutostart(state.router, enable)
                        }
                    },
                    onCheckIp = {
                        runTask("Проверяю внешний IP роутера...") {
                            RouterEngine.checkRouterIp(state.router)
                        }
                    },
                    onRunWizard = {
                        runTask("Определяю роутер и проверяю порт SSH...") {
                            val res = RouterWizard.detect(state.router)
                            if (res.host.isNotBlank() && res.host != state.router.host) {
                                updateState { it.copy(router = it.router.copy(host = res.host)) }
                            }
                            wizardResult = res
                            "Мастер: ${res.brand} (${res.host}, SSH: ${if (res.sshOpen) "открыт" else "закрыт"})"
                        }
                    }
                )

                1 -> ServersTab(
                    state = state,
                    pingMap = pingMap,
                    onAddSub = { url ->
                        runTask("Загружаю подписку...") {
                            val subId = UUID.randomUUID().toString().replace("-", "")
                            val nodes = VlessEngine.fetchSubscription(url, subId)
                            updateState { s ->
                                s.copy(
                                    subscriptions = s.subscriptions + SubscriptionItem(subId, url.substringAfter("://").take(26), url, nodes.size),
                                    servers = s.servers + nodes
                                )
                            }
                            "Добавлено серверов: ${nodes.size}"
                        }
                    },
                    onAddVless = { uri ->
                        val node = VlessEngine.parseVlessUri(uri, "manual")
                        if (node != null) {
                            updateState { it.copy(servers = it.servers + node) }
                            showMsg("Сервер «${node.name}» добавлен")
                        } else {
                            showMsg("Некорректная ссылка vless://")
                        }
                    },
                    onDeleteSub = { subId ->
                        updateState { s ->
                            s.copy(
                                subscriptions = s.subscriptions.filterNot { it.id == subId },
                                servers = s.servers.filterNot { it.sourceId == subId }
                            )
                        }
                        showMsg("Подписка удалена")
                    },
                    onSetPrimary = { id ->
                        updateState { s ->
                            s.copy(
                                primaryServerId = id,
                                backupServerIds = s.backupServerIds.filterNot { it == id }
                            )
                        }
                    },
                    onToggleBackup = { id ->
                        updateState { s ->
                            if (s.primaryServerId == id) s
                            else if (id in s.backupServerIds) s.copy(backupServerIds = s.backupServerIds.filterNot { it == id })
                            else s.copy(backupServerIds = s.backupServerIds + id)
                        }
                    },
                    onPingAll = {
                        scope.launch {
                            if (state.servers.isEmpty()) {
                                showMsg("Нет серверов для пинга")
                                return@launch
                            }
                            busyMessage = "Пинг-тест ${state.servers.size} серверов..."
                            try {
                                val res = coroutineScope {
                                    state.servers.map { srv ->
                                        async { srv.id to VlessEngine.tcpPing(srv.address, srv.port) }
                                    }.awaitAll()
                                }.toMap()
                                pingMap = res
                                val best = state.servers
                                    .filter { res[it.id] != null }
                                    .minByOrNull { res[it.id] ?: Long.MAX_VALUE }
                                showMsg(
                                    if (best != null) "Готово! Самый быстрый: ${best.name} (${res[best.id]} ms)"
                                    else "Пинг завершён, доступных серверов не найдено"
                                )
                            } finally {
                                busyMessage = null
                            }
                        }
                    },
                    onPickFastest = {
                        val sorted = state.servers
                            .filter { pingMap[it.id] != null }
                            .sortedBy { pingMap[it.id] ?: Long.MAX_VALUE }
                        if (sorted.isEmpty()) {
                            showMsg("Сначала нажмите «Пинг всех»")
                        } else {
                            updateState { s ->
                                s.copy(
                                    primaryServerId = sorted.first().id,
                                    backupServerIds = sorted.drop(1).take(3).map { it.id }
                                )
                            }
                            showMsg("Выбран самый быстрый: ${sorted.first().name} + ${minOf(3, sorted.size - 1)} резерва")
                        }
                    },
                    onDeploy = {
                        val primary = state.servers.firstOrNull { it.id == state.primaryServerId }
                        if (primary == null) {
                            showMsg("Сначала выберите Основной сервер")
                        } else {
                            val backups = state.backupServerIds.mapNotNull { bid -> state.servers.firstOrNull { it.id == bid } }
                            runTask("Применяю серверы на роутер...") {
                                val msg = RouterEngine.deployServers(
                                    state.router, primary, backups, state.bypassRuDefault, state.customDirectDomains
                                )
                                try { RouterEngine.pushSyncToRouter(state) } catch (_: Exception) {}
                                routerStatus = RouterEngine.probeRouter(state.router)
                                msg
                            }
                        }
                    },
                    onDeployJson = { rawJson ->
                        runTask("Загружаю JSON-конфиг на роутер...") {
                            val msg = RouterEngine.deployCustomJson(
                                state.router, rawJson, state.bypassRuDefault, state.customDirectDomains
                            )
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    }
                )

                2 -> ZapretTab(
                    status = routerStatus,
                    lastLog = lastLog,
                    mtgLink = mtgLink,
                    onInstall = {
                        runTask("Скачиваю bol-van/zapret (nfqws) и ставлю на роутер...") {
                            val msg = RouterEngine.installZapret(state.router)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onStart = { preset, custom ->
                        runTask("Запускаю Zapret на всю сеть...") {
                            val msg = RouterEngine.startZapret(state.router, preset, custom)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onStop = {
                        runTask("Останавливаю Zapret...") {
                            val msg = RouterEngine.stopZapret(state.router)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onTgAllNet = { enable ->
                        runTask(if (enable) "Включаю Telegram на всю сеть..." else "Отключаю Telegram на всю сеть...") {
                            RouterEngine.enableTelegramAllNetwork(state.router, enable)
                        }
                    },
                    onInstallMtg = {
                        runTask("Скачиваю MTProto-прокси (mtg) и загружаю на роутер...") {
                            RouterEngine.installMtg(state.router)
                        }
                    },
                    onStartMtg = { port, domain, useXray ->
                        runTask("Запускаю MTProto-прокси (mtg)...") {
                            val (msg, link) = RouterEngine.startMtg(state.router, port, domain, useXray)
                            mtgLink = link
                            "$msg\n$link"
                        }
                    },
                    onStopMtg = {
                        runTask("Останавливаю MTProto-прокси...") {
                            RouterEngine.stopMtg(state.router)
                        }
                    }
                )

                3 -> DiagnosticsTab(
                    state = state,
                    report = diagReport,
                    onDiagnose = {
                        runTask("Анализирую память, правила и логи роутера...") {
                            val rep = RouterEngine.diagnoseRouter(state.router)
                            diagReport = rep
                            "Диагностика завершена: ОЗУ ${rep.ramFreeMb}/${rep.ramTotalMb} МБ"
                        }
                    },
                    onRunFix = { action ->
                        runTask("Выполняю автофикс ($action)...") {
                            val msg = RouterEngine.runAutoFix(state.router, action)
                            diagReport = RouterEngine.diagnoseRouter(state.router)
                            routerStatus = RouterEngine.probeRouter(state.router)
                            msg
                        }
                    },
                    onSaveSplit = { bypassRu, domains ->
                        updateState { it.copy(bypassRuDefault = bypassRu, customDirectDomains = domains) }
                        showMsg("Исключения сохранены — примените сервер на роутер")
                    }
                )
            }
        }
    }

    if (showBugDialog) {
        AlertDialog(
            onDismissRequest = { if (!bugSending) showBugDialog = false },
            icon = { Icon(Icons.Rounded.BugReport, contentDescription = null) },
            title = { Text("Сообщить о баге") },
            text = {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Text(
                        "Опишите ошибку и прикрепите скриншоты или видео — отчёт сразу придёт разработчику в Telegram.",
                        style = MaterialTheme.typography.bodySmall
                    )
                    OutlinedTextField(
                        value = bugText,
                        onValueChange = { bugText = it },
                        label = { Text("Что случилось?") },
                        placeholder = { Text("Например: Zapret не открывает YouTube...") },
                        minLines = 3,
                        maxLines = 6,
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = bugContact,
                        onValueChange = { bugContact = it },
                        label = { Text("Ваш Telegram @username (необяз.)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text("Прикрепить подробные логи (приложение + роутер)", style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                        Switch(checked = bugIncludeLogs, onCheckedChange = { bugIncludeLogs = it })
                    }
                    FilledTonalButton(
                        onClick = { mediaPicker.launch(arrayOf("image/*", "video/*")) },
                        enabled = !bugSending && bugMediaUris.size < 5,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Icon(Icons.Rounded.AttachFile, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Прикрепить фото / видео (${bugMediaUris.size}/5)")
                    }
                    bugMediaUris.forEach { uri ->
                        val fname = remember(uri) { BugReporter.getFileName(context, uri) }
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Icon(Icons.Rounded.AttachFile, contentDescription = null, modifier = Modifier.size(16.dp))
                            Text(
                                text = fname,
                                style = MaterialTheme.typography.labelSmall,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f)
                            )
                            IconButton(
                                onClick = { bugMediaUris = bugMediaUris - uri },
                                enabled = !bugSending,
                                modifier = Modifier.size(28.dp)
                            ) {
                                Icon(Icons.Rounded.Close, contentDescription = "Убрать", modifier = Modifier.size(16.dp))
                            }
                        }
                    }
                    if (bugSending) {
                        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                    }
                }
            },
            confirmButton = {
                Button(
                    enabled = !bugSending && (bugText.isNotBlank() || bugMediaUris.isNotEmpty()),
                    onClick = {
                        scope.launch {
                            bugSending = true
                            try {
                                val platStr = routerStatus?.let {
                                    val mdl = if (it.routerModel.isNotBlank()) "${it.routerModel} · " else ""
                                    "$mdl${it.platform} ${it.arch} (${it.storageFree})"
                                } ?: "Не подключён"
                                val logsStr = if (bugIncludeLogs) {
                                    buildString {
                                        appendLine("=== APP STATE SUMMARY ===")
                                        appendLine("Router host: ${state.router.host}:${state.router.port}, wifiInterface: ${state.router.wifiInterface}")
                                        appendLine("Servers: ${state.servers.size}, Subs: ${state.subscriptions.size}, Backups: ${state.backupServerIds.size}, BypassRU: ${state.bypassRuDefault}")
                                        routerStatus?.let { st ->
                                            appendLine("Router model: ${st.routerModel.ifBlank { "(не определена)" }}")
                                            appendLine("Status: platform=${st.platform}, arch=${st.arch}, baseDir=${st.baseDir}, storage=${st.storageFree}")
                                            appendLine("Xray: installed=${st.xrayInstalled}, running=${st.xrayRunning}")
                                            appendLine("Zapret: installed=${st.zapretInstalled}, running=${st.zapretRunning}, nfqueue=${st.nfqueueSupported}")
                                            appendLine("WiFi ifaces: ${st.wifiInterfaces.joinToString { "${it.iface}(${it.ssid})" }}")
                                        }
                                        appendLine("\n=== APP EVENTS LOG ===")
                                        appendLine(lastLog)
                                        diagReport?.let { d ->
                                            appendLine("\n=== LAST DIAG REPORT ===")
                                            appendLine("RAM: ${d.ramFreeMb}/${d.ramTotalMb}MB, JFFS: ${d.jffsFreeMb}MB, OOM: ${d.oomCount}, EBT: ${d.ebtRules}, NAT: ${d.natRules}, PKTS: ${d.ebtPackets}")
                                        }
                                        appendLine("\n=== LIVE ROUTER SSH DUMP ===")
                                        try {
                                            val dump = RouterEngine.collectFullDebugLogs(state.router)
                                            appendLine(dump)
                                        } catch (sshErr: Exception) {
                                            appendLine("(Роутер недоступен по SSH при отправке репорта: ${sshErr.message})")
                                        }
                                    }
                                } else ""
                                val res = BugReporter.sendReport(
                                    context = context,
                                    text = bugText,
                                    contact = bugContact,
                                    platform = platStr,
                                    logs = logsStr,
                                    mediaUris = bugMediaUris
                                )
                                bugText = ""
                                bugMediaUris = emptyList()
                                showBugDialog = false
                                showMsg(res)
                            } catch (e: Exception) {
                                showMsg("Ошибка отправки: ${e.message}")
                            } finally {
                                bugSending = false
                            }
                        }
                    }
                ) {
                    Text(if (bugSending) "Отправка..." else "Отправить")
                }
            },
            dismissButton = {
                TextButton(enabled = !bugSending, onClick = { showBugDialog = false }) {
                    Text("Отмена")
                }
            }
        )
    }

    if (showChangelogDialog) {
        AlertDialog(
            onDismissRequest = { showChangelogDialog = false },
            icon = { Icon(Icons.Rounded.History, contentDescription = null) },
            title = { Text("История изменений (v${BuildConfig.VERSION_NAME})") },
            text = {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    AppUpdater.LOCAL_CHANGELOG.forEach { entry ->
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = "v${entry.version} — ${entry.title}",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.primary
                            )
                            entry.items.forEach { item ->
                                Text(
                                    text = "• $item",
                                    style = MaterialTheme.typography.bodySmall
                                )
                            }
                        }
                        HorizontalDivider()
                    }
                }
            },
            confirmButton = {
                Button(onClick = { showChangelogDialog = false }) {
                    Text("Закрыть")
                }
            }
        )
    }

    val wiz = wizardResult
    if (wiz != null) {
        AlertDialog(
            onDismissRequest = { wizardResult = null },
            icon = { Icon(Icons.Rounded.AutoFixHigh, contentDescription = null) },
            title = { Text("Мастер настройки роутера") },
            text = {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Card(
                        shape = RoundedCornerShape(14.dp),
                        colors = CardDefaults.cardColors(
                            containerColor = when (wiz.supportLevel) {
                                "supported" -> MaterialTheme.colorScheme.primaryContainer
                                "unsupported" -> MaterialTheme.colorScheme.errorContainer
                                else -> MaterialTheme.colorScheme.tertiaryContainer
                            }
                        ),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(wiz.brand, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.titleSmall)
                            Text(
                                "Адрес: ${wiz.host} · SSH: ${if (wiz.sshOpen) "открыт" else "закрыт"}",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace
                            )
                            Text(wiz.summary, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                    Text("Что нужно сделать:", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                    wiz.steps.forEachIndexed { idx, step ->
                        Text("${idx + 1}. $step", style = MaterialTheme.typography.bodySmall)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilledTonalButton(
                            onClick = {
                                try {
                                    context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(wiz.adminUrl)))
                                } catch (_: Exception) {}
                            },
                            modifier = Modifier.weight(1f)
                        ) {
                            Icon(Icons.Rounded.OpenInNew, null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("Админка")
                        }
                        if (!wiz.firmwareUrl.isNullOrBlank()) {
                            OutlinedButton(
                                onClick = {
                                    try {
                                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(wiz.firmwareUrl)))
                                    } catch (_: Exception) {}
                                },
                                modifier = Modifier.weight(1f)
                            ) {
                                Icon(Icons.Rounded.Download, null, modifier = Modifier.size(16.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("OpenWrt")
                            }
                        }
                    }
                }
            },
            confirmButton = {
                Button(onClick = { wizardResult = null }) {
                    Text("Понятно")
                }
            }
        )
    }
}

@Composable
fun RouterTab(
    state: AppState,
    status: RouterStatus?,
    lastLog: String,
    onRouterChange: (RouterConfig) -> Unit,
    onProbe: () -> Unit,
    onSyncPull: () -> Unit,
    onSyncPush: () -> Unit,
    onInstallXray: () -> Unit,
    onStartVpn: () -> Unit,
    onStopVpn: () -> Unit,
    onAutostart: (Boolean) -> Unit,
    onCheckIp: () -> Unit,
    onRunWizard: () -> Unit
) {
    var passVisible by remember { mutableStateOf(false) }
    val cfg = state.router

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        // Pixel Material 3 Status Hero Card
        Card(
            shape = RoundedCornerShape(24.dp),
            colors = CardDefaults.cardColors(
                containerColor = if (status?.xrayRunning == true)
                    MaterialTheme.colorScheme.primaryContainer
                else
                    MaterialTheme.colorScheme.surfaceContainerHigh
            ),
            modifier = Modifier.fillMaxWidth()
        ) {
            Column(modifier = Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Icon(
                        imageVector = if (status?.xrayRunning == true) Icons.Rounded.VerifiedUser else Icons.Rounded.Router,
                        contentDescription = null,
                        modifier = Modifier.size(28.dp)
                    )
                    Column {
                        Text(
                            text = when {
                                status == null -> "Роутер не проверен"
                                status.xrayRunning -> "VPN активен на роутере"
                                else -> "Роутер подключён · VPN выкл"
                            },
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold
                        )
                        Text(
                            text = status?.let {
                                "${it.platform} (${it.arch}) · Память: ${it.storageFree}"
                            } ?: "${cfg.host}:${cfg.port} · ${cfg.wifiInterface}",
                            style = MaterialTheme.typography.bodySmall
                        )
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = onStartVpn, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.PlayArrow, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Вкл VPN")
                    }
                    FilledTonalButton(onClick = onStopVpn, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.Stop, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Выкл")
                    }
                }
            }
        }

        // SSH Settings Card
        ElevatedCard(shape = RoundedCornerShape(22.dp), modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Подключение SSH", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = cfg.host,
                        onValueChange = { onRouterChange(cfg.copy(host = it)) },
                        label = { Text("IP роутера") },
                        singleLine = true,
                        trailingIcon = {
                            IconButton(onClick = {
                                val gw = SshClient.detectWifiGateway()
                                if (!gw.isNullOrBlank()) {
                                    onRouterChange(cfg.copy(host = gw))
                                }
                            }) {
                                Icon(Icons.Rounded.MyLocation, contentDescription = "Определить IP роутера")
                            }
                        },
                        modifier = Modifier.weight(2f)
                    )
                    OutlinedTextField(
                        value = cfg.port.toString(),
                        onValueChange = { v -> v.toIntOrNull()?.let { onRouterChange(cfg.copy(port = it)) } },
                        label = { Text("Порт") },
                        singleLine = true,
                        modifier = Modifier.weight(1f)
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = cfg.username,
                        onValueChange = { onRouterChange(cfg.copy(username = it)) },
                        label = { Text("Логин") },
                        singleLine = true,
                        modifier = Modifier.weight(1f)
                    )
                    OutlinedTextField(
                        value = cfg.password,
                        onValueChange = { onRouterChange(cfg.copy(password = it)) },
                        label = { Text("Пароль") },
                        singleLine = true,
                        visualTransformation = if (passVisible) VisualTransformation.None else PasswordVisualTransformation(),
                        trailingIcon = {
                            IconButton(onClick = { passVisible = !passVisible }) {
                                Icon(if (passVisible) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility, null)
                            }
                        },
                        modifier = Modifier.weight(1.4f)
                    )
                }
                OutlinedTextField(
                    value = cfg.wifiInterface,
                    onValueChange = { onRouterChange(cfg.copy(wifiInterface = it)) },
                    label = { Text("Целевой Wi-Fi интерфейс (напр. wl0.2)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )

                if (status != null && status.wifiInterfaces.isNotEmpty()) {
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        items(status.wifiInterfaces) { w ->
                            FilterChip(
                                selected = cfg.wifiInterface == w.iface,
                                onClick = { onRouterChange(cfg.copy(wifiInterface = w.iface)) },
                                label = { Text("${w.ssid} (${w.iface})") }
                            )
                        }
                    }
                }

                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilledTonalButton(onClick = onProbe, modifier = Modifier.weight(1f)) {
                        Text("Проверить")
                    }
                    Button(onClick = onInstallXray, modifier = Modifier.weight(1f)) {
                        Text("Установить Xray")
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = onCheckIp, modifier = Modifier.weight(1f)) {
                        Text("IP роутера")
                    }
                    OutlinedButton(onClick = { onAutostart(true) }, modifier = Modifier.weight(1f)) {
                        Text("Автозапуск")
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilledTonalButton(onClick = onSyncPull, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.CloudDownload, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("С роутера")
                    }
                    OutlinedButton(onClick = onSyncPush, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.CloudUpload, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("На роутер")
                    }
                }
                FilledTonalButton(onClick = onRunWizard, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Rounded.AutoFixHigh, null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Мастер настройки и совместимости роутера")
                }
            }
        }

        // Last Action Log
        Card(
            shape = RoundedCornerShape(18.dp),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
            modifier = Modifier.fillMaxWidth()
        ) {
            Column(modifier = Modifier.padding(14.dp)) {
                Text("События", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.height(6.dp))
                Text(
                    text = lastLog.take(700),
                    fontFamily = FontFamily.Monospace,
                    fontSize = 11.sp,
                    lineHeight = 15.sp
                )
            }
        }
    }
}

@Composable
fun ServersTab(
    state: AppState,
    pingMap: Map<String, Long?>,
    onAddSub: (String) -> Unit,
    onAddVless: (String) -> Unit,
    onDeleteSub: (String) -> Unit,
    onSetPrimary: (String) -> Unit,
    onToggleBackup: (String) -> Unit,
    onPingAll: () -> Unit,
    onPickFastest: () -> Unit,
    onDeploy: () -> Unit,
    onDeployJson: (String) -> Unit
) {
    var inputUrl by remember { mutableStateOf("") }
    var showJsonDialog by remember { mutableStateOf(false) }
    var rawJson by remember { mutableStateOf("") }

    if (showJsonDialog) {
        AlertDialog(
            onDismissRequest = { showJsonDialog = false },
            title = { Text("Загрузить Xray JSON") },
            text = {
                OutlinedTextField(
                    value = rawJson,
                    onValueChange = { rawJson = it },
                    label = { Text("Вставьте config.json") },
                    modifier = Modifier.fillMaxWidth().height(200.dp)
                )
            },
            confirmButton = {
                Button(onClick = {
                    showJsonDialog = false
                    if (rawJson.isNotBlank()) onDeployJson(rawJson)
                }) { Text("Загрузить на роутер") }
            },
            dismissButton = {
                TextButton(onClick = { showJsonDialog = false }) { Text("Отмена") }
            }
        )
    }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        item {
            ElevatedCard(shape = RoundedCornerShape(22.dp), modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = inputUrl,
                        onValueChange = { inputUrl = it },
                        label = { Text("Подписка https:// или ключ vless://") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            onClick = {
                                val t = inputUrl.trim()
                                if (t.startsWith("vless://")) onAddVless(t)
                                else if (t.startsWith("http")) onAddSub(t)
                                inputUrl = ""
                            },
                            modifier = Modifier.weight(1f)
                        ) { Text("Добавить") }
                        FilledTonalButton(onClick = { showJsonDialog = true }) {
                            Text("JSON")
                        }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilledTonalButton(onClick = onPingAll, modifier = Modifier.weight(1f)) {
                            Icon(Icons.Rounded.Speed, null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Пинг всех")
                        }
                        FilledTonalButton(onClick = onPickFastest, modifier = Modifier.weight(1f)) {
                            Icon(Icons.Rounded.AutoAwesome, null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Быстрейший")
                        }
                    }
                    Button(onClick = onDeploy, modifier = Modifier.fillMaxWidth()) {
                        Icon(Icons.Rounded.RocketLaunch, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Применить на роутер (${if (state.primaryServerId != null) "1 осн." else "0"} + ${state.backupServerIds.size} рез.)")
                    }
                }
            }
        }

        if (state.subscriptions.isNotEmpty()) {
            item {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(state.subscriptions) { sub ->
                        InputChip(
                            selected = false,
                            onClick = { onDeleteSub(sub.id) },
                            label = { Text("${sub.name} (${sub.serverCount})") },
                            trailingIcon = { Icon(Icons.Rounded.Close, null, modifier = Modifier.size(16.dp)) }
                        )
                    }
                }
            }
        }

        items(state.servers, key = { it.id }) { srv ->
            val isPrimary = srv.id == state.primaryServerId
            val backupIdx = state.backupServerIds.indexOf(srv.id)
            val ping = pingMap[srv.id]
            Card(
                shape = RoundedCornerShape(18.dp),
                colors = CardDefaults.cardColors(
                    containerColor = when {
                        isPrimary -> MaterialTheme.colorScheme.primaryContainer
                        backupIdx >= 0 -> MaterialTheme.colorScheme.tertiaryContainer
                        else -> MaterialTheme.colorScheme.surfaceContainerLow
                    }
                ),
                modifier = Modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(14.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(srv.name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(
                                "${srv.address}:${srv.port} · ${srv.security}",
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace
                            )
                        }
                        if (pingMap.containsKey(srv.id)) {
                            AssistChip(
                                onClick = {},
                                label = { Text(if (ping != null) "$ping ms" else "timeout") }
                            )
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(
                            selected = isPrimary,
                            onClick = { onSetPrimary(srv.id) },
                            leadingIcon = if (isPrimary) {
                                { Icon(Icons.Rounded.Star, null, modifier = Modifier.size(16.dp)) }
                            } else null,
                            label = { Text("Основной") }
                        )
                        FilterChip(
                            selected = backupIdx >= 0,
                            onClick = { onToggleBackup(srv.id) },
                            label = { Text(if (backupIdx >= 0) "#${backupIdx + 1} Резерв" else "+ В резерв") }
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun ZapretTab(
    status: RouterStatus?,
    lastLog: String,
    mtgLink: String,
    onInstall: () -> Unit,
    onStart: (String, String) -> Unit,
    onStop: () -> Unit,
    onTgAllNet: (Boolean) -> Unit,
    onInstallMtg: () -> Unit,
    onStartMtg: (Int, String, Boolean) -> Unit,
    onStopMtg: () -> Unit
) {
    val context = LocalContext.current
    var preset by remember { mutableStateOf("general_alt") }
    var customArgs by remember { mutableStateOf("") }
    var mtgPort by remember { mutableStateOf("4433") }
    var mtgDomain by remember { mutableStateOf("google.com") }
    var mtgUseXray by remember { mutableStateOf(true) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        Card(
            shape = RoundedCornerShape(24.dp),
            colors = CardDefaults.cardColors(
                containerColor = if (status?.zapretRunning == true)
                    MaterialTheme.colorScheme.primaryContainer
                else
                    MaterialTheme.colorScheme.surfaceContainerHigh
            ),
            modifier = Modifier.fillMaxWidth()
        ) {
            Column(modifier = Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = if (status?.zapretRunning == true) "Zapret активен на ВСЮ сеть" else "Zapret (nfqws) · YouTube & Discord",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold
                )
                Text(
                    text = "Обход DPI для всех устройств в доме (ПК, ТВ, телефоны) без VPS и без смены IP. Автоматически отклоняет QUIC (UDP 443) для мгновенного открытия YouTube по TCP.",
                    style = MaterialTheme.typography.bodySmall
                )
                if (status != null) {
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        item {
                            AssistChip(
                                onClick = {},
                                label = { Text(if (status.nfqueueSupported) "NFQUEUE: OK" else "NFQUEUE: нет") }
                            )
                        }
                        item {
                            AssistChip(
                                onClick = {},
                                label = { Text(if (status.zapretInstalled) "nfqws: установлен" else "nfqws: нет") }
                            )
                        }
                        item {
                            AssistChip(
                                onClick = {},
                                label = { Text(if (status.zapretRunning) "Статус: ON" else "Статус: OFF") }
                            )
                        }
                    }
                }
            }
        }

        ElevatedCard(shape = RoundedCornerShape(22.dp), modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Стратегия обхода DPI", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                val presets = listOf(
                    "general_alt" to "Универсальная (рек.)",
                    "multisplit" to "Мягкий multisplit",
                    "fakedsplit" to "Агрессивная fake+md5sig",
                    "custom" to "Свои аргументы"
                )
                presets.forEach { (id, label) ->
                    FilterChip(
                        selected = preset == id,
                        onClick = { preset = id },
                        label = { Text(label) },
                        modifier = Modifier.fillMaxWidth()
                    )
                }
                if (preset == "custom") {
                    OutlinedTextField(
                        value = customArgs,
                        onValueChange = { customArgs = it },
                        label = { Text("Аргументы nfqws ({DIR} = папка fake)") },
                        modifier = Modifier.fillMaxWidth()
                    )
                }
                FilledTonalButton(onClick = onInstall, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Rounded.Download, null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Установить Zapret (nfqws, ~250 КБ)")
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { onStart(preset, customArgs) }, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.PlayArrow, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Включить")
                    }
                    OutlinedButton(onClick = onStop, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.Stop, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Выключить")
                    }
                }
            }
        }

        // Telegram All-Network + MTProto Card
        ElevatedCard(shape = RoundedCornerShape(22.dp), modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Icon(
                        Icons.Rounded.Send,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(20.dp)
                    )
                    Text("Telegram на всю сеть + MTProto", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                }
                Text(
                    "1. Авто-Telegram: перенаправляет только IP Telegram со всех устройств в доме через Xray (без настройки прокси на телефонах).",
                    style = MaterialTheme.typography.bodySmall
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { onTgAllNet(true) }, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.Send, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Вкл на всю сеть")
                    }
                    OutlinedButton(onClick = { onTgAllNet(false) }, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.Stop, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Выкл")
                    }
                }
                HorizontalDivider()
                Text(
                    "2. MTProto-прокси (mtg FakeTLS) на роутере — выдаёт ссылку tg://proxy для подключения в 1 клик.",
                    style = MaterialTheme.typography.bodySmall
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = mtgPort,
                        onValueChange = { mtgPort = it },
                        label = { Text("Порт") },
                        singleLine = true,
                        modifier = Modifier.weight(1f)
                    )
                    OutlinedTextField(
                        value = mtgDomain,
                        onValueChange = { mtgDomain = it },
                        label = { Text("FakeTLS домен") },
                        singleLine = true,
                        modifier = Modifier.weight(2f)
                    )
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("Через Xray SOCKS5 (рек. в РФ)", style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                    Switch(checked = mtgUseXray, onCheckedChange = { mtgUseXray = it })
                }
                FilledTonalButton(onClick = onInstallMtg, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Rounded.Download, null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Установить MTProto (mtg, ~4.8 МБ)")
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = { onStartMtg(mtgPort.toIntOrNull() ?: 4433, mtgDomain, mtgUseXray) },
                        modifier = Modifier.weight(1f)
                    ) {
                        Icon(Icons.Rounded.PlayArrow, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Запустить")
                    }
                    OutlinedButton(onClick = onStopMtg, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Rounded.Stop, null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Стоп")
                    }
                }
                if (mtgLink.isNotBlank()) {
                    Text(
                        text = mtgLink,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 11.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            onClick = {
                                try {
                                    context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(mtgLink)))
                                } catch (_: Exception) {}
                            },
                            modifier = Modifier.weight(1f)
                        ) {
                            Icon(Icons.Rounded.OpenInNew, null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Открыть в TG")
                        }
                        OutlinedButton(
                            onClick = {
                                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                cm.setPrimaryClip(ClipData.newPlainText("MTProto", mtgLink))
                            },
                            modifier = Modifier.weight(1f)
                        ) {
                            Icon(Icons.Rounded.ContentCopy, null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Копировать")
                        }
                    }
                }
            }
        }

        Card(
            shape = RoundedCornerShape(18.dp),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
            modifier = Modifier.fillMaxWidth()
        ) {
            Column(modifier = Modifier.padding(14.dp)) {
                Text("Журнал Zapret / событий", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.height(6.dp))
                Text(
                    text = lastLog.take(800),
                    fontFamily = FontFamily.Monospace,
                    fontSize = 11.sp,
                    lineHeight = 15.sp
                )
            }
        }
    }
}

@Composable
fun DiagnosticsTab(
    state: AppState,
    report: DiagReport?,
    onDiagnose: () -> Unit,
    onRunFix: (String) -> Unit,
    onSaveSplit: (Boolean, List<String>) -> Unit
) {
    var bypassRu by remember(state.bypassRuDefault) { mutableStateOf(state.bypassRuDefault) }
    var customDomainsText by remember(state.customDirectDomains) {
        mutableStateOf(state.customDirectDomains.joinToString("\n"))
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = onDiagnose, modifier = Modifier.weight(1f)) {
                Icon(Icons.Rounded.HealthAndSafety, null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text("Проверить")
            }
            FilledTonalButton(onClick = { onRunFix("reset_rules") }, modifier = Modifier.weight(1f)) {
                Icon(Icons.Rounded.Build, null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text("Вернуть инет")
            }
        }

        if (report != null) {
            ElevatedCard(shape = RoundedCornerShape(22.dp), modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "ОЗУ: ${report.ramFreeMb}/${report.ramTotalMb} МБ · /jffs: ${report.jffsFreeMb} МБ · OOM: ${report.oomCount}",
                        style = MaterialTheme.typography.labelLarge
                    )
                    Text(
                        "Xray: ${if (report.xrayRunning) "ON" else "OFF"} (WD: ${report.watchdogRunning}) · Пакетов: ${report.ebtPackets}",
                        style = MaterialTheme.typography.bodySmall
                    )
                    HorizontalDivider()
                    report.issues.forEach { iss ->
                        Card(
                            shape = RoundedCornerShape(14.dp),
                            colors = CardDefaults.cardColors(
                                containerColor = when (iss.severity) {
                                    "err" -> MaterialTheme.colorScheme.errorContainer
                                    "warn" -> MaterialTheme.colorScheme.tertiaryContainer
                                    else -> MaterialTheme.colorScheme.primaryContainer
                                }
                            ),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(iss.title, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyMedium)
                                Text(iss.description, style = MaterialTheme.typography.bodySmall)
                                if (iss.fixAction != null) {
                                    Spacer(Modifier.height(4.dp))
                                    Button(onClick = { onRunFix(iss.fixAction) }) {
                                        Text(iss.fixLabel ?: "Исправить")
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Split Tunneling Card
        ElevatedCard(shape = RoundedCornerShape(22.dp), modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Исключения (Split Tunneling)", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(".ru, .рф, банки и РФ-сервисы без VPN", modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                    Switch(checked = bypassRu, onCheckedChange = { bypassRu = it })
                }
                OutlinedTextField(
                    value = customDomainsText,
                    onValueChange = { customDomainsText = it },
                    label = { Text("Свои домены без VPN (по одному на строку)") },
                    modifier = Modifier.fillMaxWidth().height(100.dp)
                )
                FilledTonalButton(
                    onClick = {
                        onSaveSplit(bypassRu, customDomainsText.lines().map { it.trim() }.filter { it.isNotEmpty() })
                    },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Сохранить исключения") }
            }
        }

        if (report != null && report.xrayLog.isNotBlank()) {
            Card(
                shape = RoundedCornerShape(18.dp),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                modifier = Modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(14.dp)) {
                    Text("Лог Xray (/tmp/xray.log)", style = MaterialTheme.typography.labelLarge)
                    Spacer(Modifier.height(4.dp))
                    Text(report.xrayLog.take(1200), fontFamily = FontFamily.Monospace, fontSize = 11.sp)
                }
            }
        }
    }
}

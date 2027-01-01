package com.routerxray.panel

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

data class RouterConfig(
    val host: String = "192.168.50.1",
    val port: Int = 22,
    val username: String = "admin",
    val password: String = "",
    val wifiInterface: String = "wl0.2"
)

data class ServerNode(
    val id: String,
    val name: String,
    val rawUri: String,
    val sourceId: String,
    val uuid: String,
    val address: String,
    val port: Int,
    val flow: String,
    val encryption: String,
    val security: String,
    val network: String,
    val sni: String,
    val fp: String,
    val pbk: String,
    val sid: String,
    val spx: String,
    val path: String,
    val hostHeader: String,
    val serviceName: String
)

data class SubscriptionItem(
    val id: String,
    val name: String,
    val url: String,
    val serverCount: Int
)

data class WifiInterfaceInfo(
    val iface: String,
    val ssid: String
)

data class RouterStatus(
    val platform: String = "ASUSWRT",
    val baseDir: String = "/jffs/xray",
    val arch: String = "",
    val storageFree: String = "",
    val xrayInstalled: Boolean = false,
    val xrayRunning: Boolean = false,
    val zapretInstalled: Boolean = false,
    val zapretRunning: Boolean = false,
    val nfqueueSupported: Boolean = false,
    val routerModel: String = "",
    val wifiInterfaces: List<WifiInterfaceInfo> = emptyList(),
    val ebtPackets: String = "",
    val natPackets: String = ""
)

data class DiagIssue(
    val severity: String, // "err", "warn", "ok"
    val title: String,
    val description: String,
    val fixAction: String? = null,
    val fixLabel: String? = null
)

data class DiagReport(
    val platform: String,
    val arch: String,
    val ramFreeMb: Long,
    val ramTotalMb: Long,
    val jffsFreeMb: Long,
    val xrayRunning: Boolean,
    val watchdogRunning: Boolean,
    val zapretRunning: Boolean,
    val oomCount: Long,
    val ebtRules: Long,
    val natRules: Long,
    val ebtPackets: Long,
    val issues: List<DiagIssue>,
    val xrayLog: String,
    val zapretLog: String,
    val oomLog: String
)

data class AppState(
    val router: RouterConfig = RouterConfig(),
    val subscriptions: List<SubscriptionItem> = emptyList(),
    val servers: List<ServerNode> = emptyList(),
    val primaryServerId: String? = null,
    val backupServerIds: List<String> = emptyList(),
    val bypassRuDefault: Boolean = true,
    val customDirectDomains: List<String> = emptyList()
)

object StateStore {
    private const val PREF = "router_xray_panel_state"
    private const val KEY = "state_json"

    fun load(context: Context): AppState {
        val raw = context.getSharedPreferences(PREF, Context.MODE_PRIVATE).getString(KEY, null)
            ?: return AppState()
        return try {
            val j = JSONObject(raw)
            val rj = j.optJSONObject("router") ?: JSONObject()
            val router = RouterConfig(
                host = rj.optString("host", "192.168.50.1"),
                port = rj.optInt("port", 22),
                username = rj.optString("username", "admin"),
                password = rj.optString("password", ""),
                wifiInterface = rj.optString("wifiInterface", "wl0.2")
            )
            val subs = mutableListOf<SubscriptionItem>()
            val sa = j.optJSONArray("subscriptions") ?: JSONArray()
            for (i in 0 until sa.length()) {
                val o = sa.getJSONObject(i)
                subs.add(
                    SubscriptionItem(
                        id = o.getString("id"),
                        name = o.getString("name"),
                        url = o.getString("url"),
                        serverCount = o.optInt("serverCount", 0)
                    )
                )
            }
            val srvs = mutableListOf<ServerNode>()
            val va = j.optJSONArray("servers") ?: JSONArray()
            for (i in 0 until va.length()) {
                val o = va.getJSONObject(i)
                srvs.add(
                    ServerNode(
                        id = o.getString("id"),
                        name = o.getString("name"),
                        rawUri = o.optString("rawUri", ""),
                        sourceId = o.optString("sourceId", "manual"),
                        uuid = o.optString("uuid", ""),
                        address = o.optString("address", ""),
                        port = o.optInt("port", 443),
                        flow = o.optString("flow", ""),
                        encryption = o.optString("encryption", "none"),
                        security = o.optString("security", "none"),
                        network = o.optString("network", "tcp"),
                        sni = o.optString("sni", ""),
                        fp = o.optString("fp", "chrome"),
                        pbk = o.optString("pbk", ""),
                        sid = o.optString("sid", ""),
                        spx = o.optString("spx", ""),
                        path = o.optString("path", "/"),
                        hostHeader = o.optString("hostHeader", ""),
                        serviceName = o.optString("serviceName", "")
                    )
                )
            }
            val backups = mutableListOf<String>()
            val ba = j.optJSONArray("backupServerIds") ?: JSONArray()
            for (i in 0 until ba.length()) backups.add(ba.getString(i))

            val doms = mutableListOf<String>()
            val da = j.optJSONArray("customDirectDomains") ?: JSONArray()
            for (i in 0 until da.length()) doms.add(da.getString(i))

            AppState(
                router = router,
                subscriptions = subs,
                servers = srvs,
                primaryServerId = j.optString("primaryServerId").ifEmpty { null },
                backupServerIds = backups,
                bypassRuDefault = j.optBoolean("bypassRuDefault", true),
                customDirectDomains = doms
            )
        } catch (_: Exception) {
            AppState()
        }
    }

    fun save(context: Context, state: AppState) {
        val j = JSONObject()
        val rj = JSONObject()
        rj.put("host", state.router.host)
        rj.put("port", state.router.port)
        rj.put("username", state.router.username)
        rj.put("password", state.router.password)
        rj.put("wifiInterface", state.router.wifiInterface)
        j.put("router", rj)

        val sa = JSONArray()
        for (s in state.subscriptions) {
            sa.put(JSONObject().apply {
                put("id", s.id)
                put("name", s.name)
                put("url", s.url)
                put("serverCount", s.serverCount)
            })
        }
        j.put("subscriptions", sa)

        val va = JSONArray()
        for (s in state.servers) {
            va.put(JSONObject().apply {
                put("id", s.id); put("name", s.name); put("rawUri", s.rawUri)
                put("sourceId", s.sourceId); put("uuid", s.uuid); put("address", s.address)
                put("port", s.port); put("flow", s.flow); put("encryption", s.encryption)
                put("security", s.security); put("network", s.network); put("sni", s.sni)
                put("fp", s.fp); put("pbk", s.pbk); put("sid", s.sid); put("spx", s.spx)
                put("path", s.path); put("hostHeader", s.hostHeader); put("serviceName", s.serviceName)
            })
        }
        j.put("servers", va)
        j.put("primaryServerId", state.primaryServerId ?: "")
        j.put("backupServerIds", JSONArray(state.backupServerIds))
        j.put("bypassRuDefault", state.bypassRuDefault)
        j.put("customDirectDomains", JSONArray(state.customDirectDomains))

        context.getSharedPreferences(PREF, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY, j.toString())
            .apply()
    }
}

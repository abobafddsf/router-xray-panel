package com.routerxray.panel

import android.net.Uri
import android.util.Base64
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Cookie
import okhttp3.CookieJar
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONArray
import org.json.JSONObject
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URLDecoder
import java.util.UUID
import java.util.concurrent.TimeUnit

object VlessEngine {
    private val cookieStore = mutableMapOf<String, MutableList<Cookie>>()

    val httpClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(90, TimeUnit.SECONDS)
        .followRedirects(true)
        .cookieJar(object : CookieJar {
            override fun saveFromResponse(url: HttpUrl, cookies: List<Cookie>) {
                val list = cookieStore.getOrPut(url.host) { mutableListOf() }
                for (c in cookies) {
                    list.removeAll { it.name == c.name }
                    list.add(c)
                }
            }

            override fun loadForRequest(url: HttpUrl): List<Cookie> {
                return cookieStore[url.host] ?: emptyList()
            }
        })
        .build()

    fun parseVlessUri(raw: String, sourceId: String): ServerNode? {
        val trimmed = raw.trim()
        if (!trimmed.startsWith("vless://")) return null
        return try {
            val uri = Uri.parse(trimmed)
            val uuid = uri.userInfo ?: return null
            val host = uri.host ?: return null
            val port = if (uri.port > 0) uri.port else 443
            val name = uri.fragment?.let {
                try { URLDecoder.decode(it, "UTF-8") } catch (_: Exception) { it }
            }?.ifBlank { "$host:$port" } ?: "$host:$port"

            fun q(k: String, def: String = ""): String =
                uri.getQueryParameter(k)?.trim()?.ifEmpty { def } ?: def

            ServerNode(
                id = UUID.randomUUID().toString().replace("-", ""),
                name = name,
                rawUri = trimmed,
                sourceId = sourceId,
                uuid = uuid,
                address = host,
                port = port,
                flow = q("flow"),
                encryption = q("encryption", "none"),
                security = q("security", "none"),
                network = q("type", "tcp"),
                sni = q("sni"),
                fp = q("fp", "chrome"),
                pbk = q("pbk"),
                sid = q("sid"),
                spx = q("spx"),
                path = q("path", "/"),
                hostHeader = q("host"),
                serviceName = q("serviceName")
            )
        } catch (_: Exception) {
            null
        }
    }

    suspend fun fetchSubscription(url: String, sourceId: String): List<ServerNode> =
        withContext(Dispatchers.IO) {
            val req = Request.Builder()
                .url(url.trim())
                .header("User-Agent", "v2rayNG/1.8.5")
                .build()
            val body = httpClient.newCall(req).execute().use { resp ->
                if (!resp.isSuccessful) throw RuntimeException("HTTP ${resp.code}")
                resp.body?.string() ?: ""
            }
            val content = if (body.contains("vless://")) {
                body
            } else {
                try {
                    val cleaned = body.replace("\\s".toRegex(), "")
                    val pad = (4 - (cleaned.length % 4)) % 4
                    String(Base64.decode(cleaned + "=".repeat(pad), Base64.DEFAULT), Charsets.UTF_8)
                } catch (_: Exception) {
                    body
                }
            }
            val nodes = content.lines().mapNotNull { parseVlessUri(it, sourceId) }
            if (nodes.isEmpty()) throw RuntimeException("В подписке не найдено ссылок vless://")
            nodes
        }

    suspend fun tcpPing(address: String, port: Int, timeoutMs: Int = 2500): Long? =
        withContext(Dispatchers.IO) {
            try {
                val t0 = System.currentTimeMillis()
                Socket().use { sock ->
                    sock.connect(InetSocketAddress(address, port), timeoutMs)
                }
                System.currentTimeMillis() - t0
            } catch (_: Exception) {
                null
            }
        }

    fun ruDirectDomains(): List<String> = listOf(
        "domain:ru", "domain:su", "domain:xn--p1ai", "domain:vk.com", "domain:userapi.com",
        "domain:yandex.com", "domain:yandex.net", "domain:yastatic.net", "domain:avito.st",
        "domain:2gis.com", "domain:sberbank.com", "domain:wildberries.by", "domain:wbbasket.ru",
        "domain:wbstatic.net", "domain:ozon.ru", "domain:ozone.ru", "domain:okcdn.ru",
        "domain:vkuser.net", "domain:vk-cdn.net", "domain:mradx.net", "domain:tbank.ru",
        "domain:tinkoff.ru", "domain:sber.ru", "domain:gosuslugi.ru"
    )

    fun buildDirectDomains(bypassRu: Boolean, custom: List<String>): List<String> {
        val list = if (bypassRu) ruDirectDomains().toMutableList() else mutableListOf()
        for (raw in custom) {
            val d = raw.trim()
            if (d.isEmpty()) continue
            if (d.startsWith("domain:") || d.startsWith("full:") || d.startsWith("regexp:")) {
                list.add(d)
            } else {
                list.add("domain:$d")
            }
        }
        return list
    }

    private fun buildVlessOutbound(node: ServerNode, tag: String): JSONObject {
        val settings = JSONObject().apply {
            put("address", node.address)
            put("port", node.port)
            put("id", node.uuid)
            put("encryption", node.encryption.ifEmpty { "none" })
            if (node.flow.isNotEmpty()) put("flow", node.flow)
        }
        val net = node.network.ifEmpty { "tcp" }
        val sec = node.security.ifEmpty { "none" }
        val stream = JSONObject().apply {
            put("network", net)
            put("security", sec)
            if (sec == "reality") {
                put("realitySettings", JSONObject().apply {
                    put("serverName", node.sni)
                    put("fingerprint", node.fp.ifEmpty { "chrome" })
                    put("publicKey", node.pbk)
                    put("shortId", node.sid)
                    put("spiderX", node.spx)
                })
            } else if (sec == "tls") {
                put("tlsSettings", JSONObject().apply {
                    put("serverName", node.sni.ifEmpty { node.hostHeader.ifEmpty { node.address } })
                    put("fingerprint", node.fp.ifEmpty { "chrome" })
                })
            }
            if (net == "ws") {
                put("wsSettings", JSONObject().apply {
                    put("path", node.path)
                    if (node.hostHeader.isNotEmpty()) put("host", node.hostHeader)
                })
            } else if (net == "grpc") {
                put("grpcSettings", JSONObject().apply {
                    put("serviceName", node.serviceName)
                })
            } else if (net == "xhttp" || net == "splithttp") {
                put("xhttpSettings", JSONObject().apply {
                    put("path", node.path)
                    if (node.hostHeader.isNotEmpty()) put("host", node.hostHeader)
                })
            }
        }
        return JSONObject().apply {
            put("tag", tag)
            put("protocol", "vless")
            put("settings", settings)
            put("streamSettings", stream)
        }
    }

    fun routerInboundsJson(): JSONArray = JSONArray().apply {
        put(JSONObject().apply {
            put("tag", "tproxy-tcp")
            put("listen", "0.0.0.0")
            put("port", 12345)
            put("protocol", "dokodemo-door")
            put("settings", JSONObject().apply {
                put("network", "tcp")
                put("followRedirect", true)
            })
            put("sniffing", JSONObject().apply {
                put("enabled", true)
                put("destOverride", JSONArray(listOf("http", "tls")))
            })
        })
        put(JSONObject().apply {
            put("tag", "dns-udp")
            put("listen", "0.0.0.0")
            put("port", 1053)
            put("protocol", "dokodemo-door")
            put("settings", JSONObject().apply {
                put("address", "1.1.1.1")
                put("port", 53)
                put("network", "udp")
            })
        })
        put(JSONObject().apply {
            put("tag", "socks-local")
            put("listen", "127.0.0.1")
            put("port", 10808)
            put("protocol", "socks")
            put("settings", JSONObject().apply { put("udp", false) })
        })
    }

    fun buildXrayConfig(
        primary: ServerNode,
        backups: List<ServerNode>,
        bypassRu: Boolean,
        customDomains: List<String>
    ): String {
        val outbounds = JSONArray()
        outbounds.put(buildVlessOutbound(primary, "primary"))
        backups.forEachIndexed { idx, b ->
            outbounds.put(buildVlessOutbound(b, "backup-${idx + 1}"))
        }
        outbounds.put(JSONObject().apply {
            put("tag", "direct")
            put("protocol", "freedom")
        })

        val root = JSONObject()
        root.put("log", JSONObject().apply {
            put("access", "none")
            put("loglevel", "warning")
        })
        root.put("inbounds", routerInboundsJson())
        root.put("outbounds", outbounds)

        val rules = JSONArray()
        val directDoms = buildDirectDomains(bypassRu, customDomains)
        if (directDoms.isNotEmpty()) {
            rules.put(JSONObject().apply {
                put("type", "field")
                put("inboundTag", JSONArray(listOf("tproxy-tcp")))
                put("domain", JSONArray(directDoms))
                put("outboundTag", "direct")
            })
        }

        if (backups.isNotEmpty()) {
            val costs = JSONArray().apply {
                put(JSONObject().apply {
                    put("regexp", false); put("match", "primary"); put("value", 0.1)
                })
                for (i in backups.indices) {
                    put(JSONObject().apply {
                        put("regexp", false); put("match", "backup-${i + 1}"); put("value", (i + 1).toDouble())
                    })
                }
            }
            rules.put(JSONObject().apply {
                put("type", "field")
                put("inboundTag", JSONArray(listOf("tproxy-tcp", "dns-udp", "socks-local")))
                put("balancerTag", "vpn-balancer")
            })
            root.put("observatory", JSONObject().apply {
                put("subjectSelector", JSONArray(listOf("primary", "backup-")))
                put("probeUrl", "https://www.gstatic.com/generate_204")
                put("probeInterval", "60s")
                put("enableConcurrency", false)
            })
            root.put("routing", JSONObject().apply {
                put("domainStrategy", "AsIs")
                put("balancers", JSONArray().apply {
                    put(JSONObject().apply {
                        put("tag", "vpn-balancer")
                        put("selector", JSONArray(listOf("primary", "backup-")))
                        put("fallbackTag", "backup-1")
                        put("strategy", JSONObject().apply {
                            put("type", "leastLoad")
                            put("settings", JSONObject().apply {
                                put("expected", 1)
                                put("maxRTT", "2000ms")
                                put("tolerance", 0.1)
                                put("baselines", JSONArray(listOf("150ms", "500ms", "1200ms")))
                                put("costs", costs)
                            })
                        })
                    })
                })
                put("rules", rules)
            })
        } else {
            rules.put(JSONObject().apply {
                put("type", "field")
                put("inboundTag", JSONArray(listOf("tproxy-tcp", "dns-udp", "socks-local")))
                put("outboundTag", "primary")
            })
            root.put("routing", JSONObject().apply {
                put("domainStrategy", "AsIs")
                put("rules", rules)
            })
        }
        return root.toString(2)
    }
}

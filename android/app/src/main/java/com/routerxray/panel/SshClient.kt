package com.routerxray.panel

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import com.jcraft.jsch.ChannelExec
import com.jcraft.jsch.JSch
import com.jcraft.jsch.Session
import com.jcraft.jsch.SocketFactory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.Inet4Address
import java.net.Socket
import java.util.Properties

object SshClient {
    @Volatile
    private var appContext: Context? = null

    fun init(context: Context) {
        appContext = context.applicationContext
    }

    private fun connectivityManager(): ConnectivityManager? =
        appContext?.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager

    fun findWifiNetwork(): Network? {
        val cm = connectivityManager() ?: return null
        return try {
            @Suppress("DEPRECATION")
            val nets = cm.allNetworks
            nets.firstOrNull { net ->
                val caps = cm.getNetworkCapabilities(net)
                caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
                    !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
            } ?: nets.firstOrNull { net ->
                val caps = cm.getNetworkCapabilities(net)
                caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
            }
        } catch (_: Exception) {
            null
        }
    }

    fun isPhoneVpnActive(): Boolean {
        val cm = connectivityManager() ?: return false
        return try {
            val active = cm.activeNetwork ?: return false
            val caps = cm.getNetworkCapabilities(active) ?: return false
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
        } catch (_: Exception) {
            false
        }
    }

    fun detectWifiGateway(): String? {
        val cm = connectivityManager() ?: return null
        val wifi = findWifiNetwork() ?: return null
        return try {
            val lp = cm.getLinkProperties(wifi) ?: return null
            val defRoute = lp.routes.firstOrNull { r ->
                r.isDefaultRoute && r.gateway is Inet4Address && r.gateway?.hostAddress != "0.0.0.0"
            }
            defRoute?.gateway?.hostAddress ?: lp.routes.firstOrNull { r ->
                r.gateway is Inet4Address && r.gateway?.hostAddress != "0.0.0.0"
            }?.gateway?.hostAddress
        } catch (_: Exception) {
            null
        }
    }

    private fun isLocalHost(host: String): Boolean {
        val h = host.trim().lowercase()
        return h.startsWith("192.168.") ||
            h.startsWith("10.") ||
            h.startsWith("172.") ||
            h.endsWith(".local") ||
            h == "router.asus.com" ||
            h == "my.keenetic.net"
    }

    private fun openSession(cfg: RouterConfig, connectTimeoutMs: Int): Session {
        val rawHost = cfg.host.trim()
        if (rawHost.isBlank()) throw IllegalArgumentException("IP роутера не указан")

        // If user entered a local router hostname (e.g. router.asus.com) while connected
        // to a VPN Wi-Fi whose DNS goes to 1.1.1.1, resolve directly to the Wi-Fi gateway IPv4.
        val host = if (rawHost.equals("router.asus.com", ignoreCase = true) ||
            rawHost.equals("my.keenetic.net", ignoreCase = true) ||
            rawHost.endsWith(".local", ignoreCase = true)
        ) {
            detectWifiGateway() ?: rawHost
        } else {
            rawHost
        }

        val jsch = JSch()
        val session = jsch.getSession(cfg.username.ifBlank { "admin" }, host, cfg.port)
        session.setPassword(cfg.password)

        // Bind local router SSH connections strictly to Wi-Fi network so Android 14/15
        // does not route 192.168.x.x over cellular data or a phone VPN tunnel.
        if (isLocalHost(host)) {
            val wifiNet = findWifiNetwork()
            if (wifiNet != null) {
                session.setSocketFactory(object : SocketFactory {
                    override fun createSocket(h: String, p: Int): Socket =
                        wifiNet.socketFactory.createSocket(h, p)

                    override fun getInputStream(socket: Socket): InputStream = socket.getInputStream()
                    override fun getOutputStream(socket: Socket): OutputStream = socket.getOutputStream()
                })
            }
        }

        val props = Properties()
        props["StrictHostKeyChecking"] = "no"
        props["PreferredAuthentications"] = "password,keyboard-interactive"
        session.setConfig(props)

        try {
            session.connect(connectTimeoutMs)
            return session
        } catch (e: Exception) {
            val raw = e.message ?: e.javaClass.simpleName
            if (raw.contains("timeout", ignoreCase = true) ||
                raw.contains("socket is not established", ignoreCase = true) ||
                raw.contains("ECONNREFUSED", ignoreCase = true) ||
                raw.contains("No route to host", ignoreCase = true) ||
                raw.contains("ENETUNREACH", ignoreCase = true)
            ) {
                val gw = detectWifiGateway()
                val vpnOn = isPhoneVpnActive()
                val hints = mutableListOf<String>()
                if (gw == null) {
                    hints.add("Телефон не подключён к Wi-Fi роутера.")
                } else if (gw != host) {
                    hints.add("IP шлюза вашей Wi-Fi сети: $gw (у вас указан $host) — нажмите иконку авто-IP.")
                }
                if (vpnOn) {
                    hints.add("На телефоне включён VPN — отключите его на время настройки роутера.")
                }
                hints.add("Проверьте, что в настройках роутера включён SSH (порт ${cfg.port}, режим LAN).")
                throw RuntimeException("Нет ответа от $host:${cfg.port} ($raw).\n" + hints.joinToString("\n"))
            }
            throw e
        }
    }

    suspend fun runCommand(cfg: RouterConfig, command: String, timeoutMs: Int = 15000): String =
        withContext(Dispatchers.IO) {
            val session = openSession(cfg, timeoutMs)
            try {
                val channel = session.openChannel("exec") as ChannelExec
                channel.setCommand(command)
                val out = ByteArrayOutputStream()
                val err = ByteArrayOutputStream()
                channel.outputStream = out
                channel.setErrStream(err)
                channel.connect(timeoutMs)
                while (!channel.isClosed) {
                    Thread.sleep(40)
                }
                val code = channel.exitStatus
                channel.disconnect()
                val stdout = out.toString("UTF-8")
                val stderr = err.toString("UTF-8")
                if (code != 0) {
                    throw RuntimeException("SSH ошибка (код $code): ${stderr.trim()} ${stdout.trim()}".trim())
                }
                stdout
            } finally {
                session.disconnect()
            }
        }

    suspend fun uploadBytes(cfg: RouterConfig, remotePath: String, data: ByteArray, timeoutMs: Int = 60000) =
        withContext(Dispatchers.IO) {
            val session = openSession(cfg, 15000)
            try {
                val safePath = remotePath.replace("'", "'\\''")
                val channel = session.openChannel("exec") as ChannelExec
                channel.setCommand("cat > '$safePath'")
                val err = ByteArrayOutputStream()
                channel.setErrStream(err)
                val stdin = channel.outputStream
                channel.connect(timeoutMs)
                stdin.write(data)
                stdin.flush()
                stdin.close()
                while (!channel.isClosed) {
                    Thread.sleep(40)
                }
                val code = channel.exitStatus
                channel.disconnect()
                if (code != 0) {
                    throw RuntimeException("Ошибка загрузки $remotePath: ${err.toString("UTF-8").trim()}")
                }
            } finally {
                session.disconnect()
            }
        }
}

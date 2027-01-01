package com.routerxray.panel

import com.jcraft.jsch.ChannelExec
import com.jcraft.jsch.JSch
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.util.Properties

object SshClient {
    suspend fun runCommand(cfg: RouterConfig, command: String, timeoutMs: Int = 15000): String =
        withContext(Dispatchers.IO) {
            if (cfg.host.isBlank()) throw IllegalArgumentException("IP роутера не указан")
            val jsch = JSch()
            val session = jsch.getSession(cfg.username.ifBlank { "admin" }, cfg.host.trim(), cfg.port)
            session.setPassword(cfg.password)
            val props = Properties()
            props["StrictHostKeyChecking"] = "no"
            props["PreferredAuthentications"] = "password,keyboard-interactive"
            session.setConfig(props)
            session.connect(timeoutMs)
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
            if (cfg.host.isBlank()) throw IllegalArgumentException("IP роутера не указан")
            val jsch = JSch()
            val session = jsch.getSession(cfg.username.ifBlank { "admin" }, cfg.host.trim(), cfg.port)
            session.setPassword(cfg.password)
            val props = Properties()
            props["StrictHostKeyChecking"] = "no"
            props["PreferredAuthentications"] = "password,keyboard-interactive"
            session.setConfig(props)
            session.connect(15000)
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

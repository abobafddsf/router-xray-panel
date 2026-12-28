use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use uuid::Uuid;

use crate::models::RouterConfig;

struct AskpassGuard {
    path: PathBuf,
}

impl Drop for AskpassGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn create_askpass_script(password: &str) -> Result<AskpassGuard> {
    let dir = std::env::temp_dir();
    let id = Uuid::new_v4().simple().to_string();

    #[cfg(windows)]
    let (path, content) = {
        let p = dir.join(format!("axp_ask_{id}.cmd"));
        let script = if password.contains('!') || password.contains('%') {
            "@echo off\r\npowershell -NoProfile -Command \"[Console]::Out.Write($env:AXP_SSH_PASS)\"\r\n"
        } else {
            "@echo off\r\nsetlocal EnableDelayedExpansion\r\necho !AXP_SSH_PASS!\r\n"
        };
        (p, script.to_string())
    };

    #[cfg(not(windows))]
    let (path, content) = {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(format!("axp_ask_{id}.sh"));
        let script = "#!/bin/sh\nprintf '%s\\n' \"$AXP_SSH_PASS\"\n".to_string();
        std::fs::write(&p, &script)?;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700))?;
        return Ok(AskpassGuard { path: p });
    };

    std::fs::write(&path, content)?;
    Ok(AskpassGuard { path })
}

fn build_ssh_command(cfg: &RouterConfig, askpass: &AskpassGuard) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.arg("-o")
        .arg("StrictHostKeyChecking=no")
        .arg("-o")
        .arg("UserKnownHostsFile=/dev/null")
        .arg("-o")
        .arg("LogLevel=ERROR")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-p")
        .arg(cfg.port.to_string())
        .arg(format!("{}@{}", cfg.username, cfg.host));

    if !cfg.password.is_empty() {
        cmd.env("SSH_ASKPASS", &askpass.path)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "1")
            .env("AXP_SSH_PASS", &cfg.password);
    }

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub async fn run_ssh(cfg: &RouterConfig, remote_cmd: &str) -> Result<String> {
    if cfg.host.trim().is_empty() {
        return Err(anyhow!("Адрес роутера не указан"));
    }
    let guard = create_askpass_script(&cfg.password)?;
    let mut cmd = build_ssh_command(cfg, &guard);
    cmd.arg(remote_cmd);

    let output = cmd
        .output()
        .await
        .context("Не удалось запустить ssh (убедитесь, что OpenSSH установлен в системе)")?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if !output.status.success() {
        return Err(anyhow!(
            "SSH ошибка (код {:?}): {} {}",
            output.status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }
    Ok(stdout)
}

pub async fn upload_bytes(cfg: &RouterConfig, remote_path: &str, data: &[u8]) -> Result<()> {
    if cfg.host.trim().is_empty() {
        return Err(anyhow!("Адрес роутера не указан"));
    }
    let guard = create_askpass_script(&cfg.password)?;
    let mut cmd = build_ssh_command(cfg, &guard);
    cmd.arg(format!("cat > '{}'", remote_path.replace('\'', "'\\''")));

    let mut child = cmd.spawn().context("Не удалось запустить ssh для загрузки файла")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data).await?;
        stdin.shutdown().await?;
    }

    let output = child.wait_with_output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("Ошибка загрузки {} по SSH: {}", remote_path, stderr.trim()));
    }
    Ok(())
}

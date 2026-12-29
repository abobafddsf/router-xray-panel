use std::io::{self, Write};
use std::sync::Arc;
use uuid::Uuid;

use crate::models::Subscription;
use crate::{fetch_latest_release, router, tcp_ping, vless, zapret, SharedState};

fn prompt(label: &str) -> String {
    print!("{label}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    line.trim().to_string()
}

fn pause() {
    let _ = prompt("\nНажмите Enter для продолжения...");
}

pub async fn run_cli_args(st: Arc<SharedState>, args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let cmd = args[0].to_lowercase();
    match cmd.as_str() {
        "--cli" | "-c" | "cli" | "menu" => {
            interactive_menu(st).await;
            true
        }
        "help" | "--help" | "-h" => {
            print_help();
            true
        }
        "status" | "probe" => {
            let cfg = st.data.read().await.router.clone();
            match router::probe_router(&cfg).await {
                Ok(s) => print_status(&s),
                Err(e) => eprintln!("Ошибка: {e:#}"),
            }
            true
        }
        "start" => {
            let cfg = st.data.read().await.router.clone();
            match router::start_vpn(&cfg).await {
                Ok(m) => println!("{m}"),
                Err(e) => eprintln!("Ошибка: {e:#}"),
            }
            true
        }
        "stop" => {
            let cfg = st.data.read().await.router.clone();
            match router::stop_vpn(&cfg).await {
                Ok(m) => println!("{m}"),
                Err(e) => eprintln!("Ошибка: {e:#}"),
            }
            true
        }
        "zapret-start" => {
            let cfg = st.data.read().await.router.clone();
            let preset = args.get(1).map(|s| s.as_str()).unwrap_or("general_alt");
            match zapret::start_zapret(&cfg, preset, "").await {
                Ok(m) => println!("{m}"),
                Err(e) => eprintln!("Ошибка: {e:#}"),
            }
            true
        }
        "zapret-stop" => {
            let cfg = st.data.read().await.router.clone();
            match zapret::stop_zapret(&cfg).await {
                Ok(m) => println!("{m}"),
                Err(e) => eprintln!("Ошибка: {e:#}"),
            }
            true
        }
        "ping" => {
            cli_ping_all(&st).await;
            true
        }
        "diagnose" => {
            cli_diagnose(&st).await;
            true
        }
        "fix-inet" => {
            let cfg = st.data.read().await.router.clone();
            match router::run_auto_fix(&cfg, "reset_rules").await {
                Ok(m) => println!("{m}"),
                Err(e) => eprintln!("Ошибка: {e:#}"),
            }
            true
        }
        _ => false,
    }
}

fn print_help() {
    println!("Router Xray VPN Panel v{}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Запуск без аргументов : веб-панель в браузере (http://127.0.0.1:8787)");
    println!("  --cli / menu        : интерактивное консольное меню (без браузера)");
    println!("  status              : проверить роутер (Xray / Zapret / Wi-Fi)");
    println!("  start / stop        : включить / выключить Xray VPN на роутере");
    println!("  zapret-start [pre]  : включить Zapret на всю сеть (general_alt|multisplit|fakedsplit)");
    println!("  zapret-stop         : выключить Zapret");
    println!("  ping                : пинг-тест всех серверов");
    println!("  diagnose            : умная диагностика роутера");
    println!("  fix-inet            : аварийно сбросить правила и вернуть обычный интернет");
}

fn print_status(s: &crate::models::RouterStatus) {
    println!("------------------------------------------------------");
    println!("  Платформа : {} ({})", s.platform, s.arch);
    println!("  Память    : {} | Каталог: {}", s.storage_free, s.base_dir);
    println!(
        "  Xray VPN  : {} | {}",
        if s.xray_installed { "установлен" } else { "не установлен" },
        if s.xray_running { "РАБОТАЕТ" } else { "выключен" }
    );
    println!(
        "  Zapret    : {} | {} | NFQUEUE: {}",
        if s.zapret_installed { "установлен" } else { "не установлен" },
        if s.zapret_running { "РАБОТАЕТ (вся сеть)" } else { "выключен" },
        if s.nfqueue_supported { "OK" } else { "нет" }
    );
    if !s.wifi_interfaces.is_empty() {
        println!("  Wi-Fi сети:");
        for w in &s.wifi_interfaces {
            println!("    - {} ({})", w.ssid, w.iface);
        }
    }
    println!("  ebtables  : {}", s.ebt_packets.replace('\n', " | "));
    println!("------------------------------------------------------");
}

async fn cli_ping_all(st: &Arc<SharedState>) {
    let servers = st.data.read().await.servers.clone();
    if servers.is_empty() {
        println!("Серверов нет. Добавьте подписку или ключ VLESS в пункте [6].");
        return;
    }
    println!("Замеряю TCP-пинг для {} серверов...", servers.len());
    let mut set = tokio::task::JoinSet::new();
    for srv in servers {
        set.spawn(async move {
            let ms = tcp_ping(srv.address.clone(), srv.port).await;
            (srv.id, srv.name, ms)
        });
    }
    let mut res = Vec::new();
    while let Some(Ok(item)) = set.join_next().await {
        res.push(item);
    }
    res.sort_by_key(|r| r.2.unwrap_or(u64::MAX));
    for (i, (_id, name, ms)) in res.iter().enumerate() {
        match ms {
            Some(v) => println!("  {:>2}. {:<35} {:>4} ms", i + 1, name, v),
            None => println!("  {:>2}. {:<35} timeout", i + 1, name),
        }
    }
    if let Some((best_id, best_name, Some(best_ms))) = res.first() {
        let ans = prompt(&format!(
            "\nНазначить самый быстрый ({best_name}, {best_ms} ms) Основным + топ-3 резервами? [y/N]: "
        ));
        if ans.eq_ignore_ascii_case("y") || ans.eq_ignore_ascii_case("д") {
            let backups: Vec<String> = res
                .iter()
                .skip(1)
                .take(3)
                .filter(|x| x.2.is_some())
                .map(|x| x.0.clone())
                .collect();
            {
                let mut d = st.data.write().await;
                d.primary_server_id = Some(best_id.clone());
                d.backup_server_ids = backups;
            }
            st.save().await;
            println!("Сохранено! Применить на роутер сейчас? [y/N]");
            let go = prompt("> ");
            if go.eq_ignore_ascii_case("y") || go.eq_ignore_ascii_case("д") {
                cli_deploy_selected(st).await;
            }
        }
    }
}

async fn cli_deploy_selected(st: &Arc<SharedState>) {
    let (cfg, primary, backups, bypass_ru, custom_domains, bypass_macs) = {
        let d = st.data.read().await;
        let primary = d
            .primary_server_id
            .as_deref()
            .and_then(|id| d.servers.iter().find(|s| s.id == id))
            .cloned();
        let backups: Vec<_> = d
            .backup_server_ids
            .iter()
            .filter_map(|id| d.servers.iter().find(|s| &s.id == id).cloned())
            .collect();
        (
            d.router.clone(),
            primary,
            backups,
            d.bypass_ru_default,
            d.custom_direct_domains.clone(),
            d.bypass_macs.clone(),
        )
    };
    let Some(primary) = primary else {
        println!("Основной сервер не выбран (см. пункт [6] или [8]).");
        return;
    };
    println!("Применяю конфигурацию на роутер...");
    match router::deploy_config_and_start(
        &cfg,
        &primary,
        &backups,
        bypass_ru,
        &custom_domains,
        &bypass_macs,
    )
    .await
    {
        Ok(m) => println!("{m}"),
        Err(e) => eprintln!("Ошибка: {e:#}"),
    }
}

async fn cli_diagnose(st: &Arc<SharedState>) {
    let cfg = st.data.read().await.router.clone();
    println!("Запускаю умную диагностику роутера...");
    match router::diagnose_router(&cfg).await {
        Ok(r) => {
            println!("------------------------------------------------------");
            println!(
                "  ОЗУ: {}/{} МБ | /jffs: {} МБ | OOM-сбои: {}",
                r.ram_free_mb, r.ram_total_mb, r.jffs_free_mb, r.oom_count
            );
            println!(
                "  Xray: {} (WD: {}) | Zapret: {} | Правила ebt/nat: {}/{} | Пакетов: {}",
                r.xray_running,
                r.watchdog_running,
                r.zapret_running,
                r.ebt_rules,
                r.nat_rules,
                r.ebt_packets
            );
            println!("\nНайденные пункты:");
            let mut fixable = Vec::new();
            for iss in &r.issues {
                let ico = match iss.severity.as_str() {
                    "err" => "[ERR]",
                    "warn" => "[WARN]",
                    _ => "[OK]",
                };
                println!("  {ico} {}", iss.title);
                println!("       {}", iss.description);
                if let (Some(act), Some(lbl)) = (&iss.fix_action, &iss.fix_label) {
                    fixable.push((act.clone(), lbl.clone()));
                }
            }
            if !fixable.is_empty() {
                println!("\nДоступные автофиксы:");
                for (i, (_a, lbl)) in fixable.iter().enumerate() {
                    println!("  [{}] {}", i + 1, lbl);
                }
                println!("  [0] Не применять");
                let c = prompt("Выберите номер фикса: ");
                if let Ok(idx) = c.parse::<usize>() {
                    if idx >= 1 && idx <= fixable.len() {
                        match router::run_auto_fix(&cfg, &fixable[idx - 1].0).await {
                            Ok(m) => println!("\n{m}"),
                            Err(e) => eprintln!("Ошибка фикса: {e:#}"),
                        }
                    }
                }
            }
        }
        Err(e) => eprintln!("Ошибка диагностики: {e:#}"),
    }
}

async fn interactive_menu(st: Arc<SharedState>) {
    loop {
        let (host, iface, srv_cnt, primary_name, backup_cnt) = {
            let d = st.data.read().await;
            let p = d
                .primary_server_id
                .as_deref()
                .and_then(|id| d.servers.iter().find(|s| s.id == id))
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "не выбран".to_string());
            (
                d.router.host.clone(),
                d.router.wifi_interface.clone(),
                d.servers.len(),
                p,
                d.backup_server_ids.len(),
            )
        };

        println!("\n======================================================");
        println!(
            "  Router Xray VPN Panel v{} — Консольная версия",
            env!("CARGO_PKG_VERSION")
        );
        println!("  Роутер: {host} ({iface}) | Серверов: {srv_cnt}");
        println!("  Основной: {primary_name} | Резервов: {backup_cnt}");
        println!("======================================================");
        println!("  [1]  Настроить SSH роутера (IP, порт, логин, пароль, Wi-Fi)");
        println!("  [2]  Проверить роутер (статус Xray / Zapret / Wi-Fi)");
        println!("  [3]  Установить Xray на роутер (1 клик)");
        println!("  [4]  Включить VPN (Xray)       [5] Выключить VPN (Xray)");
        println!("  [6]  Подписки и серверы (добавить URL / vless:// / выбрать)");
        println!("  [7]  Загрузить свой JSON-конфиг (.json / .txt) на роутер");
        println!("  [8]  Пинг-тест всех серверов (+ автовыбор быстрого)");
        println!("  [9]  Zapret (YouTube / Discord) на ВСЮ сеть");
        println!("  [10] Исключения (Split Tunneling: .ru / свои домены)");
        println!("  [11] Автозапуск после перезагрузки роутера");
        println!("  [12] Умная диагностика и автофиксы (вернуть интернет / ОЗУ)");
        println!("  [13] Проверить внешний IP роутера");
        println!("  [14] Проверить обновление панели");
        println!("  [0]  Выход");
        println!("------------------------------------------------------");

        let choice = prompt("Выберите пункт [0-14]: ");
        match choice.as_str() {
            "0" | "q" | "exit" => break,
            "1" => {
                let cur = st.data.read().await.router.clone();
                let h = prompt(&format!("IP роутера [{}]: ", cur.host));
                let p = prompt(&format!("SSH порт [{}]: ", cur.port));
                let u = prompt(&format!("Логин [{}]: ", cur.username));
                let pw = prompt("Пароль SSH (Enter — оставить текущий): ");
                let wi = prompt(&format!("Wi-Fi интерфейс [{}]: ", cur.wifi_interface));
                {
                    let mut d = st.data.write().await;
                    if !h.is_empty() { d.router.host = h; }
                    if let Ok(port) = p.parse::<u16>() { d.router.port = port; }
                    if !u.is_empty() { d.router.username = u; }
                    if !pw.is_empty() { d.router.password = pw; }
                    if !wi.is_empty() { d.router.wifi_interface = wi; }
                }
                st.save().await;
                println!("Настройки роутера сохранены!");
                pause();
            }
            "2" => {
                let cfg = st.data.read().await.router.clone();
                match router::probe_router(&cfg).await {
                    Ok(s) => print_status(&s),
                    Err(e) => eprintln!("Ошибка: {e:#}"),
                }
                pause();
            }
            "3" => {
                let cfg = st.data.read().await.router.clone();
                println!("Скачиваю Xray-core с GitHub и устанавливаю на роутер...");
                match router::install_xray_on_router(&cfg).await {
                    Ok(m) => println!("{m}"),
                    Err(e) => eprintln!("Ошибка: {e:#}"),
                }
                pause();
            }
            "4" => {
                let cfg = st.data.read().await.router.clone();
                match router::start_vpn(&cfg).await {
                    Ok(m) => println!("{m}"),
                    Err(e) => eprintln!("Ошибка: {e:#}"),
                }
                pause();
            }
            "5" => {
                let cfg = st.data.read().await.router.clone();
                match router::stop_vpn(&cfg).await {
                    Ok(m) => println!("{m}"),
                    Err(e) => eprintln!("Ошибка: {e:#}"),
                }
                pause();
            }
            "6" => {
                println!("\n  [1] Добавить подписку (https://...)");
                println!("  [2] Добавить одиночный ключ (vless://...)");
                println!("  [3] Выбрать Основной сервер и применить на роутер");
                let sub_c = prompt("Выбор: ");
                if sub_c == "1" {
                    let url = prompt("URL подписки: ");
                    let sub_id = Uuid::new_v4().simple().to_string();
                    match vless::fetch_subscription(&url, &sub_id).await {
                        Ok(nodes) => {
                            let cnt = nodes.len();
                            {
                                let mut d = st.data.write().await;
                                d.subscriptions.push(Subscription {
                                    id: sub_id,
                                    name: url.clone(),
                                    url,
                                    server_count: cnt,
                                });
                                d.servers.extend(nodes);
                            }
                            st.save().await;
                            println!("Добавлено серверов: {cnt}");
                        }
                        Err(e) => eprintln!("Ошибка: {e:#}"),
                    }
                } else if sub_c == "2" {
                    let uri = prompt("Ссылка vless://...: ");
                    if let Some(node) = vless::parse_vless_uri(&uri, "manual") {
                        let name = node.name.clone();
                        st.data.write().await.servers.push(node);
                        st.save().await;
                        println!("Сервер '{name}' добавлен!");
                    } else {
                        eprintln!("Не удалось разобрать ссылку vless://");
                    }
                } else if sub_c == "3" {
                    let srvs = st.data.read().await.servers.clone();
                    for (i, s) in srvs.iter().enumerate() {
                        println!("  [{:>2}] {} ({}:{})", i + 1, s.name, s.address, s.port);
                    }
                    let idx_s = prompt("Номер Основного сервера: ");
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        if idx >= 1 && idx <= srvs.len() {
                            st.data.write().await.primary_server_id = Some(srvs[idx - 1].id.clone());
                            st.save().await;
                            cli_deploy_selected(&st).await;
                        }
                    }
                }
                pause();
            }
            "7" => {
                let path = prompt("Путь к .json / .txt файлу конфига: ");
                let cleaned = path.trim_matches('"');
                match std::fs::read_to_string(cleaned) {
                    Ok(raw) => {
                        let (cfg, bru, doms, macs) = {
                            let d = st.data.read().await;
                            (
                                d.router.clone(),
                                d.bypass_ru_default,
                                d.custom_direct_domains.clone(),
                                d.bypass_macs.clone(),
                            )
                        };
                        match router::deploy_custom_json(&cfg, &raw, true, bru, &doms, &macs).await {
                            Ok(m) => println!("{m}"),
                            Err(e) => eprintln!("Ошибка: {e:#}"),
                        }
                    }
                    Err(e) => eprintln!("Не удалось прочитать файл: {e}"),
                }
                pause();
            }
            "8" => {
                cli_ping_all(&st).await;
                pause();
            }
            "9" => {
                println!("\n  [1] Установить Zapret (nfqws) на роутер (1 клик)");
                println!("  [2] Включить Zapret (Универсальная стратегия)");
                println!("  [3] Включить Zapret (Мягкий multisplit)");
                println!("  [4] Включить Zapret (Агрессивная fake+md5sig)");
                println!("  [5] Выключить Zapret");
                let zc = prompt("Выбор: ");
                let cfg = st.data.read().await.router.clone();
                let res = match zc.as_str() {
                    "1" => zapret::install_zapret_on_router(&cfg).await,
                    "2" => zapret::start_zapret(&cfg, "general_alt", "").await,
                    "3" => zapret::start_zapret(&cfg, "multisplit", "").await,
                    "4" => zapret::start_zapret(&cfg, "fakedsplit", "").await,
                    "5" => zapret::stop_zapret(&cfg).await,
                    _ => Ok("Отменено".into()),
                };
                match res {
                    Ok(m) => println!("{m}"),
                    Err(e) => eprintln!("Ошибка: {e:#}"),
                }
                pause();
            }
            "10" => {
                let (bru, doms) = {
                    let d = st.data.read().await;
                    (d.bypass_ru_default, d.custom_direct_domains.clone())
                };
                println!("Встроенный обход .ru/.рф/банков: {}", if bru { "ВКЛ" } else { "ВЫКЛ" });
                println!("Свои домены без VPN: {}", if doms.is_empty() { "(нет)".into() } else { doms.join(", ") });
                let add = prompt("Добавить домен без VPN (или Enter чтобы пропустить): ");
                if !add.is_empty() {
                    st.data.write().await.custom_direct_domains.push(add);
                    st.save().await;
                    println!("Добавлено! Примените конфиг для активации.");
                }
                pause();
            }
            "11" => {
                let cfg = st.data.read().await.router.clone();
                let ans = prompt("Включить [1] или выключить [2] автозапуск?: ");
                if ans == "1" || ans == "2" {
                    match router::configure_autostart(&cfg, ans == "1").await {
                        Ok(m) => println!("{m}"),
                        Err(e) => eprintln!("Ошибка: {e:#}"),
                    }
                }
                pause();
            }
            "12" => {
                cli_diagnose(&st).await;
                pause();
            }
            "13" => {
                let cfg = st.data.read().await.router.clone();
                match router::check_router_ip(&cfg).await {
                    Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
                    Err(e) => eprintln!("Ошибка: {e:#}"),
                }
                pause();
            }
            "14" => {
                let cur = env!("CARGO_PKG_VERSION");
                match fetch_latest_release().await {
                    Ok((tag, url, _)) => {
                        if tag == cur {
                            println!("У вас уже последняя версия v{cur}!");
                        } else {
                            println!("Доступна новая версия v{tag} (текущая v{cur}): {url}");
                        }
                    }
                    Err(e) => eprintln!("Не удалось проверить обновления: {e:#}"),
                }
                pause();
            }
            _ => println!("Неизвестный пункт."),
        }
    }
}

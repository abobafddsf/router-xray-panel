use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use url::Url;
use uuid::Uuid;

use crate::models::ServerNode;

pub fn parse_vless_uri(uri: &str, source_id: &str) -> Option<ServerNode> {
    let trimmed = uri.trim();
    if !trimmed.starts_with("vless://") {
        return None;
    }

    let parsed = Url::parse(trimmed).ok()?;
    let uuid = parsed.username().to_string();
    let address = parsed.host_str()?.to_string();
    let port = parsed.port().unwrap_or(443);

    let params: HashMap<String, String> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let name = parsed
        .fragment()
        .map(|f| percent_decode(f))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{address}:{port}"));

    let get = |k: &str, default: &str| {
        params
            .get(k)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| default.to_string())
    };

    Some(ServerNode {
        id: Uuid::new_v4().simple().to_string(),
        name,
        raw_uri: trimmed.to_string(),
        source_id: source_id.to_string(),
        uuid,
        address,
        port,
        flow: get("flow", ""),
        encryption: get("encryption", "none"),
        security: get("security", "none"),
        network: get("type", "tcp"),
        sni: get("sni", ""),
        fp: get("fp", "chrome"),
        pbk: get("pbk", ""),
        sid: get("sid", ""),
        spx: get("spx", ""),
        path: get("path", "/"),
        host_header: get("host", ""),
        service_name: get("serviceName", ""),
    })
}

fn percent_decode(input: &str) -> String {
    url::form_urlencoded::parse(format!("x={input}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_else(|| input.to_string())
}

fn try_decode_base64(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return None;
    }
    let pad = (4 - (cleaned.len() % 4)) % 4;
    let padded = format!("{cleaned}{}", "=".repeat(pad));

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&padded)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&padded))
        .ok()?;
    String::from_utf8(bytes).ok()
}

pub async fn fetch_subscription(sub_url: &str, source_id: &str) -> Result<Vec<ServerNode>> {
    let client = reqwest::Client::builder()
        .user_agent("v2rayNG/1.8.5")
        .cookie_store(true)
        .timeout(std::time::Duration::from_secs(15))
        .build()?;

    let resp = client
        .get(sub_url)
        .send()
        .await
        .context("Не удалось загрузить URL подписки")?;

    if !resp.status().is_success() {
        return Err(anyhow!("Сервер подписки вернул HTTP {}", resp.status()));
    }

    let body = resp.text().await?;
    let content = if body.contains("vless://") {
        body
    } else {
        try_decode_base64(&body).unwrap_or(body)
    };

    let nodes: Vec<ServerNode> = content
        .lines()
        .filter_map(|line| parse_vless_uri(line, source_id))
        .collect();

    if nodes.is_empty() {
        return Err(anyhow!(
            "В подписке не найдено ни одной поддерживаемой ссылки vless://"
        ));
    }
    Ok(nodes)
}

fn build_vless_outbound(node: &ServerNode, tag: &str) -> Value {
    let mut settings = serde_json::Map::new();
    settings.insert("address".into(), json!(node.address));
    settings.insert("port".into(), json!(node.port));
    settings.insert("id".into(), json!(node.uuid));
    settings.insert(
        "encryption".into(),
        json!(if node.encryption.is_empty() {
            "none"
        } else {
            &node.encryption
        }),
    );
    if !node.flow.is_empty() {
        settings.insert("flow".into(), json!(node.flow));
    }

    let mut stream = serde_json::Map::new();
    let net = if node.network.is_empty() {
        "tcp"
    } else {
        &node.network
    };
    stream.insert("network".into(), json!(net));

    let sec = if node.security.is_empty() {
        "none"
    } else {
        &node.security
    };
    stream.insert("security".into(), json!(sec));

    if sec == "reality" {
        stream.insert(
            "realitySettings".into(),
            json!({
                "serverName": node.sni,
                "fingerprint": if node.fp.is_empty() { "chrome" } else { &node.fp },
                "publicKey": node.pbk,
                "shortId": node.sid,
                "spiderX": node.spx
            }),
        );
    } else if sec == "tls" {
        let sni = if !node.sni.is_empty() {
            &node.sni
        } else if !node.host_header.is_empty() {
            &node.host_header
        } else {
            &node.address
        };
        stream.insert(
            "tlsSettings".into(),
            json!({
                "serverName": sni,
                "fingerprint": if node.fp.is_empty() { "chrome" } else { &node.fp }
            }),
        );
    }

    if net == "ws" {
        let mut ws = serde_json::Map::new();
        ws.insert("path".into(), json!(node.path));
        if !node.host_header.is_empty() {
            ws.insert("host".into(), json!(node.host_header));
        }
        stream.insert("wsSettings".into(), Value::Object(ws));
    } else if net == "grpc" {
        stream.insert(
            "grpcSettings".into(),
            json!({
                "serviceName": node.service_name
            }),
        );
    } else if net == "xhttp" || net == "splithttp" {
        let mut xh = serde_json::Map::new();
        xh.insert("path".into(), json!(node.path));
        if !node.host_header.is_empty() {
            xh.insert("host".into(), json!(node.host_header));
        }
        stream.insert("xhttpSettings".into(), Value::Object(xh));
    }

    json!({
        "tag": tag,
        "protocol": "vless",
        "settings": Value::Object(settings),
        "streamSettings": Value::Object(stream)
    })
}

pub fn ru_direct_domains() -> Vec<&'static str> {
    vec![
        "domain:ru",
        "domain:su",
        "domain:xn--p1ai",
        "domain:vk.com",
        "domain:userapi.com",
        "domain:yandex.com",
        "domain:yandex.net",
        "domain:yastatic.net",
        "domain:avito.st",
        "domain:2gis.com",
        "domain:sberbank.com",
        "domain:wildberries.by",
        "domain:wbbasket.ru",
        "domain:wbstatic.net",
        "domain:ozon.ru",
        "domain:ozone.ru",
        "domain:okcdn.ru",
        "domain:vkuser.net",
        "domain:vk-cdn.net",
        "domain:mradx.net",
        "domain:tbank.ru",
        "domain:tinkoff.ru",
        "domain:sber.ru",
        "domain:gosuslugi.ru",
    ]
}

pub fn build_direct_domains(bypass_ru: bool, custom_domains: &[String]) -> Vec<String> {
    let mut list: Vec<String> = if bypass_ru {
        ru_direct_domains().into_iter().map(String::from).collect()
    } else {
        Vec::new()
    };
    for raw in custom_domains {
        let d = raw.trim();
        if d.is_empty() {
            continue;
        }
        if d.starts_with("domain:") || d.starts_with("full:") || d.starts_with("regexp:") {
            list.push(d.to_string());
        } else {
            list.push(format!("domain:{d}"));
        }
    }
    list
}

pub fn build_xray_config(
    primary: &ServerNode,
    backups: &[ServerNode],
    bypass_ru: bool,
    custom_domains: &[String],
) -> Value {
    let mut outbounds = vec![build_vless_outbound(primary, "primary")];
    for (idx, b) in backups.iter().enumerate() {
        outbounds.push(build_vless_outbound(b, &format!("backup-{}", idx + 1)));
    }
    outbounds.push(json!({
        "tag": "direct",
        "protocol": "freedom"
    }));

    let mut root = serde_json::Map::new();
    root.insert(
        "log".into(),
        json!({
            "access": "none",
            "loglevel": "warning"
        }),
    );
    root.insert(
        "inbounds".into(),
        json!([
            {
                "tag": "tproxy-tcp",
                "listen": "0.0.0.0",
                "port": 12345,
                "protocol": "dokodemo-door",
                "settings": {
                    "network": "tcp",
                    "followRedirect": true
                },
                "sniffing": {
                    "enabled": true,
                    "destOverride": ["http", "tls"]
                }
            },
            {
                "tag": "dns-udp",
                "listen": "0.0.0.0",
                "port": 1053,
                "protocol": "dokodemo-door",
                "settings": {
                    "address": "1.1.1.1",
                    "port": 53,
                    "network": "udp"
                }
            },
            {
                "tag": "socks-local",
                "listen": "127.0.0.1",
                "port": 10808,
                "protocol": "socks",
                "settings": {
                    "udp": false
                }
            }
        ]),
    );
    root.insert("outbounds".into(), Value::Array(outbounds));

    let direct_domains = build_direct_domains(bypass_ru, custom_domains);
    let mut rules: Vec<Value> = Vec::new();
    if !direct_domains.is_empty() {
        rules.push(json!({
            "type": "field",
            "inboundTag": ["tproxy-tcp"],
            "domain": direct_domains,
            "outboundTag": "direct"
        }));
    }

    if !backups.is_empty() {
        let mut costs = vec![json!({
            "regexp": false,
            "match": "primary",
            "value": 0.1
        })];
        for idx in 0..backups.len() {
            costs.push(json!({
                "regexp": false,
                "match": format!("backup-{}", idx + 1),
                "value": (idx + 1) as f64
            }));
        }

        rules.push(json!({
            "type": "field",
            "inboundTag": ["tproxy-tcp", "dns-udp", "socks-local"],
            "balancerTag": "vpn-balancer"
        }));

        root.insert(
            "observatory".into(),
            json!({
                "subjectSelector": ["primary", "backup-"],
                "probeUrl": "https://www.gstatic.com/generate_204",
                "probeInterval": "60s",
                "enableConcurrency": false
            }),
        );
        root.insert(
            "routing".into(),
            json!({
                "domainStrategy": "AsIs",
                "balancers": [
                    {
                        "tag": "vpn-balancer",
                        "selector": ["primary", "backup-"],
                        "fallbackTag": "backup-1",
                        "strategy": {
                            "type": "leastLoad",
                            "settings": {
                                "expected": 1,
                                "maxRTT": "2000ms",
                                "tolerance": 0.1,
                                "baselines": ["150ms", "500ms", "1200ms"],
                                "costs": costs
                            }
                        }
                    }
                ],
                "rules": rules
            }),
        );
    } else {
        rules.push(json!({
            "type": "field",
            "inboundTag": ["tproxy-tcp", "dns-udp", "socks-local"],
            "outboundTag": "primary"
        }));
        root.insert(
            "routing".into(),
            json!({
                "domainStrategy": "AsIs",
                "rules": rules
            }),
        );
    }

    Value::Object(root)
}

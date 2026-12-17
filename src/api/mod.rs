pub mod cub;
pub mod jacred;
pub mod kinopoisk;
pub mod tmdb;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::Command;
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

fn detect_windows_proxy() -> Option<String> {
    #[cfg(windows)]
    {
        let mut cmd_en = Command::new("reg");
        cmd_en
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                "/v",
                "ProxyEnable",
            ])
            .creation_flags(0x08000000);
        let out_en = cmd_en.output().ok()?;
        let s_en = String::from_utf8_lossy(&out_en.stdout);
        if !s_en.contains("0x1") {
            return None;
        }

        let mut cmd_srv = Command::new("reg");
        cmd_srv
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                "/v",
                "ProxyServer",
            ])
            .creation_flags(0x08000000);
        let out_srv = cmd_srv.output().ok()?;
        let s_srv = String::from_utf8_lossy(&out_srv.stdout);
        for line in s_srv.lines() {
            if line.contains("ProxyServer") {
                if let Some(val) = line.split_whitespace().last() {
                    let v = val.trim();
                    if !v.is_empty() {
                        let url = if v.starts_with("http://") || v.starts_with("https://") || v.starts_with("socks") {
                            v.to_string()
                        } else {
                            format!("http://{v}")
                        };
                        return Some(url);
                    }
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
struct DohResolver {
    cache: Arc<Mutex<HashMap<String, Vec<IpAddr>>>>,
    bootstrap: reqwest::Client,
}

impl DohResolver {
    fn new(proxy_url: Option<&str>) -> Self {
        let mut b = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5));
        if let Some(p) = proxy_url {
            if let Ok(pr) = reqwest::Proxy::all(p) {
                b = b.proxy(pr);
            }
        }
        Self {
            cache: Arc::new(Mutex::new(HashMap::new())),
            bootstrap: b.build().unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    async fn resolve_doh(&self, host: &str) -> Vec<IpAddr> {
        if let Some(ips) = self.cache.lock().ok().and_then(|c| c.get(host).cloned()) {
            return ips;
        }

        if let Ok(addrs) = tokio::net::lookup_host((host, 443)).await {
            let valid: Vec<IpAddr> = addrs
                .map(|a| a.ip())
                .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
                .collect();
            if !valid.is_empty() {
                if let Ok(mut c) = self.cache.lock() {
                    c.insert(host.to_string(), valid.clone());
                }
                return valid;
            }
        }

        let doh_urls = [
            format!("https://8.8.8.8/resolve?name={}&type=A", urlencoding::encode(host)),
            format!("https://1.1.1.1/dns-query?name={}&type=A", urlencoding::encode(host)),
            format!("https://dns.google/resolve?name={}&type=A", urlencoding::encode(host)),
        ];

        for url in doh_urls {
            if let Ok(resp) = self
                .bootstrap
                .get(&url)
                .header("Accept", "application/dns-json")
                .send()
                .await
            {
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    if let Some(answers) = val.get("Answer").and_then(|a| a.as_array()) {
                        let ips: Vec<IpAddr> = answers
                            .iter()
                            .filter(|a| a.get("type").and_then(|t| t.as_i64()) == Some(1))
                            .filter_map(|a| a.get("data").and_then(|d| d.as_str()))
                            .filter_map(|s| s.parse::<Ipv4Addr>().ok())
                            .map(IpAddr::V4)
                            .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
                            .collect();
                        if !ips.is_empty() {
                            crate::logger::log(&format!("DoH resolved {host} -> {ips:?}"));
                            if let Ok(mut c) = self.cache.lock() {
                                c.insert(host.to_string(), ips.clone());
                            }
                            return ips;
                        }
                    }
                }
            }
        }
        Vec::new()
    }
}

impl Resolve for DohResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let resolver = self.clone();
        let host = name.as_str().to_string();
        Box::pin(async move {
            let ips = resolver.resolve_doh(&host).await;
            let addrs: Addrs = Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}

pub fn http_client(timeout_sec: u64) -> reqwest::Client {
    let sys_proxy = detect_windows_proxy();
    if let Some(ref p) = sys_proxy {
        crate::logger::log(&format!("Using Windows system proxy: {p}"));
    } else {
        crate::logger::log("No Windows system proxy detected");
    }

    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_sec.max(5)))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36");

    if let Some(ref p) = sys_proxy {
        if let Ok(mut pr) = reqwest::Proxy::all(p) {
            // Let the proxy resolve remote hosts, but bypass proxy for local TorrServe (127.0.0.1 / localhost)
            pr = pr.no_proxy(reqwest::NoProxy::from_string("127.0.0.1,localhost"));
            builder = builder.proxy(pr);
            return builder.build().unwrap_or_else(|_| reqwest::Client::new());
        }
    }

    builder
        .dns_resolver(Arc::new(DohResolver::new(sys_proxy.as_deref())))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

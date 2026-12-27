pub mod ai;
pub mod cub;
pub mod jacred;
pub mod kinopoisk;
pub mod tmdb;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::process::Command;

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
        let mut b = reqwest::Client::builder().timeout(std::time::Duration::from_secs(2));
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

    async fn udp_dns_resolve_ipv4(host: &str) -> Vec<IpAddr> {
        let mut pkt = vec![
            0x12, 0x34, // ID
            0x01, 0x00, // Standard query, recursion desired
            0x00, 0x01, // QDCOUNT = 1
            0x00, 0x00, // ANCOUNT = 0
            0x00, 0x00, // NSCOUNT = 0
            0x00, 0x00, // ARCOUNT = 0
        ];
        for label in host.split('.') {
            if label.is_empty() || label.len() > 63 {
                return Vec::new();
            }
            pkt.push(label.len() as u8);
            pkt.extend_from_slice(label.as_bytes());
        }
        pkt.push(0); // end of QNAME
        pkt.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]); // QTYPE=A, QCLASS=IN

        let Ok(sock) = tokio::net::UdpSocket::bind("0.0.0.0:0").await else {
            return Vec::new();
        };
        for dns in ["1.1.1.1:53", "8.8.8.8:53"] {
            if sock.send_to(&pkt, dns).await.is_err() {
                continue;
            }
            let mut buf = [0u8; 512];
            if let Ok(Ok((len, _))) =
                tokio::time::timeout(std::time::Duration::from_secs(2), sock.recv_from(&mut buf)).await
            {
                if len < 12 {
                    continue;
                }
                let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;
                let mut pos = 12;
                // Skip QNAME
                while pos < len && buf[pos] != 0 {
                    if (buf[pos] & 0xC0) == 0xC0 {
                        pos += 2;
                        break;
                    }
                    pos += 1 + buf[pos] as usize;
                }
                if pos < len && buf[pos] == 0 {
                    pos += 1;
                }
                pos += 4; // QTYPE + QCLASS

                let mut ips = Vec::new();
                for _ in 0..ancount {
                    if pos >= len {
                        break;
                    }
                    // Skip NAME
                    if (buf[pos] & 0xC0) == 0xC0 {
                        pos += 2;
                    } else {
                        while pos < len && buf[pos] != 0 {
                            pos += 1 + buf[pos] as usize;
                        }
                        pos += 1;
                    }
                    if pos + 10 > len {
                        break;
                    }
                    let rtype = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
                    let rdlength = u16::from_be_bytes([buf[pos + 8], buf[pos + 9]]) as usize;
                    pos += 10;
                    if pos + rdlength > len {
                        break;
                    }
                    if rtype == 1 && rdlength == 4 {
                        let ip = Ipv4Addr::new(buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]);
                        if !ip.is_loopback() && !ip.is_unspecified() {
                            ips.push(IpAddr::V4(ip));
                        }
                    }
                    pos += rdlength;
                }
                if !ips.is_empty() {
                    return ips;
                }
            }
        }
        Vec::new()
    }

    async fn resolve_doh(&self, host: &str) -> Vec<IpAddr> {
        if host == "localhost" || host == "127.0.0.1" {
            return vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        }
        if let Some(ips) = self.cache.lock().ok().and_then(|c| c.get(host).cloned()) {
            return ips;
        }

        if let Ok(addrs) = tokio::net::lookup_host((host, 443)).await {
            let valid: Vec<IpAddr> = addrs
                .map(|a| a.ip())
                .filter(|ip| ip.is_ipv4() && !ip.is_loopback() && !ip.is_unspecified())
                .collect();
            if !valid.is_empty() {
                if let Ok(mut c) = self.cache.lock() {
                    c.insert(host.to_string(), valid.clone());
                }
                return valid;
            }
        }

        let udp_ips = Self::udp_dns_resolve_ipv4(host).await;
        if !udp_ips.is_empty() {
            if let Ok(mut c) = self.cache.lock() {
                c.insert(host.to_string(), udp_ips.clone());
            }
            return udp_ips;
        }

        let doh_urls = [
            format!("https://1.1.1.1/dns-query?name={}&type=A", urlencoding::encode(host)),
            format!("https://9.9.9.9:5053/dns-query?name={}&type=A", urlencoding::encode(host)),
            format!("https://8.8.8.8/resolve?name={}&type=A", urlencoding::encode(host)),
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
        if host == "api.themoviedb.org" || host == "api.tmdb.org" {
            return vec![IpAddr::V4(Ipv4Addr::new(143, 204, 238, 64))];
        }
        if host == "image.tmdb.org" {
            return vec![IpAddr::V4(Ipv4Addr::new(79, 127, 134, 231))];
        }
        if host == "imagetmdb.com" {
            return vec![IpAddr::V4(Ipv4Addr::new(188, 114, 96, 0))];
        }
        if host == "nl.imagetmdb.com" {
            return vec![IpAddr::V4(Ipv4Addr::new(117, 55, 203, 183))];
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

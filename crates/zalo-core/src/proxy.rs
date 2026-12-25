//! Proxy dùng chung cho mọi kết nối TCP (HTTP API, tải media, WebSocket).
//!
//! Zalux **không có proxy cấu hình trong app**; mọi kết nối tự đọc theo thứ tự ưu tiên:
//! 1. `ZALUX_PROXY` / `ZALO_LAB_PROXY` (tên cũ, dùng cho lab/CI) — khai báo tường minh,
//!    sai cấu hình thì chặn kết nối (fail-closed).
//! 2. Biến chuẩn `HTTPS_PROXY` / `ALL_PROXY` / `HTTP_PROXY` (kèm biến chữ thường) và
//!    `NO_PROXY` / `no_proxy`.
//! 3. Proxy hệ điều hành: Windows registry (Internet Settings), macOS SystemConfiguration,
//!    Linux desktop (GNOME qua `gsettings`, KDE qua `kioslaverc`).
//! 4. Không có cấu hình thì nối trực tiếp.
//!
//! HTTP và WebSocket dùng cùng một bộ phân giải để không lệch nhau. Nguyên tắc
//! **fail-closed**: proxy đã khai báo qua biến môi trường mà sai cú pháp hoặc không kết nối
//! được thì kết nối thất bại, không bao giờ âm thầm đi thẳng. Cấu hình chỉ đọc một lần khi
//! khởi động; đổi proxy cần khởi động lại.
//!
//! Giới hạn đã biết: chưa hỗ trợ script PAC/WPAD và proxy cần xác thực NTLM/Kerberos.

use std::sync::OnceLock;

use base64::Engine as _;
use hyper_util::client::proxy::matcher::{Intercept, Matcher};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::{Result, ZaloApiError};

/// Cổng "discard" trên loopback: dùng khi cấu hình sai để mọi request đều lỗi thay vì đi thẳng.
const DEAD_PROXY: &str = "http://127.0.0.1:9";
const MAX_CONNECT_RESPONSE: usize = 8 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scheme {
    Http,
    Socks5,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProxyConfig {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub auth: Option<(String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SourceKind {
    /// Khai báo tường minh qua biến môi trường (ZALUX hoặc biến chuẩn).
    Configured,
    /// Proxy hệ điều hành mà reqwest cũng tự đọc (`system-proxy`).
    #[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
    SystemNative,
    /// Proxy desktop Linux do module này đọc và phải truyền tường minh vào reqwest.
    LinuxDesktop,
}

struct Active {
    source: &'static str,
    kind: SourceKind,
    config: ProxyConfig,
    matcher: Matcher,
    no_proxy: String,
}

enum State {
    Direct,
    Active(Box<Active>),
    Invalid(String),
}

static STATE: OnceLock<State> = OnceLock::new();

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl ProxyConfig {
    /// Nhận `http://[user:pass@]host:port`, `socks5://…`, `socks5h://…`,
    /// `host:port` (hiểu là HTTP) hoặc `host:port:user:pass`.
    /// Thông báo lỗi cố ý không lặp lại chuỗi nhập để tránh lộ mật khẩu vào log.
    pub fn parse(raw: &str) -> std::result::Result<Self, String> {
        let raw = raw.trim();
        let mut auth = None;
        let text = if raw.contains("://") {
            raw.to_string()
        } else {
            let parts: Vec<&str> = raw.splitn(4, ':').collect();
            if parts.len() == 4 && !raw.contains('@') && !raw.starts_with('[') {
                auth = Some((parts[2].to_string(), parts[3].to_string()));
                format!("http://{}:{}", parts[0], parts[1])
            } else {
                format!("http://{raw}")
            }
        };
        let (scheme_name, rest) = text.split_once("://").ok_or("thiếu giao thức")?;
        let scheme = match scheme_name.to_ascii_lowercase().as_str() {
            "http" => Scheme::Http,
            "socks5" | "socks5h" => Scheme::Socks5,
            _ => return Err("chỉ hỗ trợ proxy http:// hoặc socks5://".into()),
        };
        // Phân tích dưới scheme giả để `url` không tự bỏ cổng mặc định (vd `:80`).
        let url = url::Url::parse(&format!("proxy://{rest}")).map_err(|_| "địa chỉ proxy không hợp lệ")?;
        let host = url.host_str().unwrap_or_default().to_string();
        if host.is_empty() {
            return Err("thiếu máy chủ proxy".into());
        }
        let port = url.port().filter(|p| *p != 0).ok_or("thiếu cổng proxy")?;
        if !url.path().trim_matches('/').is_empty() || url.query().is_some() {
            return Err("địa chỉ proxy không được có đường dẫn".into());
        }
        if !url.username().is_empty() {
            auth = Some((
                percent_decode(url.username()),
                percent_decode(url.password().unwrap_or_default()),
            ));
        }
        Ok(Self { scheme, host, port, auth })
    }

    fn build_url(&self, auth: Option<String>) -> String {
        let scheme = match self.scheme {
            Scheme::Http => "http",
            // `socks5h`: phân giải DNS phía proxy để không lộ tên miền qua DNS cục bộ.
            Scheme::Socks5 => "socks5h",
        };
        let auth = auth.map(|a| format!("{a}@")).unwrap_or_default();
        format!("{scheme}://{auth}{}:{}", self.host, self.port)
    }

    pub fn url(&self) -> String {
        self.build_url(
            self.auth
                .as_ref()
                .map(|(u, p)| format!("{}:{}", percent_encode(u), percent_encode(p))),
        )
    }

    /// Bản hiển thị/log: không chứa mật khẩu.
    pub fn redacted(&self) -> String {
        self.build_url(self.auth.as_ref().map(|_| "***".to_string()))
    }

    fn host_unbracketed(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }

    /// Dựng cấu hình từ kết quả `hyper-util` đã chọn proxy cho đích HTTPS.
    fn from_intercept(intercept: &Intercept) -> std::result::Result<Self, String> {
        let uri = intercept.uri();
        let scheme = match uri.scheme_str() {
            Some("http") | Some("https") => Scheme::Http,
            Some("socks5") | Some("socks5h") | Some("socks") => Scheme::Socks5,
            other => return Err(format!("proxy hệ điều hành dùng giao thức chưa hỗ trợ ({other:?})")),
        };
        let host = uri
            .host()
            .ok_or_else(|| "proxy hệ điều hành thiếu máy chủ".to_string())?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        if host.is_empty() {
            return Err("proxy hệ điều hành thiếu máy chủ".into());
        }
        let port = uri.port_u16().unwrap_or(match scheme {
            Scheme::Http => 80,
            Scheme::Socks5 => 1080,
        });
        let auth = if let Some((u, p)) = intercept.raw_auth() {
            Some((u.to_string(), p.to_string()))
        } else if let Some(header) = intercept.basic_auth() {
            let raw = header
                .to_str()
                .ok()
                .and_then(|s| s.strip_prefix("Basic "))
                .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
                .ok_or_else(|| "proxy hệ điều hành có xác thực không đọc được".to_string())?;
            let text = String::from_utf8(raw).map_err(|_| "xác thực proxy không phải UTF-8".to_string())?;
            let (u, p) = text
                .split_once(':')
                .ok_or_else(|| "xác thực proxy thiếu dấu hai chấm".to_string())?;
            Some((u.to_string(), p.to_string()))
        } else {
            None
        };
        Ok(Self { scheme, host, port, auth })
    }

    /// Mở đường hầm TCP tới `host:port` xuyên qua proxy.
    pub async fn tunnel(&self, host: &str, port: u16) -> Result<TcpStream> {
        let fail = |m: String| ZaloApiError::Message(format!("proxy {}: {m}", self.redacted()));
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let proxy_addr = (self.host_unbracketed(), self.port);
        match self.scheme {
            Scheme::Socks5 => {
                let stream = match &self.auth {
                    Some((u, p)) => {
                        tokio_socks::tcp::Socks5Stream::connect_with_password(
                            proxy_addr,
                            (host, port),
                            u,
                            p,
                        )
                        .await
                    }
                    None => tokio_socks::tcp::Socks5Stream::connect(proxy_addr, (host, port)).await,
                }
                .map_err(|e| fail(e.to_string()))?;
                Ok(stream.into_inner())
            }
            Scheme::Http => {
                let mut stream = TcpStream::connect(proxy_addr)
                    .await
                    .map_err(|e| fail(e.to_string()))?;
                let authority = if host.contains(':') {
                    format!("[{host}]:{port}")
                } else {
                    format!("{host}:{port}")
                };
                let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
                if let Some((u, p)) = &self.auth {
                    let token = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"));
                    req.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
                }
                req.push_str("\r\n");
                stream
                    .write_all(req.as_bytes())
                    .await
                    .map_err(|e| fail(e.to_string()))?;
                // Đọc từng byte để không nuốt mất dữ liệu TLS phía sau phần header.
                let mut head = Vec::with_capacity(128);
                while !head.ends_with(b"\r\n\r\n") {
                    if head.len() >= MAX_CONNECT_RESPONSE {
                        return Err(fail("phản hồi CONNECT quá dài".into()));
                    }
                    head.push(stream.read_u8().await.map_err(|e| fail(e.to_string()))?);
                }
                let status = String::from_utf8_lossy(&head);
                let status = status.lines().next().unwrap_or_default();
                if status.split_whitespace().nth(1) != Some("200") {
                    return Err(fail(format!("CONNECT bị từ chối ({status})")));
                }
                Ok(stream)
            }
        }
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn first_nonempty_env(keys: &[&'static str]) -> Option<(&'static str, String)> {
    let pairs: Vec<(&'static str, String)> = keys
        .iter()
        .filter_map(|k| non_empty_env(k).map(|v| (*k, v)))
        .collect();
    pick_first_nonempty(&pairs)
}

fn pick_first_nonempty(pairs: &[(&'static str, String)]) -> Option<(&'static str, String)> {
    pairs
        .iter()
        .find(|(_, value)| !value.trim().is_empty())
        .cloned()
}

fn no_proxy_env() -> String {
    first_nonempty_env(&["NO_PROXY", "no_proxy"])
        .map(|(_, v)| v)
        .unwrap_or_default()
}

fn matcher_for(config_url: &str, no_proxy: &str) -> Matcher {
    Matcher::builder()
        .all(config_url.to_string())
        .no(no_proxy.to_string())
        .build()
}

fn destination_uri(host: &str, port: u16, tls: bool) -> Option<http::Uri> {
    let scheme = if tls { "https" } else { "http" };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    format!("{scheme}://{authority}/").parse().ok()
}

impl Active {
    fn bypasses(&self, host: &str, port: u16, tls: bool) -> bool {
        let Some(uri) = destination_uri(host, port, tls) else {
            return false;
        };
        self.matcher.intercept(&uri).is_none()
    }
}

fn active_from_config(source: &'static str, kind: SourceKind, config: ProxyConfig, no_proxy: String) -> State {
    let matcher = matcher_for(&config.url(), &no_proxy);
    State::Active(Box::new(Active {
        source,
        kind,
        config,
        matcher,
        no_proxy,
    }))
}

fn state_from_explicit(source: &'static str, raw: &str) -> State {
    match ProxyConfig::parse(raw) {
        Ok(config) => active_from_config(source, SourceKind::Configured, config, no_proxy_env()),
        Err(e) => State::Invalid(e),
    }
}

fn state_from_standard_env(source: &'static str, raw: &str) -> State {
    match ProxyConfig::parse(raw) {
        Ok(config) => active_from_config(source, SourceKind::Configured, config, no_proxy_env()),
        Err(e) => State::Invalid(e),
    }
}

fn config_from_matcher(matcher: &Matcher) -> std::result::Result<Option<ProxyConfig>, String> {
    let uri: http::Uri = "https://zalux-proxy-probe.invalid/"
        .parse()
        .map_err(|e| format!("uri dò proxy: {e}"))?;
    match matcher.intercept(&uri) {
        None => Ok(None),
        Some(intercept) => ProxyConfig::from_intercept(&intercept).map(Some),
    }
}

/// Kết quả đọc cấu hình proxy desktop Linux (GNOME hoặc KDE).
#[derive(Debug, Default, PartialEq, Eq)]
struct DesktopProxy {
    http: Option<String>,
    https: Option<String>,
    socks: Option<String>,
    ignore: Vec<String>,
    auto_detected: bool,
}

impl DesktopProxy {
    fn is_manual(&self) -> bool {
        self.http.is_some() || self.https.is_some() || self.socks.is_some()
    }
}

fn normalize_ignore_patterns(patterns: impl IntoIterator<Item = String>) -> Vec<String> {
    patterns
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .map(|p| p.strip_prefix("*.").map(|rest| format!(".{rest}")).unwrap_or(p))
        .collect()
}

fn desktop_endpoint(
    host: &str,
    port: Option<u16>,
    scheme: &str,
) -> std::result::Result<Option<String>, String> {
    let host = host.trim();
    if host.is_empty() {
        return Ok(None);
    }
    let port = port
        .filter(|p| *p > 0)
        .ok_or_else(|| "proxy desktop thiếu cổng".to_string())?;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let raw = format!("{scheme}://{host}:{port}");
    let config = ProxyConfig::parse(&raw)?;
    Ok(Some(config.url()))
}

fn normalize_desktop_proxy_url(
    raw: &str,
    default_scheme: &str,
) -> std::result::Result<Option<String>, String> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return Ok(None);
    }
    let raw = raw
        .strip_prefix("socks://")
        .map(|rest| format!("socks5://{rest}"))
        .unwrap_or_else(|| raw.to_string());
    let candidate = if raw.contains("://") {
        raw
    } else {
        format!("{default_scheme}://{raw}")
    };
    let config = ProxyConfig::parse(&candidate)?;
    Ok(Some(config.url()))
}

fn gs_string(value: &str) -> Option<String> {
    let value = value.trim();
    let inner = value.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.replace("\\'", "'").replace("\\\\", "\\"))
}

fn gs_string_array(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut s = String::new();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    s.push(next);
                }
            } else if ch == '\'' {
                break;
            } else {
                s.push(ch);
            }
        }
        out.push(s);
    }
    out
}

fn parse_gnome_gsettings(text: &str) -> std::result::Result<DesktopProxy, String> {
    let mut mode: Option<String> = None;
    let mut http_host = String::new();
    let mut http_port: Option<u16> = None;
    let mut https_host = String::new();
    let mut https_port: Option<u16> = None;
    let mut socks_host = String::new();
    let mut socks_port: Option<u16> = None;
    let mut ignore: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(3, ' ');
        let schema = parts.next().unwrap_or_default();
        let key = parts.next().unwrap_or_default();
        let value = parts.next().unwrap_or_default().trim();
        match (schema, key) {
            ("org.gnome.system.proxy", "mode") => mode = gs_string(value),
            ("org.gnome.system.proxy", "ignore-hosts") => ignore = gs_string_array(value),
            ("org.gnome.system.proxy.http", "host") => http_host = gs_string(value).unwrap_or_default(),
            ("org.gnome.system.proxy.http", "port") => http_port = value.parse().ok(),
            ("org.gnome.system.proxy.https", "host") => https_host = gs_string(value).unwrap_or_default(),
            ("org.gnome.system.proxy.https", "port") => https_port = value.parse().ok(),
            ("org.gnome.system.proxy.socks", "host") => socks_host = gs_string(value).unwrap_or_default(),
            ("org.gnome.system.proxy.socks", "port") => socks_port = value.parse().ok(),
            _ => {}
        }
    }

    let mut out = DesktopProxy {
        ignore: normalize_ignore_patterns(ignore),
        ..Default::default()
    };
    match mode.as_deref() {
        Some("manual") => {
            out.http = desktop_endpoint(&http_host, http_port, "http")?;
            out.https = desktop_endpoint(&https_host, https_port, "http")?;
            out.socks = desktop_endpoint(&socks_host, socks_port, "socks5")?;
        }
        Some("auto") => out.auto_detected = true,
        _ => {}
    }
    Ok(out)
}

fn parse_kde_kioslaverc(text: &str) -> std::result::Result<DesktopProxy, String> {
    let mut in_proxy = false;
    let mut proxy_type: Option<i32> = None;
    let mut http = None;
    let mut https = None;
    let mut socks = None;
    let mut ignore: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_proxy = line.eq_ignore_ascii_case("[proxy]");
            continue;
        }
        if !in_proxy {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "ProxyType" => proxy_type = value.trim().parse::<i32>().ok(),
            "httpProxy" => http = normalize_desktop_proxy_url(value, "http")?,
            "httpsProxy" => https = normalize_desktop_proxy_url(value, "http")?,
            "socksProxy" => socks = normalize_desktop_proxy_url(value, "socks5")?,
            "NoProxyFor" => {
                ignore = value
                    .split([',', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            _ => {}
        }
    }

    let mut out = DesktopProxy {
        ignore: normalize_ignore_patterns(ignore),
        ..Default::default()
    };
    match proxy_type {
        Some(1) => {
            out.http = http;
            out.https = https;
            out.socks = socks;
        }
        Some(2) | Some(3) => out.auto_detected = true,
        _ => {}
    }
    Ok(out)
}

fn state_from_desktop(
    proxy: DesktopProxy,
    source: &'static str,
    env_no_proxy: &str,
) -> std::result::Result<State, String> {
    if !proxy.is_manual() {
        return Ok(State::Direct);
    }
    let mut no_parts = proxy.ignore.clone();
    let env_no = env_no_proxy.trim();
    if !env_no.is_empty() {
        no_parts.push(env_no.to_string());
    }
    let no_proxy = no_parts.join(",");

    let mut builder = Matcher::builder().no(no_proxy.clone());
    if let Some(http_url) = &proxy.http {
        builder = builder.http(http_url.clone());
    }
    let https_url = proxy.https.clone().or_else(|| proxy.http.clone());
    if let Some(https_url) = https_url {
        builder = builder.https(https_url);
    }
    if let Some(socks_url) = &proxy.socks {
        builder = builder.all(socks_url.clone());
    }
    let matcher = builder.build();
    match config_from_matcher(&matcher)? {
        Some(config) => Ok(State::Active(Box::new(Active {
            source,
            kind: SourceKind::LinuxDesktop,
            config,
            matcher,
            no_proxy,
        }))),
        None => Ok(State::Direct),
    }
}

#[cfg(target_os = "linux")]
fn load_gnome_proxy(env_no_proxy: &str) -> std::result::Result<Option<State>, String> {
    let output = match std::process::Command::new("gsettings")
        .args(["list-recursively", "org.gnome.system.proxy"])
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return Ok(None),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let proxy = parse_gnome_gsettings(&text)?;
    if proxy.auto_detected {
        eprintln!("[proxy] GNOME đang bật proxy tự động (PAC) chưa hỗ trợ; bỏ qua cấu hình này");
        return Ok(None);
    }
    if !proxy.is_manual() {
        return Ok(None);
    }
    state_from_desktop(proxy, "GNOME", env_no_proxy).map(Some)
}

#[cfg(target_os = "linux")]
fn load_kde_proxy(env_no_proxy: &str) -> std::result::Result<Option<State>, String> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .map(|h| h.join(".config"))
        });
    let Some(config_dir) = config_dir else {
        return Ok(None);
    };
    let path = config_dir.join("kioslaverc");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Ok(None),
    };
    let proxy = parse_kde_kioslaverc(&text)?;
    if proxy.auto_detected {
        eprintln!("[proxy] KDE đang bật proxy tự động (PAC) chưa hỗ trợ; bỏ qua cấu hình này");
        return Ok(None);
    }
    if !proxy.is_manual() {
        return Ok(None);
    }
    state_from_desktop(proxy, "KDE", env_no_proxy).map(Some)
}

#[cfg(target_os = "linux")]
fn linux_desktop_proxy(env_no_proxy: &str) -> State {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kde = desktop.contains("kde") || desktop.contains("plasma");
    let gnome_like = ["gnome", "unity", "cinnamon", "mate", "budgie", "pantheon"]
        .iter()
        .any(|name| desktop.contains(name));
    // Desktop nhận diện được thì chỉ đọc cấu hình của desktop đó để tránh dùng nhầm file cấu hình cũ.
    let order: &[u8] = if kde {
        &[0]
    } else if gnome_like {
        &[1]
    } else {
        &[1, 0]
    };
    let mut errors = Vec::new();
    for &which in order {
        let result = if which == 0 {
            load_kde_proxy(env_no_proxy)
        } else {
            load_gnome_proxy(env_no_proxy)
        };
        match result {
            Ok(Some(state)) => return state,
            Ok(None) => {}
            Err(e) => {
                eprintln!("[proxy] lỗi đọc proxy desktop Linux: {e}");
                errors.push(e);
            }
        }
    }
    if errors.is_empty() {
        State::Direct
    } else {
        State::Invalid(errors.join("; "))
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn system_os_proxy() -> State {
    let matcher = Matcher::from_system();
    match config_from_matcher(&matcher) {
        Ok(Some(config)) => State::Active(Box::new(Active {
            source: if cfg!(target_os = "windows") {
                "Windows"
            } else {
                "macOS"
            },
            kind: SourceKind::SystemNative,
            config,
            matcher,
            no_proxy: String::new(),
        })),
        Ok(None) => State::Direct,
        Err(e) => State::Invalid(e),
    }
}

fn init_state() -> State {
    if let Some((key, raw)) = first_nonempty_env(&["ZALUX_PROXY", "ZALO_LAB_PROXY"]) {
        return state_from_explicit(key, &raw);
    }
    if let Some((key, raw)) = first_nonempty_env(&[
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]) {
        return state_from_standard_env(key, &raw);
    }
    os_proxy_state()
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn os_proxy_state() -> State {
    system_os_proxy()
}

#[cfg(target_os = "linux")]
fn os_proxy_state() -> State {
    linux_desktop_proxy(&no_proxy_env())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn os_proxy_state() -> State {
    State::Direct
}

fn log_state(state: &State) {
    match state {
        State::Direct => eprintln!("[proxy] không có proxy cấu hình, kết nối trực tiếp"),
        State::Active(active) => {
            eprintln!(
                "[proxy] dùng proxy từ {}: {}",
                active.source,
                active.config.redacted()
            );
        }
        State::Invalid(error) => {
            eprintln!("[proxy] cấu hình sai ({error}) -> chặn kết nối để tránh đi thẳng");
        }
    }
}

fn state() -> &'static State {
    STATE.get_or_init(|| {
        let state = init_state();
        log_state(&state);
        state
    })
}

/// `true` khi người dùng đã khai báo proxy (kể cả khai báo sai).
pub fn is_configured() -> bool {
    !matches!(state(), State::Direct)
}

/// Mô tả trạng thái đang chạy để hiển thị (đã ẩn mật khẩu).
pub fn status() -> Option<std::result::Result<String, String>> {
    match state() {
        State::Direct => None,
        State::Active(active) => Some(Ok(active.config.redacted())),
        State::Invalid(e) => Some(Err(e.clone())),
    }
}

fn attach_reqwest_proxy(
    builder: reqwest::ClientBuilder,
    url: &str,
    no_proxy: Option<reqwest::NoProxy>,
) -> reqwest::ClientBuilder {
    match reqwest::Proxy::all(url) {
        Ok(proxy) => builder.proxy(proxy.no_proxy(no_proxy)),
        Err(_) => match reqwest::Proxy::all(DEAD_PROXY) {
            Ok(proxy) => builder.proxy(proxy),
            Err(_) => builder,
        },
    }
}

/// Thay cho `reqwest::Client::builder()`: mọi HTTP client phải đi qua hàm này.
pub fn client_builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    match state() {
        State::Direct => builder,
        State::Invalid(_) => attach_reqwest_proxy(builder, DEAD_PROXY, None),
        State::Active(active) => match active.kind {
            // Windows/macOS: reqwest system-proxy tự đọc cùng cấu hình như `active.matcher`.
            SourceKind::SystemNative => builder,
            SourceKind::Configured | SourceKind::LinuxDesktop => {
                let no_proxy = if active.no_proxy.trim().is_empty() {
                    None
                } else {
                    reqwest::NoProxy::from_string(&active.no_proxy)
                };
                attach_reqwest_proxy(builder, &active.config.url(), no_proxy)
            }
        },
    }
}

/// Đường hầm cho kết nối thô (WebSocket). `None` = không dùng proxy cho đích này.
pub async fn connect_tunnel(host: &str, port: u16, tls: bool) -> Result<Option<TcpStream>> {
    match state() {
        State::Direct => Ok(None),
        State::Invalid(e) => Err(ZaloApiError::Message(format!("cấu hình proxy sai: {e}"))),
        State::Active(active) => {
            if active.bypasses(host, port, tls) {
                return Ok(None);
            }
            active.config.tunnel(host, port).await.map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parses_supported_forms() {
        let a = ProxyConfig::parse("127.0.0.1:8080").unwrap();
        assert_eq!((a.scheme, a.port, a.auth.clone()), (Scheme::Http, 8080, None));
        let b = ProxyConfig::parse("1.2.3.4:80:user:p@ss");
        // Có '@' thì không coi là dạng host:port:user:pass.
        assert!(b.is_err());
        let c = ProxyConfig::parse("1.2.3.4:80:user:pa:ss").unwrap();
        assert_eq!(c.port, 80);
        assert_eq!(c.auth, Some(("user".into(), "pa:ss".into())));
        let d = ProxyConfig::parse("socks5://u:p%40ss@[::1]:1080").unwrap();
        assert_eq!(d.scheme, Scheme::Socks5);
        assert_eq!(d.auth, Some(("u".into(), "p@ss".into())));
        assert_eq!(d.url(), "socks5h://u:p%40ss@[::1]:1080");
        assert_eq!(d.redacted(), "socks5h://***@[::1]:1080");
    }

    #[test]
    fn rejects_bad_input_without_echoing_it() {
        for bad in ["ftp://h:1", "http://hostonly", "https://h:443", "u:secret@", "h:0"] {
            let err = ProxyConfig::parse(bad).err().unwrap();
            assert!(!err.contains("secret"));
        }
        assert!(ProxyConfig::parse("garbage://x").is_err());
    }

    #[test]
    fn no_proxy_bypasses_matching_hosts() {
        let cfg = ProxyConfig::parse("http://127.0.0.1:8080").unwrap();
        let state = active_from_config(
            "test",
            SourceKind::Configured,
            cfg,
            "zalo.me,.local,10.0.0.0/8".to_string(),
        );
        let State::Active(active) = state else {
            panic!("phải là Active");
        };
        assert!(active.bypasses("chat.zalo.me", 443, true));
        assert!(active.bypasses("zalo.me", 443, true));
        assert!(active.bypasses("printer.local", 443, true));
        assert!(active.bypasses("10.1.2.3", 443, true));
        assert!(!active.bypasses("example.com", 443, true));
    }

    #[test]
    fn basic_auth_from_matcher_intercept_roundtrips() {
        let matcher = Matcher::builder()
            .all("http://u:p@127.0.0.1:8888".to_string())
            .build();
        let cfg = config_from_matcher(&matcher).unwrap().unwrap();
        assert_eq!((cfg.scheme, cfg.host.as_str(), cfg.port), (Scheme::Http, "127.0.0.1", 8888));
        assert_eq!(cfg.auth, Some(("u".into(), "p".into())));
    }

    #[test]
    fn schemeless_windows_registry_proxy_value_is_treated_as_http() {
        // Giá trị ProxyServer trên Windows thường chỉ là `host:port`, không có scheme.
        let matcher = Matcher::builder()
            .all("127.0.0.1:8080".to_string())
            .build();
        let cfg = config_from_matcher(&matcher).unwrap().unwrap();
        assert_eq!(
            (cfg.scheme, cfg.host.as_str(), cfg.port),
            (Scheme::Http, "127.0.0.1", 8080)
        );
        assert_eq!(cfg.url(), "http://127.0.0.1:8080");
    }

    #[test]
    fn parses_gnome_manual_proxy_and_ignores() {
        let sample = "\
org.gnome.system.proxy mode 'manual'
org.gnome.system.proxy.http host 'proxy.corp'
org.gnome.system.proxy.http port 8080
org.gnome.system.proxy.https host 'proxy.corp'
org.gnome.system.proxy.https port 8443
org.gnome.system.proxy.socks host ''
org.gnome.system.proxy.socks port 0
org.gnome.system.proxy ignore-hosts ['localhost', '127.0.0.0/8', '*.local']
";
        let proxy = parse_gnome_gsettings(sample).unwrap();
        assert!(proxy.is_manual());
        assert_eq!(proxy.http.as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(proxy.https.as_deref(), Some("http://proxy.corp:8443"));
        assert_eq!(proxy.socks, None);
        assert_eq!(
            proxy.ignore,
            vec!["localhost".to_string(), "127.0.0.0/8".to_string(), ".local".to_string()]
        );
        assert!(!proxy.auto_detected);
    }

    #[test]
    fn gnome_auto_mode_is_flagged_not_manual() {
        let sample = "org.gnome.system.proxy mode 'auto'\norg.gnome.system.proxy ignore-hosts []\n";
        let proxy = parse_gnome_gsettings(sample).unwrap();
        assert!(proxy.auto_detected);
        assert!(!proxy.is_manual());
    }

    #[test]
    fn parses_kde_manual_proxy() {
        let sample = "\
[General]
foo=bar
[proxy]
ProxyType=1
httpProxy=http://proxy.corp:8080
httpsProxy=http://proxy.corp:8080
NoProxyFor=localhost, 10.0.0.0/8, *.local
";
        let proxy = parse_kde_kioslaverc(sample).unwrap();
        assert!(proxy.is_manual());
        assert_eq!(proxy.http.as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(proxy.https.as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(
            proxy.ignore,
            vec!["localhost".to_string(), "10.0.0.0/8".to_string(), ".local".to_string()]
        );
    }

    #[test]
    fn kde_without_manual_mode_is_ignored() {
        let sample = "[proxy]\nProxyType=0\nhttpProxy=http://proxy.corp:8080\n";
        let proxy = parse_kde_kioslaverc(sample).unwrap();
        assert!(!proxy.is_manual());
        assert!(!proxy.auto_detected);
    }

    #[test]
    fn explicit_and_standard_env_build_active_or_invalid_state() {
        let state = state_from_standard_env("HTTPS_PROXY", "socks5://127.0.0.1:1080");
        let State::Active(active) = state else {
            panic!("phải là Active");
        };
        assert_eq!((active.source, active.kind), ("HTTPS_PROXY", SourceKind::Configured));
        assert_eq!(active.config.scheme, Scheme::Socks5);
        assert_eq!(active.config.port, 1080);

        let invalid = state_from_explicit("ZALUX_PROXY", "garbage://secret");
        match invalid {
            State::Invalid(msg) => assert!(!msg.contains("secret")),
            _ => panic!("cấu hình sai phải là Invalid"),
        }
    }

    #[test]
    fn desktop_state_uses_http_proxy_for_https_when_needed() {
        let proxy = DesktopProxy {
            http: Some("http://proxy.corp:8080".into()),
            ignore: vec![".local".into()],
            ..Default::default()
        };
        let state = state_from_desktop(proxy, "GNOME", "").unwrap();
        let State::Active(active) = state else {
            panic!("phải là Active");
        };
        assert_eq!(active.config.host, "proxy.corp");
        assert_eq!(active.config.port, 8080);
        assert!(active.bypasses("printer.local", 443, true));
        assert!(!active.bypasses("id.zalo.me", 443, true));
    }

    #[test]
    fn env_priority_skips_blank_and_picks_first_nonempty() {
        let pairs = vec![
            ("HTTPS_PROXY", "   ".to_string()),
            ("https_proxy", "http://a:1".to_string()),
            ("ALL_PROXY", "http://b:2".to_string()),
        ];
        let (key, value) = pick_first_nonempty(&pairs).unwrap();
        assert_eq!(key, "https_proxy");
        assert_eq!(value, "http://a:1");
        assert!(pick_first_nonempty(&[("HTTPS_PROXY", String::new())]).is_none());
    }

    async fn fake_http_proxy(reply: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(s.read_u8().await.unwrap());
            }
            s.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8(head).unwrap()
        });
        (port, h)
    }

    #[tokio::test]
    async fn http_connect_sends_auth_and_keeps_payload() {
        let (port, h) = fake_http_proxy("HTTP/1.1 200 OK\r\n\r\nXY").await;
        let cfg = ProxyConfig::parse(&format!("http://u:p@127.0.0.1:{port}")).unwrap();
        let mut s = cfg.tunnel("chat.zalo.me", 443).await.unwrap();
        let mut rest = [0u8; 2];
        s.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"XY");
        let head = h.await.unwrap();
        assert!(head.starts_with("CONNECT chat.zalo.me:443 HTTP/1.1\r\n"));
        assert!(head.contains("Proxy-Authorization: Basic dTpw\r\n"));
    }

    #[tokio::test]
    async fn http_connect_refusal_is_an_error() {
        let (port, _h) = fake_http_proxy("HTTP/1.1 407 Auth Required\r\n\r\n").await;
        let cfg = ProxyConfig::parse(&format!("127.0.0.1:{port}")).unwrap();
        assert!(cfg.tunnel("chat.zalo.me", 443).await.is_err());
    }

    #[tokio::test]
    async fn socks5_sends_domain_name_to_proxy() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut hello = [0u8; 3];
            s.read_exact(&mut hello).await.unwrap();
            s.write_all(&[5, 0]).await.unwrap();
            let mut head = [0u8; 5];
            s.read_exact(&mut head).await.unwrap();
            let mut rest = vec![0u8; head[4] as usize + 2];
            s.read_exact(&mut rest).await.unwrap();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
            (head[3], rest)
        });
        let cfg = ProxyConfig::parse(&format!("socks5://127.0.0.1:{port}")).unwrap();
        cfg.tunnel("chat.zalo.me", 443).await.unwrap();
        let (atyp, rest) = h.await.unwrap();
        assert_eq!(atyp, 3, "phải gửi tên miền để proxy tự phân giải DNS");
        assert_eq!(&rest[..rest.len() - 2], b"chat.zalo.me");
    }
}

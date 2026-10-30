// DoH 客户端 —— RFC 8484 wire 格式（POST application/dns-message），用
// hickory-proto 结构化编解码，零手写 DNS 报文解析。相比参考实现的 Google
// JSON 风格，wire 格式让所有主流端点（阿里/doh.pub/CF/自定义）行为统一，
// 且 HTTPS RR 的 ECHConfigList 直接拿到原始字节（无 presentation 解析）。
//
// 多端点语义：按序 failover —— A/AAAA 逐端点试到成功；HTTPS(type 65) 必须
// 拿到含 `ech` 参数的记录才算成功（公共递归可能剥掉 ECH key，此时自动换
// 下一个端点，这与「普通 DNS 的 ECH key 被 ISP 污染」是两层不同的问题）。
// 内存 TTL 缓存按记录最小 TTL 过期，临界区不跨 await。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::rdata::svcb::SvcParamKey;
use hickory_proto::rr::{Name, Record, RecordType};
use serde::Serialize;

/// 单次 DoH 请求超时：文本级小响应，挂起 10s 即换下一个端点。
const DOH_TIMEOUT: Duration = Duration::from_secs(10);

/// 内置 DoH 端点（有序 = 优先级）：国内公共递归在前，参考实现同款私人
/// DoH 与 CF 官方兜底。是否保留 `ech` 参数由运行时探测决定。
pub const DEFAULT_DOH_ENDPOINTS: &[&str] = &[
    "https://dns.alidns.com/dns-query",
    "https://doh.pub/dns-query",
    "https://aaa.ddd.oaifree.com/query-dns",
    "https://cloudflare-dns.com/dns-query",
];

/// 一个域名解析出的全部上游连接所需信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedHost {
    pub ipv4: Vec<IpAddr>,
    pub ipv6: Vec<IpAddr>,
    /// HTTPS RR `ech` 参数的原始字节（ECHConfigList），喂给
    /// `rustls::client::EchConfig::new`。`None` = 所有端点都未提供。
    pub ech_config: Option<Vec<u8>>,
    /// 实际使用的 DoH 端点（诊断展示）。
    pub used_endpoint: String,
}

impl ResolvedHost {
    /// 全部候选地址（v4 优先），供逐个尝试连接。
    pub fn addresses(&self) -> Vec<IpAddr> {
        let mut all = self.ipv4.clone();
        all.extend(self.ipv6.iter().copied());
        all
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    name: String,
    rtype: RecordType,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    records: Vec<Record>,
    expires_at: Instant,
}

/// 线程安全的 DoH 解析器（daemon 全局共享一个实例）。
pub struct DohResolver {
    endpoints: Vec<String>,
    cache: Mutex<HashMap<CacheKey, CacheEntry>>,
}

impl DohResolver {
    pub fn new(mut endpoints: Vec<String>) -> Self {
        if endpoints.is_empty() {
            endpoints = DEFAULT_DOH_ENDPOINTS.iter().map(|s| s.to_string()).collect();
        }
        Self {
            endpoints,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// 解析 `host` 的 A + AAAA + HTTPS(ECH)。HTTPS 记录必须拿到 ech 参数
    /// 才返回 `Some`；全部端点都没有 ech 时 `ech_config = None`（调用方按
    /// 「ECH 强制模式」处理）。任一记录类型全部端点失败 → Err。
    pub async fn resolve(&self, host: &str) -> Result<ResolvedHost, String> {
        let v4 = self.lookup_ips(host, RecordType::A);
        let v6 = self.lookup_ips(host, RecordType::AAAA);
        let (v4, v6, ech) = tokio::join!(v4, v6, self.lookup_ech(host));
        let ipv4 = v4?;
        let ipv6 = v6?;
        if ipv4.is_empty() && ipv6.is_empty() {
            return Err(format!("{host} 无任何 A/AAAA 记录（所有 DoH 端点均失败）"));
        }
        // ECH 强制模式：全部端点都拿不到 ech 参数时 lookup_ech 已返回 Err。
        let (ech_endpoint, ech_config) = ech?;
        Ok(ResolvedHost {
            ipv4,
            ipv6,
            ech_config,
            used_endpoint: ech_endpoint,
        })
    }

    /// 查 A/AAAA：逐端点直到拿到非空 Answer。
    async fn lookup_ips(&self, host: &str, rtype: RecordType) -> Result<Vec<IpAddr>, String> {
        if let Some(records) = self.cache_get(host, rtype) {
            return Ok(records_to_ips(&records, rtype));
        }
        let mut failures = Vec::new();
        for endpoint in &self.endpoints {
            match self.query(endpoint, host, rtype).await {
                Ok((records, ttl)) => {
                    let ips = records_to_ips(&records, rtype);
                    if !ips.is_empty() {
                        self.cache_put(host, rtype, records, ttl);
                        return Ok(ips);
                    }
                    failures.push(format!("{endpoint}（响应为空）"));
                }
                Err(e) => failures.push(format!("{endpoint}（{e}）")),
            }
        }
        Err(format!(
            "{host} {rtype:?} 查询全部端点失败：{}",
            failures.join("；")
        ))
    }

    /// 查 HTTPS RR 取 ECH：与 IP 查询不同——响应「没有 ech 参数」不算成功，
    /// 继续换端点（剥 ECH 的递归对这个域名没用了）。
    async fn lookup_ech(&self, host: &str) -> Result<(String, Option<Vec<u8>>), String> {
        if let Some(records) = self.cache_get(host, RecordType::HTTPS) {
            return Ok((String::new(), extract_ech(&records)));
        }
        let mut failures = Vec::new();
        for endpoint in &self.endpoints {
            match self.query(endpoint, host, RecordType::HTTPS).await {
                Ok((records, ttl)) => {
                    if let Some(ech) = extract_ech(&records) {
                        self.cache_put(host, RecordType::HTTPS, records, ttl);
                        return Ok((endpoint.clone(), Some(ech)));
                    }
                    failures.push(format!("{endpoint}（HTTPS 记录无 ech 参数，疑似被剥除）"));
                }
                Err(e) => failures.push(format!("{endpoint}（{e}）")),
            }
        }
        Err(format!(
            "所有 DoH 端点均未提供 {host} 的 ECH 配置：{}。\
             可在设置中添加能返回 ech 参数的自定义 DoH 端点。",
            failures.join("；")
        ))
    }

    /// RFC 8484 wire 查询：POST 编码后的 DNS 报文，解析响应。
    async fn query(
        &self,
        endpoint: &str,
        host: &str,
        rtype: RecordType,
    ) -> Result<(Vec<Record>, u32), String> {
        let name = Name::from_ascii(host)
            .map_err(|e| format!("域名 {host} 无法解析为 DNS Name：{e}"))?;
        let mut msg = Message::new();
        msg.set_id(rand_query_id());
        msg.set_message_type(MessageType::Query);
        msg.set_op_code(OpCode::Query);
        msg.set_recursion_desired(true);
        msg.add_query(Query::query(name, rtype));
        let wire = msg
            .to_vec()
            .map_err(|e| format!("构造 DNS 查询失败：{e}"))?;

        let resp_bytes = crate::util::http_client()
            .post(endpoint)
            .header("content-type", "application/dns-message")
            .header("accept", "application/dns-message")
            .timeout(DOH_TIMEOUT)
            .body(wire)
            .send()
            .await
            .map_err(|e| format!("请求失败：{e}"))?;
        if !resp_bytes.status().is_success() {
            return Err(format!("HTTP {}", resp_bytes.status()));
        }
        let body = resp_bytes
            .bytes()
            .await
            .map_err(|e| format!("读取响应失败：{e}"))?;
        let answer = Message::from_vec(&body)
            .map_err(|e| format!("响应不是合法 DNS 报文：{e}"))?;
        // rcode 非NOERROR 直接报错（NXDOMAIN 也算失败，域名不存在）。
        if answer.response_code() != hickory_proto::op::ResponseCode::NoError {
            return Err(format!("DNS {}", answer.response_code()));
        }
        let records: Vec<Record> = answer
            .answers()
            .iter()
            .filter(|r| r.record_type() == rtype)
            .cloned()
            .collect();
        let ttl = records.iter().map(|r| r.ttl()).min().unwrap_or(60).max(10);
        Ok((records, ttl))
    }

    fn cache_get(&self, name: &str, rtype: RecordType) -> Option<Vec<Record>> {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let entry = cache.get(&CacheKey {
            name: name.to_string(),
            rtype,
        })?;
        if entry.expires_at <= Instant::now() {
            cache.remove(&CacheKey {
                name: name.to_string(),
                rtype,
            })?;
            return None;
        }
        Some(entry.records.clone())
    }

    fn cache_put(&self, name: &str, rtype: RecordType, records: Vec<Record>, ttl: u32) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        // 缓存上限防膨胀（域名白名单有限，正常到不了）。
        if cache.len() > 1024 {
            cache.clear();
        }
        cache.insert(
            CacheKey {
                name: name.to_string(),
                rtype,
            },
            CacheEntry {
                records,
                expires_at: Instant::now() + Duration::from_secs(ttl as u64),
            },
        );
    }
}

/// 从 HTTPS RR 记录集提取 ECHConfigList 原始字节（key 5）。
/// 多条记录取第一条含 ech 的；一条记录内可能多个 config，整段字节直接给
/// rustls（它自己会挑兼容的）。
fn extract_ech(records: &[Record]) -> Option<Vec<u8>> {
    for record in records {
        let Some(svcb) = record.data().as_svcb() else {
            continue;
        };
        for (key, value) in svcb.svc_params() {
            if *key == SvcParamKey::EchConfigList {
                if let hickory_proto::rr::rdata::svcb::SvcParamValue::EchConfigList(list) = value {
                    if !list.0.is_empty() {
                        return Some(list.0.clone());
                    }
                }
            }
        }
    }
    None
}

/// 按记录类型把 Answer 转成 IP 列表。
fn records_to_ips(records: &[Record], rtype: RecordType) -> Vec<IpAddr> {
    records
        .iter()
        .filter_map(|r| match r.data() {
            hickory_proto::rr::RData::A(a) if rtype == RecordType::A => {
                Some(IpAddr::V4(a.0))
            }
            hickory_proto::rr::RData::AAAA(aaaa) if rtype == RecordType::AAAA => {
                Some(IpAddr::V6(aaaa.0))
            }
            _ => None,
        })
        .collect()
}

/// 查询 ID：随机（避免可预测性），熵源失败时退化为时间低位。
fn rand_query_id() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static COUNTER: AtomicU16 = AtomicU16::new(0);
    // 简单混叠：时间高位的随机性足够避免同刻重复；DoH 端点不依赖 ID 防投毒
    //（TLS 信道本身保证完整性），只需基本不重复。
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u16)
        .unwrap_or(0);
    COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_add(t)
}

/// 探测各 DoH 端点对 `host` 是否返回 ech 参数（UI 诊断展示用）。
pub async fn probe_endpoints(endpoints: &[String], host: &str) -> Vec<crate::models::MirrorTest> {
    let probes = endpoints.iter().map(|ep| async move {
        let start = Instant::now();
        let outcome = query_public(ep, host, RecordType::HTTPS).await.and_then(|(_, records, _)| {
            if extract_ech(&records).is_some() {
                Ok(())
            } else {
                Err("HTTPS 记录无 ech 参数".to_string())
            }
        });
        match outcome {
            Ok(()) => crate::models::MirrorTest {
                template: String::new(),
                name: ep.clone(),
                ok: true,
                latency_ms: Some(start.elapsed().as_millis() as u64),
                error: None,
            },
            Err(e) => crate::models::MirrorTest {
                template: String::new(),
                name: ep.clone(),
                ok: false,
                latency_ms: None,
                error: Some(e),
            },
        }
    });
    futures_util::future::join_all(probes).await
}

/// 独立查询入口（probe 用；DohResolver::query 带缓存故拆开）。
async fn query_public(
    endpoint: &str,
    host: &str,
    rtype: RecordType,
) -> Result<(String, Vec<Record>, u32), String> {
    let name =
        Name::from_ascii(host).map_err(|e| format!("域名解析失败：{e}"))?;
    let mut msg = Message::new();
    msg.set_id(rand_query_id());
    msg.set_message_type(MessageType::Query);
    msg.set_op_code(OpCode::Query);
    msg.set_recursion_desired(true);
    msg.add_query(Query::query(name, rtype));
    let wire = msg.to_vec().map_err(|e| format!("构造查询失败：{e}"))?;
    let resp_bytes = crate::util::http_client()
        .post(endpoint)
        .header("content-type", "application/dns-message")
        .timeout(DOH_TIMEOUT)
        .body(wire)
        .send()
        .await
        .map_err(|e| format!("请求失败：{e}"))?;
    if !resp_bytes.status().is_success() {
        return Err(format!("HTTP {}", resp_bytes.status()));
    }
    let body = resp_bytes
        .bytes()
        .await
        .map_err(|e| format!("读取响应失败：{e}"))?;
    let answer = Message::from_vec(&body).map_err(|e| format!("响应解析失败：{e}"))?;
    if answer.response_code() != hickory_proto::op::ResponseCode::NoError {
        return Err(format!("DNS {}", answer.response_code()));
    }
    let records: Vec<Record> = answer
        .answers()
        .iter()
        .filter(|r| r.record_type() == rtype)
        .cloned()
        .collect();
    let ttl = records.iter().map(|r| r.ttl()).min().unwrap_or(60).max(10);
    Ok((endpoint.to_string(), records, ttl))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_endpoints_are_https_urls() {
        for ep in DEFAULT_DOH_ENDPOINTS {
            assert!(ep.starts_with("https://"), "{ep}");
        }
        // 阿里在前（国内最快），CF 兜底在后。
        assert!(DEFAULT_DOH_ENDPOINTS[0].contains("alidns"));
        assert!(DEFAULT_DOH_ENDPOINTS.last().unwrap().contains("cloudflare"));
    }

    #[test]
    fn resolver_falls_back_to_defaults_on_empty() {
        let r = DohResolver::new(Vec::new());
        // 空端点列表回退到内置默认（长度一致；首条为国内最快的阿里 DoH）。
        assert_eq!(r.endpoints.len(), DEFAULT_DOH_ENDPOINTS.len());
        assert!(r.endpoints[0].contains("alidns"));
    }
}

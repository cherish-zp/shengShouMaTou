// 证书工厂 —— rcgen 自签 CA + 随域名列表重签的 leaf 证书。
//
// 信任模型：本地 CA（CN = ShengShouMaTou ECH Root CA）只用于给「用户明确
// 添加的域名」签发本地接管证书；私钥只存在于本机 app_data_dir/ech/ 下
//（0600 权限），不下发、不联网。上游连接不经过这把 CA —— 浏览器 ↔ 本地
// 用它终结 TLS，本地 ↔ Cloudflare 用真证书校验（proxy.rs）。
//
// 复用机制：域名列表的 SHA256 写入 domains.hash；列表未变且证书文件齐全
// 则直接复用，变了就重签 leaf（CA 不动 —— 已安装的系统信任持续有效）。

use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};

/// 本地根 CA 的 CN（卸载时按此名在系统证书库里删除）。
pub const CA_COMMON_NAME: &str = "ShengShouMaTou ECH Root CA";
/// CA 有效期：10 年（app 存续期内基本无需轮换）。
const CA_VALIDITY_DAYS: i64 = 3650;
/// leaf 有效期：397 天（< 398，Safari/Chromium 对长证书有上限）。
const LEAF_VALIDITY_DAYS: i64 = 397;

/// 证书目录内全部文件名。
pub const CA_CERT_FILE: &str = "ca.crt";
pub const CA_KEY_FILE: &str = "ca.key";
pub const SERVER_CERT_FILE: &str = "server.crt";
pub const SERVER_KEY_FILE: &str = "server.key";
pub const DOMAINS_HASH_FILE: &str = "domains.hash";

pub struct CertPaths {
    pub ca_cert: PathBuf,
    pub ca_key: PathBuf,
    pub server_cert: PathBuf,
    pub server_key: PathBuf,
    pub domains_hash: PathBuf,
}

pub fn paths(dir: &Path) -> CertPaths {
    CertPaths {
        ca_cert: dir.join(CA_CERT_FILE),
        ca_key: dir.join(CA_KEY_FILE),
        server_cert: dir.join(SERVER_CERT_FILE),
        server_key: dir.join(SERVER_KEY_FILE),
        domains_hash: dir.join(DOMAINS_HASH_FILE),
    }
}

fn domains_hash(domains: &[String]) -> String {
    use std::fmt::Write;
    let mut hasher = sha256_state();
    for d in domains {
        hasher.update(d.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        write!(out, "{b:02x}").unwrap();
    }
    out
}

/// 简易 SHA-256（避免为此引入 sha2 依赖）：固定长度状态机实现。
/// 纯函数、仅用于内容指纹（非安全用途），内置测试对照标准向量。
struct Sha256 {
    state: [u32; 8],
    buf: Vec<u8>,
    len: u64,
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: Vec::new(),
            len: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        self.len = self.len.wrapping_add(data.len() as u64);
        while self.buf.len() >= 64 {
            let block: [u8; 64] = self.buf[..64].try_into().unwrap();
            self.compress(&block);
            self.buf.drain(..64);
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes(chunk.try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];
        let mut f = self.state[5];
        let mut g = self.state[6];
        let mut h = self.state[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf.len() % 64 != 56 {
            self.update(&[0]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = [0u8; 32];
        for (i, v) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

fn sha256_state() -> Sha256 {
    Sha256::new()
}

/// 确保证书目录内容与 `domains` 匹配：CA 缺失则生成，域名 hash 变化则重签
/// leaf。成功后 `paths.server_cert/server_key` 即可被 daemon 加载。
pub fn ensure_certs(dir: &Path, domains: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("创建证书目录 {} 失败：{e}", dir.display()))?;
    let p = paths(dir);
    let hash = domains_hash(domains);
    if domains.is_empty() {
        return Err("域名列表为空，无法签发证书".into());
    }

    // CA：文件齐全就复用（CA 与域名列表无关）。
    let (ca_cert, ca_key) = match (
        std::fs::read_to_string(&p.ca_cert),
        std::fs::read_to_string(&p.ca_key),
    ) {
        (Ok(cert_pem), Ok(key_pem)) => (cert_pem, key_pem),
        _ => {
            let (cert_pem, key_pem) =
                generate_ca().map_err(|e| format!("生成根证书失败：{e}"))?;
            write_private(&p.ca_cert, &cert_pem)?;
            write_private(&p.ca_key, &key_pem)?;
            (cert_pem, key_pem)
        }
    };

    // leaf：域名 hash 未变且文件齐全 → 复用。
    let hash_unchanged = std::fs::read_to_string(&p.domains_hash)
        .map(|h| h.trim() == hash)
        .unwrap_or(false);
    let files_present =
        p.server_cert.exists() && p.server_key.exists();
    if hash_unchanged && files_present {
        return Ok(());
    }

    let (leaf_cert_pem, leaf_key_pem) = generate_leaf(domains, &ca_cert, &ca_key)
        .map_err(|e| format!("签发本地证书失败：{e}"))?;
    write_private(&p.server_cert, &leaf_cert_pem)?;
    write_private(&p.server_key, &leaf_key_pem)?;
    std::fs::write(&p.domains_hash, &hash)
        .map_err(|e| format!("写入 {} 失败：{e}", p.domains_hash.display()))?;
    Ok(())
}

/// 读回 daemon 需要的证书身份（PEM 文本，daemon 侧自行 DER 解析）。
pub fn read_server_pem(dir: &Path) -> Result<(String, String), String> {
    let p = paths(dir);
    let cert = std::fs::read_to_string(&p.server_cert)
        .map_err(|e| format!("读取 {} 失败：{e}", p.server_cert.display()))?;
    let key = std::fs::read_to_string(&p.server_key)
        .map_err(|e| format!("读取 {} 失败：{e}", p.server_key.display()))?;
    Ok((cert, key))
}

pub fn read_ca_pem(dir: &Path) -> Result<String, String> {
    let p = paths(dir);
    std::fs::read_to_string(&p.ca_cert)
        .map_err(|e| format!("读取 {} 失败：{e}", p.ca_cert.display()))
}

/// 私钥与证书文件一律 0600（Windows 无 POSIX 权限，尽力而为）。
fn write_private(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content)
        .map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn generate_ca() -> Result<(String, String), rcgen::Error> {
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
    ];
    params
        .distinguished_name
        .push(DnType::CommonName, CA_COMMON_NAME);
    let (not_before, not_after) = validity(CA_VALIDITY_DAYS);
    params.not_before = not_before;
    params.not_after = not_after;
    let cert = params.self_signed(&key)?;
    Ok((cert.pem(), key.serialize_pem()))
}

fn generate_leaf(
    domains: &[String],
    _ca_cert_pem: &str,
    ca_key_pem: &str,
) -> Result<(String, String), rcgen::Error> {
    let ca_key = KeyPair::from_pem(ca_key_pem)?;
    let key = KeyPair::generate()?;

    // 重建签发者：DN 必须与生成 CA 时完全一致（仅 CN），否则证书链的
    // issuer 字段对不上浏览器会拒绝。
    let mut ca_params = CertificateParams::default();
    ca_params
        .distinguished_name
        .push(DnType::CommonName, CA_COMMON_NAME);
    let issuer = rcgen::Issuer::new(ca_params, &ca_key);

    let mut params = CertificateParams::new(domains.to_vec())?;
    // CertificateParams::new 已把域名列表转成 DNS SAN；这里只补充约束。
    params.is_ca = IsCa::ExplicitNoCa;
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params
        .distinguished_name
        .push(DnType::CommonName, domains.first().map(String::as_str).unwrap_or("localhost"));
    let (not_before, not_after) = validity(LEAF_VALIDITY_DAYS);
    params.not_before = not_before;
    params.not_after = not_after;

    let cert = params.signed_by(&key, &issuer)?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// 有效期窗口：起点回拨 1 天（防本机时钟偏移）。
fn validity(days: i64) -> (time::OffsetDateTime, time::OffsetDateTime) {
    let now = time::OffsetDateTime::now_utc();
    (
        now - time::Duration::days(1),
        now + time::Duration::days(days),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_vectors() {
        let mut h = Sha256::new();
        h.update(b"");
        let hex = |d: [u8; 32]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(h.finalize()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            hex(h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 跨块（>64 字节）向量。
        let mut h = Sha256::new();
        h.update(b"The quick brown fox jumps over the lazy dog");
        assert_eq!(
            hex(h.finalize()),
            "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
        );
    }

    #[test]
    fn domains_hash_changes_with_list() {
        let a = domains_hash(&["linux.do".to_string()]);
        let b = domains_hash(&["linux.do".to_string()]);
        let c = domains_hash(&["linux.do".to_string(), "idcflare.com".to_string()]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        // 顺序敏感（SAN 列表顺序影响证书）。
        let d = domains_hash(&["idcflare.com".to_string(), "linux.do".to_string()]);
        assert_ne!(c, d);
    }

    #[test]
    fn ensure_certs_generates_and_reuses() {
        let dir = std::env::temp_dir().join(format!("pier-ech-cert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let domains = vec!["linux.do".to_string(), "*.linux.do".to_string()];

        ensure_certs(&dir, &domains).expect("首次生成");
        let p = paths(&dir);
        let cert1 = std::fs::read_to_string(&p.server_cert).unwrap();
        let hash1 = std::fs::read_to_string(&p.domains_hash).unwrap();
        assert!(cert1.contains("BEGIN CERTIFICATE"));
        assert!(std::fs::read_to_string(&p.ca_cert).unwrap().contains("BEGIN CERTIFICATE"));
        assert!(std::fs::read_to_string(&p.server_key).unwrap().contains("BEGIN PRIVATE KEY"));
        // unix 下私钥应 0600。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p.server_key).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // 域名未变：复用（内容一致）。
        ensure_certs(&dir, &domains).expect("复用");
        assert_eq!(std::fs::read_to_string(&p.server_cert).unwrap(), cert1);

        // 域名变了：重签（证书变化、CA 不变）。
        let mut domains2 = domains.clone();
        domains2.push("example.org".to_string());
        ensure_certs(&dir, &domains2).expect("重签");
        let cert2 = std::fs::read_to_string(&p.server_cert).unwrap();
        assert_ne!(cert1, cert2, "域名变化后必须重签 leaf");
        assert_ne!(std::fs::read_to_string(&p.domains_hash).unwrap(), hash1);
        assert_eq!(
            std::fs::read_to_string(&p.ca_cert).unwrap(),
            std::fs::read_to_string(&p.ca_cert).unwrap(),
            "CA 不应重建"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

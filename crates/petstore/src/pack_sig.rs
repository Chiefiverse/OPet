//! `.petpack` 的 detached 附署验签（㉙，DESIGN §6.1.26 / PAID-EDITION §5-2）。
//!
//! **载体裁决**（为什么不是 manifest 内签名）：包清单 `manifest.toml` 在 zip **里面**，
//! 而签名对象是**整只 zip 的字节** ⇒ 签名在数学上不可能装进被签的东西里。所以官方产线是
//! 旁挂一份 `<file>.petpack.minisign`（minisign 官方格式，四行：untrusted / 签名 /
//! trusted / global）。`manifest.signature` 字段**降级为回执**：只用来跟附署对表
//! （不一致 = [`Verdict::ReceiptMismatch`]，点名），**永远不是验签输入**。
//!
//! 格式事实（本机对 minisign 0.10.0 的 tests.rs 官方向量做了独立数学复核，全程不走
//! crate 代码：纯 Python 转录 RFC 8032 §6 + hashlib.blake2b，留档
//! `~/.local/share/opet/scratch/minisign_crosscheck_29.py`，Stage A 自证 + Stage B 两向量
//! strict/loose 全绿）：
//! - 公钥 base64 解出 42 B = `"Ed"` + keyid(8, 小端) + ed25519 公钥(32)；
//! - 签名 base64 解出 74 B = 算法(2: `"Ed"`=legacy 直签 / `"ED"`=prehashed) + keyid(8) + 签名(64)；
//! - prehashed 档 = Ed25519 签 **BLAKE2b-512(数据)**（无密钥，64 B，`PREHASH_BYTES`）；
//! - global 行 = Ed25519 签（64 B 主签名原文 ‖ trusted comment 正文）。
//!
//! ⚠️ **legacy `"Ed"` 照收**（`allow_legacy = true`）：官方 minisign CLI 对 < 40 MB 的文件
//! 默认就产 legacy 签，拒它 = 官方产物装不上（假门禁）。两档在 [`Verdict::Ok`] 里以
//! `prehashed` 报出来，屏上可见、不混同。
//!
//! 分层：`minisign` 只进本 crate（IO 外门），**不进 `petcore`**（硬约束 #8 / D13，
//! 同 `rusqlite` 的先例，见根 Cargo.toml 第五次入册注释块）。

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use minisign::{PublicKey, SecretKey, SecretKeyBox, SignatureBox};

use crate::keys::Key;

/// 附署文件的命名约定：包路径原样 + `.minisign`（`x.petpack` → `x.petpack.minisign`）。
/// ⚠️ 唯一拼法只有这一处；CLI 与 `install` 都从这里拿路径，别在调用方各拼一遍。
pub fn sidecar_path(pack: &Path) -> PathBuf {
    let mut name = pack.as_os_str().to_os_string();
    name.push(".minisign");
    PathBuf::from(name)
}

/// 验签结果。**失败分档且各档有名**（"红要红得能指认"，假门禁一族的反面）：
/// 解析坏 ≠ 数学错 ≠ 表外钥 ≠ 没签。`verify` 的 GATE 行与 `install` 的拒绝文案共用这套名字。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 验过。`keyid` = 命中的那把（显示用 `{:016X}`），`prehashed` = true 是 `"ED"` 档、
    /// false 是 legacy `"Ed"` 档。
    Ok { keyid: u64, prehashed: bool },
    /// 附署在，但 Ed25519 验不过（改一个字节就落这里）。
    Bad(String),
    /// 附署文件不存在（宽松模式 = warn 后继续；严格模式 = 拒）。
    Absent,
    /// 附署存在但解析不了（缺行 / base64 坏 / 长度不对）。
    Malformed(String),
    /// keyid 不在 [`crate::keys::OFFICIAL_KEYS`] ⇒ 点名拒绝，绝不静默降级成"没签"。
    UnknownKey { keyid: u64 },
    /// 附署验过了，但 `manifest.signature` 那枚**回执**与附署的签名行不一致。
    ReceiptMismatch { expected: String, got: String },
}

impl Verdict {
    /// GATE 行 / 屏上用的短名（全仓唯一定义处，别处不许再手写这几个字符串）。
    pub fn gate_name(&self) -> &'static str {
        match self {
            Verdict::Ok { .. } => "ok",
            Verdict::Bad(_) => "bad",
            Verdict::Absent => "absent",
            Verdict::Malformed(_) => "malformed",
            Verdict::UnknownKey { .. } => "unknown-key",
            Verdict::ReceiptMismatch { .. } => "receipt-mismatch",
        }
    }
}

/// 附署四行里的签名行（第二行）。纯文本进、Option 出——回执对表也要用它，所以独立出来。
pub fn signature_line(box_text: &str) -> Option<&str> {
    box_text.lines().nth(1).map(str::trim)
}

/// **现场事实（0.10.0 实测，本机 repro 逐行对过源码）**：crate 的 `to_string` 把第四行写成
/// **裸 base64**（无 `global: ` 前缀），而 `from_string` 把第四行整行直接喂解码器
/// （signature_box.rs:85 取行、:120 解码，中间没有去前缀那一步）⇒ 官方 minisign CLI 写的
/// `global: <b64>` 会被 `:` 顶回 `InvalidInput`（且被 map 成 Io kind）。
/// 这个 crate 自己写的文件反而是"无前缀"形。适配层 = 在这里剥前缀（唯一入口），
/// 两种形制（官方带前缀 / crate 自产不带）都进同一套判定。`pack sign` 自验与 CLI 也走这里。
pub fn normalize_box_text(text: &str) -> std::borrow::Cow<'_, str> {
    let mut lines = text.lines();
    let Some(fourth) = lines.nth(3) else {
        return std::borrow::Cow::Borrowed(text);
    };
    let Some(rest) = fourth.trim().strip_prefix("global:") else {
        return std::borrow::Cow::Borrowed(text);
    };
    let head: Vec<&str> = text.lines().take(3).collect();
    std::borrow::Cow::Owned(format!("{}\n{}", head.join("\n"), rest.trim()))
}

/// 核心判定：数据字节 + 附署文本 + 受信钥表 ⇒ [`Verdict`]。**零 IO**，直接喂测试向量。
///
/// 顺序是定死的三段：**先结构 → 按 keyid 选钥 → 再验数学**。反了就会把"表外钥的坏签"
/// 报成 UnknownKey（拿没验过的东西当"认得的钥匙来了"），也会让官方向量测例测不到选钥段。
pub fn verify_bytes(data: &[u8], box_text: &str, keys: &[Key]) -> Verdict {
    let sig = match SignatureBox::from_string(&normalize_box_text(box_text)) {
        Ok(s) => s,
        Err(e) => return Verdict::Malformed(format!("附署解析失败: {e}")),
    };
    let mut raw = [0u8; 8];
    let kn = sig.keynum();
    if kn.len() != 8 {
        return Verdict::Malformed(format!("keynum 长度 {} ≠ 8", kn.len()));
    }
    raw.copy_from_slice(kn);
    let keyid = u64::from_le_bytes(raw);
    let Some(key) = keys.iter().find(|k| k.keyid == keyid) else {
        return Verdict::UnknownKey { keyid };
    };
    let pk = match PublicKey::from_base64(key.public_key_b64) {
        Ok(pk) => pk,
        // 登记表里的钥本身坏了 = 实现事故，不是包的错；归 Malformed（同一个"仪器红"家族）。
        Err(e) => return Verdict::Malformed(format!("内置公钥解析失败（keys.rs 坏了）: {e}")),
    };
    // quiet=true 不吃 stderr；output=false 不回显数据；allow_legacy=true 见模块头。
    match minisign::verify(&pk, &sig, Cursor::new(data), true, false, true) {
        Ok(()) => Verdict::Ok {
            keyid,
            prehashed: sig.is_prehashed(),
        },
        Err(e) => Verdict::Bad(format!("minisign: {e}")),
    }
}

/// 文件版：包字节 + 附署文件 + 回执（`manifest.signature`）⇒ [`Verdict`]。
/// 附署不存在 = [`Verdict::Absent`]（在这里**不做**严格/宽松的判断——那是调用方的门）。
///
/// 回执只在附署验过之后才对表：`Ok → ReceiptMismatch` 的次序意味着"签名本身是官方的、
/// 只是清单里抄错/抄旧了"——这正是回执作为独立一档存在的理由（坏签永远先报坏签）。
pub fn verify_file(pack: &Path, sig: &Path, keys: &[Key], receipt: Option<&str>) -> Verdict {
    let box_text = match std::fs::read_to_string(sig) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Verdict::Absent,
        Err(e) => return Verdict::Malformed(format!("读附署 {} 失败: {e}", sig.display())),
    };
    let data = match std::fs::read(pack) {
        Ok(d) => d,
        Err(e) => return Verdict::Bad(format!("读包文件 {} 失败: {e}", pack.display())),
    };
    let verdict = verify_bytes(&data, &box_text, keys);
    match &verdict {
        Verdict::Ok { .. } => {
            let got = signature_line(&box_text).unwrap_or_default().to_string();
            match receipt.map(str::trim) {
                Some(expected) if expected != got => Verdict::ReceiptMismatch {
                    expected: expected.to_string(),
                    got,
                },
                _ => verdict,
            }
        }
        _ => verdict,
    }
}

/// 产附署：包文件 + 私钥文本（未加密档）⇒ 写 `<file>.minisign`（**官方形**：第四行带
/// `global: ` 前缀，`minisign -Vm` 可读）⇒ 回读 + 用导出的公钥自验。返回 `(keyid, prehashed)`；
/// 一切失败都是**点名字符串**（加密钥 / 键体坏 / IO / 数学），调用方只管打印。
///
/// 分层：`minisign` 类型不出本模块（同 `verify_bytes`）——CLI 侧因此不需要 minisign 依赖。
/// ⚠ 0.10.0 的 `sign()` 恒产 prehashed `"ED"` 档（lib.rs:96 `SIGALG_PREHASHED`）⇒
/// 自产附署永远是 prehashed；legacy `"Ed"` 只可能来自官方 CLI，读侧照收（模块头）。
pub fn sign_file(pack: &Path, key_text: &str) -> Result<(u64, bool), String> {
    let data = std::fs::read(pack).map_err(|e| format!("读包 {} 失败: {e}", pack.display()))?;
    let skb = SecretKeyBox::from_string(key_text)
        .map_err(|e| format!("私钥不是合法的 minisign SecretKeyBox: {e}"))?;
    // 加密钥（有口令）单独一档点名：口令不进 argv、v1 不做 TTY 交互，所以这不是"忘了做"，
    // 是范围决定——报"解析失败"会把用户支去检查一个根本没坏的文件。
    let sk = SecretKey::from_unencrypted_box(skb)
        .map_err(|_| "私钥带口令保护（加密档）⇒ 只支持未加密私钥".to_string())?;
    let pk = PublicKey::from_secret_key(&sk)
        .map_err(|e| format!("从私钥导公钥失败（键体坏了）: {e}"))?;
    let mut kn = [0u8; 8];
    kn.copy_from_slice(pk.keynum());
    let keyid = u64::from_le_bytes(kn);
    let name = pack
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let boxed = minisign::sign(
        Some(&pk),
        &sk,
        Cursor::new(&data),
        Some(&format!("timestamp:{stamp}\tfile:{name}")),
        Some("opet pack sign"),
    )
    .map_err(|e| format!("签名失败: {e}"))?;
    // crate 的 to_string 写**裸**第四行（现场事实见 normalize_box_text）⇒ 落盘前补官方前缀。
    let mut lines: Vec<String> = boxed.to_string().lines().map(str::to_string).collect();
    if lines.len() != 4 {
        return Err(format!(
            "签名框不是四行形（得到 {} 行）⇒ 中止，不落盘",
            lines.len()
        ));
    }
    lines[3] = format!("global: {}", lines[3].trim());
    let side = sidecar_path(pack);
    std::fs::write(&side, lines.join("\n") + "\n")
        .map_err(|e| format!("写附署 {} 失败: {e}", side.display()))?;
    // 自验从盘上读回来：写形制与读形制必须接得上（假绿一族的防线）。
    let back = std::fs::read_to_string(&side).map_err(|e| format!("回读附署失败: {e}"))?;
    let parsed = SignatureBox::from_string(&normalize_box_text(&back))
        .map_err(|e| format!("附署回读解析失败（写读形制脱节）: {e}"))?;
    match minisign::verify(&pk, &parsed, Cursor::new(&data), true, false, true) {
        Ok(()) => Ok((keyid, parsed.is_prehashed())),
        Err(e) => Err(format!("自验失败: {e}")),
    }
}

//! ㊾ D17 #1 权益刷新链：**签名权益清单**的读入、验签与落账（判据 = DESIGN §6.1.26 ㊾；
//! PAID-EDITION §5-1 结案批）。
//!
//! 一句话形状：开发者从 itch 商家账本（Whirlpool `game/GAME_ID/purchases`，**钥匙永不下发**）
//! 归约出一份 `entitlements.json` + minisign 旁挂附署 ⇒ 用户机验签后把购买落成 `opet_full`
//! 的 active 权益行、把退款翻成 revoked。判定那半截（`pull_persist_locked`）**零新机制**，
//! 本模块只补「知悉」——㉞「立刻撤」拍板欠的那条渠道。
//!
//! ## 为什么不走 [`crate::licenses::LicenseService`] trait
//!
//! trait 的形状是「连平台」的（面向 M9 MoR 那类有买家侧 API 的渠道）。itch 这张脸经实测
//! **没有买家侧查询门**（侦察 = plan §Context；官方只有开发者钥匙族 + 无 webhook），
//! 「刷新」自此不是一个网络往返，而是**吃一份签过名的静态文件**——文件的获取方式（curl /
//! 浏览器 / 随包带）不归本模块管。故链走这里的自由函数，trait 与其 Noop 实现原样在册。
//!
//! ## 身份尺（用户自报，明文邮箱永不落盘）
//!
//! itch 购买行**没有稳定的 user id**（旁证实读，上架后现量），能当键的只有用户名与邮箱，
//! 而邮箱是 PII ⇒ 三层：
//! - 主键 `who` = itch 用户名（trim + ascii 小写后比对；用户名本身不是 secret，落库）；
//! - 副键 = 嵌套哈希：`email_inner = sha256(归一化邮箱)` **存本地**，清单里给
//!   `email_sha256 = sha256(salt_bytes ‖ email_inner)`（32 hex 小写）。
//!   ⚠️ 定形订正（plan 写的 sha256(salt ‖ 邮箱) 有个当场会炸的洞）：salt 每份清单随机 ⇒
//!   若直接哈希邮箱，换一版清单就得让全体用户重新 link。嵌套形把盐敏的那层隔离在清单侧，
//!   link 一次终身有效；哈希公式**变了 = schema 版本号必须变**（产线与客户端同一把尺，
//!   由 `tests/fixtures/license/hash_vectors.json` 钉死，两侧测例吃同一份向量）。
//! - `link --email` 明文只过命令行一手，现算现丢。

use rusqlite::{Connection, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::keys::Key;
use crate::licenses::{self, FULL_EDITION_PACK};
use crate::pack_sig;

/// 本模块认识的清单格式版本。**唯一的版本闸**：产线与客户端都从这里取值。
pub const SCHEMA_VERSION: u32 = 1;
/// 清单行数上限（超限 = 「不像清单」，点名拒；防手滑喂了全平台账本之类的结构性误用）。
pub const MAX_ROWS: usize = 1000;
/// salt 的字节数（hex 编码后 32 字符）。
pub const SALT_BYTES: usize = 16;

/// `license_state` 的键族（㊾ 起，L594 预留注释的正名启用）。
pub const ITCH_USER_KEY: &str = "itch_user";
/// 存的是**内层哈希**（hex64），不是邮箱——见模块头的身份尺。
pub const ITCH_EMAIL_INNER_KEY: &str = "itch_email_inner";
/// 上一次吃过的清单的 `generated_at`（旧清单重放闸的水位线）。
pub const LAST_MANIFEST_TS_KEY: &str = "last_manifest_ts";
/// 上一次吃过的清单的 sha256（幂等证人 + `license status` 的「上次是哪份」）。
pub const ENTITLEMENT_CACHE_SIG_KEY: &str = "entitlement_cache_sig";
/// ㊿ 自动拉取的那扇窗的**宾语**：清单地址。**键在场 = 用户显式开过 watch**（开闸只有一条路：
/// win32 的 `--license-watch` / CLI 的 `license sync --url` 成功登记）⇒ 缺省态零外网。
/// 明文存（与「用户名不是 secret」同判词：它是一个公开的静态文件地址，不是凭据）。
pub const MANIFEST_URL_KEY: &str = "manifest_url";
/// 上一次**自动**拉取并落账成功的墙钟秒（重启免轰炸的持久事实源；`Instant` 不跨进程）。
/// ⚠️ 只在成功那一次写：失败不推这格，否则断网一天会把下次重试也押后一天。
pub const AUTO_SYNC_LAST_TS_KEY: &str = "auto_sync_last_ts";
/// 上一次**试着**自动拉取的墙钟秒（出网之前写）。它不参与任何判定 —— 排期只吃
/// [`AUTO_SYNC_LAST_TS_KEY`] —— 它是**给人看的那本账**：用户开了窗之后问"它到底动过没有"，
/// 光看成功那一格答不了（一台从没通网的机器与一台还没到点的机器长得一样）。
/// 两家同一把：Linux 的启动顺带与 win32 的开机顺带都在发包前写这一行。
pub const AUTO_SYNC_ATTEMPT_TS_KEY: &str = "auto_sync_attempt_ts";

/// 权益行的来源前缀：**清单链只碰这个前缀的行**（`starter`/`free`/`gacha` 结构上碰不到）。
pub const PURCHASE_SOURCE_PREFIX: &str = "purchase:itch";

// ---- 清单形状 ----

/// 一份权益清单（`entitlements.json` 的正文）。`deny_unknown_fields` 与 `ContentPack` 同族：
/// 产线多写一个字段 = 客户端点名拒，而不是静默吃掉一个「以为是判据其实没人读」的东西。
/// `Serialize` 只为 `apply` 的内容指纹（重放闸与缓存账吃**解析后**的形 = 排版不同的同内容
/// 清单同指纹；**签名的宾语仍是原始字节**，见 `verify` 那节，两把尺各管各的）。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    /// 产线生成清单的墙钟（unix 秒）。重放闸吃它，**不吃本机时钟**（本项目判定链不读墙钟
    /// 纪律的又一面：比较的是清单之间，不是清单与当下）。
    pub generated_at: i64,
    pub game_id: String,
    /// 32 位小写 hex（16 B）。副键哈希的盐。
    pub salt: String,
    pub purchases: Vec<PurchaseRow>,
}

/// 一行购买归约（产线把同一订单的正负流水归约成一行的产物，见 tools/entitlement_manifest.py）。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PurchaseRow {
    /// itch 用户名；产线拿不到（或为空）时为 null。
    pub who: Option<String>,
    /// `sha256(salt ‖ email_inner)` 的小写 hex；产线拿不到邮箱时为 null。
    pub email_sha256: Option<String>,
    /// itch 订单号（= `entitlements.external_ref` 的落值）。
    pub order_ref: String,
    /// 归约后该订单净值 ≤ 0 ⇒ true（退款形状 = 负数行，侦察旁证；字段现量后改式不改形）。
    pub refunded: bool,
}

/// 读清单字节：JSON 解析 + 三道闸（schema / salt 形 / 行数）。**零库、零盘**。
///
/// 返回 `Err(点名)` 的每一档都必须是一句人话——调用方直接把它打给用户。
pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
    let m: Manifest =
        serde_json::from_slice(bytes).map_err(|e| format!("清单不是合法 JSON: {e}"))?;
    if m.schema != SCHEMA_VERSION {
        return Err(format!(
            "清单 schema={} 不认识（本客户端只吃 v{SCHEMA_VERSION}）⇒ 升级客户端，别改清单硬喂",
            m.schema
        ));
    }
    if m.salt.len() != SALT_BYTES * 2 || !m.salt.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "salt 不是 {} 位 hex（读到 {:?} 长 {}）",
            SALT_BYTES * 2,
            &m.salt[..m.salt.len().min(8)],
            m.salt.len()
        ));
    }
    if m.purchases.len() > MAX_ROWS {
        return Err(format!(
            "清单有 {} 行，超过上限 {MAX_ROWS} ⇒ 不像清单（喂错了文件？）",
            m.purchases.len()
        ));
    }
    for (i, row) in m.purchases.iter().enumerate() {
        if row.order_ref.trim().is_empty() {
            return Err(format!(
                "第 {i} 行的 order_ref 是空的（无 ref ⇒ 落不了账，拒整份）"
            ));
        }
        if let Some(h) = &row.email_sha256 {
            if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("第 {i} 行的 email_sha256 不是 hex64: {h:?}"));
            }
        }
    }
    Ok(m)
}

// ---- 哈希尺（产线 Python 与这里的 Rust 必须是同一把） ----

/// 归一化邮箱：trim + ascii 小写（**不做**更花哨的规范化——口径越简单，两侧越不易漂；
/// 登记在册：大小写不敏感是 Gmail 之外的通用常识，作为权益匹配尺足够，不是身份认证）。
pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

fn hex32(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 内层尺：`sha256(归一化邮箱)` 的小写 hex。本地存它（不是邮箱）。
pub fn email_inner(email: &str) -> String {
    hex32(&Sha256::digest(normalize_email(email).as_bytes()))
}

/// 外层尺：`sha256(salt_bytes ‖ email_inner_bytes)` 的小写 hex。
/// `email_inner` 必须是 hex64（内层尺的输出形），salt 必须是 hex32——不是就 Err（宁拒不错算）。
pub fn manifest_email_hash(salt_hex: &str, email_inner_hex: &str) -> Result<String, String> {
    let salt = hex_decode(salt_hex).ok_or_else(|| format!("salt 不是 hex: {salt_hex:?}"))?;
    let inner = hex_decode(email_inner_hex)
        .ok_or_else(|| format!("email_inner 不是 hex64: {email_inner_hex:?}"))?;
    if inner.len() != 32 {
        return Err(format!("email_inner 不是 32 字节（读到 {}）", inner.len()));
    }
    let mut h = Sha256::new();
    h.update(&salt);
    h.update(&inner);
    Ok(hex32(&h.finalize()))
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

// ---- 自动节奏（㊿：sync 不再是"用户想起来才跑"） ----

/// 自动拉取的最小间隔（秒）。**两家共用这一把尺**：win32 环内的到期判断与 `opet overlay`
/// 的启动顺带都从这里取值，不各写一份 86400。
///
/// 语义要说准：它是**知悉延迟的上限**，不是"退款后 24 h 才撤"——产线归约仍是人肉（在册），
/// 所以真实链路是「dev 生成清单 → 发布 → 客户端 ≤24 h 内吃到」。
pub const AUTO_SYNC_INTERVAL_SECS: i64 = 24 * 60 * 60;

/// 清单地址的形制尺：**https 且只有 https**，且主机名非空、整串无空白/控制字符。
///
/// ㊾ 那半只臂里这条判断写在 `fetch_https` 内（前缀一判）；㊿ 起它上提到这里，
/// 因为开闸（`--license-watch`）与拉取（sync）两头都要吃它——病在开闸时报，
/// 不拖到用户不在场的那次自动拉取。比原尺严的两点（主机名、空白）都是"这根本不像个 URL"。
pub fn url_scheme_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    !host.is_empty() && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// 到期尺（纯函数，不读墙钟——墙钟由调用方喂进来，与 ㊾ 「判定不吃本机时钟」同族）。
///
/// 三档：没成功过 ⇒ 到期；上次成功的时间戳**在未来** ⇒ 也算到期（回拨护：宁可多查一次，
/// 也不要因为时钟倒着走就永远不到期）；否则按间隔。
/// ⚠️ 这一把尺只管"值不值得再跑一趟"，**循环内的重试节流不住在这儿**——它在调用方的
/// 进程内 `next_due` 上（失败也要推，否则断网时每一 tick 都发一发）。
pub fn sync_due(last_success: Option<i64>, now: i64) -> bool {
    match last_success {
        None => true,
        Some(prev) if prev > now => true,
        Some(prev) => now - prev >= AUTO_SYNC_INTERVAL_SECS,
    }
}

/// 开那扇窗：先吃 [`url_scheme_ok`]（宁拒不落错键），再写 [`MANIFEST_URL_KEY`]。
pub fn watch_open(conn: &Connection, url: &str) -> Result<(), String> {
    if !url_scheme_ok(url) {
        return Err(format!(
            "清单地址不合形制：{url:?}（要 https:// 开头、主机名非空、不含空白）"
        ));
    }
    licenses::license_state_set(conn, MANIFEST_URL_KEY, url)
}

/// 窗现在开着没有（回 `Some(url)` = 开着）。
pub fn watch_read(conn: &Connection) -> Result<Option<String>, String> {
    licenses::license_state_get(conn, MANIFEST_URL_KEY)
}

/// 关窗：删键，回「本来有没有开着」（没开过 = `false`，是幂等档而不是错）。
/// ⚠️ 只删 `manifest_url`，**不动**水位线与已落的权益账——关窗是取消以后的自动查询，
/// 不是把机器上的账抹掉（那是另一件事，且没拍板解绑语义）。
pub fn watch_close(conn: &Connection) -> Result<bool, String> {
    licenses::license_state_del(conn, MANIFEST_URL_KEY)
}

/// 上次自动落账成功的墙钟秒。键在而值不是整数 ⇒ `Err`（尺坏了要点名，不许当"没跑过"）。
pub fn auto_sync_last(conn: &Connection) -> Result<Option<i64>, String> {
    match licenses::license_state_get(conn, AUTO_SYNC_LAST_TS_KEY)? {
        Some(v) => v
            .parse::<i64>()
            .map(Some)
            .map_err(|_| format!("auto_sync_last_ts 不是整数: {v:?}")),
        None => Ok(None),
    }
}

/// 记一次成功（只在真落账之后调用；失败不推这格，见 [`AUTO_SYNC_LAST_TS_KEY`]）。
pub fn note_auto_sync(conn: &Connection, ts: i64) -> Result<(), String> {
    licenses::license_state_set(conn, AUTO_SYNC_LAST_TS_KEY, &ts.to_string())
}

/// 上次**试着**自动拉取的墙钟秒（尺坏了同样点名，见 [`auto_sync_last`] 那条极性）。
pub fn auto_sync_attempt(conn: &Connection) -> Result<Option<i64>, String> {
    match licenses::license_state_get(conn, AUTO_SYNC_ATTEMPT_TS_KEY)? {
        Some(v) => v
            .parse::<i64>()
            .map(Some)
            .map_err(|_| format!("auto_sync_attempt_ts 不是整数: {v:?}")),
        None => Ok(None),
    }
}

/// 记一次**尝试**：在发包之前落笔，所以一台彻底没网的机器也有一条"我动过"的账。
/// 与 [`note_auto_sync`] 各写各的键 ⇒ 失败绝不推排期（那把尺的语义没被这一枚搅动）。
pub fn note_auto_sync_attempt(conn: &Connection, ts: i64) -> Result<(), String> {
    licenses::license_state_set(conn, AUTO_SYNC_ATTEMPT_TS_KEY, &ts.to_string())
}

// ---- link（身份绑定；两键落 license_state，明文邮箱不落盘） ----

/// 绑身份，回**播报行**（一到两句）。**每一档都出声**（与 `Marked::report` 相反：link 是
/// 人主动敲的命令，静默反而像没生效）。两样都不给 = `Err`（CLI 翻退出码 2）。
///
/// `email` 传进来只为了**现算内层哈希就丢弃**——本函数没有任何路径把明文写进库。
/// 覆盖语义：link 本来就是「我在告诉你我是谁」，与渠道标的首写者赢不同族（解绑语义没拍板，
/// 想解绑直接 UPDATE `license_state`，登记在册）。
pub fn link(
    conn: &Connection,
    itch_user: Option<&str>,
    email: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    if let Some(u) = itch_user {
        let u = u.trim();
        if u.is_empty() {
            return Err("itch 用户名是空的".into());
        }
        licenses::license_state_set(conn, ITCH_USER_KEY, &u.to_ascii_lowercase())?;
        out.push(format!("已绑定 itch 用户名: {u}"));
    }
    if let Some(e) = email {
        if normalize_email(e).is_empty() {
            return Err("邮箱是空的".into());
        }
        licenses::license_state_set(conn, ITCH_EMAIL_INNER_KEY, &email_inner(e))?;
        out.push("已绑定 itch 邮箱（存的是内层哈希，明文邮箱没落盘）".into());
    }
    if out.is_empty() {
        return Err("link 需要 --itch USER 或 --email EMAIL（至少一个）".into());
    }
    Ok(out)
}

/// 本地已绑定的身份（sync 的输入）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub user: Option<String>,
    pub email_inner: Option<String>,
}

/// 读回 link 面。两键都没有 = 未绑定（sync 会点名拒动）。
pub fn read_identity(conn: &Connection) -> Result<Identity, String> {
    Ok(Identity {
        user: licenses::license_state_get(conn, ITCH_USER_KEY)?,
        email_inner: licenses::license_state_get(conn, ITCH_EMAIL_INNER_KEY)?,
    })
}

// ---- apply（唯一的落账嘴） ----

/// 归约后的动作账。**granted/revoked 是行数**；`reasons` 是人话（调用方逐行打）。
/// 口径定死（`license sync` 汇总行的宾语）：`granted` = 落/恢复的授予行（幂等重放也计 1，
/// 理由进 `reasons`）；`untouched` = **命中身份但没产生任何翻动**的退款空枪
/// （清单说退了、本地没有这条 active）。已 active 的授予不双计。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub granted: usize,
    pub revoked: usize,
    pub untouched: usize,
    pub reasons: Vec<String>,
    /// 旧清单重放闸拦下 ⇒ true（此时零变更，`--force` 才越过）。
    pub stale_rejected: bool,
    /// 整份清单的 sha256（吃下去的那份的指纹，落 `entitlement_cache_sig`）。
    pub manifest_sha256: String,
}

/// 行命中本地身份吗。用户名比对 = 两侧同吃 [`normalize_email`] 的口径（trim+小写；
/// itch 用户名大小写不敏感）。两边都缺 ⇒ 不命中（**不猜**）。
fn row_matches(row: &PurchaseRow, id: &Identity, salt_hex: &str) -> Result<bool, String> {
    if let (Some(who), Some(mine)) = (&row.who, &id.user) {
        if normalize_email(who) == *mine {
            return Ok(true);
        }
    }
    if let (Some(h), Some(inner)) = (&row.email_sha256, &id.email_inner) {
        if manifest_email_hash(salt_hex, inner)? == *h {
            return Ok(true);
        }
    }
    Ok(false)
}

/// **知悉链唯一的落账嘴**（形状针数它）。`dry_run` = 归约照算、库一字不写（预览形）。
///
/// 顺序定死：重放闸 → FK 前置 → 归约 → 写。任一步点名失败 ⇒ 返回 `Err` 且**此前未写**
/// （重放闸与 FK 都在 entitlements 写之前；FK 那条是 INSERT OR IGNORE，不会半途）。
pub fn apply(
    conn: &Connection,
    manifest: &Manifest,
    id: &Identity,
    ts: i64,
    dry_run: bool,
    force: bool,
) -> Result<Report, String> {
    let bytes = serde_json::to_vec(manifest).map_err(|e| e.to_string())?;
    let mut report = Report {
        manifest_sha256: hex32(&Sha256::digest(&bytes)),
        ..Default::default()
    };
    // 1. 旧清单重放闸：吃清单之间的先后，不吃本机墙钟。
    let last = licenses::license_state_get(conn, LAST_MANIFEST_TS_KEY)?;
    if !force
        && let Some(prev) = last.and_then(|v| v.parse::<i64>().ok())
        && manifest.generated_at <= prev
    {
        report.stale_rejected = true;
        report.reasons.push(format!(
            "清单 generated_at={} 不比已吃过的 {prev} 新 ⇒ 整份拒（防旧清单把退款翻回来；--force 越过）",
            manifest.generated_at
        ));
        return Ok(report);
    }
    // 2. 身份：什么都没绑 ⇒ 点名拒动（不猜是谁的权益）。
    if id.user.is_none() && id.email_inner.is_none() {
        report
            .reasons
            .push("没有绑定 itch 身份 ⇒ 清单没人可对表（opet license link 先走一遍）".into());
        return Ok(report);
    }
    // 3. 归约（纯算，dry_run 也走完，这样 dry-run 打印的就是真跑会做的）。
    let mut grant_ref: Option<String> = None;
    let mut revoke_refs: Vec<String> = Vec::new();
    for row in &manifest.purchases {
        if !row_matches(row, id, &manifest.salt)? {
            continue;
        }
        if row.refunded {
            revoke_refs.push(row.order_ref.clone());
        } else {
            // 多行命中取**字典序最小 order_ref** = 最早那一笔（确定性裁决，不是「随便第一行」）。
            grant_ref = Some(match &grant_ref {
                Some(cur) => cur.min(&row.order_ref).clone(),
                None => row.order_ref.clone(),
            });
        }
    }
    if grant_ref.is_none() && revoke_refs.is_empty() {
        report
            .reasons
            .push("清单里没有这一行的主人（用户名与邮箱哈希都没命中）".into());
        return Ok(report);
    }
    if dry_run {
        if let Some(r) = &grant_ref {
            report
                .reasons
                .push(format!("dry-run: 将授予 opet_full（order={r}）"));
        }
        for r in &revoke_refs {
            report.reasons.push(format!("dry-run: 将撤销 order={r}"));
        }
        return Ok(report);
    }
    // 4. FK 前置：opet_full 是伪包（不进目录对表），生产库可能压根没这行 ⇒
    //    record_entitlement 必炸（㉞③ 先例）。INSERT OR IGNORE 幂等，真包行在场时零动作。
    ensure_full_pack_row(conn)?;
    // 5. 写。撤销先走（先撤后授 = 同一份清单里自相矛盾的行退化为「最后说没有」，保守方向）。
    let rv = revoke_by_order_refs(conn, &revoke_refs, ts)?;
    report.revoked = rv.rows;
    report.untouched += revoke_refs.len() - rv.refs_with_rows;
    if rv.rows > 0 {
        report.reasons.push(format!(
            "退款知悉 ⇒ 撤销 {} 行（命中 order {} 笔），像素留在盘上由用户自删",
            rv.rows, rv.refs_with_rows
        ));
    }
    if let Some(r) = &grant_ref {
        let before = licenses::full_edition_active(conn)?;
        let e = licenses::record_entitlement(
            conn,
            FULL_EDITION_PACK,
            PURCHASE_SOURCE_PREFIX,
            Some(r),
            ts,
        )?;
        report.granted = 1;
        report.reasons.push(if before {
            format!("opet_full 已 active ⇒ 幂等重放（order={r}，没攒第二行）")
        } else {
            format!(
                "购买知悉 ⇒ opet_full active（order={}，id={}）",
                e.external_ref.unwrap_or_default(),
                e.id
            )
        });
    }
    // 6. 水位线与指纹推进（stale 走不到这里；force 越过时同样推进 = 以最后一次吃掉的为准）。
    licenses::license_state_set(
        conn,
        LAST_MANIFEST_TS_KEY,
        &manifest.generated_at.to_string(),
    )?;
    licenses::license_state_set(conn, ENTITLEMENT_CACHE_SIG_KEY, &report.manifest_sha256)?;
    Ok(report)
}

/// FK 前置的落点（独立成函数 = 形状针之外最好读的一口）。真包行在场 ⇒ OR IGNORE 零动作。
fn ensure_full_pack_row(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO content_packs(id, title, kind, store, pack_path, is_dlc)
         VALUES ('opet_full','完整版权益（伪包）','bundle','itch','license:opet_full',0)",
        [],
    )
    .map_err(|e| format!("落 opet_full 伪包行失败: {e}"))?;
    Ok(())
}

/// 撤销账：**翻了的行数** 与 **有行可翻的 ref 个数**。后者用来给 `Report.untouched`
/// 划掉「清单说退了、本地压根没有这条 active」的空枪（空枪不是动作，得能看见）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevokeStat {
    pub rows: usize,
    pub refs_with_rows: usize,
}

/// 按订单号撤权益行。**审查订正在册**：`licenses::revoke` 是 id 形（权益行上没有用户键），
/// 所以「按清单撤」必须先 SELECT 再逐行翻——这一口就是那条 SELECT 的唯一住处。
///
/// 前缀尺 = `source LIKE 'purchase:itch%'`：starter/free/gacha 的来源标签结构上不进这张嘴。
pub fn revoke_by_order_refs(
    conn: &Connection,
    refs: &[String],
    ts: i64,
) -> Result<RevokeStat, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id FROM entitlements WHERE external_ref = ?1 AND source LIKE ?2 AND status = 'active'",
        )
        .map_err(|e| e.to_string())?;
    let like = format!("{PURCHASE_SOURCE_PREFIX}%");
    let mut stat = RevokeStat::default();
    for r in refs {
        let ids: Vec<i64> = stmt
            .query_map(params![r, like], |row| row.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if !ids.is_empty() {
            stat.refs_with_rows += 1;
        }
        for id in ids {
            licenses::revoke(conn, id, ts)?;
            stat.rows += 1;
        }
    }
    Ok(stat)
}

// ---- verify（把 ㉙ 的信任根接进清单链） ----

/// 清单验签 = [`pack_sig::verify_bytes`] 吃**原始字节**（不是 parse 后重序列化的——签的字节
/// ≠ 读的字节 = 又一族「格式解析就是判据宾语」）+ 受信钥表。
pub fn verify(data: &[u8], box_text: &str, keys: &[Key]) -> pack_sig::Verdict {
    pack_sig::verify_bytes(data, box_text, keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate::migrate;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c
    }

    fn manifest(rows: Vec<PurchaseRow>, at: i64) -> Manifest {
        Manifest {
            schema: SCHEMA_VERSION,
            generated_at: at,
            game_id: "12345".into(),
            salt: "00112233445566778899aabbccddeeff".into(),
            purchases: rows,
        }
    }

    fn row(who: Option<&str>, email: Option<&str>, order: &str, refunded: bool) -> PurchaseRow {
        PurchaseRow {
            who: who.map(Into::into),
            email_sha256: email.map(Into::into),
            order_ref: order.into(),
            refunded,
        }
    }

    fn bytes_of(m: &Manifest) -> Vec<u8> {
        // 测里 parse 的输入直接用结构体序列化（生产路径吃文件字节，同一形状）。
        serde_json::to_vec(m).unwrap()
    }

    fn round_trip(m: &Manifest) -> Manifest {
        parse(&bytes_of(m)).unwrap()
    }

    #[test]
    fn parse_gates_name_every_bad_shape() {
        // schema 不认识
        let bad = r#"{"schema":2,"generated_at":1,"game_id":"g","salt":"00112233445566778899aabbccddeeff","purchases":[]}"#;
        assert!(parse(bad.as_bytes()).unwrap_err().contains("schema=2"));
        // salt 不是 32 hex
        let bad = r#"{"schema":1,"generated_at":1,"game_id":"g","salt":"nope","purchases":[]}"#;
        assert!(parse(bad.as_bytes()).unwrap_err().contains("salt"));
        // 空 order_ref 点名行号
        let m = manifest(vec![row(Some("a"), None, "  ", false)], 1);
        assert!(parse(&bytes_of(&m)).unwrap_err().contains("第 0 行"));
        // 未知字段 = 拒（deny_unknown_fields）
        let bad = r#"{"schema":1,"generated_at":1,"game_id":"g","salt":"00112233445566778899aabbccddeeff","purchases":[],"extra":1}"#;
        assert!(parse(bad.as_bytes()).unwrap_err().contains("JSON"));
    }

    #[test]
    fn the_hash_ruler_matches_the_committed_vectors() {
        // 产线 Python 与这里的 Rust 共吃这份向量 = 静默全 miss 的防线。
        let vectors = include_str!("../../../tests/fixtures/license/hash_vectors.json");
        let v: serde_json::Value = serde_json::from_str(vectors).unwrap();
        for case in v["cases"].as_array().unwrap() {
            let email = case["email"].as_str().unwrap();
            let salt = case["salt"].as_str().unwrap();
            let inner = email_inner(email);
            assert_eq!(
                inner,
                case["email_inner"].as_str().unwrap(),
                "内层尺漂了: {email}"
            );
            let outer = manifest_email_hash(salt, &inner).unwrap();
            assert_eq!(
                outer,
                case["email_sha256"].as_str().unwrap(),
                "外层尺漂了, salt={salt}"
            );
        }
        // 坏形宁拒不错算。
        assert!(manifest_email_hash("zz", &"0".repeat(64)).is_err());
        assert!(manifest_email_hash("00", &"0".repeat(63)).is_err());
        assert!(manifest_email_hash(&"0".repeat(32), "00").is_err());
    }

    #[test]
    fn link_stores_user_and_inner_hash_and_never_the_email() {
        let c = db();
        let lines = link(&c, Some(" Alex "), Some(" Alex@Example.COM ")).unwrap();
        assert_eq!(lines.len(), 2, "两样都给 ⇒ 两句播报，一句不能少");
        assert_eq!(
            licenses::license_state_get(&c, ITCH_USER_KEY)
                .unwrap()
                .as_deref(),
            Some("alex")
        );
        assert_eq!(
            licenses::license_state_get(&c, ITCH_EMAIL_INNER_KEY)
                .unwrap()
                .as_deref(),
            Some(email_inner("alex@example.com").as_str())
        );
        // 库的每一个值里都不许出现明文邮箱（扫全表）。
        let mut stmt = c.prepare("SELECT key, value FROM license_state").unwrap();
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            rows.iter().all(|(_, v)| !v.contains("alex@example.com")),
            "明文邮箱落盘了: {rows:?}"
        );
        // 什么都不给 / 给空白 = Err 且不碰库。
        let c2 = db();
        assert!(link(&c2, None, None).is_err());
        assert!(link(&c2, Some("  "), None).is_err());
        assert_eq!(read_identity(&c2).unwrap(), Identity::default());
    }

    #[test]
    fn apply_grants_then_refund_revokes_then_repurchase_restores() {
        let c = db();
        link(&c, Some("alex"), None).unwrap();
        let id = read_identity(&c).unwrap();
        // 购买：授予。
        let m = round_trip(&manifest(vec![row(Some("Alex"), None, "A100", false)], 10));
        let r = apply(&c, &m, &id, 1, false, false).unwrap();
        assert_eq!((r.granted, r.revoked, r.stale_rejected), (1, 0, false));
        assert!(licenses::full_edition_active(&c).unwrap());
        // 退款清单：撤销 + 落锁。
        let m2 = round_trip(&manifest(vec![row(Some("alex"), None, "A100", true)], 20));
        let r2 = apply(&c, &m2, &id, 2, false, false).unwrap();
        assert_eq!(r2.revoked, 1);
        assert!(!licenses::full_edition_active(&c).unwrap());
        assert!(
            !licenses::pull_persist_locked(&c).unwrap(),
            "没标 free 不锁（fail-open 极性不动）"
        );
        licenses::license_state_set(&c, licenses::EDITION_KEY, licenses::EDITION_FREE).unwrap();
        assert!(
            licenses::pull_persist_locked(&c).unwrap(),
            "标了 free 且退款 ⇒ 锁 = 立刻撤的端到"
        );
        // 重购：同 order_ref 回来（active 恢复，不攒第二行）。
        let m3 = round_trip(&manifest(vec![row(Some("alex"), None, "A100", false)], 30));
        let r3 = apply(&c, &m3, &id, 3, false, false).unwrap();
        assert_eq!(r3.granted, 1);
        assert!(licenses::full_edition_active(&c).unwrap());
        let n: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM entitlements WHERE pack_id='opet_full'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "重购攒出第二行 = record_entitlement 的幂等嘴没吃到");
    }

    #[test]
    fn the_ruler_only_touches_purchase_rows() {
        let c = db();
        // 别的来源同 order_ref 的行必须在撤销射程外。
        licenses::license_state_set(&c, licenses::EDITION_KEY, licenses::EDITION_FREE).unwrap();
        ensure_full_pack_row(&c).unwrap();
        for (src, id) in [
            ("starter", "S1"),
            ("gacha", "G1"),
            ("free", "F1"),
            (PURCHASE_SOURCE_PREFIX, "P1"),
        ] {
            licenses::record_entitlement(&c, FULL_EDITION_PACK, src, Some(id), 0).unwrap();
        }
        let n = revoke_by_order_refs(&c, &["S1".into(), "G1".into(), "F1".into(), "P1".into()], 9)
            .unwrap();
        assert_eq!(
            (n.rows, n.refs_with_rows),
            (1, 1),
            "前缀尺漏了 = 清单链能撤别人的账"
        );
        let still: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM entitlements WHERE status='active'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(still, 3);
    }

    #[test]
    fn stale_replay_is_refused_and_force_advances_the_watermark() {
        let c = db();
        link(&c, Some("alex"), None).unwrap();
        let id = read_identity(&c).unwrap();
        let m = round_trip(&manifest(vec![row(Some("alex"), None, "A1", false)], 100));
        apply(&c, &m, &id, 1, false, false).unwrap();
        // 同 generated_at 再来 = 拒（同刻也算旧，幂等靠它省一次往返）。
        let r = apply(&c, &m, &id, 2, false, false).unwrap();
        assert!(r.stale_rejected && r.granted == 0 && r.revoked == 0);
        // 更旧的退款清单（攻击面本体：拿旧签的未退清单翻回转让）⇒ 同样拒。
        let older = round_trip(&manifest(vec![row(Some("alex"), None, "A1", false)], 50));
        assert!(
            apply(&c, &older, &id, 3, false, false)
                .unwrap()
                .stale_rejected
        );
        // --force 点名越过，水位线推进到吃掉的这份。
        let r = apply(&c, &older, &id, 4, false, true).unwrap();
        assert!(!r.stale_rejected);
        assert_eq!(
            licenses::license_state_get(&c, LAST_MANIFEST_TS_KEY)
                .unwrap()
                .as_deref(),
            Some("50")
        );
    }

    #[test]
    fn dry_run_and_unlinked_change_nothing_but_say_the_same_words() {
        let c = db();
        let m = round_trip(&manifest(vec![row(Some("alex"), None, "A1", false)], 10));
        // 未 link：点名，零写。
        let r = apply(&c, &m, &Identity::default(), 1, false, false).unwrap();
        assert_eq!((r.granted, r.revoked), (0, 0));
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM entitlements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        // link 后 dry-run：有词、无写。
        link(&c, Some("alex"), None).unwrap();
        let id = read_identity(&c).unwrap();
        let r = apply(&c, &m, &id, 1, true, false).unwrap();
        assert!(r.reasons.iter().any(|s| s.contains("dry-run")));
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM entitlements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "dry-run 写了库 = 预览不是预览");
        assert!(
            licenses::license_state_get(&c, LAST_MANIFEST_TS_KEY)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn email_identity_survives_salt_changes_without_relink() {
        // 嵌套尺的存在理由：换一份 salt 不同的清单，同一邮箱仍命中（明文邮箱已丢弃）。
        let c = db();
        link(&c, None, Some("a@b.co")).unwrap();
        let id = read_identity(&c).unwrap();
        let mut m = manifest(vec![], 10);
        m.salt = "ffeeddccbbaa99887766554433221100".into();
        m.purchases.push(row(
            None,
            Some(&manifest_email_hash(&m.salt, &email_inner("a@b.co")).unwrap()),
            "A7",
            false,
        ));
        let m = round_trip(&m);
        let r = apply(&c, &m, &id, 1, false, false).unwrap();
        assert_eq!(r.granted, 1, "换盐就 miss = 嵌套尺白设计");
    }

    #[test]
    fn verify_uses_the_sidecar_over_raw_manifest_bytes() {
        // 临时钥形同 pack_sig 测试族（0.10.0 实 API：kp.sk/kp.pk）；表外 keyid = UnknownKey 整批拒。
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let key_text = kp
            .sk
            .to_box(Some("opet ㊾ entitlements test"))
            .unwrap()
            .into_string();
        let data = br#"{"schema":1}"#.to_vec();
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("m.json");
        std::fs::write(&pack, &data).unwrap();
        let (keyid, _) = pack_sig::sign_file_on_tty(&pack, &key_text, None, false).unwrap();
        let box_text = std::fs::read_to_string(pack_sig::sidecar_path(&pack)).unwrap();
        let mut kn = [0u8; 8];
        kn.copy_from_slice(kp.pk.keynum());
        assert_eq!(
            keyid,
            u64::from_le_bytes(kn),
            "keyid 必须与公钥 keynum 同源"
        );
        let key = Key {
            keyid,
            public_key_b64: Box::leak(kp.pk.to_base64().into_boxed_str()),
        };
        // 同字节 ⇒ Ok；改一字节 ⇒ Bad；表外钥表 ⇒ UnknownKey（点名 keyid）。
        assert!(matches!(
            verify(&data, &box_text, &[key]),
            pack_sig::Verdict::Ok { .. }
        ));
        assert!(matches!(
            verify(br#"{"schema":2}"#, &box_text, &[key]),
            pack_sig::Verdict::Bad(_)
        ));
        assert!(matches!(
            verify(
                &data,
                &box_text,
                &[Key {
                    keyid: 7,
                    public_key_b64: "x"
                }]
            ),
            pack_sig::Verdict::UnknownKey { .. }
        ));
    }

    // ---- ㊿ 自动节奏 ----

    #[test]
    fn the_url_ruler_is_https_and_shape_not_just_a_prefix() {
        // 正面：真清单会长的样子。
        assert!(url_scheme_ok("https://opet.example/entitlements.json"));
        assert!(url_scheme_ok("https://example.com"));
        // http 明文 = 拒（㊾ 的口径，本批上提成两家共用）。
        assert!(!url_scheme_ok("http://example.com/e.json"));
        // 比原尺严的两点：主机名空、串里有空白/控制字符。
        assert!(!url_scheme_ok("https://"));
        assert!(!url_scheme_ok("https:///e.json"));
        assert!(!url_scheme_ok("https://exa mple.com/e.json"));
        assert!(!url_scheme_ok("https://example.com/e.json\n"));
        // 前缀不是子串：别的串法一律拒。
        assert!(!url_scheme_ok("HTTPS://example.com/"));
        assert!(!url_scheme_ok("xhttps://example.com/"));
    }

    #[test]
    fn watch_roundtrip_is_the_key_being_present_and_is_reversible() {
        let c = db();
        // 缺省 = 窗没开（默认态零外网的盘上证人）。
        assert_eq!(watch_read(&c).unwrap(), None);
        assert_eq!(auto_sync_last(&c).unwrap(), None);
        // 不合形的地址根本落不了键（病在开闸时报）。
        assert!(watch_open(&c, "http://example.com/e.json").is_err());
        assert_eq!(watch_read(&c).unwrap(), None);
        watch_open(&c, "https://example.com/e.json").unwrap();
        assert_eq!(
            watch_read(&c).unwrap().as_deref(),
            Some("https://example.com/e.json")
        );
        // 改地址 = 覆盖（同一条窗、换一个宾语），不是攒第二行。
        watch_open(&c, "https://other.example/e.json").unwrap();
        assert_eq!(
            watch_read(&c).unwrap().as_deref(),
            Some("https://other.example/e.json")
        );
        // 关窗：删的是窗，不是账（水位线照旧在场）。
        note_auto_sync(&c, 1_700_000_000).unwrap();
        assert!(watch_close(&c).unwrap());
        assert_eq!(watch_read(&c).unwrap(), None);
        assert_eq!(auto_sync_last(&c).unwrap(), Some(1_700_000_000));
        // 再关一次 = 幂等，回 false（没开过不是错）。
        assert!(!watch_close(&c).unwrap());
    }

    #[test]
    fn the_sync_due_ruler_fires_on_interval_and_survives_clock_skew() {
        let span = AUTO_SYNC_INTERVAL_SECS;
        // 没成功过 ⇒ 到期（开机第一发就查）。
        assert!(sync_due(None, 1_000));
        // 间隔内 ⇒ 不到期；到点 ⇒ 到期（边界含等号 = 正好 24 h 那一次要跑）。
        assert!(!sync_due(Some(1_000), 1_000 + span - 1));
        assert!(sync_due(Some(1_000), 1_000 + span));
        // 回拨护：上次记在未来 ⇒ 仍判到期，不因为时钟倒着走就永远不到期。
        assert!(sync_due(Some(9_000), 1_000));
        // 坏值不在这一把尺里（`auto_sync_last` 负责点名，见下一条）。
    }

    #[test]
    fn a_broken_ruler_value_is_named_not_treated_as_never_run() {
        let c = db();
        licenses::license_state_set(&c, AUTO_SYNC_LAST_TS_KEY, "昨天").unwrap();
        let e = auto_sync_last(&c).unwrap_err();
        assert!(e.contains("不是整数"), "报错要点名那格，实际：{e}");
        // 尝试那一格同极性：坏值 = 点名（把它当"从没试过"会让 status 说一句假话）。
        licenses::license_state_set(&c, AUTO_SYNC_ATTEMPT_TS_KEY, "前天").unwrap();
        let e = auto_sync_attempt(&c).unwrap_err();
        assert!(e.contains("不是整数"), "报错要点名那格，实际：{e}");
    }

    /// ㊿ 尝试那一格**只记账、不参与判定**：写了 attempt 而 last 仍空 ⇒ 尺照旧答"该发了"。
    /// 否则"试过一次但没成"会把下次押后 24 h = 断网一天押后一天，正是那把尺要避免的形状。
    #[test]
    fn an_attempt_is_a_log_and_never_a_schedule() {
        let c = db();
        assert_eq!(auto_sync_attempt(&c).unwrap(), None);
        note_auto_sync_attempt(&c, 1_700_000_000).unwrap();
        assert_eq!(auto_sync_attempt(&c).unwrap(), Some(1_700_000_000));
        assert_eq!(auto_sync_last(&c).unwrap(), None, "两把尺各管各的键");
        assert!(
            sync_due(auto_sync_last(&c).unwrap(), 1_700_000_001),
            "失败过一次之后下次开机还得再试"
        );
        // 再写 = 覆盖而不是累加（一格里塞两个数 ⇒ 读的人得先猜格式）。
        note_auto_sync_attempt(&c, 1_700_000_900).unwrap();
        assert_eq!(auto_sync_attempt(&c).unwrap(), Some(1_700_000_900));
    }
}

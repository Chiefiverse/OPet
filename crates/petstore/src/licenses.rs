//! 权益与内容包：**v1 只有 `Noop` 实现，一行 HTTP 都不发**（D2、硬约束 #4）。
//!
//! 这一层的存在有两个理由：
//!
//! 1. **命令位先留好**（§10.2 `opet license sync --dry-run` 打印 "everything free"），
//!    M7/M8 接 itch/Steam/MoR 时只换 [`LicenseService`] 的实现，不动 schema、不动调用方。
//! 2. **红线 1 的结构层**：[`ContentPack`] 是付费内容包的清单类型，它**没有** `rarity`
//!    与 `weight` 字段，并且 `#[serde(deny_unknown_fields)]` ⇒ 带 `"weight"` 的包 JSON
//!    在解析期就失败。"付费只能买明码标价的确定性内容"因此不是靠自觉，而是靠类型（§3.11.4 第 2 条）。
//!
//! 撤销语义（退款 ⇒ `Revoked`）单独钉了测试：撤销**不删文件、不删库存**，
//! 重新购买即恢复 —— 因为"删文件"在用户看来自创损失，而解锁判定本来就是君子锁（硬约束 #6：不做 DRM）。

use rusqlite::{Connection, OptionalExtension, params};

/// 权益状态。与 `entitlements.status` 的 CHECK 三值一一对应。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LicenseState {
    Active,
    Revoked,
    Expired,
}

impl LicenseState {
    pub const ALL: [Self; 3] = [Self::Active, Self::Revoked, Self::Expired];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    pub const fn is_usable(self) -> bool {
        matches!(self, Self::Active)
    }
}

impl std::fmt::Display for LicenseState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条权益记录（`entitlements` 行）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entitlement {
    pub id: i64,
    pub pack_id: String,
    /// `'purchase:itch#order' | 'redeem:code' | 'free' | 'gacha'`
    pub source: String,
    pub status: LicenseState,
    /// 订单号。**只存引用，不存任何支付凭证明细**（硬约束 #4 的隐私口径）。
    pub external_ref: Option<String>,
    pub acquired_at: i64,
}

/// 付费内容包的清单。
///
/// ⚠️ 这张结构体是红线：**不许**加 `rarity` / `weight` / `pool` / `drop_rate` 之类的字段。
/// 明码标价的包卖的是"确定性内容"，一旦能携带权重，"花钱改变概率"就从数据层进来了。
/// `deny_unknown_fields` 让旧版本或第三方伪造的包 JSON 直接解析失败，而不是"忽略掉"。
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContentPack {
    pub format: u32,
    pub id: String,
    pub title: String,
    /// `pets | accessories | bundle`
    pub kind: String,
    /// 明码标价（分）。`None` = 免费包。
    #[serde(default)]
    pub price_cents: Option<i64>,
    #[serde(default)]
    pub currency_code: Option<String>,
    /// `itch | steam | mor | free`
    pub store: String,
    pub pack_path: String,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub release_notes: Option<String>,
    #[serde(default = "default_true")]
    pub is_dlc: bool,
    /// 包里的确定性内容（就是这一袋东西，买了就有）。
    pub items: Vec<String>,
}

const fn default_true() -> bool {
    true
}

// ---- [`ContentPack::from_toml`] 的四只取字段小工具 ----
//
// 每一只都**区分"没有这个键"与"有这个键但类型不对"**：后者是错误，不是缺省。
// 把类型写错当成没写，等于让打包的人"少写一个 price_cents"就得到一个免费包。

fn toml_str(t: &toml_edit::Table, key: &str) -> Result<Option<String>, String> {
    let Some(item) = t.get(key) else {
        return Ok(None);
    };
    match item.as_str() {
        Some(s) => Ok(Some(s.to_owned())),
        None => Err(format!("`{key}` 不是字符串")),
    }
}

fn toml_int(t: &toml_edit::Table, key: &str) -> Result<Option<i64>, String> {
    let Some(item) = t.get(key) else {
        return Ok(None);
    };
    match item.as_integer() {
        Some(v) => Ok(Some(v)),
        None => Err(format!("`{key}` 不是整数")),
    }
}

fn toml_bool(t: &toml_edit::Table, key: &str) -> Result<Option<bool>, String> {
    let Some(item) = t.get(key) else {
        return Ok(None);
    };
    match item.as_bool() {
        Some(v) => Ok(Some(v)),
        None => Err(format!("`{key}` 不是布尔")),
    }
}

fn toml_str_array(t: &toml_edit::Table, key: &str) -> Result<Option<Vec<String>>, String> {
    let Some(item) = t.get(key) else {
        return Ok(None);
    };
    let Some(arr) = item.as_array() else {
        return Err(format!("`{key}` 不是数组"));
    };
    let mut out = Vec::with_capacity(arr.len());
    for (i, v) in arr.iter().enumerate() {
        let Some(s) = v.as_str() else {
            return Err(format!("`{key}[{i}]` 不是字符串"));
        };
        out.push(s.to_owned());
    }
    Ok(Some(out))
}

impl ContentPack {
    pub const FORMAT_V1: u32 = 1;

    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// 包内那份 `manifest.toml`（§3.11.1 规定的成员名，`opet pack install` 的第 1 步）→ [`ContentPack`]。
    ///
    /// **为什么手写解析而不是开 `toml_edit` 的 serde 反序列化**：本仓库锁定的 `toml_edit`
    /// **没有开 `serde` feature**（`Cargo.lock` 里它的依赖只有 `indexmap`/`toml_datetime`/
    /// `toml_parser`/`toml_writer`/`winnow`），开它会把 `serde_core` + `serde_spanned` 拉进依赖图
    /// ⇒ D8 的 allowlist 要为每个新 crate 逐条核许可证原文，那是"第 N 次真加依赖"量级的事，
    /// 不该由一个安装器顺手做掉。而本 crate 的 `config.rs` **早就立过同一条口径**：
    /// 写用 `toml_edit`（保 decor），**读自己写**。这里只借它的解析树（`parse` 是默认 feature）。
    ///
    /// ⚠️ 手写解析最容易犯的错有两个，这里各自钉了一条测试：
    /// ① "某个字段忘了读" ⇒ 静默默认值。所以 12 个字段逐个有用例。
    /// ② **"未知的键直接忽略"** ⇒ 红线 1 从"结构上不可能"退化成"没人写就不发生"，
    ///    也就是本项目"假门禁"那一族。所以未知的键**一律拒绝并点名**，
    ///    且与 JSON 侧同一组敌意键（`weight`/`rarity`/`drop_rate`/`pool`）各测一条。
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let doc = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("`manifest.toml` 不是合法 TOML: {e}"))?;
        let root = doc.as_table();
        let bad = |why: String| format!("`manifest.toml`: {why}");

        /// 本版本认识的字段全集 ⇒ 与结构体一一对应。**加字段必须同时加这里**，
        /// 否则新字段会被当成"未知键"拒掉 —— 红得响亮，比静默忽略好。
        const KNOWN: [&str; 12] = [
            "format",
            "id",
            "title",
            "kind",
            "price_cents",
            "currency_code",
            "store",
            "pack_path",
            "signature",
            "release_notes",
            "is_dlc",
            "items",
        ];
        let extra: Vec<&str> = root
            .iter()
            .map(|(k, _)| k)
            .filter(|k| !KNOWN.contains(k))
            .collect();
        if !extra.is_empty() {
            return Err(bad(format!(
                "未知字段 {extra:?} ⇒ 整包拒绝。包清单只许带明码标价的确定性内容，\
                 概率/稀有度/权重这类键不在认识范围内，本版本也不打算认"
            )));
        }

        let format = toml_int(root, "format")?.ok_or_else(|| bad("缺必填字段 `format`".into()))?;
        let format = u32::try_from(format).map_err(|_| {
            bad(format!(
                "`format` = {format} 不是合法的格式版本（要 0 以上的整数）"
            ))
        })?;
        Ok(Self {
            format,
            id: toml_str(root, "id")?.ok_or_else(|| bad("缺必填字段 `id`".into()))?,
            title: toml_str(root, "title")?.ok_or_else(|| bad("缺必填字段 `title`".into()))?,
            kind: toml_str(root, "kind")?.ok_or_else(|| bad("缺必填字段 `kind`".into()))?,
            price_cents: toml_int(root, "price_cents")?,
            currency_code: toml_str(root, "currency_code")?,
            store: toml_str(root, "store")?.ok_or_else(|| bad("缺必填字段 `store`".into()))?,
            pack_path: toml_str(root, "pack_path")?
                .ok_or_else(|| bad("缺必填字段 `pack_path`".into()))?,
            signature: toml_str(root, "signature")?,
            release_notes: toml_str(root, "release_notes")?,
            is_dlc: toml_bool(root, "is_dlc")?.unwrap_or(true),
            items: toml_str_array(root, "items")?
                .ok_or_else(|| bad("缺必填字段 `items`".into()))?,
        })
    }

    /// 结构自检：`kind`/`store` 必须落在 DDL 的 CHECK 里，格式版本必须是 1。
    /// （SQLite 的 CHECK 只在写入时生效，这里是"解析后立刻"的第二道。）
    pub fn validate(&self) -> Result<(), String> {
        if self.format != Self::FORMAT_V1 {
            return Err(format!(
                "包格式版本 {} 不被支持（只认 {}）",
                self.format,
                Self::FORMAT_V1
            ));
        }
        if !matches!(self.kind.as_str(), "pets" | "accessories" | "bundle") {
            return Err(format!("kind = {:?} 不在 CHECK 白名单", self.kind));
        }
        if !matches!(self.store.as_str(), "itch" | "steam" | "mor" | "free") {
            return Err(format!("store = {:?} 不在 CHECK 白名单", self.store));
        }
        if self.store == "free" && self.price_cents.unwrap_or(0) != 0 {
            return Err("store=free 的包不能带价格".into());
        }
        if self.store != "free" && self.price_cents.unwrap_or(0) <= 0 {
            return Err("付费包必须给出正的价格（明码标价，不许'0 元抽奖'这种灰区）".into());
        }
        if self.items.is_empty() {
            return Err("包里一件东西都没有 ⇒ 卖的是什么？".into());
        }
        Ok(())
    }
}

/// 联网权益服务。**v1 唯一实现是 [`NoopLicenseService`]。**
///
/// `sync` 的返回类型刻意是"人类可读的一行"而不是结构化差异：v1 它只会打印
/// "noop: everything free"（§10.2:959），做不出结构来；将来接真渠道时再定形状。
pub trait LicenseService {
    /// 干跑还是真同步。`dry_run` 时**不写库、不发请求**。
    fn sync(&self, conn: &Connection, dry_run: bool) -> Result<String, String>;
}

/// v1 的实现：什么都不做，全部视为已拥有。
pub struct NoopLicenseService;

impl LicenseService for NoopLicenseService {
    fn sync(&self, _conn: &Connection, _dry_run: bool) -> Result<String, String> {
        Ok("noop: everything free".into())
    }
}

// ---- 读写路径 ----

/// 记一条包购买/兑换。**幂等**：同一个 `external_ref` 再来一次只把 `Revoked` 恢复成
/// `Active`，不会攒出第二份权益（重新购买即恢复，§3.4 的退款语义）。
pub fn record_entitlement(
    conn: &Connection,
    pack_id: &str,
    source: &str,
    external_ref: Option<&str>,
    ts: i64,
) -> Result<Entitlement, String> {
    if let Some(existing) = find_by_external_ref(conn, external_ref)? {
        if existing.status != LicenseState::Active {
            conn.execute(
                "UPDATE entitlements SET status = 'active', last_sync_at = ?1 WHERE id = ?2",
                params![ts, existing.id],
            )
            .map_err(|e| e.to_string())?;
            return get(conn, existing.id);
        }
        return Ok(existing);
    }
    conn.execute(
        "INSERT INTO entitlements(pack_id, source, status, external_ref, acquired_at, last_sync_at)
         VALUES (?1, ?2, 'active', ?3, ?4, ?4)",
        params![pack_id, source, external_ref, ts],
    )
    .map_err(|e| format!("写入权益失败（pack_id={pack_id} 在 content_packs 里吗？): {e}"))?;
    let id = conn.last_insert_rowid();
    get(conn, id)
}

/// 退款 ⇒ `Revoked`。**不删任何文件、不改库存**（硬约束 #6：没有 DRM）。
pub fn revoke(conn: &Connection, entitlement_id: i64, ts: i64) -> Result<LicenseState, String> {
    let n = conn
        .execute(
            "UPDATE entitlements SET status = 'revoked', last_sync_at = ?1 WHERE id = ?2",
            params![ts, entitlement_id],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err(format!("没有 id={entitlement_id} 这条权益"));
    }
    Ok(LicenseState::Revoked)
}

pub fn mark_expired(conn: &Connection, entitlement_id: i64, ts: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE entitlements SET status = 'expired', last_sync_at = ?1 WHERE id = ?2",
        params![ts, entitlement_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 这个包当前可用吗（有且只有一条 `active` 就算可用）。
pub fn is_unlocked(conn: &Connection, pack_id: &str) -> Result<bool, String> {
    Ok(conn
        .query_row(
            "SELECT COUNT(*) FROM entitlements WHERE pack_id = ?1 AND status = 'active'",
            params![pack_id],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())?
        > 0)
}

// ---- ㉙ D17 版本判定（抽卡落盘开关的机制位；文案与名单 = 批2） ----

/// 伪包 id：**完整版权益的载体**（D17 拍板 = 账本 entitlement 行）。它不是真的资产包，
/// 不出现在 `packs/`、不进目录对表 ⇒ 只借 `--redeem`/`is_unlocked` 这条现成通道。
pub const FULL_EDITION_PACK: &str = "opet_full";
/// `license_state` 预留表的**首个用户**：版本标记键。
pub const EDITION_KEY: &str = "edition";
/// 唯一会锁落盘的标记值。谁写它（出厂 SQL / 首启写标）= 批2 拍板，本批只建机制。
pub const EDITION_FREE: &str = "free";

/// `opet_full` 当前有效吗（只有 `active` 算数；revoked/expired 回落锁）。
pub fn full_edition_active(conn: &Connection) -> Result<bool, String> {
    is_unlocked(conn, FULL_EDITION_PACK)
}

/// **这台存档禁禁止抽卡落盘？** 判定 = D17 拍板的极性：**fail-open、标记驱动**。
///
/// 只有「显式打了 `edition=free` 标记」**且**「`opet_full` 无 active 权益」才锁 ⇒
/// 现存开发库 / Wine 十轮 / CI 都没有标记 = 全放行、零税（反向的 fail-closed 会把每台
/// 开发机锁红，当场否决）。权益后到（装了完整版）自动解锁，标记不用回改。
///
/// ⚠ 本函数**只回答**，不改任何东西；翻转点在消费侧（`overlay_report::Gacha::connect`
/// 与 `opet pull`），且只有那两处——形状测 `the_dry_run_flip_lives_only_in_ensure_gacha` 钉着。
pub fn pull_persist_locked(conn: &Connection) -> Result<bool, String> {
    if license_state_get(conn, EDITION_KEY)?.as_deref() != Some(EDITION_FREE) {
        return Ok(false);
    }
    Ok(!full_edition_active(conn)?)
}

// ---- ㉚ D17 实现面批2：谁写这枚标记（渠道文件 → 账本，一次性落标） ----

/// 渠道标记文件的名字，放在**台账文件的同目录**（装机版 = NSIS 第 `SecEngine` 段写；
/// 见 `packaging/windows/installer.nsi`）。
///
/// 为什么是**文件**而不是命令：`opet`（opet-cli）为 `x86_64-pc-windows-gnu` 编不过
/// （红在 `wayland-sys`），安装包里没有可执行的 `opet license mark-free` 可 call ⇒
/// 「安装渠道拥有这个事实」这句话在 Windows 上只能落成一枚文件。
///
/// 为什么**不是** `config.toml`：那是用户可编辑的 UI 设置面（封闭键表），把渠道事实放进去
/// = 给用户一把"解锁抽卡落盘"的可见旋钮。
pub const EDITION_FILE: &str = "edition";

/// [`materialize_edition`] 的五种结果（`Refused` 有两形：内容不认 / 读不出来）。
/// **每一档都必须能打成一行人话**（[`Marked::report`]），
/// 而**只有 `Written` 改过库** ⇒ 本函数不打 stderr（判定权在这里、措辞给调用方，
/// 与 `inv_check` 同族），两处挂点（`overlay_report::Gacha::connect` 与 `opet license mark-free`）
/// 因此共用一份说法。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marked {
    /// 没有台账目录 = 内存库（`Store::in_memory()` 的 `path: None`）⇒ **结构上不可能打标**。
    /// 开发机 / Wine 十轮 / CI 全走这一档，所以"零税"不是约定，是类型。
    NoLedgerDir,
    /// 库在盘上，但同目录没有渠道文件 ⇒ 静默不写（自造 `--db`、老存档、用户自己删了那枚）。
    Absent,
    /// 库里已经有 `edition` 键 ⇒ **首写者赢，永不覆盖**。解锁走 `opet_full` 权益行，
    /// 不走"重标"；这一档也是复装/二次调用的形状。
    Already,
    /// 真写了那一行。
    Written,
    /// 渠道文件在场但**不认**：内容不是 `free`，或读不出来。点名拒写（不猜、不覆盖、不静默）。
    /// 携带给人看的短说明（已截断）。
    Refused(String),
}

/// 盘上那枚 [`EDITION_FILE`] 的**只读**读数。与 [`Marked`] 是两个对象：
/// 这一层答"文件说了什么"，那一层答"账本因此变成什么"。
///
/// 抽出来是为了 `opet license status` —— 状态查询**不许写库**，而"认不认这枚文件"的判定
/// （trim、大小写不敏感、只认 `free`）必须和落标那一步**同一把尺**，否则 `status` 报
/// `在(free)` 而启动时拒写，两条路各说各话。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Channel {
    Absent,
    Free,
    /// 在场但不是 `free`。携带截断后的内容。
    Unrecognized(String),
    /// 在场但读不出来（权限、目录被换成了文件、是二进制）。携带 `io::Error` 原文。
    Unreadable(String),
}

/// 只读那枚渠道文件。**不碰数据库、不写任何盘**。
pub fn read_channel_file(dir: &std::path::Path) -> Channel {
    let text = match std::fs::read_to_string(dir.join(EDITION_FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Channel::Absent,
        Err(e) => return Channel::Unreadable(e.to_string()),
    };
    let value = text.trim();
    if value.eq_ignore_ascii_case(EDITION_FREE) {
        Channel::Free
    } else {
        Channel::Unrecognized(truncate(value))
    }
}

impl Marked {
    /// 该出声吗：`Written` / `Refused` 出声，其余三档静默（静默的那三档是装机日常）。
    pub fn speaks(&self) -> bool {
        matches!(self, Self::Written | Self::Refused(_))
    }

    /// 一行证人（不带换行；调用方自己 `eprintln!` 并加前缀）。
    pub fn report(&self) -> String {
        match self {
            Self::NoLedgerDir => "内存库没有台账目录 ⇒ 版本标记不落（结构上不可能打标）".into(),
            Self::Absent => {
                format!("没有渠道文件 {EDITION_FILE} ⇒ 版本标记不落（开发态/自造 --db）")
            }
            Self::Already => format!("{EDITION_KEY} 已在账上 ⇒ 首写者赢，不改写"),
            Self::Written => format!(
                "渠道文件 {EDITION_FILE} ⇒ 账本记 {EDITION_KEY}={EDITION_FREE}（抽卡不落盘，D17）"
            ),
            Self::Refused(why) => {
                format!("渠道文件 {EDITION_FILE} 不认（{why}）⇒ 拒写，按现有账本判定")
            }
        }
    }
}

/// 把渠道文件**一次性**落进账本：读同目录那枚 `edition`，是 `free` 且库里还没标记 ⇒ 写
/// `license_state.edition = free`。判定只看盘上事实，**不看墙钟**（`clock.rs` 是全项目
/// 唯一读墙钟的地方，这条不参与）。
///
/// 为什么需要它：㉙ 建的是"标记驱动 + fail-open"的锁，而标记**没有任何写入方** ⇒ 锁永远
/// 不成立。本函数就是那个写入方；它必须在**读判定之前**跑（`Gacha::connect` 里
/// `pull_persist_locked` 之前），否则装机首启不锁 = 抽卡已经落盘了才想起打标。
///
/// 为什么是**一次性**（首写者赢）：这枚标记的语义是"这个库是哪个渠道发出来的"，
/// 而那是安装期事实。允许后写者覆盖 = 用户（或第二个包）能改自己的渠道，
/// 于是"免费档不落盘"变成一句可以擦掉的话。
///
/// `ledger_dir` 传 `None` = 内存库；传 `Some(dir)` = 台账文件所在目录。
pub fn materialize_edition(
    conn: &Connection,
    ledger_dir: Option<&std::path::Path>,
) -> Result<Marked, String> {
    let Some(dir) = ledger_dir else {
        return Ok(Marked::NoLedgerDir);
    };
    // 库里已经有标记 ⇒ 先看账再看盘：复装、二次调用、用户自己删了那枚文件，全都静默且不改写。
    if license_state_get(conn, EDITION_KEY)?.is_some() {
        return Ok(Marked::Already);
    }
    match read_channel_file(dir) {
        Channel::Absent => Ok(Marked::Absent),
        Channel::Free => {
            license_state_set(conn, EDITION_KEY, EDITION_FREE)?;
            Ok(Marked::Written)
        }
        Channel::Unrecognized(v) => Ok(Marked::Refused(format!(
            "内容是 {v:?}，只认 {EDITION_FREE:?}"
        ))),
        Channel::Unreadable(e) => Ok(Marked::Refused(format!("读不出来: {e}"))),
    }
}

/// 给人看的字段值不许无限长（一枚 4 MB 的 `edition` 文件会把日志糊满）。
fn truncate(s: &str) -> String {
    const KEEP: usize = 24;
    let cut: String = s.chars().take(KEEP).collect();
    if s.chars().count() > KEEP {
        format!("{cut}…")
    } else {
        cut
    }
}

pub fn list(conn: &Connection) -> Result<Vec<Entitlement>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, pack_id, source, status, external_ref, acquired_at
             FROM entitlements ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    rows.map(|t| {
        let t = t.map_err(|e| e.to_string())?;
        let status = LicenseState::parse(&t.3)
            .ok_or_else(|| format!("entitlements.status = {:?} 不在 CHECK 白名单", t.3))?;
        Ok(Entitlement {
            id: t.0,
            pack_id: t.1,
            source: t.2,
            status,
            external_ref: t.4,
            acquired_at: t.5,
        })
    })
    .collect()
}

fn get(conn: &Connection, id: i64) -> Result<Entitlement, String> {
    let row = conn
        .query_row(
            "SELECT pack_id, source, status, external_ref, acquired_at FROM entitlements WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(Entitlement {
        id,
        pack_id: row.0,
        source: row.1,
        status: LicenseState::parse(&row.2).ok_or_else(|| format!("非法 status {:?}", row.2))?,
        external_ref: row.3,
        acquired_at: row.4,
    })
}

fn find_by_external_ref(
    conn: &Connection,
    reference: Option<&str>,
) -> Result<Option<Entitlement>, String> {
    let Some(reference) = reference else {
        return Ok(None);
    };
    let found = conn
        .query_row(
            "SELECT id FROM entitlements WHERE external_ref = ?1 ORDER BY id LIMIT 1",
            params![reference],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match found {
        Some(id) => Ok(Some(get(conn, id)?)),
        None => Ok(None),
    }
}

/// `license_state` 的读写（M7 才会用到：`mor_endpoint`、缓存签名、离线宽限期）。
pub fn license_state_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO license_state(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn license_state_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    // `.flatten()`：`license_state.value` 是可空列，但本模块的写入路径从不写 NULL，
    // 所以"行不存在"与"值是 NULL"在这里合并成 None —— 调用方只关心"有没有值"。
    Ok(conn
        .query_row(
            "SELECT value FROM license_state WHERE key = ?1",
            params![key],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .flatten())
}

/// 删一枚 `license_state` 键（㊿ 起：`--license-unwatch` 关那扇窗用）。
/// 返回是否真删掉了一行（键本来不在场 = `false`，**不是**错——unwatch 一个没 watch 的档
/// 是幂等动作，播报形状由调用方决定）。
pub fn license_state_del(conn: &Connection, key: &str) -> Result<bool, String> {
    let n = conn
        .execute("DELETE FROM license_state WHERE key = ?1", params![key])
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// 把 [`ContentPack`] 写进 `content_packs`（`items` 不落这张表，它属于包的资产清单）。
pub fn register_pack(conn: &Connection, pack: &ContentPack) -> Result<(), String> {
    pack.validate()?;
    conn.execute(
        "INSERT INTO content_packs(id, title, kind, price_cents, currency_code, store, pack_path, signature, release_notes, is_dlc)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, price_cents = excluded.price_cents,
           pack_path = excluded.pack_path, signature = excluded.signature,
           release_notes = excluded.release_notes, is_dlc = excluded.is_dlc",
        params![
            pack.id,
            pack.title,
            pack.kind,
            pack.price_cents,
            pack.currency_code,
            pack.store,
            pack.pack_path,
            pack.signature,
            pack.release_notes,
            pack.is_dlc as i64
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate::migrate;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c.execute(
            "INSERT INTO content_packs(id, title, kind, store, pack_path) VALUES ('cat_series_01','猫咪系列','pets','itch','packs/cat_series_01.petpack')",
            [],
        )
        .unwrap();
        c
    }

    /// ㉙ D17 真值表：**fail-open、标记驱动**，五态各一条——
    /// ① 无标记（开发库/Wine/CI 的形状 = 零税的那半）；② 显式 free 无权益（锁）；
    /// ③ **别包权益 ≠ 完整版**（starter 不受染 = 防"随便一行权益就解锁"）；
    /// ④ free + active `opet_full` ⇒ 解锁（权益后到自动生效，标记不回改）；
    /// ⑤ 退款 revoked ⇒ 回落再锁；⑥ 标记非 free 值（"paid"）不触发锁。
    #[test]
    fn d17_pull_persist_locked_truth_table() {
        let c = db();
        c.execute(
            "INSERT INTO content_packs(id, title, kind, store, pack_path) VALUES
             ('opet_full','完整版','pets','free','license/opet_full'),
             ('starter_01','入门包','pets','itch','packs/starter_01.petpack')",
            [],
        )
        .unwrap();
        assert!(
            !pull_persist_locked(&c).unwrap(),
            "无标记必须放行 = fail-open 极性"
        );
        license_state_set(&c, EDITION_KEY, EDITION_FREE).unwrap();
        assert!(pull_persist_locked(&c).unwrap(), "free 且无 opet_full ⇒ 锁");
        record_entitlement(&c, "starter_01", "free", None, 1).unwrap();
        assert!(
            pull_persist_locked(&c).unwrap(),
            "别包权益解不开完整版 ⇒ 解锁源必须点名 opet_full"
        );
        let e =
            record_entitlement(&c, FULL_EDITION_PACK, "redeem:code", Some("d17-e2e-1"), 2).unwrap();
        assert!(
            !pull_persist_locked(&c).unwrap(),
            "权益到货即解锁，标记一个字不用动"
        );
        revoke(&c, e.id, 3).unwrap();
        assert!(
            pull_persist_locked(&c).unwrap(),
            "退款 revoked 必须回落再锁"
        );
        license_state_set(&c, EDITION_KEY, "paid").unwrap();
        assert!(
            !pull_persist_locked(&c).unwrap(),
            "只有 EDITION_FREE 这一个值触发锁"
        );
    }

    fn pack_json(extra: &str) -> String {
        format!(
            r#"{{"format":1,"id":"cat_series_01","title":"猫咪系列","kind":"pets",
                "price_cents":990,"currency_code":"USD","store":"itch",
                "pack_path":"packs/cat_series_01.petpack","is_dlc":true,
                "items":["cat_shiro","cap_blue"]{extra}}}"#
        )
    }

    /// 一份**十二个键写全**的 `manifest.toml`（§3.11.1 规定的包内成员名）。
    /// 逐行一个键，是为了让下面"删掉某个键"和"把某个键写成别的类型"两组测试能改写它。
    const FULL_TOML: &str = r#"format = 1
id = "cat_series_01"
title = "猫咪系列"
kind = "pets"
price_cents = 990
currency_code = "USD"
store = "itch"
pack_path = "packs/cat_series_01.petpack"
signature = "minisign:r2x9"
release_notes = "第一版"
is_dlc = true
items = ["cat_shiro", "cap_blue"]
"#;

    /// 删掉这些键所在的行（= "打包的人忘了写"）。
    fn without(text: &str, keys: &[&str]) -> String {
        text.lines()
            .filter(|l| !keys.iter().any(|k| l.starts_with(&format!("{k} ="))))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 把某键那一行换成 `line`（不存在就追加 ⇒ 同一只助手也用来注入未知键）。
    fn set(text: &str, line: &str) -> String {
        let key = line.split(" = ").next().expect("测试自己写的行要有 ` = `");
        format!("{}\n{line}\n", without(text, &[key]))
    }

    #[test]
    fn a_pack_with_weights_does_not_parse() {
        // 红线 1 的结构层：付费包携带概率权重 ⇒ 解析期失败，不是"解析后忽略"。
        for bad in [
            r#","weight":{"SSR":0.02}"#,
            r#","rarity":"SSR""#,
            r#","drop_rate":0.5"#,
            r#","pool":"ssr_only""#,
        ] {
            let err = ContentPack::from_json(&pack_json(bad)).err();
            assert!(err.is_some(), "带 {bad} 的包 JSON 本该被拒绝");
        }
        assert!(
            ContentPack::from_json(&pack_json("")).is_ok(),
            "正常包不该被拒"
        );
    }

    #[test]
    fn from_toml_reads_every_one_of_the_twelve_fields() {
        // 手写解析的第一号失效模式 = "忘了一个字段" ⇒ 它静默变成默认值，测试全绿而包里丢了东西。
        // 所以这份断言写的是**整个结构体字面量**：漏读任何一个字段，这一条就红。
        let p = ContentPack::from_toml(FULL_TOML).unwrap();
        assert_eq!(
            p,
            ContentPack {
                format: 1,
                id: "cat_series_01".into(),
                title: "猫咪系列".into(),
                kind: "pets".into(),
                price_cents: Some(990),
                currency_code: Some("USD".into()),
                store: "itch".into(),
                pack_path: "packs/cat_series_01.petpack".into(),
                signature: Some("minisign:r2x9".into()),
                release_notes: Some("第一版".into()),
                is_dlc: true,
                items: vec!["cat_shiro".into(), "cap_blue".into()],
            }
        );
        assert_eq!(p.validate(), Ok(()), "这份清单应当是合法包");
    }

    #[test]
    fn from_toml_names_whichever_required_field_is_missing() {
        for key in [
            "format",
            "id",
            "title",
            "kind",
            "store",
            "pack_path",
            "items",
        ] {
            let text = without(FULL_TOML, &[key]);
            assert!(
                !text.contains(&format!("{key} =")),
                "测试自己的删行没删掉 {key}"
            );
            let err = ContentPack::from_toml(&text).unwrap_err();
            assert!(
                err.contains(&format!("缺必填字段 `{key}`")),
                "缺 {key} 时报的错没点名它：{err}"
            );
        }
    }

    #[test]
    fn from_toml_treats_absent_optionals_as_none_and_is_dlc_as_default_true() {
        let slim = without(FULL_TOML, &["signature", "release_notes", "is_dlc"]);
        let p = ContentPack::from_toml(&slim).unwrap();
        assert_eq!(p.signature, None);
        assert_eq!(p.release_notes, None);
        assert!(
            p.is_dlc,
            "不写 is_dlc = 独立商品（与 JSON 侧 default_true 同源）"
        );
        // price_cents / currency_code 缺省 = 免费包的形状，但 store 必须跟着改成 free 才合法。
        let free = without(FULL_TOML, &["price_cents", "currency_code"])
            .replace("store = \"itch\"", "store = \"free\"");
        let p = ContentPack::from_toml(&free).unwrap();
        assert_eq!(p.price_cents, None);
        assert_eq!(p.validate(), Ok(()));
    }

    #[test]
    fn from_toml_rejects_a_wrongly_typed_field_instead_of_ignoring_it() {
        // "写成字符串就当没写"正是"少写一个 price_cents ⇒ 白拿"那条灰区，逐键验。
        for (line, msg) in [
            ("price_cents = \"990\"", "不是整数"),
            ("is_dlc = \"yes\"", "不是布尔"),
            ("items = \"cat_shiro\"", "不是数组"),
            ("items = [1, 2]", "[0]` 不是字符串"),
            ("title = 3", "不是字符串"),
            ("format = \"one\"", "不是整数"),
            ("format = 4294967296", "不是合法的格式版本"),
        ] {
            let text = set(FULL_TOML, line);
            let err = ContentPack::from_toml(&text).unwrap_err();
            assert!(err.contains(msg), "`{line}` 本该报「{msg}」，实报：{err}");
        }
    }

    #[test]
    fn from_toml_rejects_probability_bearing_keys_by_name() {
        // JSON 侧 `a_pack_with_weights_does_not_parse` 的 TOML 同胞。未知键**忽略**就是假门禁：
        // 红线从"结构上不可能"退化成"没人写就不发生"。
        for (key, line) in [
            ("weight", "weight = 0.02"),
            ("rarity", "rarity = \"SSR\""),
            ("drop_rate", "drop_rate = 0.5"),
            ("pool", "pool = \"ssr_only\""),
            ("formatx", "formatx = 1"), // 拼错的已知键也一样拒 —— 不猜意图
        ] {
            let text = format!("{FULL_TOML}{line}\n");
            let err = ContentPack::from_toml(&text).unwrap_err();
            assert!(
                err.contains("未知字段") && err.contains(key),
                "带 `{key}` 的包本该被点名拒绝，实报：{err}"
            );
        }
        assert!(ContentPack::from_toml(FULL_TOML).is_ok(), "正常包不该被拒");
    }

    #[test]
    fn from_toml_passes_the_same_validate_as_json() {
        // 两个读入口必须共用第二道自检，否则换 manifest 格式就等于换掉了红线。
        let p =
            ContentPack::from_toml(&FULL_TOML.replace("store = \"itch\"", "store = \"casino\""))
                .unwrap();
        assert!(p.validate().unwrap_err().contains("store"));
    }

    #[test]
    fn validate_catches_store_price_contradictions() {
        let mut p = ContentPack::from_json(&pack_json("")).unwrap();
        assert_eq!(p.validate(), Ok(()));
        p.store = "free".into();
        assert!(p.validate().unwrap_err().contains("free"));
        p.store = "itch".into();
        p.price_cents = Some(0);
        assert!(p.validate().unwrap_err().contains("正的价格"));
        // 逐条查 ⇒ 每步只留一个错，否则前一个错会先返回，后面的断言其实是空过。
        p.price_cents = Some(990);
        assert_eq!(p.validate(), Ok(()), "修回价格后应重新合法");
        p.items.clear();
        assert!(p.validate().unwrap_err().contains("一件东西都没有"));
    }

    #[test]
    fn refund_revokes_without_deleting_and_repurchase_restores() {
        let c = db();
        let e = record_entitlement(
            &c,
            "cat_series_01",
            "purchase:itch#A1",
            Some("itch#A1"),
            100,
        )
        .unwrap();
        assert_eq!(e.status, LicenseState::Active);
        assert!(is_unlocked(&c, "cat_series_01").unwrap());

        revoke(&c, e.id, 200).unwrap();
        assert_eq!(get(&c, e.id).unwrap().status, LicenseState::Revoked);
        assert!(!is_unlocked(&c, "cat_series_01").unwrap());

        // 重新购买：同一个订单引用 ⇒ 恢复 active，且**不新增第二行**
        let again = record_entitlement(
            &c,
            "cat_series_01",
            "purchase:itch#A1",
            Some("itch#A1"),
            300,
        )
        .unwrap();
        assert_eq!(again.id, e.id, "重新购买不该攒出第二条权益");
        assert_eq!(again.status, LicenseState::Active);
        assert!(is_unlocked(&c, "cat_series_01").unwrap());
        assert_eq!(list(&c).unwrap().len(), 1);
    }

    #[test]
    fn revoked_is_not_the_same_as_expired() {
        // 撤销与过期在语义上不是一回事：过期可以靠续订恢复，撤销是交易被收回。
        let c = db();
        let e = record_entitlement(&c, "cat_series_01", "redeem:code", None, 100).unwrap();
        mark_expired(&c, e.id, 150).unwrap();
        assert_eq!(get(&c, e.id).unwrap().status, LicenseState::Expired);
        assert!(!is_unlocked(&c, "cat_series_01").unwrap());
    }

    #[test]
    fn free_packs_still_get_an_entitlement_row() {
        // 免费包也要走同一条路径，否则"有没有权益"在两类包上语义不同，M7 一定要踩。
        let c = db();
        record_entitlement(&c, "cat_series_01", "free", None, 1).unwrap();
        record_entitlement(&c, "cat_series_01", "free", None, 2).unwrap();
        assert_eq!(list(&c).unwrap().len(), 2, "无订单号的免费包每次都记一行");
        assert!(is_unlocked(&c, "cat_series_01").unwrap());
    }

    #[test]
    fn noop_service_says_everything_free_and_writes_nothing() {
        let c = db();
        let before = list(&c).unwrap().len();
        let msg = NoopLicenseService.sync(&c, true).unwrap();
        assert_eq!(msg, "noop: everything free");
        assert_eq!(list(&c).unwrap().len(), before);
    }

    #[test]
    fn license_state_round_trips_and_allows_null_value() {
        let c = db();
        assert_eq!(license_state_get(&c, "mor_endpoint").unwrap(), None);
        license_state_set(&c, "mor_endpoint", "https://example.invalid").unwrap();
        assert_eq!(
            license_state_get(&c, "mor_endpoint").unwrap().as_deref(),
            Some("https://example.invalid")
        );
        license_state_set(&c, "mor_endpoint", "").unwrap();
        assert_eq!(
            license_state_get(&c, "mor_endpoint").unwrap().as_deref(),
            Some("")
        );
    }

    #[test]
    fn register_pack_rejects_a_bad_kind_before_the_database_does() {
        let c = db();
        let mut p = ContentPack::from_json(&pack_json("")).unwrap();
        p.kind = "surprise_box".into();
        assert!(
            register_pack(&c, &p).is_err(),
            "CHECK 之外的 kind 不该写进去"
        );
        p.kind = "bundle".into();
        assert_eq!(register_pack(&c, &p), Ok(()));
    }

    #[test]
    fn state_strings_match_the_ddl_check() {
        // DDL 的 CHECK 三值与枚举必须一字不差，否则写入永远成功、读取永远失败。
        for s in LicenseState::ALL {
            assert!(matches!(s.as_str(), "active" | "revoked" | "expired"));
            assert_eq!(LicenseState::parse(s.as_str()), Some(s));
        }
        let c = db();
        let e = record_entitlement(&c, "cat_series_01", "free", Some("x"), 1).unwrap();
        assert!(
            c.query_row(
                "SELECT 1 FROM entitlements WHERE id = ?1 AND status = ?2",
                params![e.id, e.status.as_str()],
                |_| Ok(()),
            )
            .is_ok()
        );
    }

    // ---- ㉚ 渠道文件 → 账本一次性落标 --------------------------------------

    #[test]
    fn the_channel_marks_the_ledger_once_and_never_again() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = crate::Store::open(&dir.path().join("opet.db")).unwrap();
        // ① 库在盘上但没有渠道文件 = 开发机/自造 --db 的形状：静默、不锁。
        assert_eq!(s.materialize_edition().unwrap(), Marked::Absent);
        assert!(
            !s.materialize_edition().unwrap().speaks(),
            "Absent 不许出声"
        );
        assert!(!s.pull_persist_locked().unwrap());

        // ② 装机形状：同目录一枚 `free`（NSIS 写的是带换行的）⇒ 落标 + 锁成立。
        std::fs::write(dir.path().join(EDITION_FILE), "free\n").unwrap();
        let marked = s.materialize_edition().unwrap();
        assert_eq!(marked, Marked::Written);
        assert!(marked.speaks(), "写了就必须有一条证人");
        assert!(s.pull_persist_locked().unwrap(), "落标之后必须锁");

        // ③ 二次调用（复装、重启宠物）：静默，且**不重写**。
        assert_eq!(s.materialize_edition().unwrap(), Marked::Already);
        assert!(
            !s.materialize_edition().unwrap().speaks(),
            "Already 不许每轮都喊"
        );

        // ④ 首写者赢：标记已在账上之后，渠道文件被换成别的值也不许改写、不许翻锁。
        std::fs::write(dir.path().join(EDITION_FILE), "full").unwrap();
        assert_eq!(s.materialize_edition().unwrap(), Marked::Already);
        assert_eq!(
            license_state_get(s.conn(), EDITION_KEY).unwrap().as_deref(),
            Some(EDITION_FREE),
            "渠道文件后来写什么都不能改这枚标记"
        );
        assert!(s.pull_persist_locked().unwrap());
    }

    #[test]
    fn an_unrecognized_channel_file_is_named_and_writes_nothing() {
        // 「内容非 free ⇒ 点名拒写」那一档。拒写必须**留下名字**：一枚写着 `full` 的文件
        // 静默生效（锁上）或静默忽略（不锁）都是把渠道事实交给运气。
        let dir = tempfile::TempDir::new().unwrap();
        let s = crate::Store::open(&dir.path().join("opet.db")).unwrap();
        std::fs::write(dir.path().join(EDITION_FILE), "full").unwrap();
        let marked = s.materialize_edition().unwrap();
        assert!(
            matches!(marked, Marked::Refused(ref w) if w.contains("full")),
            "该点名拒写: {marked:?}"
        );
        assert!(marked.speaks());
        assert_eq!(license_state_get(s.conn(), EDITION_KEY).unwrap(), None);
        assert!(
            !s.pull_persist_locked().unwrap(),
            "拒写之后一切照旧（没标记 = 不锁）"
        );

        // 空文件 / 纯空白：同样拒（一枚被截断的文件不该等于"没标记"）。
        std::fs::write(dir.path().join(EDITION_FILE), "").unwrap();
        assert!(matches!(
            s.materialize_edition().unwrap(),
            Marked::Refused(_)
        ));
        assert_eq!(license_state_get(s.conn(), EDITION_KEY).unwrap(), None);

        // 大小写与空白是宽容的（装机脚本写 `FREE` 不该变成一条产品故障）。
        std::fs::write(dir.path().join(EDITION_FILE), "  FREE \r\n").unwrap();
        assert_eq!(s.materialize_edition().unwrap(), Marked::Written);
    }

    #[test]
    fn in_memory_store_never_materializes() {
        // 零税的那一半：`in_memory()` 的 `path = None` ⇒ 结构上没有目录可看，
        // 开发机 / Wine 十轮 / CI 无论盘上有没有一枚叫 `edition` 的文件都不会被打标。
        let s = crate::Store::in_memory().unwrap();
        assert_eq!(s.materialize_edition().unwrap(), Marked::NoLedgerDir);
        assert!(!s.materialize_edition().unwrap().speaks());
        assert!(!s.pull_persist_locked().unwrap());
        assert_eq!(license_state_get(s.conn(), EDITION_KEY).unwrap(), None);
    }

    #[test]
    fn a_copied_ledger_keeps_the_lock_without_the_channel_file() {
        // 权威只有账本：拷走的 `opet.db` 自带锁，而删掉渠道文件解不开它。
        // （反过来说明这枚文件不是 DRM —— 硬约束 #6：解锁判定只是君子锁。）
        let src = tempfile::TempDir::new().unwrap();
        std::fs::write(src.path().join(EDITION_FILE), EDITION_FREE).unwrap();
        {
            let s = crate::Store::open(&src.path().join("opet.db")).unwrap();
            assert_eq!(s.materialize_edition().unwrap(), Marked::Written);
        }
        let dst = tempfile::TempDir::new().unwrap();
        std::fs::copy(src.path().join("opet.db"), dst.path().join("opet.db")).unwrap();
        let s = crate::Store::open(&dst.path().join("opet.db")).unwrap();
        assert!(
            !dst.path().join(EDITION_FILE).exists(),
            "本测例的前提就是新目录没有渠道文件"
        );
        assert_eq!(s.materialize_edition().unwrap(), Marked::Already);
        assert!(
            s.pull_persist_locked().unwrap(),
            "拷走的账本必须把锁一起带走（判定只读 DB）"
        );
    }

    /// ㉚ S3：`opet license status` 只许**读**，而它读的必须正是落标用的那把尺。
    /// 两边分开证：**判形逐档对齐**（否则 status 说 `在(free)` 而启动时拒写 = 两条路各说各话），
    /// 以及**status 那条路一个字都不写**（否则"查一下版本"能把免费档账本改脏）。
    #[test]
    fn the_read_only_ruler_agrees_with_the_writer_shape_for_shape() {
        let cases: [(Option<&str>, &str); 4] = [
            (None, "absent"),
            (Some("free\n"), "free"),
            (Some("full"), "other"),
            (Some("   "), "blank"),
        ];
        for (body, tag) in cases {
            let dir = tempfile::TempDir::new().unwrap();
            if let Some(text) = body {
                std::fs::write(dir.path().join(EDITION_FILE), text).unwrap();
            }
            let s = crate::Store::open(&dir.path().join("opet.db")).unwrap();
            let seen = read_channel_file(dir.path());
            let marked = s.materialize_edition().unwrap();
            match (&seen, &marked) {
                (Channel::Absent, Marked::Absent)
                | (Channel::Free, Marked::Written)
                | (Channel::Unrecognized(_), Marked::Refused(_)) => {}
                (a, b) => panic!("{tag}: 只读尺 {a:?} 与落标结果 {b:?} 不同形"),
            }
            if !matches!(marked, Marked::Written) {
                assert_eq!(
                    license_state_get(s.conn(), EDITION_KEY).unwrap(),
                    None,
                    "{tag}: 只读那一步不该已经把标记写进账本"
                );
            }
        }
        // 读不出来（同名目录挡着）也要两形一致，且不许 panic。
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join(EDITION_FILE)).unwrap();
        assert!(matches!(
            read_channel_file(dir.path()),
            Channel::Unreadable(_)
        ));
        let s = crate::Store::open(&dir.path().join("opet.db")).unwrap();
        assert!(
            matches!(s.materialize_edition().unwrap(), Marked::Refused(_)),
            "目录挡住同名文件 = 渠道事实读不出，必须点名而不是当成'没有'"
        );
    }
}

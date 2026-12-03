//! 抽取目录（banner 里有什么、同档内谁更常见）。
//!
//! **每档内权重必须公示**：§3.6 的概率表只到稀有度，但"抽到 SSR 之后是哪一只"同样是随机数，
//! 所以 [`Catalog`] 里的 `weight` 属于披露范围，`opet catalog rates` 会连同稀有度一起打出来。
//!
//! 一处与设计书的偏离（已回写 §3.4）：ER 图 :394 画了 `GACHA_BANNERS ||--o{ GACHA_POOL`，
//! 但 DDL 里没有 `gacha_pool` 表。v1 只有一个 banner = 整份目录，权重放在目录 JSON 里；
//! M8 真做多 banner（限时池、子集池）时再建表引用 item id。

use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;

use super::rarity::Rarity;

/// 目录格式版本位（D4：Petdex 导入推迟到 v1.1，但版本位现在就留）。
pub const CATALOG_FORMAT_V1: u32 = 1;

/// `inventory.kind` 的取值（§3.4:423）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
pub enum ItemKind {
    #[serde(rename = "pet")]
    Pet,
    #[serde(rename = "accessory")]
    Accessory,
}

impl ItemKind {
    pub const ALL: [Self; 2] = [Self::Pet, Self::Accessory];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pet => "pet",
            Self::Accessory => "accessory",
        }
    }

    /// 反查 `inventory.kind` / `gacha_pull.item_kind` 的 CHECK 值。
    /// 未知值返回 `None` 而不是兜底成 `Pet`：库里出现没见过的 kind 说明有人手改过行，
    /// 静默兜底会让审计链的下一环算错摘要。
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

impl fmt::Display for ItemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `accessories.slot` 的取值（§3.4 的 CHECK 六值；v1 只有前五值，`feet` 是 v2 加的）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Head,
    Face,
    Neck,
    Back,
    Hand,
    Feet,
}

impl Slot {
    /// 顺序 = 历史顺序，`feet` 追加在最后：换装页的"换一件"循环按这个下标走，
    /// 插在中间会把已签收配件的循环序改掉。
    pub const ALL: [Self; 6] = [
        Self::Head,
        Self::Face,
        Self::Neck,
        Self::Back,
        Self::Hand,
        Self::Feet,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Face => "face",
            Self::Neck => "neck",
            Self::Back => "back",
            Self::Hand => "hand",
            Self::Feet => "feet",
        }
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogItem {
    pub id: String,
    /// 规范显示名 = 中文。库里落的、审计认的都是它；译名只是渲染期视图（见 [`Self::name_for`]）。
    pub name: String,
    /// 按 locale 的显示名，全部可选：缺译回退 `name`，未知语言码同样回退 ⇒ 显示永不留白。
    /// 三枚显式字段（而非 map）是故意的 —— `deny_unknown_fields` 能抓到拼错的语言字段名，
    /// map 的错键只会静默消失。
    #[serde(default)]
    pub name_en: Option<String>,
    #[serde(default)]
    pub name_ja: Option<String>,
    #[serde(default)]
    pub name_ko: Option<String>,
    pub kind: ItemKind,
    pub rarity: Rarity,
    /// 同档内相对权重，必须 > 0。等权就全填 1000。
    /// ⚠️ 池外件（[`CatalogItem::in_pool`] = false）的这一枚是**惰性字段**：
    /// 它不进任何求和、不进公示，只保留"将来回到池里时的相对常见度"。
    pub weight: u32,
    /// **是否在抽卡池内**（D17 实现面批2 = DESIGN §6.1.26 ㉚）。缺省 `true` ⇒
    /// 目录 JSON 不写这个字段就等于"池内件"，现有 30 件因此一字不改。
    ///
    /// `false` 的语义只有一件事：**抽样永远选不到它**。目录仍然认识它 ——
    /// 收藏册、物品名四语、审计重放、`catalog validate` 全都照旧看得见他，
    /// 所以「付费件退出池」不需要把件从目录里删掉（删了就等于册上凭空少一格）。
    ///
    /// 这条同时是 §3.11.5 那条包门禁**能放行付费包**的唯一根据：包禁的是"携带池内件"，
    /// 而池内/池外由这里判，不由"件存不存在"判。判定只许走 [`Catalog::is_pool_item`]。
    #[serde(default = "in_pool_default")]
    pub in_pool: bool,
    /// 配件必须有挂点；宠物必须没有（与 DDL 的 `slot CHECK` 同一条约束）。
    #[serde(default)]
    pub slot: Option<Slot>,
    /// 资产路径。v1 只有 `cat_shiro` 真烘出来了，所以缺文件是常态：
    /// 结构校验不管它，存在性检查归 CLI（`catalog validate --strict-assets`）。
    #[serde(default)]
    pub manifest_path: Option<String>,
}

impl CatalogItem {
    /// **物品名的唯一出口**（"一处写"纪律，同两家 dress 门禁盯 `self.wear(` 的理由）：
    /// 报表层任何一块面要上屏物品名，只能经这里取，不许再摸 `item.name`。
    /// `lang_code` = `overlay_common::ui::l10n::Lang::code()` 的那四个值；
    /// 缺译 / `"zh"` / 未知码 ⇒ 回退中文 `name`（必填字段 ⇒ 返回值永不为空）。
    /// petcore 不依赖 overlay-common，所以这里吃字符串而不是 `Lang`。
    pub fn name_for(&self, lang_code: &str) -> &str {
        let translated = match lang_code {
            "en" => self.name_en.as_deref(),
            "ja" => self.name_ja.as_deref(),
            "ko" => self.name_ko.as_deref(),
            _ => None,
        };
        translated.unwrap_or(&self.name)
    }
}

/// [`CatalogItem::in_pool`] 的缺省值：**在池里**。
///
/// 这个方向是刻意的。反向缺省（缺省 = 池外）会让"漏写字段"表现为**抽不到**，
/// 而抽不到在屏上没有任何症状（玩家只会觉得手感不对，报表与日志全绿）；
/// 现在的缺省下，漏写最坏是"该卖的件还能抽到"，那是 `pack install` 当场能红的形状。
fn in_pool_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub format: u32,
    pub id: String,
    pub banner_id: String,
    pub items: Vec<CatalogItem>,
}

impl Catalog {
    pub fn from_json(text: &str) -> Result<Self, CatalogError> {
        serde_json::from_str(text).map_err(|e| CatalogError::Json(e.to_string()))
    }

    /// §6.1 交付项里的"10 只宠物 20 件配件"默认目录。
    pub const DEFAULT_JSON: &'static str = include_str!("../../assets/gacha/cat_series_01.json");

    pub fn default_v1() -> Result<Self, CatalogError> {
        let c = Self::from_json(Self::DEFAULT_JSON)?;
        c.validate()?;
        Ok(c)
    }

    /// 某档的**全部**目录件（含池外件）。屏上面（收藏册、卡片、报表）用它 ——
    /// 付费件退出池不等于从册上消失，恰恰相反，"你还没有它"正是要看得见的那一格。
    pub fn items_of(&self, rarity: Rarity) -> impl Iterator<Item = &CatalogItem> {
        self.items.iter().filter(move |i| i.rarity == rarity)
    }

    /// 某档的**池内**件。顺序 = `items` 里的出现顺序（band 边界是审计契约，
    /// 所以这里只许 `filter`，不许排序或分组）。抽样与公示只用它。
    pub fn pool_items_of(&self, rarity: Rarity) -> impl Iterator<Item = &CatalogItem> {
        self.items_of(rarity).filter(|i| i.in_pool)
    }

    /// 全目录的池内件。
    pub fn pool_items(&self) -> impl Iterator<Item = &CatalogItem> {
        self.items.iter().filter(|i| i.in_pool)
    }

    /// **"这件在不在随机池里"的唯一判定口**（㉚）。
    ///
    /// 这条判断有三个下游，而它们必须同判：抽样（抽不到 ⇒ 公示不含它）、
    /// `.petpack` 的门禁（池内件不许出现在付费包里，§3.11.5）、
    /// 碎片自选（池外 SSR 不许白拿）。各写一遍 `find(id).is_some()`
    /// = 三个可撒谎源；㉙ 之前确实就是这么长的（`pack.rs` 与 `store.rs` 各一张嘴）。
    pub fn is_pool_item(&self, id: &str) -> bool {
        self.find(id).is_some_and(|i| i.in_pool)
    }

    /// 池内件总数。任何测例都不许再写目录件数那个字面量（30）——
    /// 名单是数据，翻转是下一批，而写死的数会在翻转日悄悄变红或更坏：悄悄变绿。
    pub fn pool_count(&self) -> usize {
        self.pool_items().count()
    }

    pub fn find(&self, id: &str) -> Option<&CatalogItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// 某档的**池内**权重总和。空档返回 0（[`Catalog::validate`] 会把它判成错误）。
    pub fn total_weight(&self, rarity: Rarity) -> u64 {
        self.pool_items_of(rarity).map(|i| i.weight as u64).sum()
    }

    /// 结构校验。全部是"公示与实现会不会不一致"级别的检查，不是风格检查：
    /// 每一项都对应一条玩家可见的承诺。
    pub fn validate(&self) -> Result<(), CatalogError> {
        if self.format != CATALOG_FORMAT_V1 {
            return Err(CatalogError::UnknownFormat(self.format));
        }
        if self.items.is_empty() {
            return Err(CatalogError::Empty);
        }
        let mut seen = BTreeSet::new();
        for item in &self.items {
            if !seen.insert(item.id.as_str()) {
                return Err(CatalogError::DuplicateId(item.id.clone()));
            }
            if item.weight == 0 {
                return Err(CatalogError::ZeroWeight(item.id.clone()));
            }
            match (item.kind, item.slot) {
                (ItemKind::Pet, Some(s)) => {
                    return Err(CatalogError::SlotMismatch {
                        id: item.id.clone(),
                        reason: format!("宠物不该有挂点 {s}"),
                    });
                }
                (ItemKind::Accessory, None) => {
                    return Err(CatalogError::SlotMismatch {
                        id: item.id.clone(),
                        reason: "配件必须有 slot ∈ head/face/neck/back/hand/feet".into(),
                    });
                }
                _ => {}
            }
        }
        // 公示里写了这一档的概率，目录里却一件都没有 ⇒ 那个概率就是说谎。
        for rarity in Rarity::ALL {
            if self.total_weight(rarity) == 0 {
                return Err(CatalogError::EmptyPool(rarity));
            }
        }
        Ok(())
    }

    /// 同档内按权重选一件。`roll` 必须来自 [`super::stream::PullStream`]，
    /// 且落在 `[0, total_weight)`。band 顺序 = 目录里 `items` 的出现顺序（审计契约的一部分）。
    ///
    /// ⚠️ 这里的迭代集**必须**与 [`Catalog::total_weight`] 是同一个（都走 [`Catalog::pool_items_of`]）。
    /// 两把尺不一致的话，池外件仍会占掉一段 band 宽度却不进总和 ⇒ 抽样整体偏移一格，
    /// 而"偏移"在公示比对里读起来像概率变了、在审计链里读起来像有人改了权重。
    pub fn pick_weighted(&self, rarity: Rarity, roll: u64) -> Option<&CatalogItem> {
        let total = self.total_weight(rarity);
        if total == 0 {
            return None;
        }
        let mut target = roll % total;
        for item in self.pool_items_of(rarity) {
            if target < item.weight as u64 {
                return Some(item);
            }
            target -= item.weight as u64;
        }
        None // 只在权重溢出 u64 时可能，理论到不了
    }

    pub fn pets(&self) -> impl Iterator<Item = &CatalogItem> {
        self.items.iter().filter(|i| i.kind == ItemKind::Pet)
    }

    pub fn accessories(&self) -> impl Iterator<Item = &CatalogItem> {
        self.items.iter().filter(|i| i.kind == ItemKind::Accessory)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    Json(String),
    UnknownFormat(u32),
    Empty,
    DuplicateId(String),
    ZeroWeight(String),
    SlotMismatch { id: String, reason: String },
    EmptyPool(Rarity),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(msg) => write!(f, "目录 JSON 解析失败: {msg}"),
            Self::UnknownFormat(v) => write!(f, "目录 format={v}，本版本只认 {CATALOG_FORMAT_V1}"),
            Self::Empty => write!(f, "目录里一件物品都没有"),
            Self::DuplicateId(id) => write!(f, "物品 id 重复: {id}"),
            Self::ZeroWeight(id) => write!(f, "{id} 的权重为 0，永远抽不到"),
            Self::SlotMismatch { id, reason } => write!(f, "{id}: {reason}"),
            Self::EmptyPool(r) => write!(f, "公示里有 {r} 的概率，目录里却没有 {r} 物品"),
        }
    }
}

impl std::error::Error for CatalogError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, rarity: Rarity, weight: u32, slot: Option<Slot>) -> CatalogItem {
        CatalogItem {
            id: id.into(),
            name: id.into(),
            name_en: None,
            name_ja: None,
            name_ko: None,
            kind: if slot.is_some() {
                ItemKind::Accessory
            } else {
                ItemKind::Pet
            },
            rarity,
            weight,
            in_pool: true,
            slot,
            manifest_path: None,
        }
    }

    fn cat(items: Vec<CatalogItem>) -> Catalog {
        Catalog {
            format: CATALOG_FORMAT_V1,
            id: "t".into(),
            banner_id: "t".into(),
            items,
        }
    }

    #[test]
    fn default_catalog_is_valid_and_is_10_pets_20_accessories() {
        let c = Catalog::default_v1().unwrap();
        assert_eq!(c.items.len(), 30);
        assert_eq!(c.pets().count(), 10, "§6.1 要求 10 只宠物");
        assert_eq!(c.accessories().count(), 20, "§6.1 要求 20 件配件");
        for r in Rarity::ALL {
            assert!(c.items_of(r).count() > 0, "{r} 档空了");
        }
        // SSR 档只有 3 件：碎片商店自选（120 碎片）的候选集就是这个。
        assert_eq!(c.items_of(Rarity::SSR).count(), 3);
    }

    #[test]
    fn default_catalog_carries_all_four_locales_for_every_item() {
        // 发行目录必须逐件四语齐全 —— 缺译在运行时只会静默回退中文，屏幕上看不出"漏了一条"，
        // 所以这条账必须由测例来对（§7-R12 翻向：物品名从此随 --lang 切换）。
        let c = Catalog::default_v1().unwrap();
        for i in &c.items {
            for (code, field) in [
                ("en", i.name_en.as_deref()),
                ("ja", i.name_ja.as_deref()),
                ("ko", i.name_ko.as_deref()),
            ] {
                let n = field.unwrap_or_else(|| panic!("{} 缺 {code} 译名", i.id));
                assert!(!n.trim().is_empty(), "{} 的 {code} 译名是空白", i.id);
                assert_eq!(
                    i.name_for(code),
                    n,
                    "{} 的 name_for({code}) 没取到译名",
                    i.id
                );
            }
            assert_eq!(i.name_for("zh"), i.name);
        }
    }

    #[test]
    fn name_for_falls_back_and_old_json_still_loads() {
        // 回退链 = 缺译→中文、未知码→中文；同时"没有新字段的旧目录"必须照常装载
        // （三枚字段是 additive-optional，format 不升档）。
        let old_shape = r#"{"format":1,"id":"t","banner_id":"t","items":[
            {"id":"a","name":"甲","kind":"pet","rarity":"N","weight":10},
            {"id":"b","name":"乙","kind":"pet","rarity":"N","weight":10,"name_en":"B-en"}]}"#;
        let c = Catalog::from_json(old_shape).unwrap();
        let (a, b) = (c.find("a").unwrap(), c.find("b").unwrap());
        assert_eq!(
            (a.name_en.as_ref(), a.name_ja.as_ref(), a.name_ko.as_ref()),
            (None, None, None)
        );
        for code in ["en", "ja", "ko", "zh", "fr", ""] {
            assert_eq!(a.name_for(code), "甲", "无译名的项在 {code} 档必须回退中文");
        }
        assert_eq!(b.name_for("en"), "B-en");
        assert_eq!(b.name_for("ja"), "乙", "只有 en 的项在 ja 档回退中文");
        assert_eq!(b.name_for("zh"), "乙");
    }

    #[test]
    fn each_rejected_shape_is_the_error_you_would_want() {
        let full = || {
            Rarity::ALL
                .iter()
                .enumerate()
                .map(|(i, r)| item(&format!("i{i}"), *r, 10, None))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cat(full()).validate(),
            Ok(()),
            "四档各一件的最小目录应当合法"
        );

        let mut dup = full();
        let first = dup[0].id.clone();
        dup[1].id = first;
        assert_eq!(
            cat(dup).validate(),
            Err(CatalogError::DuplicateId("i0".into()))
        );

        let mut zero = full();
        zero[0].weight = 0;
        assert_eq!(
            cat(zero).validate(),
            Err(CatalogError::ZeroWeight("i0".into()))
        );

        let mut thin = full();
        thin.retain(|i| i.rarity != Rarity::SSR);
        assert_eq!(
            cat(thin).validate(),
            Err(CatalogError::EmptyPool(Rarity::SSR))
        );

        let mut pet_with_slot = full();
        pet_with_slot[0].slot = Some(Slot::Head);
        assert!(matches!(
            cat(pet_with_slot).validate(),
            Err(CatalogError::SlotMismatch { .. })
        ));

        assert_eq!(cat(vec![]).validate(), Err(CatalogError::Empty));
        let mut bad = cat(full());
        bad.format = 7;
        assert_eq!(bad.validate(), Err(CatalogError::UnknownFormat(7)));
    }

    #[test]
    fn unknown_fields_are_refused_not_ignored() {
        // 目录里出现 "rate"/"weight_pct" 这类字段说明有人想绕过 Rates，必须解析失败。
        let text = Catalog::DEFAULT_JSON.replacen(
            "\"weight\": 1000,",
            "\"weight\": 1000, \"drop_rate\": 0.02,",
            1,
        );
        assert!(Catalog::from_json(&text).is_err());
    }

    #[test]
    fn weighted_pick_is_proportional_to_weights() {
        let c = Catalog {
            items: vec![
                item("heavy", Rarity::SR, 9_000, Some(Slot::Head)),
                item("light", Rarity::SR, 1_000, Some(Slot::Neck)),
                item("othershouldnever", Rarity::N, 5, None),
            ],
            ..cat(vec![])
        };
        let total = c.total_weight(Rarity::SR);
        assert_eq!(total, 10_000);
        let mut heavy = 0u64;
        for roll in 0..total {
            if c.pick_weighted(Rarity::SR, roll).unwrap().id == "heavy" {
                heavy += 1;
            }
        }
        assert_eq!(heavy, 9_000, "band 边界不精确");
        // roll 落在别的档的权重上也不该串档
        assert_eq!(c.pick_weighted(Rarity::SR, total).unwrap().id, "heavy");
        assert_eq!(
            c.pick_weighted(Rarity::N, 1).unwrap().id,
            "othershouldnever"
        );
        assert!(
            c.pick_weighted(Rarity::SSR, 0).is_none(),
            "空档必须返回 None"
        );
    }

    #[test]
    fn slot_and_kind_strings_match_the_ddl_check_constraints() {
        // §3.4 的 CHECK 值必须是这几个字符串，否则写入即失败。
        assert_eq!(
            Slot::ALL.map(|s| s.as_str()),
            ["head", "face", "neck", "back", "hand", "feet"]
        );
        assert_eq!(ItemKind::ALL.map(|k| k.as_str()), ["pet", "accessory"]);
    }

    // ---- ㉚ D17 实现面批2：池成员位 ---------------------------------------

    #[test]
    fn in_pool_defaults_to_true_so_the_shipped_catalog_is_unchanged() {
        // 缺省方向 = 在池里，且**发行目录一字未改**（翻转名单是下一批的数据活）。
        // 这条是本批"零行为变"的证人：它红了就说明有人已经在真 JSON 上写 in_pool。
        let c = Catalog::default_v1().unwrap();
        assert!(c.items.iter().all(|i| i.in_pool), "在册目录应当全员池内");
        assert_eq!(c.pool_count(), c.items.len());
        assert_eq!(c.pool_count(), 30, "30 是**量出来**的数，不是判据本身");
        for r in Rarity::ALL {
            assert_eq!(c.pool_items_of(r).count(), c.items_of(r).count());
        }
        // 两种"没写这个字段"的 JSON 形必须**同判**：漏一个分支 = 默认值写读不对称，
        // 而这种不对称在这台机器上永远不会自己暴露（翻转日的坏包正是从这里过去的）。
        let base = r#"{"format":1,"id":"t","banner_id":"t","items":[{"id":"a","name":"甲","kind":"pet","rarity":"N","weight":10}]}"#;
        let plain = Catalog::from_json(base).unwrap();
        let explicit =
            Catalog::from_json(&base.replace("\"weight\":10", "\"weight\":10,\"in_pool\":true"))
                .unwrap();
        assert_eq!(plain.pool_count(), explicit.pool_count());
        assert_eq!(plain.is_pool_item("a"), explicit.is_pool_item("a"));
    }

    #[test]
    fn in_pool_is_omissible_and_a_false_sticks() {
        // 同一族写法先例 = name_for_falls_back_and_old_json_still_loads：
        // additive-optional 字段既要是可缺省的，也要能被显式写反。
        let text = r#"{"format":1,"id":"t","banner_id":"t","items":[
            {"id":"a","name":"甲","kind":"pet","rarity":"N","weight":10},
            {"id":"b","name":"乙","kind":"pet","rarity":"N","weight":10,"in_pool":false}]}"#;
        let c = Catalog::from_json(text).unwrap();
        assert!(c.find("a").unwrap().in_pool, "没写的件必须在池里");
        assert!(!c.find("b").unwrap().in_pool, "写了 false 的件不许被忽略");
        assert!(c.is_pool_item("a"));
        assert!(!c.is_pool_item("b"));
        assert!(
            !c.is_pool_item("nope"),
            "目录里根本没有的 id 不算池内（否则包门禁会放过拼错的 id）"
        );
    }

    #[test]
    fn a_pool_false_item_is_never_picked_yet_still_listed() {
        // 正反两半都要有：**抽不到**（抽样 + 权重总和都出局），
        // 但**看得见**（items_of 仍含它 ⇒ 收藏册/物品名/审计不受影响）。
        let items = vec![
            item("free_sr", Rarity::SR, 3_000, Some(Slot::Head)),
            {
                let mut paid = item("paid_sr", Rarity::SR, 7_000, Some(Slot::Neck));
                paid.in_pool = false;
                paid
            },
            item("n", Rarity::N, 5, None),
            item("r", Rarity::R, 5, None),
            item("ssr", Rarity::SSR, 5, None),
        ];
        let c = cat(items);
        c.validate().unwrap();
        // 总和只数池内件：付费件那 7000 权重不许进任何求和。
        assert_eq!(c.total_weight(Rarity::SR), 3_000);
        assert_eq!(c.pool_items_of(Rarity::SR).count(), 1);
        assert_eq!(c.items_of(Rarity::SR).count(), 2, "屏上那一面仍认得付费件");
        let mut hits = 0;
        for roll in 0..9_000u64 {
            let picked = c.pick_weighted(Rarity::SR, roll).unwrap();
            assert_eq!(picked.id, "free_sr", "roll={roll} 抽到了池外件");
            hits += 1;
        }
        assert_eq!(hits, 9_000);
        assert_eq!(c.pool_count(), 4);
    }

    #[test]
    fn draining_a_tier_out_of_the_pool_is_the_lie_the_gate_must_catch() {
        // EmptyPool 自本批起跟的是**池**而不是目录：某档公示写了概率、
        // 池内却一件不剩 ⇒ 那个概率就是说谎（这条跟着 flag 走是**正确**的跟随）。
        let items = vec![
            item("n", Rarity::N, 5, None),
            item("r", Rarity::R, 5, None),
            item("sr", Rarity::SR, 5, Some(Slot::Head)),
            {
                let mut paid = item("paid_ssr", Rarity::SSR, 5, None);
                paid.in_pool = false;
                paid
            },
        ];
        assert_eq!(
            cat(items).validate(),
            Err(CatalogError::EmptyPool(Rarity::SSR))
        );
    }

    /// **源级门禁（㉚）**：全仓的池判定只许走 [`Catalog::is_pool_item`]，别处不许自己拼一个。
    ///
    /// 为什么这条必须存在：翻转日改的是**数据**，而 `catalog.find(id).is_some()` 在"目录仍认识
    /// 全部 30 件"的事实下**永远返回 true** ⇒ 保留旧写法，翻转后红的是"名单没翻"、绿的是
    /// "逻辑没接上"。这一族源级门禁此前两次被证伪成假门禁（`overlay-common/src/ui.rs` 里
    /// `assert_eq!(menu_code.matches("Page::`).count(), 0` 数的是自己的 needle），所以：
    ///
    /// - needle **拆成两段**（同一行里同时出现 `find(` 与 `.is_some()`）—— 单写
    ///   `"catalog.find("` 会红在文档注释上，`".is_some()"` 单独数会红在
    ///   `Store::open_with(... .is_some())` 这种毫不相干的正确代码上；
    /// - **反向半也钉**：只写"旧写法计数 = 0"的门禁有个洞 —— 把两处判定整个删掉它就绿
    ///   （删除即通过）。所以两个文件各必须**真的**出现 `is_pool_item(` 至少一次。
    #[test]
    fn the_pool_verdict_has_one_mouth() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("workspace 根");
        for name in [
            "crates/petstore/src/pack.rs",
            "crates/petstore/src/db/store.rs",
        ] {
            let Ok(code) = std::fs::read_to_string(root.join(name)) else {
                panic!("读不到 {name} ⇒ 移动文件或改路径时连同本门禁一起改");
            };
            let composed: Vec<&str> = code
                .lines()
                .map(str::trim_start)
                // 注释行里的旧写法是**教材**（「为什么不用 find().is_some()」），不是判定。
                .filter(|l| !l.starts_with("//") && l.contains("find(") && l.contains(".is_some()"))
                .collect();
            assert!(
                composed.is_empty(),
                "{name} 里有人自己拼池判定 ⇒ 随机池有了第二个定义口: {composed:?}"
            );
            let mouths = code.matches("is_pool_item(").count();
            assert!(
                mouths >= 1,
                "{name} 没有 is_pool_item( 调用 ⇒ 唯一判定口是被**拆了**不是被绕了：\
                 付费包门禁与碎片自选都不再查池，§3.11.5 那条闸已经不成立"
            );
        }
    }
}

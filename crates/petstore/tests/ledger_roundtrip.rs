//! `Store` 的账本往返：抽 → 落库 → 读回来 → 推导状态 → 再抽。
//!
//! 本文件最重要的三条（其余都是它们的边角）：
//! - [`splitting_the_batch_does_not_change_the_history`]：分批抽与一次抽完**逐字段相同**。
//!   这是"每抽独立派生骰子流"（`gacha::stream`）的全部意义 —— 如果骰子是一条长流，
//!   "用户点了 3 次单抽还是点了一次十连"就会改变历史，第三方重放立刻作废。
//! - `same_seed_replays_identically` 与 `a_different_seed_actually_changes_the_ledger`
//!   两条一起看才成立。只写前者，可能测的是"常量返回常量"这种假绿。
//!
//! 全部走 `tempfile` 里的库：这些测试会真写数据。

use petcore::gacha::{Catalog, Currency, GachaParams, ItemKind, PullState, Rarity};
use petstore::db::{AUDIT_HEAD_KEY, AUDIT_LEN_KEY, PAID_STARTER_ITEMS, SEED_KEY, STARTER_ITEMS};
use petstore::ledger::{PullRow, ledger_items_outside_catalog};
use petstore::{DbPath, Store};
use tempfile::TempDir;

const SEED: u64 = 7;
const BANNER: &str = "cat_series";
const PROFILE: &str = "local";

/// 返回 `(临时目录, 库)`；目录必须跟着库一起活着，否则 SQLite 文件先被删。
fn store(seed: u64) -> (TempDir, Store) {
    let dir = TempDir::new().expect("tempdir");
    let mut s = Store::open(&dir.path().join("opet.db")).expect("建库");
    s.reseed(seed).expect("播种");
    (dir, s)
}

fn catalog() -> Catalog {
    Catalog::default_v1().expect("默认目录")
}

/// 只比"会被算进摘要"的字段：`ts` 是墙钟，本来就不参与可重放。
/// 用结构体而不是十元组，失败时打印的是字段名而不是位置。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Replayable {
    seq: i64,
    rarity: String,
    item_id: String,
    pity_before: u32,
    batch_index: u32,
    dice_used: u32,
    duplicate: bool,
    shards_gained: u32,
    ssr_prob: u32,
    rng_state_hash: String,
    prev_digest: String,
}

impl From<&PullRow> for Replayable {
    fn from(r: &PullRow) -> Self {
        Self {
            seq: r.seq,
            rarity: r.rarity.as_str().to_string(),
            item_id: r.item_id.clone(),
            pity_before: r.pity_before,
            batch_index: r.batch_index,
            dice_used: r.dice_used,
            duplicate: r.duplicate,
            shards_gained: r.shards_gained,
            ssr_prob: r.ssr_prob,
            rng_state_hash: r.rng_state_hash.clone(),
            prev_digest: r.prev_digest.clone(),
        }
    }
}

fn replayable(rows: &[PullRow]) -> Vec<Replayable> {
    rows.iter().map(Replayable::from).collect()
}

#[test]
fn pull_lands_the_ledger_inventory_and_shards() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    let rep = s.pull(&p, &cat, BANNER, 10).expect("十连");

    assert_eq!(rep.first_seq, 1);
    assert_eq!(rep.last_seq, 10);
    assert_eq!(rep.outcomes.len(), 10);
    let rows = s.rows(PROFILE, BANNER).unwrap();
    assert_eq!(rows.len(), 10);
    assert_eq!(
        rows.iter().map(|r| r.seq).collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );

    // 稀有度计数与 outcomes 一致
    let counts: [u32; 4] = rep.counts;
    assert_eq!(
        counts.iter().sum::<u32>(),
        10,
        "四档计数之和必须等于抽数: {counts:?}"
    );
    for r in &rows {
        let want = cat.find(&r.item_id).expect("账本里的 id 必须在目录里");
        assert_eq!(want.rarity, r.rarity, "{} 的稀有度对不上目录", r.item_id);
        assert_eq!(want.kind, r.item_kind);
    }
    assert!(ledger_items_outside_catalog(&rows, &cat).is_empty());

    // 库存：10 抽 = 10 个 count；重复数与碎片对得上
    let total: i64 = s
        .conn()
        .query_row("SELECT COALESCE(SUM(count),0) FROM inventory", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(total, 10, "每抽都该进库存");
    let dups: i64 = s
        .conn()
        .query_row(
            "SELECT COALESCE(SUM(duplicates),0) FROM inventory",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dups as u32, rep.duplicates, "库存的重复数与报告不符");
    let gained: u64 = rows.iter().map(|r| u64::from(r.shards_gained)).sum();
    assert_eq!(u64::from(rep.shards_gained), gained);
    assert_eq!(s.shards(Currency::Shards).unwrap(), gained);
    assert_eq!(rep.shards_after, gained, "报告里的余额该是写库之后的");

    // 链锚点与长度都盖进了 meta
    assert_eq!(
        s.meta_get(AUDIT_LEN_KEY).unwrap().as_deref(),
        Some("10"),
        "audit_len 该等于账本条数"
    );
    assert!(s.meta_get(AUDIT_HEAD_KEY).unwrap().is_some());
    assert_eq!(s.meta_get(SEED_KEY).unwrap().as_deref(), Some("7"));
    assert_eq!(s.seed(), SEED);

    // 十连地板：§3.6:593 说这一批里至少一件 SR 以上
    assert!(
        rows.iter()
            .any(|r| r.rarity == Rarity::SR || r.rarity == Rarity::SSR),
        "十连里一件 SR+ 都没有 ⇒ 地板失效"
    );
    // 抽完之后 pity 该从账本推出来
    let (state, next_seq) = s.pity_state(&p, PROFILE, BANNER).unwrap();
    assert_eq!(next_seq, 11);
    assert_eq!(state.batch_index, 0, "刚满一批，下一抽是新批的第 0 抽");
    assert_eq!(state.batch_best, None, "新批不许继承上一批的最好档");
    assert_eq!(state.since_ssr, 10, "这一批没出 SSR ⇒ 窗口累计 10");

    // 库里存的参数与代码里的参数是同一件事
    assert_eq!(s.banner_params(BANNER).unwrap(), p);
    assert_eq!(s.banner_currency(BANNER).unwrap(), Currency::CompanionTime);
    assert_eq!(s.verify(&cat, PROFILE, BANNER).unwrap().len, 10);
}

#[test]
fn same_seed_replays_identically() {
    let (_d1, mut a) = store(SEED);
    let (_d2, mut b) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    let ra = a.pull(&p, &cat, BANNER, 10).unwrap();
    let rb = b.pull(&p, &cat, BANNER, 10).unwrap();
    assert_eq!(ra.head_hex, rb.head_hex, "同 seed 的链尾该逐位相同");
    assert_eq!(
        replayable(&a.rows(PROFILE, BANNER).unwrap()),
        replayable(&b.rows(PROFILE, BANNER).unwrap())
    );
}

#[test]
fn a_different_seed_actually_changes_the_ledger() {
    // 上一条测试的反面：如果两个 seed 也给出同一份账本，那"可重放"测的是常量。
    let (_d1, mut a) = store(SEED);
    let (_d2, mut b) = store(SEED + 1);
    let cat = catalog();
    let p = GachaParams::V1;
    a.pull(&p, &cat, BANNER, 10).unwrap();
    b.pull(&p, &cat, BANNER, 10).unwrap();
    assert_ne!(
        replayable(&a.rows(PROFILE, BANNER).unwrap()),
        replayable(&b.rows(PROFILE, BANNER).unwrap()),
        "换了 seed 账本却一模一样 ⇒ 上面那条 same_seed 是假绿"
    );
}

#[test]
fn splitting_the_batch_does_not_change_the_history() {
    // 3 + 7 与一次 10：逐字段相同（含链摘要）。
    let (_d, mut once) = store(SEED);
    let (_d2, mut split) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    let r10 = once.pull(&p, &cat, BANNER, 10).unwrap();
    split.pull(&p, &cat, BANNER, 3).unwrap();
    let r7 = split.pull(&p, &cat, BANNER, 7).unwrap();
    assert_eq!(r7.first_seq, 4);
    assert_eq!(r7.last_seq, 10);
    assert_eq!(
        replayable(&once.rows(PROFILE, BANNER).unwrap()),
        replayable(&split.rows(PROFILE, BANNER).unwrap()),
        "分批抽改变了历史 ⇒ 骰子流不再与 (seed, seq) 一一对应，审计重放会作废"
    );
    assert_eq!(
        r10.head_hex,
        split.meta_get(AUDIT_HEAD_KEY).unwrap().unwrap()
    );
    assert_eq!(
        once.verify(&cat, PROFILE, BANNER).unwrap().len,
        split.verify(&cat, PROFILE, BANNER).unwrap().len
    );
}

#[test]
fn state_derived_from_the_ledger_equals_the_engines_own_state() {
    // "不建 pity 表"这个决定的持续担保：库外没人再存状态，推导必须永远等于引擎推进。
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    let mut st = PullState::fresh();
    for batch in [1u32, 10, 7, 4, 9] {
        let rep = s.pull(&p, &cat, BANNER, batch).unwrap();
        for o in &rep.outcomes {
            st = st.advanced(&p, o.rarity);
        }
        let (got, next) = s.pity_state(&p, PROFILE, BANNER).unwrap();
        assert_eq!(got, st, "第 {} 抽后状态漂了", rep.last_seq);
        assert_eq!(next, rep.last_seq + 1);
    }
    assert_eq!(s.verify(&cat, PROFILE, BANNER).unwrap().len, 31);
}

#[test]
fn published_params_are_compared_not_trusted() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    s.pull(&p, &cat, BANNER, 1).unwrap();

    let mut drifted = p;
    drifted.hard_pity = 90;
    let err = s
        .pull(&drifted, &cat, BANNER, 1)
        .expect_err("改了参数没重跑公示，本该拒绝");
    assert!(
        matches!(err, petstore::db::StoreError::PublishedParamsDiffer { .. }),
        "错误类型不对: {err}"
    );
    // 库里仍是公示的那份 ⇒ 重放用的是"当年公示的参数"，不是"现在的代码常量"
    assert_eq!(s.banner_params(BANNER).unwrap(), p);
    assert_eq!(s.banner_params(BANNER).unwrap().hard_pity, 80);
}

#[test]
fn one_ledger_one_banner_is_enforced() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    s.pull(&p, &cat, BANNER, 2).unwrap();
    let err = s
        .pull(&p, &cat, "dog_series", 1)
        .expect_err("第二张 banner 混进同一条链，本该拒绝");
    assert!(
        matches!(err, petstore::db::StoreError::SingleLedgerRequired { .. }),
        "错误类型不对: {err}"
    );
    assert_eq!(s.rows(PROFILE, "dog_series").unwrap().len(), 0);
}

#[test]
fn redeem_ssr_is_deterministic_and_outside_the_chain() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    s.pull(&p, &cat, BANNER, 1).unwrap();
    let len_before = s.meta_get(AUDIT_LEN_KEY).unwrap().unwrap();
    let head_before = s.meta_get(AUDIT_HEAD_KEY).unwrap().unwrap();

    // 碎片不够：先报错，什么都不写
    let err = s.redeem_ssr(&p, &cat, "wing").unwrap_err();
    assert!(
        matches!(err, petstore::db::StoreError::NotEnoughShards { .. }),
        "该先报碎片不足: {err}"
    );
    // 非 SSR 不能自选
    let n_id = cat
        .items
        .iter()
        .find(|i| i.rarity == Rarity::N)
        .unwrap()
        .id
        .clone();
    assert!(s.redeem_ssr(&p, &cat, &n_id).is_err(), "{n_id} 不是 SSR");

    s.add_shards(Currency::Shards, 200).unwrap();
    let after = s.redeem_ssr(&p, &cat, "wing").unwrap();
    assert_eq!(after, 200 - u64::from(p.ssr_redeem_cost));
    assert_eq!(s.item_count("wing").unwrap(), 1);
    // 兑换不进链：长度与链尾都不许动
    assert_eq!(s.meta_get(AUDIT_LEN_KEY).unwrap().unwrap(), len_before);
    assert_eq!(s.meta_get(AUDIT_HEAD_KEY).unwrap().unwrap(), head_before);
    assert_eq!(s.verify(&cat, PROFILE, BANNER).unwrap().len, 1);
    let from: String = s
        .conn()
        .query_row(
            "SELECT obtained_from FROM inventory WHERE item_id = 'wing'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(from, "redeem:shards", "兑换的来源要写清楚，不能混进 gacha");
}

#[test]
fn a_pool_false_ssr_cannot_be_redeemed_with_shards() {
    // D17 ㉚：抽卡路径被 `pack.rs` 的门守住了，但碎片自选是**第二条**通向"拥有某件"的确定性门。
    // 名单翻转日（付费件出池）如果这条门只看"目录认识它 + 它是 SSR"，免费用户就能拿 120 碎片
    // **白买**一件付费品 —— 而 §3.11.5 那条"付费内容不进随机池"的红线会显得已经守住了。
    let (_d, mut s) = store(SEED);
    let mut cat = catalog();
    let target = cat
        .items
        .iter()
        .find(|i| i.rarity == Rarity::SSR)
        .expect("目录里有 SSR")
        .id
        .clone();
    assert!(cat.is_pool_item(&target), "翻转前应判定为池内：{target}");
    for it in cat.items.iter_mut() {
        if it.id == target {
            it.in_pool = false;
        }
    }
    assert!(!cat.is_pool_item(&target), "{target} 已出池");
    assert_eq!(cat.pool_count(), cat.items.len() - 1, "只动了这一件");
    // 碎片管够 ⇒ 报错的只能是池判定，不是余额（否则这条测的是"穷"不是" gate"）
    s.add_shards(Currency::Shards, 200).unwrap();
    let err = s
        .redeem_ssr(&GachaParams::V1, &cat, &target)
        .expect_err("出池件该被点名拒绝");
    assert!(
        matches!(err, petstore::db::StoreError::RedeemItemNotInPool(ref id) if id == &target),
        "错误类型或点名不对: {err}"
    );
    // 拒了就必须什么都没发生：碎片一分不少、库存没有这一行
    assert_eq!(s.shards(Currency::Shards).unwrap(), 200);
    assert_eq!(s.item_count(&target).unwrap(), 0);
}

#[test]
fn reseed_clears_history_so_the_chain_stays_valid() {
    // 换 seed 不清账本 ⇒ 重放必然对不上（旧记录里的哈希来自旧 seed）。
    // 这条测试钉住 `reseed` 的清理范围。
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    s.pull(&p, &cat, BANNER, 5).unwrap();
    s.reseed(99).unwrap();
    assert_eq!(s.rows(PROFILE, BANNER).unwrap().len(), 0);
    assert_eq!(s.item_count("cat_shiro").unwrap(), 0);
    assert!(s.meta_get(AUDIT_HEAD_KEY).unwrap().is_none());
    assert!(s.meta_get(AUDIT_LEN_KEY).unwrap().is_none());
    assert_eq!(s.shards(Currency::Shards).unwrap(), 0);
    assert_eq!(s.seed(), 99);
    let rep = s.pull(&p, &cat, BANNER, 3).unwrap();
    assert_eq!(rep.first_seq, 1, "清空后该从第 1 抽重新起链");
    assert_eq!(s.verify(&cat, PROFILE, BANNER).unwrap().len, 3);
}

#[test]
fn install_catalog_is_idempotent() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let a = s.install_catalog(&cat).unwrap();
    let b = s.install_catalog(&cat).unwrap();
    assert_eq!(a, b, "第二次 install 不该改动任何行数");
    let pets: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM pets", [], |r| r.get(0))
        .unwrap();
    let acc: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM accessories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pets, 10);
    assert_eq!(acc, 20);
}

#[test]
fn the_default_archive_refuses_writes_unless_explicitly_allowed() {
    // 计划"风险"表最后一条：元测试/探针绝不能落到用户真存档。
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("opet.db");
    let db = DbPath {
        path: path.clone(),
        source: petstore::paths::PathSource::XdgDataHome,
    };
    let err = match Store::open_with(&db, false) {
        Ok(_) => panic!("默认解析出的路径居然被允许写入"),
        Err(e) => e,
    };
    assert!(
        matches!(err, petstore::db::StoreError::DefaultArchiveNotAllowed(_)),
        "错误类型不对: {err}"
    );
    assert!(!path.exists(), "被拒时连文件都不该创建");
    Store::open_with(&db, true).expect("显式放行后可以打开");

    // 相对路径：`opet pull` 会被 systemd user service 起，cwd 不可预测 ⇒ 明确拒绝
    let rel = DbPath {
        path: "opet.db".into(),
        source: petstore::paths::PathSource::CliArg,
    };
    let err2 = match Store::open_with(&rel, true) {
        Ok(_) => panic!("相对路径居然被接受"),
        Err(e) => e,
    };
    assert!(err2.to_string().contains("绝对路径"), "{err2}");
}

// ---- starter 赠送（免费档的开箱礼物 = ㉝ 点名的那份名单）----
//
// 这一族与 `redeem_ssr_is_deterministic_and_outside_the_chain` 同形：不掷骰 ⇒ 不进链。
// 九件全在抽卡池里（名单拍板 = 「全都留池」），所以**刻意**不查 `PackItemInGachaPool`
// （那道门禁只守付费包）。名单的第二份抄本在 `packs/free_roster.txt` ⇒ 同源闸见文件末尾。

#[test]
fn starter_is_idempotent_and_never_bumps_count_or_shards() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let first = s.grant_starter(&cat).unwrap();
    assert_eq!(first.added.len(), 9, "首跑九件全新增: {first:?}");
    assert!(first.already.is_empty());

    let second = s.grant_starter(&cat).unwrap();
    assert!(second.added.is_empty(), "二跑一件都不该新增: {second:?}");
    assert_eq!(second.already.len(), 9);

    for (_, id) in STARTER_ITEMS {
        assert_eq!(s.item_count(id).unwrap(), 1, "{id} 的 count 不许被赠送累加");
    }
    assert_eq!(s.shards(Currency::Shards).unwrap(), 0, "赠送不发碎片");
    let rows: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM inventory", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 9, "幂等靠主键，不许插重复行");
}

#[test]
fn starter_grants_three_pets_and_six_accessories_all_marked_starter() {
    let (_d, mut s) = store(SEED);
    s.grant_starter(&catalog()).unwrap();
    let mut stmt = s
        .conn()
        .prepare("SELECT kind, item_id, obtained_from FROM inventory ORDER BY kind, item_id")
        .unwrap();
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 9);
    let pets = rows.iter().filter(|(k, _, _)| k == "pet").count();
    let accs = rows.iter().filter(|(k, _, _)| k == "accessory").count();
    assert_eq!((pets, accs), (3, 6), "3 只本体 + 每宠两件配件: {rows:?}");
    for (_, id, from) in &rows {
        assert_eq!(from, "starter", "{id} 的来源要写清楚，不能混进 gacha");
    }
    for (_, want) in STARTER_ITEMS {
        assert!(
            rows.iter().any(|(_, id, _)| id == want),
            "{want} 没进库存: {rows:?}"
        );
    }
}

/// 名单抄本的公共读法（`packs/*.txt`）：去注释、两列形制、kind 只认 pet/acc。
/// 两份抄本各钉一条测例 ⇒ 解析只有一张嘴，报错措辞也共用。
fn read_roster(root: &std::path::Path, file: &str) -> Vec<(ItemKind, String)> {
    let path = root.join(file);
    let Ok(text) = std::fs::read_to_string(&path) else {
        panic!(
            "读不到 {} ⇒ 挪动文件或改名单落点时连同本门禁一起改",
            path.display()
        );
    };
    let mut roster = Vec::new();
    for (no, line) in text.lines().enumerate() {
        let body = line.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let mut cols = body.split_whitespace();
        let (Some(kind), Some(id), None) = (cols.next(), cols.next(), cols.next()) else {
            panic!("roster 第 {} 行不是「<kind> <slug>」两列: {body:?}", no + 1);
        };
        let kind = match kind {
            "pet" => ItemKind::Pet,
            "acc" => ItemKind::Accessory,
            other => panic!("roster 第 {} 行 kind = {other:?}，只认 pet / acc", no + 1),
        };
        roster.push((kind, id.to_string()));
    }
    assert!(!roster.is_empty(), "空名单 = 假门禁（产线自己也会退 2）");
    roster
}

fn workspace_root() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace 根")
}

/// 同 (kind, id) 双向包含 + 顺序无关的集合相等断言，失败时把两份表都打出来。
fn assert_same_list(a: &[(ItemKind, String)], b: &[(ItemKind, String)], what: &str) {
    assert_eq!(a.len(), b.len(), "{what} 件数不同: a={a:?} b={b:?}");
    for (kind, id) in a {
        assert!(
            b.iter().any(|(k, i)| k == kind && i == id),
            "{what}: {id} 在 a 里而 b 里没有（或 kind 对不上）: b={b:?}"
        );
    }
    for (kind, id) in b {
        assert!(
            a.iter().any(|(k, i)| k == kind && i == id),
            "{what}: {id} 在 b 里而 a 里没有: a={a:?}"
        );
    }
}

/// 免费名单的同源钉（㉝）：`STARTER_ITEMS` 与 `packs/free_roster.txt` 双向同表。
#[test]
fn starter_items_and_the_free_roster_are_the_same_list() {
    let roster = read_roster(workspace_root(), "packs/free_roster.txt");
    let want: Vec<(ItemKind, String)> = STARTER_ITEMS
        .iter()
        .map(|(k, i)| (*k, (*i).to_string()))
        .collect();
    assert_same_list(
        &roster,
        &want,
        "免费名单（STARTER_ITEMS vs free_roster.txt）",
    );
}

/// 付费名单的同源钉（㉞）：`PAID_STARTER_ITEMS` 与 `packs/full_starter_roster.txt` 双向同表，
/// 且**免费 9 件是它的子集**（拍板「6+4=10、3+2=5」= full 初始盘含免费全部）。
/// 两份抄本各钉各的：漂移 = "送进库存的件"与"产线量的件"不是一批，而两边各自都绿。
#[test]
fn paid_starter_items_and_the_full_roster_are_the_same_list() {
    let roster = read_roster(workspace_root(), "packs/full_starter_roster.txt");
    let want: Vec<(ItemKind, String)> = PAID_STARTER_ITEMS
        .iter()
        .map(|(k, i)| (*k, (*i).to_string()))
        .collect();
    assert_same_list(
        &roster,
        &want,
        "付费名单（PAID_STARTER_ITEMS vs full_starter_roster.txt）",
    );
    let free: Vec<(ItemKind, String)> = STARTER_ITEMS
        .iter()
        .map(|(k, i)| (*k, (*i).to_string()))
        .collect();
    for (kind, id) in &free {
        assert!(
            roster.iter().any(|(k, i)| k == kind && i == id),
            "免费起手件 {id} 不在 full 名单里 ⇒ 拍板「full 含免费全部」被破坏"
        );
    }
}

/// full 名单的目录侧形状（㉞）：15 件全在册、kind 对得上、全在池（「全都留池」同 ㉝ 的红线），
/// 本体恰 5 只，配件槽位 histogram = head 5 / hand 3 / back 2（每宠恰好两件且不撞槽在
/// 目录里不可见 —— `fits` 那半归 `tools/free_pack.sh --gate-only`）。
#[test]
fn paid_starter_items_are_catalogued_in_pool_and_shapes_are_five_by_two() {
    let cat = catalog();
    let mut heads = 0;
    let mut hands = 0;
    let mut backs = 0;
    let mut bodies = 0;
    for (kind, id) in PAID_STARTER_ITEMS {
        assert!(
            cat.is_pool_item(id),
            "{id} 是 full 开局礼物而不在池里 ⇒ 付费用户白拿一件抽不到的东西（白拿红线同 ㉝）"
        );
        let item = cat.find(id).unwrap_or_else(|| panic!("{id} 不在册目录"));
        assert_eq!(item.kind, kind, "{id} 的 kind 与清单不符");
        match kind {
            ItemKind::Pet => bodies += 1,
            ItemKind::Accessory => match item.slot.map(|s| s.as_str()) {
                Some("head") => heads += 1,
                Some("hand") => hands += 1,
                Some("back") => backs += 1,
                other => panic!("{id} 的槽位 = {other:?}，名单预期 head/hand/back"),
            },
        }
    }
    assert_eq!(bodies, 5, "full 初始盘 = 5 本体（拍板原文）");
    assert_eq!(
        (heads, hands, backs),
        (5, 3, 2),
        "10 配件的槽位分布 = 每只本体一顶 head×5 + 三只 hand + 两只 back"
    );
}

/// 付费赠送的行为面（㉞）：新库跑 `grant_paid_starter` ⇒ 15 件全新增、全标 `starter`、
/// 不发碎片；**先领过免费 9 件的库**再领 ⇒ 净 +6、幂等二跑 +0、库里恰 15 行。
/// 顺序敏感的那半拍在这条里 = 追加不插入的名单形状。
#[test]
fn paid_starter_adds_six_to_a_free_granted_db_and_is_idempotent() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let free = s.grant_starter(&cat).unwrap();
    assert_eq!(free.added.len(), 9);
    let paid = s.grant_paid_starter(&cat).unwrap();
    assert_eq!(
        paid.added.len(),
        6,
        "免费 9 件已拥有 ⇒ full 只净追加牛马六件: {paid:?}"
    );
    assert_eq!(paid.already.len(), 9);
    let again = s.grant_paid_starter(&cat).unwrap();
    assert!(again.added.is_empty(), "二跑幂等: {again:?}");
    let rows: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM inventory", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 15, "不许插重复行");
    let shards = s.shards(Currency::Shards).unwrap();
    assert_eq!(shards, 0, "赠送不发碎片");
    let from_starter: i64 = s
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM inventory WHERE obtained_from = 'starter'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(from_starter, 15);
}

/// 渠道选名单 = 落盘锁的同一把尺（㉞ 载体 A 的判定面）：
/// 裸内存库（打不了标 = fail-open）⇒ full 表；写 `edition=free` 且无权益 ⇒ 免费表；
/// `free` + active `opet_full` ⇒ 解回 full；别的包权益**解不开**（解锁源点名）。
#[test]
fn starter_list_dispatch_follows_the_persist_lock() {
    let mem = Store::in_memory().unwrap();
    assert_eq!(
        mem.starter_items_for().len(),
        PAID_STARTER_ITEMS.len(),
        "无标记 = fail-open ⇒ full 名单（开发机/Wine/CI 档）"
    );

    let (_d, s) = store(SEED);
    // 权益行的外键事实源：content_packs 先有这两行（形制同 licenses.rs 的 d17 真值表测）。
    s.conn()
        .execute(
            "INSERT INTO content_packs(id, title, kind, store, pack_path) VALUES
             ('opet_full','完整版','pets','free','license/opet_full'),
             ('starter_01','入门包','pets','itch','packs/starter_01.petpack')",
            [],
        )
        .unwrap();
    petstore::licenses::license_state_set(s.conn(), petstore::licenses::EDITION_KEY, "free")
        .unwrap();
    assert_eq!(s.starter_items_for().len(), STARTER_ITEMS.len());

    petstore::licenses::record_entitlement(s.conn(), "starter_01", "free", None, 1).unwrap();
    assert_eq!(
        s.starter_items_for().len(),
        STARTER_ITEMS.len(),
        "别包权益解不开完整版 ⇒ 名单也不许跟着解"
    );

    petstore::licenses::record_entitlement(
        s.conn(),
        petstore::licenses::FULL_EDITION_PACK,
        "redeem:code",
        None,
        2,
    )
    .unwrap();
    assert_eq!(
        s.starter_items_for().len(),
        PAID_STARTER_ITEMS.len(),
        "opet_full 到手 ⇒ 抽卡落盘与 full 名单同时解（同一把尺）"
    );
}

/// 共享嘴（㉟）的行为面：文件库裸跑 = 无渠道文件 ⇒ fail-open full 15 件、`locked=false`；
/// 二跑幂等。落标→判锁→赠送整段由一次调用完成 = win32 首启与 `opet starter` 同一条路。
#[test]
fn auto_grant_starter_serves_the_full_roster_on_a_bare_db_and_is_idempotent() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let ag = s.auto_grant_starter(&cat).unwrap();
    assert!(
        !ag.locked,
        "裸库无渠道文件 = fail-open（判定不 fail-open 成报错）"
    );
    assert_eq!(ag.grant.added.len(), PAID_STARTER_ITEMS.len());
    let again = s.auto_grant_starter(&cat).unwrap();
    assert!(again.grant.added.is_empty(), "二跑幂等: {again:?}");
    assert_eq!(again.grant.already.len(), PAID_STARTER_ITEMS.len());
    let rows: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM inventory", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, PAID_STARTER_ITEMS.len() as i64);
}

/// 共享嘴的渠道分流（㉟）：渠道文件 `edition=free` ⇒ 送 9 件且 `locked=true`；
/// 之后 `opet_full` 到手 ⇒ 同一条调用净追加 6 件（升级 = 补送，不是重送）。
#[test]
fn auto_grant_starter_follows_the_edition_marker_and_entitlement() {
    let (d, mut s) = store(SEED);
    let cat = catalog();
    std::fs::write(d.path().join(petstore::licenses::EDITION_FILE), "free\n").unwrap();
    let ag = s.auto_grant_starter(&cat).unwrap();
    assert!(ag.locked, "渠道文件 free = 首启即锁 ⇒ 送免费名单");
    assert_eq!(ag.grant.added.len(), STARTER_ITEMS.len());

    // 升级面：权益行有 FK，content_packs 必须先有（形制同上一条 ㉞ 测）。
    s.conn()
        .execute(
            "INSERT INTO content_packs(id, title, kind, store, pack_path) VALUES
             ('opet_full','完整版','pets','free','license/opet_full')",
            [],
        )
        .unwrap();
    petstore::licenses::record_entitlement(
        s.conn(),
        petstore::licenses::FULL_EDITION_PACK,
        "redeem:code",
        None,
        2,
    )
    .unwrap();
    let up = s.auto_grant_starter(&cat).unwrap();
    assert!(!up.locked, "opet_full active ⇒ 同一条调用解回 full");
    assert_eq!(
        up.grant.added.len(),
        PAID_STARTER_ITEMS.len() - STARTER_ITEMS.len(),
        "升级 = 净追加 6 件（幂等逐件，免费 9 件进 already）: {up:?}"
    );
    assert_eq!(up.grant.already.len(), STARTER_ITEMS.len());
}

/// 名单的另一半：**九件全在抽卡池里**（拍板「全都留池」）。
/// 出池件当开局礼物 = 免费用户白拿一件抽不到的东西 ⇒ 那条在册红线在这里钉着，
/// 而不是靠"目录 30 件恰好全在池内"这个当前事实顺带成立。
///
/// 顺带量两件配件的槽位形状：起手六件 = 3 `head`（每宠一顶）+ 2 `hand` + 1 `back`
/// ⇒ 同一只本体身上两件配件永不撞槽。**"每件 fits 哪只本体"这半在目录里没有**
/// （`fits` 只在 `accessory.json`，而素材不入库）⇒ 那半归 `tools/free_pack.sh` 的运行时闸。
#[test]
fn starter_items_are_all_in_the_pool_and_the_hats_do_not_collide() {
    let cat = catalog();
    let mut slots: Vec<(&'static str, usize)> = Vec::new();
    let mut heads = 0;
    let mut bodies = 0;
    for (kind, id) in STARTER_ITEMS {
        assert!(
            cat.is_pool_item(id),
            "{id} 是免费档开局礼物而不在池里 ⇒ 白拿一件抽不到的东西"
        );
        let item = cat.find(id).expect("起手件必须在册目录里");
        assert_eq!(item.kind, kind, "{id} 的 kind 与清单不符");
        match kind {
            ItemKind::Pet => bodies += 1,
            ItemKind::Accessory => {
                let slot = item
                    .slot
                    .map(|s| s.as_str())
                    .unwrap_or_else(|| panic!("{id} 在目录里没有 slot ⇒ 挂点缺失"));
                if slot == "head" {
                    heads += 1;
                }
                match slots.iter_mut().find(|(s, _)| *s == slot) {
                    Some((_, n)) => *n += 1,
                    None => slots.push((slot, 1)),
                }
            }
        }
    }
    assert_eq!(bodies, 3, "起手本体 = 3 只");
    assert_eq!(heads, 3, "每宠一顶帽子 ⇒ head 恰好 3 件");
    slots.sort();
    assert_eq!(
        slots,
        [("back", 1), ("hand", 2), ("head", 3)],
        "槽位分布变了就是名单变了 ⇒ 先看这份表再改断言"
    );
}

#[test]
fn starter_stays_outside_the_audit_chain() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    s.pull(&p, &cat, BANNER, 1).unwrap();
    let len_before = s.meta_get(AUDIT_LEN_KEY).unwrap().unwrap();
    let head_before = s.meta_get(AUDIT_HEAD_KEY).unwrap().unwrap();

    s.grant_starter(&cat).unwrap();

    assert_eq!(s.meta_get(AUDIT_LEN_KEY).unwrap().unwrap(), len_before);
    assert_eq!(s.meta_get(AUDIT_HEAD_KEY).unwrap().unwrap(), head_before);
    assert_eq!(
        s.verify(&cat, PROFILE, BANNER).unwrap().len,
        1,
        "赠送之后整链仍验得过"
    );
}

#[test]
fn starter_does_not_loosen_the_pack_pool_gate() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    s.grant_starter(&cat).unwrap();
    // 赠送发的是池内件；装包那条路对同一个 id 仍必须拒绝 ⇒ 两条路径各守各的。
    let err = s
        .grant_pack_items("demo_01", &cat, &[(ItemKind::Pet, "rabbit".to_string())])
        .unwrap_err();
    assert!(
        matches!(err, petstore::db::StoreError::PackItemInGachaPool(_)),
        "赠送不该把装包的池门禁松开: {err}"
    );
}

#[test]
fn starter_skips_an_already_owned_item_without_rewriting_it() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    s.conn()
        .execute(
            "INSERT INTO inventory(kind, item_id, count, duplicates, obtained_at, obtained_from)
             VALUES ('pet', 'rabbit', 1, 0, 0, 'test:pre')",
            [],
        )
        .unwrap();
    let g = s.grant_starter(&cat).unwrap();
    assert_eq!(g.already, vec!["pet/rabbit".to_string()]);
    assert_eq!(
        g.added.len(),
        STARTER_ITEMS.len() - 1,
        "除已拥有那件外照发: {g:?}"
    );
    assert_eq!(s.item_count("rabbit").unwrap(), 1);
    let from: String = s
        .conn()
        .query_row(
            "SELECT obtained_from FROM inventory WHERE item_id = 'rabbit'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(from, "test:pre", "已拥有那件的来源不许被赠送改写");
}

#[test]
fn starter_rolls_back_when_the_catalog_lacks_an_item() {
    let (_d, mut s) = store(SEED);
    let mut cat = catalog();
    cat.items.retain(|i| i.id != "bear");
    let err = s.grant_starter(&cat).unwrap_err();
    assert!(
        matches!(err, petstore::db::StoreError::UnknownItem(_)),
        "该点名缺的是哪一件: {err}"
    );
    assert!(
        s.owned().unwrap().is_empty(),
        "缺件 ⇒ 整笔回滚，合规那五件也一个字不写"
    );
}

/// 赠送写在账本外，而 `duplicate` 是按真实库存算的 ⇒ 重放起点必须带上那些件。
/// 正反两半一起才算数：只写正的那一半，可能是"这 30 抽刚好没抽到赠送件"的假绿。
#[test]
fn starter_then_pull_replays_only_because_the_replay_knows_off_ledger_ownership() {
    let (_d, mut s) = store(SEED);
    let cat = catalog();
    let p = GachaParams::V1;
    s.grant_starter(&cat).unwrap();
    s.pull(&p, &cat, BANNER, 30).unwrap();

    let rows = s.rows(PROFILE, BANNER).unwrap();
    let starter_ids: Vec<&str> = STARTER_ITEMS.iter().map(|(_, id)| *id).collect();
    assert!(
        rows.iter()
            .any(|r| r.duplicate && starter_ids.contains(&r.item_id.as_str())),
        "这 30 抽必须真的重复抽到一件已赠送的件，否则下面两半都测不到东西"
    );

    assert_eq!(s.verify(&cat, PROFILE, BANNER).unwrap().len, 30);

    let records: Vec<_> = rows
        .iter()
        .map(PullRow::to_record)
        .collect::<Result<_, _>>()
        .unwrap();
    let err =
        petcore::gacha::verify_replay(s.seed(), &p, &cat, &records, &petcore::gacha::Owned::new())
            .expect_err("起点传空集就该红 —— 这才是上面那条绿的理由");
    assert!(
        matches!(
            err,
            petcore::gacha::AuditError::ReplayMismatch {
                field: "duplicate",
                ..
            }
        ),
        "该红在 duplicate 上: {err}"
    );
}

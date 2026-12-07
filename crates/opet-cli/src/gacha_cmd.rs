//! M3 的命令行面：`gacha-sim` / `catalog` / `pull` / `redeem` / `starter` / `audit` / `license`。
//!
//! 与 `overlay` 一样**自己返回退出码**，不走 `main.rs` 的 `Result<(), String>` 通道 ——
//! 因为其中几条命令的"失败"是**门禁判红**（`gacha-sim` 偏差超限、`pull --currency real_money`
//! 被红线挡下），那是要给 CI `grep` 的干净输出，不该附带一坨 usage。
//!
//! 参数解析继续 hand-rolled `--k v`（与 `sim`/`overlay` 同一套），**不引 clap**：
//! 本项目的口径是"少一个依赖就少一个许可证要核的地方"（D8 的 allowlist）。

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use petcore::gacha::sim::{
    BASE_SIGMA, BaseCheck, CHI2_CRITICAL_MILLIONTHS, EFFECTIVE_HORIZON, Fit, MAX_DEV_MILLIONTHS,
    Observed, effective_rates, simulate,
};
use petcore::gacha::{
    Catalog, ChainReport, DEFAULT_RATES_JSON, GachaParams, ItemKind, Owned, Rarity, Rates,
    RatesFile, disclose, hex, verify_chain, verify_chain_anchored, verify_replay,
};
use petstore::ledger::PullRow;
use petstore::{DbPath, Store, StoreError};

use crate::{ints, word};

pub const USAGE: &str = "\
M3 可用（headless，不碰显示服务器）：
  opet gacha-sim [--pulls N] [--seed S] [--seeds K] [--catalog FILE] [--rates-file FILE] [--basis N]
      概率门禁：实测分布 vs 公示综合概率（马氏链精确期望，不掷骰）。
      末行 GATE … result=PASS/FAIL，判红即非零退出。
      0.15% 这条门禁按 100 万抽定标（n=10⁶ 时四档的裕量按标准差计 = N 3.0 / R 4.9 / SR 4.6 /
      SSR 8.3 个 SD ⇒ N 最先撞线）：把 --pulls 调小属于冒烟，判红可能只是抽样噪声，不要当回归。
      --seeds K>1 时改为跑 K 个独立 seed 的散布诊断（明确标注非门禁，退出码恒 0）
  opet catalog rates [--out crates/petcore/assets/gacha/rates.json] [--basis N] [--catalog FILE]
      从引擎生成概率公示（含逐件概率）。不写 --out 就打 stdout。
      公示是推导产物，不许手改：改了参数没重跑，gacha-sim 与单测两头都会红
  opet catalog validate [--catalog FILE] [--strict-assets] [--inv] [--assets-root DIR]
      结构校验目录。两个开关**量的不是同一件事**，别混用：
      --strict-assets = 开发树口径：逐条查 catalog 里那串 `manifest_path` 字符串指向的文件
      （它指向仓库/临时目录，**不对玩家负责**；配件名还是旧的 `item.json` 那一族）
      --inv = INV 门禁（FLOW §3）：池内每一件都要在**加载器真的会读的源**上解析得出
      （清单可解析 + 清单声明的 sheet 在）。缺的逐件点名 id 与要装的包名。
      ⚠ **一台从没装过包的机器上这条必然大面积红 —— 那是它在正常工作，别去'修绿'它**；
      红 = 现在开抽就可能抽到一件加载不出来的东西。--assets-root 额外把开发态 assets/ 当内置源查。
      末行 GATE inv pool=N ok=N missing=N result=PASS/FAIL，判红即非零退出
  opet pull --count N [--banner ID] [--db PATH] [--dry-run] [--currency NAME] [--seed S] [--allow-reseed]
      抽取并落账本。--dry-run 走内存库：不建库、不写盘、不扣币。
      --currency 一律拒绝（红线 1：随机数不许被真钱驱动），拒绝即 SCHEMA_ERROR。
      --seed 会清空账本与库存（换 seed 后旧链必然验不过），所以必须配 --allow-reseed
  opet redeem --item ID [--db PATH]
      碎片商店自选 SSR（价 = 公示 ssr_redeem_cost）。不掷骰 ⇒ 不进抽取链
  opet starter --db FILE
      开箱赠送免费档名单（3 只 N 档本体 + 每宠两件配件 = 6 件，名单见 packs/free_roster.txt）。
      幂等；不掷骰 ⇒ 不进 gacha_pull，也不进审计链。
      --db 必填：这条路写库存，而写默认存档另有 --allow-default-archive 那道闸
  opet audit verify [--db PATH | --file FILE --seed S] [--expect-head HEX] [--banner ID] [--account NAME]
      链完整性 + 重放。带 --file 时**完全不吃数据库**：第三方只需导出文件 + seed + 公示参数
      --expect-head HEX 给链尾锚点（`opet pull` 打印的 head=）。**不给就查不出截尾**：
      哈希链只让每条记住上一条，删掉末尾几行剩下的部分照样自洽 ⇒ 只验'没被改'，不验'没被删'
  opet audit export --out FILE [--db PATH] [--banner ID] [--account NAME]
      导出 JSONL 账本
  opet license status --db PATH
      只读版本事实，六行 k=v：账本里的 edition 标记 / opet_full 权益 / 同目录那枚渠道文件 /
      落盘判定 / 绑定的身份 / 上次清单水位线；㊿ 起再加两行 = 自动那扇窗开没开（watch=）
      与上次**试着**自动拉取是什么时候（attempt=）。**一个字都不写** ⇒ 查版本不会把免费档
      账本改脏（D17 ㉚）
  opet license mark-free --db PATH
      把这份账本标成免费版（= 抽卡不落盘）。**幂等**：已有标记 ⇒ 打「照旧」并退 0，绝不改写
      只有向下方向，所以不需要 --allow-default-archive 那类破坏性门禁：
      解锁走 entitlements 的 opet_full 行（`opet pack install` 落的），不走这条命令
  opet license link --db PATH [--itch USER] [--email EMAIL]
      绑定 itch 身份 = ㊾ 权益清单的对表键。用户名存小写形；邮箱**现算内层哈希即丢弃**，
      明文邮箱不落盘。重跑 = 覆盖（「再说一遍我是谁」），link 不解绑（解绑语义未拍板）
  opet license sync --db PATH [--file MANIFEST | --url URL] [--dry-run] [--force] [--trust-key PUB]
      吃签名权益清单：parse（三道闸）→ 验签（旁挂 `<文件>.minisign`，信任根 = keys.rs 表）→
      apply（重放闸 → 归约 → 落账）。购买 ⇒ opet_full active；退款 ⇒ 撤销（「立刻撤」的知悉渠道）
      清单来源三档 = --file / --url / 都不给（吃上次登记的地址）。各给一份或都不给而本机没登记 = 点名拒
      --url = 本机 CLI 这一路的联网口（Linux 交付面唯一；Windows 装机面走 GUI 内的系统栈）：
      https-only、connect 5 s、总 15 s、单文件 1 MiB 上限，抓 `<url>` 与 `<url>.minisign` 两件
      成功且非 --dry-run ⇒ 顺手登记这个地址（此后 bare sync 免参、`opet overlay` 启动顺带有的可查）
      --dry-run 只归约打印不写库（**也不登记**）；--force 越过旧清单重放闸（点名用）；--trust-key 追加一枚
      补充信任根（测试/预发用，会打警示行；正式清单须由 keys.rs 登记的官方钥签）
      汇总行 = `license sync granted=N revoked=M untouched=K stale=S sha=HEX`（人读细节各成一行）
  opet license unwatch --db PATH
      取消清单地址的登记（= sync 那次顺手登记的反操作）。只删那一行：水位线、权益账、身份绑定照旧
      没登记过时同样退 0 并播报「本来就没登记过」⇒ 幂等，不是错

写默认存档（$XDG_DATA_HOME/opet/opet.db）需要 --allow-default-archive 或
OPET_ALLOW_DEFAULT_ARCHIVE=1，否则报 DefaultArchiveNotAllowed ⇒ 随手一条命令写脏真存档。
OPET_DB 环境变量与 --db 等价，--db 优先。
";

/// 一条命令的走向：`Ok(())` = 0，`Err(code)` = 已自行打印原因并定好退出码。
type Cmd = Result<(), ExitCode>;

fn fail(reason: &str) -> ExitCode {
    eprintln!("错误: {reason}");
    ExitCode::FAILURE
}

/// 红线 4 的 CLI 落点：`--currency` 这个**参数本身**就是非法的。
///
/// 故意**不去解析**这个值：一旦 `Currency::parse("real_money")` 之类的东西存在，
/// 它就迟早被别处调用，"真钱驱动随机数"于是有了合法路径。这里只做字符串拒绝。
/// 输出逐字含 `SCHEMA_ERROR`（§10.2:960），CI 可以 grep 而不是靠退出码猜。
fn refuse_currency(raw: &str) -> ExitCode {
    eprintln!(
        "SCHEMA_ERROR: --currency={raw} 被拒绝。抽取的驱动货币由 `gacha_banner.currency` \
         的 CHECK 固定为 companion_time/shards，真钱不能驱动随机数（硬约束 1）。 \
         要买内容请走明码标价的确定性内容包（`content_packs.price_cents`）。"
    );
    ExitCode::FAILURE
}

pub fn dispatch(argv: &[String]) -> ExitCode {
    let cmd = argv.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = argv.iter().skip(1).cloned().collect();
    match dispatch_inner(cmd, &rest) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

/// `dispatch` 的第一参数是命令名（`gacha-sim`/`catalog`/…），`other` 分支的报错要提它。
fn dispatch_inner(cmd: &str, args: &[String]) -> Cmd {
    match cmd {
        "gacha-sim" => gacha_sim(args),
        "catalog" => catalog(args),
        "pull" => pull(args),
        "redeem" => redeem(args),
        "starter" => starter(args),
        "audit" => audit(args),
        "license" => license(args),
        other => Err(fail(&format!(
            "未知的 {cmd} 参数: {other}（可用：gacha-sim, catalog, pull, redeem, starter, audit, license）"
        ))),
    }
}

struct Flags {
    pulls: u64,
    seed: u64,
    seed_explicit: bool,
    seeds: u64,
    count: u32,
    count_explicit: bool,
    banner: String,
    account: String,
    db: Option<PathBuf>,
    out: Option<PathBuf>,
    file: Option<PathBuf>,
    catalog: Option<PathBuf>,
    rates_file: Option<PathBuf>,
    item: Option<String>,
    currency: Option<String>,
    basis: u64,
    expect_head: Option<String>,
    dry_run: bool,
    strict_assets: bool,
    /// INV 门禁（FLOW §3 推论 2）：`catalog validate --inv`。判定本体在 `petstore::pack::inv_check`。
    inv: bool,
    /// 开发态那份 `assets/`（内置侧源）。**只跟 `--inv` 一起用**，单独给就拒绝（假开关）。
    assets_root: Option<PathBuf>,
    allow_default: bool,
    allow_reseed: bool,
    verbose: bool,
    /// ㊾ license link：itch 用户名（存库前小写化）。
    itch: Option<String>,
    /// ㊾ license link：明文邮箱，只路过命令行到哈希函数，永不落盘。
    email: Option<String>,
    /// ㊾ license sync：清单 URL（https-only，本机 CLI 这一路的联网口；Windows 装机面那扇
    /// 系统窗在 `overlay-win32::net`，两家的信任根分野登记在 DESIGN ㊿）。
    url: Option<String>,
    /// ㊾ license sync：越过旧清单重放闸。
    force: bool,
    /// ㊾ license sync：补充信任根（.pub.minisign 路径；测试/预发用）。
    trust_key: Option<PathBuf>,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            pulls: EFFECTIVE_HORIZON,
            seed: 1,
            seed_explicit: false,
            seeds: 0,
            count: 1,
            count_explicit: false,
            banner: petstore::DEFAULT_BANNER.to_string(),
            account: petstore::DEFAULT_PROFILE.to_string(),
            db: None,
            out: None,
            file: None,
            catalog: None,
            rates_file: None,
            item: None,
            currency: None,
            basis: EFFECTIVE_HORIZON,
            expect_head: None,
            dry_run: false,
            strict_assets: false,
            inv: false,
            assets_root: None,
            allow_default: false,
            allow_reseed: false,
            verbose: false,
            itch: None,
            email: None,
            url: None,
            force: false,
            trust_key: None,
        }
    }
}

fn parse_flags(args: &[String]) -> Result<Flags, String> {
    let mut f = Flags::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pulls" => f.pulls = ints(args, &mut i, "--pulls")?,
            "--basis" => f.basis = ints(args, &mut i, "--basis")?,
            "--seed" => {
                f.seed = ints(args, &mut i, "--seed")?;
                f.seed_explicit = true;
            }
            "--seeds" => f.seeds = ints(args, &mut i, "--seeds")?,
            "--count" => {
                let n = ints(args, &mut i, "--count")?;
                f.count = u32::try_from(n).map_err(|_| format!("--count 最大 u32，实得 {n}"))?;
                f.count_explicit = true;
            }
            "--banner" => f.banner = word(args, &mut i, "--banner")?,
            "--account" => f.account = word(args, &mut i, "--account")?,
            "--db" => f.db = Some(PathBuf::from(word(args, &mut i, "--db")?)),
            "--out" => f.out = Some(PathBuf::from(word(args, &mut i, "--out")?)),
            "--file" => f.file = Some(PathBuf::from(word(args, &mut i, "--file")?)),
            "--catalog" => f.catalog = Some(PathBuf::from(word(args, &mut i, "--catalog")?)),
            "--rates-file" => {
                f.rates_file = Some(PathBuf::from(word(args, &mut i, "--rates-file")?))
            }
            "--item" => f.item = Some(word(args, &mut i, "--item")?),
            "--expect-head" => f.expect_head = Some(word(args, &mut i, "--expect-head")?),
            "--currency" => f.currency = Some(word(args, &mut i, "--currency")?),
            "--dry-run" => f.dry_run = true,
            "--strict-assets" => f.strict_assets = true,
            "--inv" => f.inv = true,
            "--assets-root" => {
                f.assets_root = Some(PathBuf::from(word(args, &mut i, "--assets-root")?))
            }
            "--allow-default-archive" => f.allow_default = true,
            "--allow-reseed" => f.allow_reseed = true,
            "--verbose" => f.verbose = true,
            "--itch" => f.itch = Some(word(args, &mut i, "--itch")?),
            "--email" => f.email = Some(word(args, &mut i, "--email")?),
            "--url" => f.url = Some(word(args, &mut i, "--url")?),
            "--force" => f.force = true,
            "--trust-key" => f.trust_key = Some(PathBuf::from(word(args, &mut i, "--trust-key")?)),
            other => return Err(format!("未知选项: {other}")),
        }
        i += 1;
    }
    Ok(f)
}

/// M3 与 M4 的包命令共用这一只（`opet pack install/verify` 的池内冲突判定要同一份目录，
/// 否则"随机池"就有了两个定义）。
pub(crate) fn load_catalog(explicit: Option<&Path>) -> Result<Catalog, String> {
    match explicit {
        None => Catalog::default_v1().map_err(|e| e.to_string()),
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| format!("读目录 {} 失败: {e}", p.display()))?;
            let c = Catalog::from_json(&text).map_err(|e| e.to_string())?;
            c.validate().map_err(|e| e.to_string())?;
            Ok(c)
        }
    }
}

// ---- gacha-sim ----

fn fmt_pair(key: &str, v: u64) -> String {
    format!("{key}{v}")
}

/// 门禁行的唯一打印处。`tag` 让单 seed 与散布诊断共用同一套键名（CI 只 grep 一种写法）。
fn print_fit(tag: &str, obs: &Observed, fit: &Fit, elapsed_s: f64) {
    println!(
        "{tag} pulls={} counts={}{}{}{}",
        obs.pulls,
        obs.counts[Rarity::N.index()],
        fmt_pair(" R=", obs.counts[Rarity::R.index()]),
        fmt_pair(" SR=", obs.counts[Rarity::SR.index()]),
        fmt_pair(" SSR=", obs.counts[Rarity::SSR.index()]),
    );
    println!(
        "{tag} published={}{}{}{}",
        fit.published[0],
        fmt_pair(" R=", fit.published[1] as u64),
        fmt_pair(" SR=", fit.published[2] as u64),
        fmt_pair(" SSR=", fit.published[3] as u64),
    );
    println!(
        "{tag} dev_N={} dev_R={} dev_SR={} dev_SSR={} unit=millionths gate={MAX_DEV_MILLIONTHS} worst={}",
        fit.dev_millionths[0],
        fit.dev_millionths[1],
        fit.dev_millionths[2],
        fit.dev_millionths[3],
        fit.worst_dev(),
    );
    println!(
        "{tag} chi2={:.6} chi2_millionths={} gate_millionths={CHI2_CRITICAL_MILLIONTHS} p={:.6} (p 仅诊断)",
        fit.chi2(),
        fit.chi2_millionths,
        fit.p_value(),
    );
    if elapsed_s > 0.0 {
        println!(
            "{tag} throughput={:.0} pulls/s wall={elapsed_s:.3}s",
            obs.pulls as f64 / elapsed_s.max(1e-9)
        );
    }
}

fn gacha_sim(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
    let params = GachaParams::V1;
    // 参照物 = 公示的那一列。先读**仓库里那份文件**：要验的是"公示说的话"，
    // 不是"参数此刻算出的话"。文件与参数不一致时这里就红，不用等 disclose 的单测。
    let published =
        published_column(&params, f.basis, f.rates_file.as_deref()).map_err(|e| fail(&e))?;

    if f.seeds > 1 {
        return spread(&params, &catalog, &published, &f);
    }
    if f.pulls == 0 {
        return Err(fail("--pulls 至少 1"));
    }

    let started = std::time::Instant::now();
    let obs = simulate(&params, &catalog, f.seed, f.pulls).map_err(|e| fail(&e.to_string()))?;
    let wall = started.elapsed().as_secs_f64();
    let fit = Fit::new(obs.counts, obs.pulls, &published);
    let base = BaseCheck::run(&obs.base_counts, obs.base_pulls, &params.rates);

    println!(
        "gacha-sim seed={} catalog={} banner={} basis={} max_dev_millionths={MAX_DEV_MILLIONTHS}",
        f.seed, catalog.id, catalog.banner_id, f.basis
    );
    print_fit("gacha-sim", &obs, &fit, wall);
    println!(
        "gacha-sim base_subset={} base_N={} base_R={} base_SR={} base_SSR={} sigma={BASE_SIGMA} ok={}",
        obs.base_pulls,
        obs.base_counts[0],
        obs.base_counts[1],
        obs.base_counts[2],
        obs.base_counts[3],
        base.ok(),
    );
    println!(
        "gacha-sim floor_hits={} hard_pity_hits={} max_pity={} duplicates={} shards={}",
        obs.floor_hits, obs.hard_pity_hits, obs.max_since_ssr, obs.duplicates, obs.shards
    );
    let pass = fit.dev_ok() && fit.chi2_ok() && base.ok() && obs.total() == obs.pulls;
    println!(
        "GATE dev_ok={} chi2_ok={} base_ok={} total_ok={} result={}",
        fit.dev_ok(),
        fit.chi2_ok(),
        base.ok(),
        obs.total() == obs.pulls,
        if pass { "PASS" } else { "FAIL" },
    );
    if pass { Ok(()) } else { Err(ExitCode::FAILURE) }
}

/// 散布诊断：K 个独立 seed，每个 `--pulls` 抽。**明确不是门禁**（它只回答两件事：
/// "<0.15% 不是这一个 seed 走运"，以及"逐 seed 的散布宽度是不是纯统计噪声"），退出码恒 0。
///
/// 单 seed 在 10⁵ 抽上超 0.15% 是**预期的**（N 档 SD 就有 1550 百万分位），所以判读看
/// `pooled` 那一行（K×N 抽合并后的同一条门禁），`seeds_over_gate` 只提供"噪声量级"的印象。
fn spread(params: &GachaParams, catalog: &Catalog, published: &Rates, f: &Flags) -> Cmd {
    println!(
        "spread seeds={} pulls_each={} NON-GATE diagnostic",
        f.seeds, f.pulls
    );
    let mut worst = 0u64;
    let mut chi2_max = 0f64;
    let mut min_ssr = u64::MAX;
    let mut max_ssr = 0u64;
    let mut over = 0u64;
    // 汇总不是"平均各 seed 的偏差"，而是把计数直接加起来再跑同一条门禁：
    // K×N 抽合起来就是 K×N 次独立试验，`Fit` 的 SD 自动按总抽数算，判读不用换算。
    let mut pooled = [0u64; 4];
    for k in 1..=f.seeds {
        let obs = simulate(params, catalog, k, f.pulls).map_err(|e| fail(&e.to_string()))?;
        let fit = Fit::new(obs.counts, obs.pulls, published);
        println!(
            "  seed={} dev_N={} dev_R={} dev_SR={} dev_SSR={} worst={} chi2={:.4}",
            k,
            fit.dev_millionths[0],
            fit.dev_millionths[1],
            fit.dev_millionths[2],
            fit.dev_millionths[3],
            fit.worst_dev(),
            fit.chi2(),
        );
        worst = worst.max(fit.worst_dev());
        chi2_max = chi2_max.max(fit.chi2());
        min_ssr = min_ssr.min(obs.counts[Rarity::SSR.index()]);
        max_ssr = max_ssr.max(obs.counts[Rarity::SSR.index()]);
        if !fit.dev_ok() {
            over += 1;
        }
        for (t, c) in obs.counts.iter().enumerate() {
            pooled[t] += c;
        }
    }
    let total = f.pulls * f.seeds;
    let pool = Fit::new(pooled, total, published);
    println!(
        "spread pooled pulls={total} dev_N={} dev_R={} dev_SR={} dev_SSR={} worst={} gate={MAX_DEV_MILLIONTHS} chi2={:.4}",
        pool.dev_millionths[0],
        pool.dev_millionths[1],
        pool.dev_millionths[2],
        pool.dev_millionths[3],
        pool.worst_dev(),
        pool.chi2(),
    );
    // 二项 SD 只用来判读跨度（float 不进任何门禁）。
    let expected = f.pulls * published.ssr as u64 / 1_000_000;
    let p = published.ssr as f64 / 1e6;
    let sigma = (f.pulls as f64 * p * (1.0 - p)).sqrt();
    println!(
        "spread per_seed_worst={worst} chi2_max={chi2_max:.4} seeds_over_gate={over}/{} ssr_span={min_ssr}..{max_ssr} expected={expected} sigma={sigma:.1} 跨度/SD={:.2}",
        f.seeds,
        (max_ssr.saturating_sub(min_ssr)) as f64 / sigma.max(1.0),
    );
    Ok(())
}

/// 门禁参照列的取法：**公示声明优先**（内嵌的那份，或 `--rates-file` 指定的那份）。
/// [`Published::check`] 会把声明与"参数现算的引擎输出"整份比对，于是改了参数没重跑
/// `catalog rates` 时 CLI 也是红的（不留"只有单测能发现"的缝）。
///
/// 只有当调用方显式要求别的视界（`--basis`）时才退回"按视界现算"，并且**必须打提示**：
/// 那一列此时比的是期望自洽，不再是"公示说的话"。
fn published_column(
    params: &GachaParams,
    basis: u64,
    explicit: Option<&Path>,
) -> Result<Rates, String> {
    let from_file;
    let text: &str = match explicit {
        Some(p) => {
            from_file = std::fs::read_to_string(p)
                .map_err(|e| format!("读公示文件 {} 失败: {e}", p.display()))?;
            &from_file
        }
        None => DEFAULT_RATES_JSON,
    };
    let decl = RatesFile::read(text)?;
    let effective = decl.check(params)?;
    if basis != decl.basis_pulls {
        eprintln!(
            "提示: --basis {basis} 与公示文件的视界 {} 不同 ⇒ 参照列改为按 {basis} 抽视界现算。\
             此时这一列只能证明期望自洽；要验公示请用默认视界（{}）。",
            decl.basis_pulls, decl.basis_pulls
        );
        return Ok(effective_rates(params, basis));
    }
    Ok(effective)
}

// ---- catalog ----

fn catalog(args: &[String]) -> Cmd {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    match sub {
        "rates" => catalog_rates(&rest),
        "validate" => catalog_validate(&rest),
        other => Err(fail(&format!(
            "未知的 catalog 子命令: {other}（可用：rates, validate）"
        ))),
    }
}

fn catalog_rates(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
    let file = disclose::build(&GachaParams::V1, &catalog, f.basis).map_err(|e| fail(&e))?;
    let json = file.to_json();
    match &f.out {
        Some(p) => {
            // `--out rates.json`（裸文件名）的 parent 是 Some("")，对它 create_dir_all 会失败。
            if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("建目录 {} 失败: {e}", dir.display()))
                    .map_err(|e| fail(&e))?;
            }
            std::fs::write(p, &json).map_err(|e| fail(&format!("写 {} 失败: {e}", p.display())))?;
            println!(
                "catalog rates: 写入 {}（{} 字节，basis_pulls={}，items={}）",
                p.display(),
                json.len(),
                f.basis,
                file.items.len()
            );
        }
        None => print!("{json}"),
    }
    println!(
        "base N={} R={} SR={} SSR={} ({} {} {} {})",
        file.base.n,
        file.base.r,
        file.base.sr,
        file.base.ssr,
        file.base_percent.n,
        file.base_percent.r,
        file.base_percent.sr,
        file.base_percent.ssr,
    );
    println!(
        "effective N={} R={} SR={} SSR={} ({} {} {} {}) method={}",
        file.effective.n,
        file.effective.r,
        file.effective.sr,
        file.effective.ssr,
        file.effective_percent.n,
        file.effective_percent.r,
        file.effective_percent.sr,
        file.effective_percent.ssr,
        file.method
    );
    Ok(())
}

fn catalog_validate(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    // `--assets-root` 只对 `--inv` 有意义 ⇒ 单独给就拒绝，不留"写了却没人读"的开关（假开关那一族）。
    let root_arg: Option<&Path> = match (&f.assets_root, f.inv) {
        (Some(_), false) => {
            return Err(fail(
                "--assets-root 只在 --inv 下有用（它给的是那条内置源）",
            ));
        }
        (_, true) => f.assets_root.as_deref(),
        (None, false) => None,
    };
    let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
    // 两个数一起打（㉚）：`items` = 目录件数（收藏册那一面认得的），
    // `pool` = 抽卡池件数（抽样与公示认得的）。名单翻转日之前两者恒等，
    // 只打一个数会让翻转那天读成"目录被改坏了"。
    println!(
        "catalog validate: id={} banner={} items={} pool={} pets={} accessories={} pool_pets={} pool_accessories={}",
        catalog.id,
        catalog.banner_id,
        catalog.items.len(),
        catalog.pool_count(),
        catalog.pets().count(),
        catalog.accessories().count(),
        catalog
            .pool_items()
            .filter(|i| i.kind == ItemKind::Pet)
            .count(),
        catalog
            .pool_items()
            .filter(|i| i.kind == ItemKind::Accessory)
            .count()
    );
    for r in Rarity::ALL {
        println!(
            "  {r:<3} pool_items={} catalog_items={} pool_weight={}",
            catalog.pool_items_of(r).count(),
            catalog.items_of(r).count(),
            catalog.total_weight(r)
        );
    }
    if f.strict_assets {
        // §9.2 第 22 条（用户 2026-11-07 拍板 = B）：**口径边界写在清单前面**，因为这一串
        // `MISSING` 长得和 `--inv` 的红一模一样，而它回答的是另一个问题。
        println!(
            "  ⚠ 以下逐条查的是 catalog 里那串 `manifest_path` **字符串**（开发树口径：\
             它指向仓库/临时目录，不对玩家负责）⇒ \"这件能不能加载\"请看 `--inv`"
        );
        let mut missing = 0usize;
        for item in &catalog.items {
            match &item.manifest_path {
                Some(p) if !Path::new(p).exists() => {
                    println!("  MISSING {} → {p}", item.id);
                    missing += 1;
                }
                None => {
                    println!("  NO_MANIFEST {}", item.id);
                    missing += 1;
                }
                _ => {}
            }
        }
        if missing > 0 {
            return Err(fail(&format!(
                "{missing} 件物品缺可用资产（这条判的是开发树里的路径；装到玩家机器上之后\
                 那一轮该问 `opet catalog validate --inv`）"
            )));
        }
    }
    // ⚠ 这条与上面 `--strict-assets` **量的不是同一件事**：strict 查的是 catalog 里那串
    // `manifest_path` 字符串（历史口径，配件名还是旧的 `item.json`），`--inv` 查的是加载器
    // 真的会去读的那条源（内置 `assets/` + 装机后的资产根），并且逐件解析清单、按清单说的
    // 名字找 sheet。两者不一致时以 `--inv` 为准（FLOW §3）。
    if f.inv {
        let report =
            petstore::pack::inv_check(&petstore::paths::Env::from_process(), &catalog, root_arg);
        println!("catalog validate --inv sources={}", report.sources.len());
        for s in &report.sources {
            println!("  查 {s}");
        }
        for c in report.items.iter().filter(|c| !c.is_ok()) {
            for p in &c.problems {
                println!("  MISSING {}/{} ⇒ {p}", c.kind.as_str(), c.id);
            }
        }
        println!(
            "GATE inv {} sources={} result={}",
            report.summary(),
            report.sources.len(),
            if report.ok() { "PASS" } else { "FAIL" },
        );
        if !report.ok() {
            return Err(ExitCode::FAILURE);
        }
    }
    println!("catalog validate: OK");
    Ok(())
}

// ---- pull / redeem ----

fn open_store(f: &Flags) -> Result<Store, ExitCode> {
    let db = DbPath::resolve(f.db.as_deref());
    let allowed = f.allow_default || std::env::var_os(petstore::db::ALLOW_DEFAULT_ENV).is_some();
    let mut store = Store::open_with(&db, allowed).map_err(store_fail)?;
    if f.seed_explicit {
        // 换 seed 必须连带清账本（旧链的哈希与新 seed 对不上），所以这条是破坏性操作，
        // 不给 `--allow-reseed` 就拒绝 —— 绝不能让人以为"--seed 只是复放一次"。
        if !f.allow_reseed {
            return Err(fail(
                "--seed 会删除 gacha_pull / inventory / shards（换 seed 后旧审计链必然验不过）。 \
                 确实要重开一条链请加 --allow-reseed。",
            ));
        }
        store
            .reseed(f.seed)
            .map_err(|e| fail(&format!("重播种失败: {e}")))?;
    }
    Ok(store)
}

fn store_fail(e: StoreError) -> ExitCode {
    fail(&e.to_string())
}

fn pull(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    if let Some(raw) = &f.currency {
        return Err(refuse_currency(raw));
    }
    if f.count == 0 {
        return Err(fail("--count 至少 1"));
    }
    let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
    let params = GachaParams::V1;

    if f.dry_run {
        // 不碰磁盘、不扣币：只把"公示说了什么、引擎会给出什么"打出来（§10.2:949）。
        let published =
            published_column(&params, f.basis, f.rates_file.as_deref()).map_err(|e| fail(&e))?;
        let mut store = Store::in_memory().map_err(store_fail)?;
        if f.seed_explicit {
            // 内存库刚建、历史为空 ⇒ `--dry-run` 给 `--seed` 就是"照着这个 seed 复演一遍"，
            // 没有可丢的东西，所以这里不需要 `--allow-reseed`（真库上那条守卫照旧生效）。
            store.reseed(f.seed).map_err(store_fail)?;
        }
        store
            .install_catalog(&catalog)
            .map_err(|e| fail(&format!("装目录失败: {e}")))?;
        println!(
            "pull --dry-run banner={} count={} 内存库：不写盘、不扣币、进程退出即消失",
            f.banner, f.count
        );
        println!(
            "  公示 base N={} R={} SR={} SSR={} / effective N={} R={} SR={} SSR={}",
            params.rates.n,
            params.rates.r,
            params.rates.sr,
            params.rates.ssr,
            published.n,
            published.r,
            published.sr,
            published.ssr
        );
        let report = store
            .pull_for(&params, &catalog, &f.banner, &f.account, f.count)
            .map_err(store_fail)?;
        for line in report.lines() {
            println!("  {line}");
        }
        println!(
            "dry_run count={} N={} R={} SR={} SSR={} dup={} shards=+{} pity={} seed={}",
            f.count,
            report.count(Rarity::N),
            report.count(Rarity::R),
            report.count(Rarity::SR),
            report.count(Rarity::SSR),
            report.duplicates,
            report.shards_gained,
            report.outcomes.last().map(|o| o.pity_before).unwrap_or(0),
            store.seed()
        );
        return Ok(());
    }

    let mut store = open_store(&f)?;
    // ㉚ 与 GUI 同一个挂序：**先落标再判定**。少了这一句，装机后第一次用 CLI 抽卡会赶在
    // 宠物启动之前把抽卡写进本该不落盘的免费档账本（锁形同虚设 = 静默失败的产品病）。
    match store.materialize_edition() {
        Ok(marked) if marked.speaks() => eprintln!("pull: {}", marked.report()),
        Ok(_) => {}
        Err(e) => eprintln!("pull: 渠道标记落标失败（{e}）⇒ 不动账本，按现有标记判定"),
    }
    // ㉙ D17：与 GUI **同一判定、同一退化**（`licenses::pull_persist_locked`，fail-open 标记驱动）
    // ——「同名不同物」的防线：CLI 与宠物两条路对"免费版不落盘"必须说同一句话。
    // 锁 ⇒ 弃真库换内存库、照抽、stderr 点名（这是产品行为不是错误，退 0 不变）。
    match store.pull_persist_locked() {
        Ok(true) => {
            eprintln!(
                "pull: 免费版（edition=free 且无 opet_full 权益）⇒ 抽卡只体验、不落盘（D17）"
            );
            store = Store::in_memory().map_err(store_fail)?;
        }
        Ok(false) => {}
        Err(e) => eprintln!("pull: 版本判定失败（{e}）⇒ 按未锁处理（fail-open 同极），照常落盘"),
    }
    store
        .install_catalog(&catalog)
        .map_err(|e| fail(&format!("装目录失败: {e}")))?;
    let started = std::time::Instant::now();
    let report = store
        .pull_for(&params, &catalog, &f.banner, &f.account, f.count)
        .map_err(store_fail)?;
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    for line in report.lines() {
        println!("{line}");
    }
    println!(
        "pull banner={} account={} count={} seq={}..{} N={} R={} SR={} SSR={} dup={} shards=+{} balance={}",
        report.banner_id,
        report.profile_id,
        f.count,
        report.first_seq,
        report.last_seq,
        report.count(Rarity::N),
        report.count(Rarity::R),
        report.count(Rarity::SR),
        report.count(Rarity::SSR),
        report.duplicates,
        report.shards_gained,
        report.shards_after,
    );
    println!(
        "pull chain_len={} head={} seed={}",
        report.chain_len,
        report.head_hex,
        store.seed()
    );
    // §6.1"抽取不阻塞渲染"的口径：含 DB 写 + 双哈希的墙钟，**不含**建库迁移与装目录
    //（那是一次性的，混进来就不是抽取成本了）。
    let gate_ms = if f.count == 1 { 1.0 } else { 10.0 };
    let cold = report.chain_len == f.count as u64;
    let gate_ok = ms <= gate_ms;
    println!(
        "latency_ms={:.3} per_pull_ms={:.3} gate_ms={gate_ms} ok={} cold_start={cold} \
         (首库那一次带 WAL 建文件与 fsync，不作门禁判定，只报数)",
        ms,
        ms / f.count as f64,
        gate_ok || cold,
    );
    if f.verbose {
        let rep = store
            .verify(&catalog, &report.profile_id, &report.banner_id)
            .map_err(store_fail)?;
        println!("verify len={} head={}", rep.len, hex(&rep.head));
    }
    if gate_ok || cold {
        Ok(())
    } else {
        Err(ExitCode::FAILURE)
    }
}

fn redeem(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    let item = f
        .item
        .clone()
        .ok_or_else(|| fail("redeem 需要 --item ID"))?;
    let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
    let mut store = open_store(&f)?;
    store
        .install_catalog(&catalog)
        .map_err(|e| fail(&format!("装目录失败: {e}")))?;
    let balance = store
        .redeem_ssr(&GachaParams::V1, &catalog, item.as_str())
        .map_err(store_fail)?;
    println!(
        "redeem item={item} 碎片刻余={balance}（兑换不掷骰 ⇒ 不进 gacha_pull，也不进审计链；库存记 obtained_from='redeem:shards'）"
    );
    Ok(())
}

/// 开箱赠送（渠道感知，㉞；共享嘴重构随 ㉟）。`--db` 必填：这条路**写库存**，而写默认存档要另一道显式门禁。
///
/// 名单选择走 [`Store::auto_grant_starter`] = win32 首启自动送吃的同一张嘴
/// （先落标再判定，顺序与 `Gacha::connect` 同）：
/// `edition=free` 且无 active `opet_full` ⇒ 免费 9 件；否则 ⇒ full 15 件（5 本体 + 10 配件）。
fn starter(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    if f.db.is_none() {
        return Err(fail(
            "starter 会写库存 ⇒ 必须显式给 --db 绝对路径（缺省那条指向真实存档，由 \
             --allow-default-archive 单独守）。",
        ));
    }
    let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
    let mut store = open_store(&f)?;
    let ag = store
        .auto_grant_starter(&catalog)
        .map_err(|e| fail(&format!("赠送失败: {e}")))?;
    if ag.marked.speaks() {
        eprintln!("starter: {}", ag.marked.report());
    }
    let grant = ag.grant;
    println!(
        "starter 新增={} 已有={}（渠道 = {} 档；赠送不掷骰 ⇒ 不进 gacha_pull，也不进审计链；库存记 obtained_from='starter'）",
        grant.added.len(),
        grant.already.len(),
        if ag.locked { "free" } else { "full" },
    );
    for key in &grant.added {
        println!("  + {key}");
    }
    for key in &grant.already {
        println!("  = {key}（已在库里，count 不动）");
    }
    Ok(())
}

// ---- license（㉚ D17 版本事实） ----

/// 版本事实的 CLI 面：`status` 只读、`mark-free` 幂等且**只向下**。
///
/// 为什么要这条命令：装机之后"我这台的抽卡到底落不落盘"在盘上没有任何人话出口 ——
/// 三枚事实（账本里的 `license_state.edition` / `entitlements` 的 `opet_full` / 台账同目录
/// 那枚 `edition` 文件）分散在两处，而用户手里只有 `--db` 那一枚路径。
fn license(args: &[String]) -> Cmd {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    match sub {
        "status" => license_status(&rest),
        "mark-free" => license_mark_free(&rest),
        "link" => license_link(&rest),
        "sync" => license_sync(&rest),
        "unwatch" => license_unwatch(&rest),
        other => Err(fail(&format!(
            "未知的 license 子命令: {other}（可用：status, mark-free, link, sync, unwatch）"
        ))),
    }
}

/// ㊿ 关掉自动拉取那扇窗（Linux 侧的开关，与 win32 的 `--license-unwatch` 同一对语义）。
///
/// 为什么要有这一条：登记只发生在一次成功的 `--url` 拉取之后，若没有反向动作，用户的同意
/// 就只能靠手改 SQLite 来撤回 —— 同意门必须能关。删的是 `manifest_url` 一枚键，
/// **不动**水位线与已落权益账（关窗 ≠ 退款；那是产线那侧的事实）。
fn license_unwatch(args: &[String]) -> Cmd {
    let (store, _f) = license_store(args, "unwatch")?;
    let was_open = petstore::entitlements::watch_close(store.conn()).map_err(lic_fail)?;
    println!(
        "license unwatch watch=off（{}）",
        if was_open {
            "已删登记的清单地址；水位线与权益账照旧"
        } else {
            "本来就没登记过 ⇒ 幂等，没写任何一行"
        }
    );
    Ok(())
}

/// 五条都必带 `--db`，且**不许带会动库的开关**。
///
/// `--seed` 那一条不是形式主义：`open_store` 里它配 `--allow-reseed` 会删 `gacha_pull`/库存，
/// 而 `license status` 的全部承诺就是"一个字都不写" ⇒ 承诺写在 USAGE 上，闸门就得立在解析里。
/// `--force`/`--trust-key` 是 sync 专属 ⇒ 给别的子命令就点名拒（假开关比没开关坏：
/// 用户以为越过了闸，其实那条路根本没走）。
fn license_store(args: &[String], cmd: &str) -> Result<(Store, Flags), ExitCode> {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    if f.db.is_none() {
        return Err(fail(&format!(
            "license {cmd} 需要 --db FILE：版本是**某一份账本**的事实，而缺省那条指向真实存档 \
             （`DbPath::resolve` 的 XDG 档）。查版本也不该把默认存档扯进来。"
        )));
    }
    if f.seed_explicit || f.allow_reseed {
        return Err(fail(&format!(
            "license {cmd} 不重播种（--seed 会删账本与库存），也不接受这两个开关 \
             —— 这条命令族只读版本事实、写 edition/身份，或吃一份签过名的清单。"
        )));
    }
    if cmd != "sync" && (f.force || f.trust_key.is_some()) {
        return Err(fail(
            "--force/--trust-key 只属于 license sync（重放闸与信任根都在那一条路上）",
        ));
    }
    // ㊿ 清单来源旗的归属：`--url`/`--file` 是 sync 专属。给别的子命令带地址 = 用户以为
    // 登记上了，其实那条路根本不读它 ⇒ 静默忽略比当场点名坏（与上面那条同族理由）。
    if cmd != "sync" && (f.url.is_some() || f.file.is_some()) {
        return Err(fail(
            "--url/--file 只属于 license sync（清单来源与地址登记都在那一条路上）",
        ));
    }
    open_store(&f).map(|s| (s, f))
}

/// 只读那把尺的措辞出口（`licenses::Channel` → 一行给人看的话）。
fn channel_word(ch: &petstore::licenses::Channel, file: &Path) -> String {
    use petstore::licenses::Channel as C;
    match ch {
        C::Absent => format!("不在 {}", file.display()),
        C::Free => format!("在(free) {}", file.display()),
        C::Unrecognized(v) => format!("不认({v:?}) {}", file.display()),
        C::Unreadable(e) => format!("读不出({e}) {}", file.display()),
    }
}

fn lock_word(locked: bool) -> &'static str {
    if locked {
        "锁（免费版 ⇒ 抽卡只体验、不落盘）"
    } else {
        "不锁（抽卡落进这份账本）"
    }
}

/// `petstore::licenses` 那一族函数的错误是 `String`（不是 `StoreError`）⇒ 退出码另走一口，
/// 不许把 `store_fail` 拿来凑数（那会让"标记写不进去"报成"存档打不开"这种不相干的话）。
fn lic_fail(e: String) -> ExitCode {
    fail(&e)
}

/// `license status` 的正文 = **纯函数**（形状与措辞可在宿主测出来，命令本体只管打印）。
///
/// 为什么拆：这条命令的全部价值在于"读出来的四行是对的"，而打印在测例里读不回来。
/// 那格"渠道文件在场但账本未落标"的提示是**条件行** ⇒ 条件行必须由纯函数给，
/// 否则它有没有、什么时候出现，只能靠人盯 stdout。
fn status_lines(
    edition: Option<&str>,
    full: bool,
    channel: &petstore::licenses::Channel,
    file: &Path,
    locked: bool,
) -> Vec<String> {
    let mut out = vec![
        format!("license edition={}", edition.unwrap_or("无")),
        format!("license opet_full={}", if full { "active" } else { "无" }),
        format!("license channel={}", channel_word(channel, file)),
        format!("license pull_persist={}", lock_word(locked)),
    ];
    // 装机后还没开过宠物那一段：渠道文件在场、账本还没落标 ⇒ 判定读的是"无标记"= 不锁。
    // 这一格不许留白，否则 `status` 的正确回答会被读成"安装包写错了"。落标发生在判定前，
    // 而那条路只在 `Gacha::connect` 与 `opet pull` 里 —— 本命令**故意**不代劳 = 只读承诺。
    if !locked && edition.is_none() && matches!(channel, petstore::licenses::Channel::Free) {
        out.push(
            "license hint=渠道文件在场而账本未落标 ⇒ 下次起宠物或 `opet pull` 会在判定前落标，自此锁"
                .into(),
        );
    }
    out
}

fn license_status(args: &[String]) -> Cmd {
    let (store, _f) = license_store(args, "status")?;
    let dir = store
        .path()
        .expect("license_store 要求 --db ⇒ 台账必有目录")
        .parent();
    let edition =
        petstore::licenses::license_state_get(store.conn(), petstore::licenses::EDITION_KEY)
            .map_err(lic_fail)?;
    let full = petstore::licenses::full_edition_active(store.conn()).map_err(lic_fail)?;
    let channel = petstore::licenses::read_channel_file(dir);
    let locked = store.pull_persist_locked().map_err(lic_fail)?;
    for line in status_lines(
        edition.as_deref(),
        full,
        &channel,
        &dir.join(petstore::licenses::EDITION_FILE),
        locked,
    ) {
        println!("{line}");
    }
    // ㊾ 两行由命令本体补打（status_lines 的四行措辞族原样不动 = 既有判词的形状证人）：
    // 身份绑定与上次清单的水位线，都是 `license sync` 排障第一眼要看的东西。
    let id = petstore::entitlements::read_identity(store.conn()).map_err(lic_fail)?;
    let ident = match (id.user.as_deref(), id.email_inner.is_some()) {
        (Some(u), true) => format!("user={u}+email-hash"),
        (Some(u), false) => format!("user={u}"),
        (None, true) => "email-hash".into(),
        (None, false) => "未绑定".into(),
    };
    println!("license identity={ident}");
    let last = petstore::licenses::license_state_get(
        store.conn(),
        petstore::entitlements::LAST_MANIFEST_TS_KEY,
    )
    .map_err(lic_fail)?;
    let sig = petstore::licenses::license_state_get(
        store.conn(),
        petstore::entitlements::ENTITLEMENT_CACHE_SIG_KEY,
    )
    .map_err(lic_fail)?;
    println!(
        "license last_manifest={}",
        match (last, sig) {
            (Some(ts), Some(s)) => format!("ts={ts} sha={}", &s[..s.len().min(16)]),
            (Some(ts), None) => format!("ts={ts}"),
            _ => "无".into(),
        }
    );
    // ㊿ 那扇自动拉取的窗开没开 = 键在场与否（status 依旧只读 ⇒ 只报不写）。
    // 排在 last_manifest 之后：先看见"上次吃的是哪份清单"，再看见"下次会自动去哪拿"。
    let watch = petstore::entitlements::watch_read(store.conn()).map_err(lic_fail)?;
    println!(
        "license watch={}",
        match watch {
            Some(u) => format!("on url={u}"),
            None => "off".into(),
        }
    );
    // 开过窗之后，"动过没有"与"成功过没有"是两件事（只报不写，与上面同一条 status 纪律）。
    let tried = petstore::entitlements::auto_sync_attempt(store.conn()).map_err(lic_fail)?;
    println!(
        "license attempt={}",
        tried
            .map(|ts| format!("ts={ts}"))
            .unwrap_or_else(|| "无".into())
    );
    Ok(())
}

/// 幂等：**已有标记 ⇒ 打「照旧」并退 0，绝不改写**（与 `materialize_edition` 的"首写者赢"
/// 同一条纪律）。方向只有向下（标 free = 锁），所以它不需要 `--allow-reseed` 那类门禁：
/// 把免费版改成付费版走 `opet pack install` 落的权益行，不走这条路。
fn license_mark_free(args: &[String]) -> Cmd {
    let (store, _f) = license_store(args, "mark-free")?;
    let have = petstore::licenses::license_state_get(store.conn(), petstore::licenses::EDITION_KEY)
        .map_err(lic_fail)?;
    match have {
        Some(v) => {
            println!("license mark-free: 照旧（edition={v} 已在账上 ⇒ 首写者赢，本次没有改写）")
        }
        None => {
            petstore::licenses::license_state_set(
                store.conn(),
                petstore::licenses::EDITION_KEY,
                petstore::licenses::EDITION_FREE,
            )
            .map_err(lic_fail)?;
            println!("license mark-free: 已写 edition=free（这份账本自此是免费版）");
        }
    }
    let locked = store.pull_persist_locked().map_err(lic_fail)?;
    println!("license pull_persist={}", lock_word(locked));
    Ok(())
}

// ---- license link / sync（㊾ 权益刷新链的 CLI 面） ----

fn license_link(args: &[String]) -> Cmd {
    let (store, f) = license_store(args, "link")?;
    let lines = petstore::entitlements::link(store.conn(), f.itch.as_deref(), f.email.as_deref())
        .map_err(lic_fail)?;
    for l in lines {
        println!("license link: {l}");
    }
    Ok(())
}

/// `--url` 那一只臂的取字节：https-only、connect 5 s、总 15 s、1 MiB 上限（超限即断，
/// 内存不被一枚远端响应顶穿）。
///
/// **Linux 交付面上的唯一联网口**（硬约束「默认零外联」的在册例外，只在这条命令、只在这个
/// 函数）。㊿ 起 Windows 装机面另有一扇窗（overlay-win32 的 `net.rs`，走系统栈不是用户态栈），
/// 理由是交付面结构：本 crate 交叉不到 windows-gnu，`--url` 那一臂在 Windows 上不存在。
/// 两扇窗各归各家、各自唯一，判据与形制尺同一把（[`petstore::entitlements::url_scheme_ok`]）。
fn fetch_https(url: &str) -> Result<Vec<u8>, String> {
    const CAP: u64 = 1_048_576;
    if !petstore::entitlements::url_scheme_ok(url) {
        return Err(format!(
            "清单地址不合形制：{url:?}（只吃 https://，主机名要非空、不含空白）"
        ));
    }
    // ureq 以 rustls-no-provider 组装（根 Cargo.toml 第六次真加依赖那段）⇒ 环 provider
    // 必须在这里亲手交出去；重复安装 = AlreadyInstalled，忽略即幂等。
    // ring 的 default_provider 在 0.23.48 挂 deprecated（理由是"无后量子算法"）——替代是
    // aws-lc，而本机没有 cmake/go（D8 实测否证，见根 Cargo.toml 注释）⇒ ring 是唯一能编的
    // provider，这口 deprecated 是**量出来的取舍**，allow 只圈这两行、注释留因。
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_connect(Some(std::time::Duration::from_secs(5)))
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .build(),
    );
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("取 {url} 失败: {e}"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!(
            "{url} 回了 {status}（不是 2xx ⇒ 不吃错误页当清单）"
        ));
    }
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut resp.body_mut().as_reader(), &mut buf)
        .map_err(|e| format!("读 {url} 的响应体失败: {e}"))?;
    if buf.len() as u64 > CAP {
        return Err(format!(
            "{url} 超过 1 MiB 上限（读到 {} B）⇒ 不像清单",
            buf.len()
        ));
    }
    Ok(buf)
}

/// 清单来源的决议结果（㊿）。`Remote` 带 `from_registry` 只为让"吃已登记地址"这一格
/// 有可测的形状 ⇒ 播报与写登记都据这一位，不在别处重算。
enum Source<'a> {
    File(&'a std::path::Path),
    Remote { url: &'a str, from_registry: bool },
}

/// **清单来源三档 = 纯函数**：显式 `--url` ／显式 `--file`／都没给 ⇒ 吃已登记的那一行。
///
/// 为什么拆（`status_lines` 同族）：这一格的两种错形与那一格"bare sync 读的是登记行"都是
/// 判据本身，而命令本体的播报在测例里读不回来。决议在函数里，取字节与登记在调用方。
/// 登记动作只有一个出处：一次走到落账的 `--url` 拉取（见调用方）；没登记过 ⇒ 点名拒，
/// 并把"怎么才能不重打地址"这句话还给用户（默认不联网，所以那扇窗不会自己出现）。
fn sync_source<'a>(
    file: Option<&'a std::path::Path>,
    url: Option<&'a str>,
    registered: Option<&'a str>,
) -> Result<Source<'a>, &'static str> {
    match (file, url) {
        (Some(_), Some(_)) => {
            Err("license sync 的 --file 与 --url 只能给一个（各给一份 = 吃哪份？）")
        }
        (Some(p), None) => Ok(Source::File(p)),
        (None, Some(u)) => Ok(Source::Remote {
            url: u,
            from_registry: false,
        }),
        (None, None) => match registered {
            Some(u) => Ok(Source::Remote {
                url: u,
                from_registry: true,
            }),
            None => Err(
                "license sync 要 --file MANIFEST 或 --url URL：本机也没登记过地址。\
                 登记 = 带 --url 成功跑一次之后自动写下，此后 bare sync 与启动顺带都免参",
            ),
        },
    }
}

/// 清单链的**一条路**（取字节 → parse → 验签 → apply → 远端来源登记），两个调用方共用：
/// `opet license sync`（tag = `license sync`）与 `opet overlay` 的启动顺带（tag = `license auto`）。
///
/// 为什么合而不是各写一遍：落账的嘴必须只有一张（`the_entitlement_apply_has_exactly_one_mouth_in_cli`
/// 钉这一格），而"顺带"与"手动"的差别只在**谁触发**与**播报前缀**，不在链的形制。
/// `note_auto` = 这一发是自动跑的 ⇒ 成功时另写"上次成功"的时间戳（24 h 那把尺的宾语）；
/// 手动 sync 不改它（用户自己跑的每一次都算顺带之前的准备，不该把自动那一格推后）。
fn sync_run(
    store: &Store,
    source: &Source<'_>,
    dry_run: bool,
    force: bool,
    trust_key: Option<&std::path::Path>,
    tag: &str,
    note_auto: bool,
) -> Cmd {
    let (data, sidecar) = match source {
        Source::File(p) => {
            let data =
                std::fs::read(p).map_err(|e| fail(&format!("读清单 {} 失败: {e}", p.display())))?;
            let side = petstore::pack_sig::sidecar_path(p);
            let text = std::fs::read_to_string(&side).map_err(|e| {
                fail(&format!(
                    "读旁挂附署 {} 失败: {e}（产线的第二件产物）",
                    side.display()
                ))
            })?;
            (data, text)
        }
        Source::Remote { url, .. } => {
            let data = fetch_https(url).map_err(lic_fail)?;
            let text = fetch_https(&format!("{url}.minisign")).map_err(lic_fail)?;
            let text = String::from_utf8(text)
                .map_err(|_| fail(&format!("{url}.minisign 不是 UTF-8 文本附署")))?;
            (data, text)
        }
    };
    let manifest = petstore::entitlements::parse(&data).map_err(lic_fail)?;
    // 信任根 = keys.rs 表；--trust-key 只**追加**，永远替不掉表（表外钥单独在场仍是 UnknownKey）。
    let mut keys: Vec<petstore::keys::Key> = petstore::keys::OFFICIAL_KEYS.to_vec();
    if let Some(p) = trust_key {
        let text = std::fs::read_to_string(p)
            .map_err(|e| fail(&format!("读补充信任根 {} 失败: {e}", p.display())))?;
        let (keyid, b64) = petstore::pack_sig::pub_key_from_text(&text).map_err(lic_fail)?;
        // Key 的 base64 是 &'static str（登记表的设计：信任根随代码编译期定形）⇒ 一次性
        // 进程里 leak 一枚字符串 = 最便宜的接缝，sync 一次活一辈子，不循环。
        keys.push(petstore::keys::Key {
            keyid,
            public_key_b64: Box::leak(b64.into_boxed_str()),
        });
        println!(
            "{tag} warning=在用补充信任根 --trust-key（keyid={keyid:016X}）⇒ 产线路径别带这枚旗"
        );
    }
    match petstore::pack_sig::verify_bytes(&data, &sidecar, &keys) {
        petstore::pack_sig::Verdict::Ok { keyid, prehashed } => {
            println!(
                "{tag} sig=ok keyid={keyid:016X} {}",
                if prehashed { "prehashed" } else { "legacy" }
            );
        }
        v => {
            return Err(fail(&format!(
                "清单验签没过（{}）: {} ⇒ 一个字节都没写",
                v.gate_name(),
                match &v {
                    petstore::pack_sig::Verdict::Bad(s)
                    | petstore::pack_sig::Verdict::Malformed(s) => s.clone(),
                    petstore::pack_sig::Verdict::UnknownKey { keyid } =>
                        format!("keyid={keyid:016X} 不在信任根表里"),
                    other => format!("{other:?}"),
                }
            )));
        }
    }
    let id = petstore::entitlements::read_identity(store.conn()).map_err(lic_fail)?;
    let report = petstore::entitlements::apply(
        store.conn(),
        &manifest,
        &id,
        petstore::clock::now_secs(),
        dry_run,
        force,
    )
    .map_err(lic_fail)?;
    // ㊿ 真跑（非 dry-run）且来源是远端 ⇒ 把这次的地址**登记**下来。写的是与 win32
    // `--license-watch` 同一个键、同一把形制尺（`watch_open` 自己还会再判一遍 https）。
    // 登记之后：bare `sync` 免参、`opet overlay` 启动顺带有的可查；关掉走 `license unwatch`。
    // 判据口径 = "验签过且走完 apply 的一次远端拉取"：清单被重放闸判旧（stale）也算地址成立
    // ——地址是用户亲手指的，新旧由那一把时序尺管，不归登记管。
    if !dry_run {
        if let Source::Remote { url, .. } = source {
            petstore::entitlements::watch_open(store.conn(), url).map_err(lic_fail)?;
            println!("{tag} watch=on url={url}");
        }
    }
    // ㊿ 24 h 那把尺的"上次成功"：**只有自动那一发写**，且只在链走通之后写（失败不推后下一格
    // ——否则一次断网就把顺带压成 48 h、72 h）。
    if note_auto && !dry_run {
        petstore::entitlements::note_auto_sync(store.conn(), petstore::clock::now_secs())
            .map_err(lic_fail)?;
    }
    for r in &report.reasons {
        println!("{tag}: {r}");
    }
    println!(
        "{tag} granted={} revoked={} untouched={} stale={} sha={}",
        report.granted,
        report.revoked,
        report.untouched,
        report.stale_rejected as u8,
        &report.manifest_sha256[..16]
    );
    Ok(())
}

fn license_sync(args: &[String]) -> Cmd {
    let (store, f) = license_store(args, "sync")?;
    let registered = petstore::entitlements::watch_read(store.conn()).map_err(lic_fail)?;
    let source =
        sync_source(f.file.as_deref(), f.url.as_deref(), registered.as_deref()).map_err(fail)?;
    if let Source::Remote {
        url,
        from_registry: true,
    } = &source
    {
        println!("license sync: 吃已登记的清单地址 {url}（没登记过 = 首次带 --url 跑一次）");
    }
    sync_run(
        &store,
        &source,
        f.dry_run,
        f.force,
        f.trust_key.as_deref(),
        "license sync",
        false,
    )
}

/// ㊿ `opet overlay` 启动顺带那一格：**默认依然零联网**，只有用户拿 `--url` 成功跑过一次
/// （= 登记表里那行在场）才可能出网，且要过 24 h 那把尺。
///
/// 三条纪律：
/// - 没给 `--db`/`OPET_DB` ⇒ **一字节不写**（默认存档那条路的红线，与 ㉟ 兜底档同极性）；
/// - 任何失败只播报、不改走向（返回 `()`：这条路的对错不该决定宠物起不起来）；
/// - 静默跳过没到点的那一次（顺带不该每次开机都念一遍"还没到 24 h"）。
pub fn startup_license_tick(db: Option<&str>) {
    use petstore::entitlements as ent;
    let Some(path) = db else { return };
    let store = match Store::open(std::path::Path::new(path)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("license auto: 存档打不开 ⇒ 顺带跳过（不影响启动）: {e}");
            return;
        }
    };
    let url = match ent::watch_read(store.conn()) {
        Ok(Some(u)) => u,
        Ok(None) => return,
        Err(e) => {
            eprintln!("license auto: 登记表读不出 ⇒ 顺带跳过: {e}");
            return;
        }
    };
    let last = match ent::auto_sync_last(store.conn()) {
        Ok(v) => v,
        Err(e) => {
            // 尺本身坏了 = 点名（把它当"从没跑过"会让每次开机都去撞一遍网络）。
            eprintln!("license auto: {e}");
            return;
        }
    };
    let now = petstore::clock::now_secs();
    if !ent::sync_due(last, now) {
        return;
    }
    println!("license auto: 距上次成功已过 24 h ⇒ 吃登记的清单地址（关它：opet license unwatch）");
    let source = Source::Remote {
        url: &url,
        from_registry: true,
    };
    // 出网**之前**先落一笔"我试过了"：这台机器到底动没动过，`license status` 要答得出
    // （一台从没通网的机器与一台还没到点的机器，光看成功那格长得一样）。排期不吃它。
    if let Err(e) = ent::note_auto_sync_attempt(store.conn(), now) {
        eprintln!("license auto: 尝试那一格写不进（{e}）⇒ 照发，只是这本账缺这一页");
    }
    if sync_run(&store, &source, false, false, None, "license auto", true).is_err() {
        // 失败原因由 sync_run 那条路自己点名（已经在 stderr 上了）；这里只补一句定性，
        // 让"顺带没成"读起来是**跳过**而不是"宠物坏了"。
        eprintln!("license auto: 这一发没成 ⇒ 跳过（不影响启动，下次到点再试）");
    }
}

// ---- audit ----

fn audit(args: &[String]) -> Cmd {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    match sub {
        "verify" => audit_verify(&rest),
        "export" => audit_export(&rest),
        other => Err(fail(&format!(
            "未知的 audit 子命令: {other}（可用：verify, export）"
        ))),
    }
}

fn audit_verify(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    match (&f.file, &f.db) {
        (Some(path), _) => {
            // 第三方路径：只吃导出文件 + seed + 公示参数，完全不碰数据库。
            if !f.seed_explicit {
                return Err(fail(
                    "重放的输入是 (seed, seq)：--file 必须同时给 --seed S（库里的 seed 不适用，\
                     你正在验的就是'别人给的账本'）。",
                ));
            }
            if f.count_explicit {
                return Err(fail(
                    "--count 只对 pull 有意义；audit verify 验的是文件里的全部记录。",
                ));
            }
            let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
            verify_export(path, &f, &GachaParams::V1, &catalog)
        }
        (None, _) => {
            let catalog = load_catalog(f.catalog.as_deref()).map_err(|e| fail(&e))?;
            let store = open_store(&f)?;
            let rep = store
                .verify(&catalog, &f.account, &f.banner)
                .map_err(store_fail)?;
            print_report("db", &rep, &f, &store);
            Ok(())
        }
    }
}

fn verify_export(path: &Path, f: &Flags, params: &GachaParams, catalog: &Catalog) -> Cmd {
    let text = std::fs::read_to_string(path)
        .map_err(|e| fail(&format!("读 {} 失败: {e}", path.display())))?;
    let records =
        Store::records_from_jsonl(&text).map_err(|e| fail(&format!("导出文件不可解: {e}")))?;
    // 先验链（有没有被删行/改行），再重放（骰子结果与公开挑战值对不对得上）。
    //
    // ⚠️ **没给 `--expect-head` 时，删掉末尾若干行是查不出来的**：哈希链是"每条记住上一条
    // 的摘要"，截尾只是少了几个尾节点，剩下的部分照样自洽，重放也只按文件里的长度跑。
    // 所以第三方要么用 `--expect-head`（从别处拿到的锚点：`opet pull` 打印的
    // `head=`、或作者公布的 checksum），要么接受"这条防线只能证明没被改，不能证明没被删"。
    let rep = match &f.expect_head {
        Some(head) => {
            verify_chain_anchored(&records, head).map_err(|e| fail(&format!("链校验失败: {e}")))?
        }
        None => {
            if f.verbose {
                eprintln!(
                    "提示: 未给 --expect-head ⇒ 本次只验'没被改/没被删中间行'，\
                     截尾删行不在本次可检范围内。"
                );
            }
            verify_chain(&records).map_err(|e| fail(&format!("链校验失败: {e}")))?
        }
    };
    // 第三方只有导出文件，没有库 ⇒ 账本外所有权（starter/pack/redeem）无从得知，起点传空集。
    // 代价明写：若这份账本来自"先赠送再抽卡"的库，重放会在 duplicate 上假报不符。
    verify_replay(f.seed, params, catalog, &records, &Owned::new())
        .map_err(|e| fail(&format!("重放不一致（骰子被动过的证据）: {e}")))?;
    println!(
        "audit verify mode=file file={} seed={} len={} head={} counts={} {} {} {} 重放一致",
        path.display(),
        f.seed,
        rep.len,
        hex(&rep.head),
        rep.counts[0],
        rep.counts[1],
        rep.counts[2],
        rep.counts[3],
    );
    Ok(())
}

fn print_report(mode: &str, rep: &ChainReport, f: &Flags, store: &Store) {
    println!(
        "audit verify mode={mode} account={} banner={} len={} head={} seed={}",
        f.account,
        f.banner,
        rep.len,
        hex(&rep.head),
        store.seed()
    );
    println!(
        "  counts N={} R={} SR={} SSR={}",
        rep.counts[0], rep.counts[1], rep.counts[2], rep.counts[3]
    );
    // pity 不建表、从账本推导，所以把推导结果打出来，供与 `pull --dry-run` 对账。
    if let Ok(rows) = store.rows(&f.account, &f.banner)
        && let Some(last) = rows.last()
    {
        let row: &PullRow = last;
        println!(
            "  末条 seq={} pity_before={} ssr_prob={} dice_used={}",
            row.seq, row.pity_before, row.ssr_prob, row.dice_used
        );
    }
}

fn audit_export(args: &[String]) -> Cmd {
    let f = parse_flags(args).map_err(|e| fail(&e))?;
    let out = f
        .out
        .clone()
        .ok_or_else(|| fail("audit export 需要 --out FILE"))?;
    let store = open_store(&f)?;
    let text = store
        .export_jsonl(&f.account, &f.banner)
        .map_err(store_fail)?;
    std::fs::write(&out, &text).map_err(|e| fail(&format!("写 {} 失败: {e}", out.display())))?;
    println!(
        "audit export out={} bytes={} lines={}（第三方只需这个文件 + seed + 公示参数）",
        out.display(),
        text.len(),
        text.lines().count()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// `--seed` 必须**逐位**进 `u64`：走 f64 的 `num()` 只有 53 位有效位，会把一个真账本
    /// 重放成另一个哈希。不是假想敌 —— 实测 `7377030585196009423` 经 f64 变成 `…472`，
    /// 于是 `audit verify --file` 会把没被动过的账本报成"骰子被动过"。
    #[test]
    fn seed_is_parsed_exactly_beyond_the_float_mantissa() {
        let args = sv(&["--seed", "7377030585196009423"]);
        let mut i = 0;
        let got = ints(&args, &mut i, "--seed").unwrap();
        assert_eq!(got, 7377030585196009423);
        assert_eq!(i, 1, "游标停在**值**上：调用方的 `i += 1` 才会跳过它");
        assert_ne!(
            got as f64 as u64, got,
            "这个 seed 本该超出 53 位有效位 —— 否则本测试什么也没证明"
        );
    }

    #[test]
    fn a_non_integer_or_missing_option_value_is_an_error_not_a_default() {
        for bad in ["1.5", "-1", "0x10", "", "73770305851960094230", "１２"] {
            let args = sv(&["--seed", bad]);
            let mut i = 0;
            assert!(
                ints(&args, &mut i, "--seed").is_err(),
                "{bad:?} 本该被拒，而不是被悄悄接进 u64 或截断"
            );
        }
        let args = sv(&["--seed"]);
        let mut i = 0;
        assert!(ints(&args, &mut i, "--seed").is_err(), "缺值也要报错");
    }

    /// 红线 4 的 CLI 落点：`--currency` **在任何 IO 之前**就被挡下。
    /// 这条测试的价值在于它不依赖数据库 —— 传什么都不该建库、不该掷骰。
    #[test]
    fn currency_flag_is_refused_before_anything_is_opened() {
        for bad in ["real_money", "cash", "usd", "CNY"] {
            let code = dispatch_inner("pull", &sv(&["--currency", bad, "--count", "1"]));
            assert_eq!(code, Err(ExitCode::FAILURE), "{bad} 本该被红线挡下");
        }
        // 连合法的软通货名字也不接受：这个参数根本不该存在（存在就会迟早被别处调用）。
        let ok = parse_flags(&sv(&["--currency", "shards"])).unwrap();
        assert_eq!(ok.currency.as_deref(), Some("shards"));
        assert_eq!(
            dispatch_inner("pull", &sv(&["--currency", "shards"])),
            Err(ExitCode::FAILURE),
            "--currency 一旦出现就必须失败，不论它的值是什么"
        );
    }

    /// `--file` 这一支的入口条件：重放的输入是 `(seed, seq)`，所以没 seed 就没法验；
    /// `--count` 在这里没有意义（验的是文件里的全部记录）。
    /// 两条都必须在**读文件之前**判定 ⇒ 用的路径可以不存在。
    #[test]
    fn file_verification_demands_the_seed_it_will_replay_with() {
        let no_seed = sv(&["--file", "/tmp/opet_definitely_absent.jsonl"]);
        assert_eq!(
            audit_verify(&no_seed),
            Err(ExitCode::FAILURE),
            "不给 --seed 就不该去读文件"
        );
        let with_count = sv(&[
            "--file",
            "/tmp/opet_definitely_absent.jsonl",
            "--seed",
            "1",
            "--count",
            "5",
        ]);
        assert_eq!(audit_verify(&with_count), Err(ExitCode::FAILURE));
    }

    #[test]
    fn expect_head_flag_absence_is_not_a_silent_pass() {
        let f = parse_flags(&sv(&[
            "--expect-head",
            "4d6a4bad4dc180fd7eeebde3b864c69e1b4e5f0c616c62c061ca8dd67664b51c",
        ]))
        .unwrap();
        assert!(f.expect_head.is_some());
        assert!(
            parse_flags(&sv(&["--expect-head"])).is_err(),
            "缺值的 --expect-head 要报错，不能当成'没给锚点'而退回到查不出截尾的那条路"
        );
    }

    /// ㉙ D17 CLI 侧：锁住的库 ⇒ `opet pull` 与宠物**同退化**（弃真库换内存库、退 0 不变，
    /// stderr 点名是产品行为）。取证同 overlay-report 那条：另开连接数 `gacha_pull` 行 = 0。
    /// 这条测例的价值 = 「两条路一把尺」——GUI 与 CLI 对"免费版不落盘"不许分叉成两个事实。
    #[test]
    fn cli_pull_degrades_like_the_gui_on_a_locked_db() {
        let p = std::env::temp_dir().join(format!("opet-d17-cli-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        {
            let s = Store::open(&p).unwrap();
            petstore::licenses::license_state_set(s.conn(), "edition", "free").unwrap();
        }
        assert_eq!(
            pull(&sv(&["--db", p.to_str().unwrap(), "--count", "2"])),
            Ok(()),
            "锁 = 产品行为不是错误 ⇒ 退出码照 0"
        );
        let s2 = Store::open(&p).unwrap();
        let n: i64 = s2
            .conn()
            .query_row("SELECT COUNT(*) FROM gacha_pull", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "CLI 锁住时仍写了真库 ⇒ 两条路已分叉成两把尺");
        drop(s2);
        let _ = std::fs::remove_file(&p);
    }

    /// ㉚ S2：CLI 这条路也要**自己**把渠道文件落进账本，而且必须落在判定之前。
    /// 行为取证而非数文本：顺序反了的话，这一轮 `pull_persist_locked` 读到的是"无标记"，
    /// `gacha_pull` 就会落 2 行 —— 这条测例正是为那个形状而红。
    #[test]
    fn cli_pull_lays_the_channel_file_before_it_judges() {
        let dir = std::env::temp_dir().join(format!("opet-d17-cli-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("opet.db");
        std::fs::write(dir.join(petstore::licenses::EDITION_FILE), "free\n").unwrap();
        assert_eq!(
            pull(&sv(&["--db", db.to_str().unwrap(), "--count", "2",])),
            Ok(())
        );
        let s = Store::open(&db).unwrap();
        assert_eq!(
            s.materialize_edition().unwrap(),
            petstore::licenses::Marked::Already,
            "渠道文件没落进账本 ⇒ 落标那一手只在 GUI 里，CLI 是第二条路"
        );
        assert!(
            s.pull_persist_locked().unwrap(),
            "落了标却没锁 ⇒ 落标排在判定之后"
        );
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM gacha_pull", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "锁住了还落盘 ⇒ 首启的抽卡进了本该干净的免费档账本");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ㉚ S3 门禁族：USAGE 与路由表**必须互相对得上**。
    ///
    /// 这一族此前不存在 ⇒ "加了命令忘了进 usage"和"usage 里写了一条根本不存在的命令"
    /// 两个方向都无人管。本批一次加了 `license` 与它的两个子命令，正是会被它红的形状。
    /// 覆盖范围 = 根 USAGE 的 M3 段（本批动的那一段）+ `gacha_cmd::USAGE` + 三张派发表；
    /// `sim`/`overlay`/`pack`/`ctl` 各段的对表不在本条里（各自另有措辞测）。
    #[test]
    fn every_subcommand_advertised_in_usage_exists() {
        let root = include_str!("main.rs");
        let me = include_str!("gacha_cmd.rs");
        let usage = |src: &str, head: &str, next: Option<&str>| -> String {
            let start = src.find(head).unwrap_or_else(|| {
                panic!("USAGE 里没有「{head}」这一段 ⇒ 改了标题就连同本门禁一起改")
            });
            let rest = &src[start..];
            let end = next.and_then(|n| rest.find(n)).unwrap_or(rest.len());
            rest[..end].to_string()
        };
        let m3 = usage(root, "M3 可用", Some("M4 可用"));
        let mut advertised: Vec<String> = Vec::new();
        let mut subs: Vec<String> = Vec::new();
        for line in m3.lines().filter(|l| l.starts_with("  opet ")) {
            let mut it = line
                .trim_start()
                .strip_prefix("opet ")
                .unwrap()
                .split_whitespace();
            let name = it.next().expect("行首 `opet ` 后面必有命令名");
            advertised.push(name.to_string());
            for tok in it {
                // 参数位的形状：`--count` / `[--dry-run]` / `N` / `FILE`；子命令位是小写词。
                if tok.starts_with('-')
                    || tok.starts_with('[')
                    || !tok.contains(|c: char| c.is_lowercase())
                {
                    continue;
                }
                subs.extend(tok.split('|').map(str::to_string));
            }
        }
        let mut want: Vec<String> = crate::GACHA_CMDS.iter().map(|s| s.to_string()).collect();
        want.sort();
        // 去重：一条命令可以在 USAGE 里占两行（`license status` / `license mark-free`），
        // 但路由表只有一名。去重放在比对**之前**，否则文档多写一行就红。
        advertised.sort();
        advertised.dedup();
        assert_eq!(
            advertised, want,
            "根 USAGE 的 M3 段与路由表 GACHA_CMDS 不一致 ⇒ 有人在文档里开了口，或在表里接不住"
        );
        for name in crate::GACHA_CMDS {
            assert!(
                me.contains(&format!("opet {name}")),
                "`opet {name} --usage` 那份参数表里没有它 ⇒ 玩家看不到完整参数"
            );
        }
        for sub in &subs {
            assert!(
                me.contains(&format!("\"{sub}\" =>")),
                "USAGE 广告了子命令 {sub}，但派发表里没有这一臂（打进去只会得到「未知的子命令」）"
            );
        }
        assert!(
            !subs.is_empty(),
            "M3 段一条子命令都没提到 ⇒ 解析形状变了，本门禁的宾语没了（假绿）"
        );
        // 报错文本里的名单与表同源：漏一名 = 用户照报错找不到入口。
        assert!(
            me.contains(&crate::GACHA_CMDS.join(", ")),
            "dispatch 的「未知的 …（可用：…）」名单与 GACHA_CMDS 脱钩了"
        );
    }

    /// ㉚ S3：`license status` 承诺"一个字都不写"，`mark-free` 承诺幂等且只向下。
    /// 承诺写在 USAGE 上 ⇒ 闸门就得在行为里测出来，不能只写在注释里。
    #[test]
    fn license_status_reads_and_mark_free_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("opet-lic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("opet.db");
        let dbarg = db.to_str().unwrap();
        // 无 --db 不许碰默认存档（红线：随手一条查询不该把真存档扯进来）。
        assert!(license(&sv(&["status"])).is_err(), "缺 --db 必须点名拒绝");
        // 带 --seed 的"查询"会删账本 ⇒ 方向上就不属于只读命令。
        assert!(
            license(&sv(&["status", "--db", dbarg, "--seed", "7"])).is_err(),
            "license 不许吃 --seed（那条会清空账本与库存）"
        );

        assert_eq!(license(&sv(&["status", "--db", dbarg])), Ok(()));
        let s = Store::open(&db).unwrap();
        assert_eq!(
            petstore::licenses::license_state_get(s.conn(), "edition").unwrap(),
            None,
            "status 是查询，不许把标记写进去"
        );
        drop(s);

        assert_eq!(license(&sv(&["mark-free", "--db", dbarg])), Ok(()));
        let s = Store::open(&db).unwrap();
        assert_eq!(
            petstore::licenses::license_state_get(s.conn(), "edition")
                .unwrap()
                .as_deref(),
            Some("free")
        );
        assert!(s.pull_persist_locked().unwrap());
        drop(s);

        // 第二次：照旧、退 0，且不许把标记改成别的（也不许解铃 —— 铃只由权益解）。
        assert_eq!(license(&sv(&["mark-free", "--db", dbarg])), Ok(()));
        let s = Store::open(&db).unwrap();
        assert_eq!(
            petstore::licenses::license_state_get(s.conn(), "edition")
                .unwrap()
                .as_deref(),
            Some("free"),
            "幂等 = 不重写"
        );
        assert!(s.pull_persist_locked().unwrap(), "重复调用不许把锁翻掉");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ㉚ 条件行的形状：只有"渠道文件说了 free 而账本还没落标"那一格许提示。
    /// 多提示 = 每条 `status` 都在教育已经装对机的用户；少提示 = 装机首启前那一格读成 bug。
    #[test]
    fn the_status_hint_appears_only_in_the_unlaid_window() {
        use petstore::licenses::Channel as C;
        let f = std::path::Path::new("/x/edition");
        let lines = |ed: Option<&str>, full: bool, ch: C, locked: bool| {
            status_lines(ed, full, &ch, f, locked)
        };
        // ① 装了免费包、还没起过宠物 = 唯一该出声的一格。
        let v = lines(None, false, C::Free, false);
        assert_eq!(v.len(), 5, "该给提示的一格没给措辞: {v:?}");
        assert!(v[4].starts_with("license hint="), "{v:?}");
        for l in &v {
            assert!(
                l.starts_with("license "),
                "措辞跑出了前缀 ⇒ 脚本没法整段 grep: {l}"
            );
        }
        // ② 已落标（正常锁态）= 四行，不许再喊"未落标"。
        assert_eq!(lines(Some("free"), false, C::Free, true).len(), 4);
        // ③ 开发态（同目录没有文件）= 四行。
        assert_eq!(lines(None, false, C::Absent, false).len(), 4);
        // ④ 装了完整版而没标记（自造 --db 那类）= 四行，且不许提"自此锁"。
        let w = lines(None, true, C::Absent, false);
        assert_eq!(w.len(), 4);
        assert!(w[1].ends_with("active"));
        // ⑤ 不认的渠道文件：读得要**点名**，但不能长得像"锁好了"。
        let u = lines(None, false, C::Unrecognized("full".into()), false);
        assert!(u[2].contains("不认(\"full\")"), "{:?}", u[2]);
        assert_eq!(u.len(), 4, "拒写的那一格没有未落标可提示");
    }

    // ---- ㊾ license link / sync 的行为闸（夹具 = 仓库 tests/fixtures/license/） ----

    fn fixture(name: &str) -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/license")
            .join(name)
            .to_str()
            .expect("夹具路径必须在仓库里")
            .to_string()
    }

    fn lic_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("opet-lic49-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sync_args(db: &str, man: &str) -> Vec<String> {
        sv(&[
            "sync",
            "--db",
            db,
            "--file",
            &fixture(man),
            "--trust-key",
            &fixture("test.pub.minisign"),
        ])
    }

    /// 端到端真链：link → grant → 重放拒 → refund 撤 → 旧清单翻不回。
    /// 判红方向 = 「知悉链」的极性本身（授予能来、退款能走、旧的失效）。
    #[test]
    fn license_link_then_sync_grants_refund_revokes_and_stale_holds() {
        use petstore::entitlements as ent;
        let dir = lic_dir("e2e");
        let db = dir.join("opet.db");
        let d = db.to_str().unwrap();
        assert_eq!(
            license(&sv(&[
                "link",
                "--db",
                d,
                "--itch",
                "Tester",
                "--email",
                "tester@example.com"
            ])),
            Ok(())
        );
        let s = Store::open(&db).unwrap();
        let id = ent::read_identity(s.conn()).unwrap();
        assert_eq!(id.user.as_deref(), Some("tester"), "link 的落库形 = 小写");
        assert!(
            id.email_inner.is_some(),
            "邮箱内层哈希必须在场（明文不在 = 另一条测管）"
        );
        drop(s);

        assert_eq!(license(&sync_args(d, "manifest_grant.json")), Ok(()));
        let s = Store::open(&db).unwrap();
        assert!(
            petstore::licenses::full_edition_active(s.conn()).unwrap(),
            "grant 后必须在场"
        );
        drop(s);
        // 同一份再来 = 重放闸拒（退 0、账不翻、active 照旧）。
        assert_eq!(license(&sync_args(d, "manifest_grant.json")), Ok(()));
        // 退款清单（generated_at 更新）：撤销。
        assert_eq!(license(&sync_args(d, "manifest_refund.json")), Ok(()));
        let s = Store::open(&db).unwrap();
        assert!(
            !petstore::licenses::full_edition_active(s.conn()).unwrap(),
            "退款清单后必须撤 = 知悉链端到端"
        );
        petstore::licenses::license_state_set(
            s.conn(),
            petstore::licenses::EDITION_KEY,
            petstore::licenses::EDITION_FREE,
        )
        .unwrap();
        assert!(
            s.pull_persist_locked().unwrap(),
            "退款 + free 标 ⇒ 落盘自此锁（立刻撤）"
        );
        drop(s);

        // 攻击面本体：旧签的 grant 清单重喂 ⇒ 结构上翻不回退款（水位线 1700000001 挡着）。
        assert_eq!(license(&sync_args(d, "manifest_grant.json")), Ok(()));
        let s = Store::open(&db).unwrap();
        assert!(
            !petstore::licenses::full_edition_active(s.conn()).unwrap(),
            "重放闸被越过 = 旧清单能撤销退款这件事本身"
        );
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 五只闸各判各的红：缺源 / 双源 / 缺件 / 无信任根 / 坏签 —— 外加 dry-run 与
    /// 假开关（`--force` 给错子命令）两条方向闸。**全部要求零写入**。
    #[test]
    fn license_sync_gates_are_each_named_and_write_nothing() {
        let dir = lic_dir("gates");
        let db = dir.join("opet.db");
        let d = db.to_str().unwrap();
        let grant = fixture("manifest_grant.json");
        let pubk = fixture("test.pub.minisign");
        assert_eq!(
            license(&sv(&["link", "--db", d, "--itch", "tester"])),
            Ok(())
        );

        assert!(license(&sv(&["sync", "--db", d])).is_err(), "缺源不猜");
        assert!(
            license(&sv(&[
                "sync",
                "--db",
                d,
                "--file",
                &grant,
                "--url",
                "https://x.test/y.json"
            ]))
            .is_err(),
            "双源必须拒"
        );
        assert!(
            license(&sv(&[
                "sync",
                "--db",
                d,
                "--file",
                "/nonexistent-㊾/m.json"
            ]))
            .is_err(),
            "缺件点名要存在"
        );
        assert!(
            license(&sv(&["sync", "--db", d, "--file", &grant])).is_err(),
            "夹具钥不是官方钥 ⇒ 不带 --trust-key 必须 UnknownKey 级判红"
        );
        assert!(
            license(&sv(&[
                "sync",
                "--db",
                d,
                "--file",
                &fixture("manifest_badsig.json"),
                "--trust-key",
                &pubk
            ]))
            .is_err(),
            "坏签必须红在验签闸（parse 过得去 ≠ 放行）"
        );
        // --force/--trust-key 只属于 sync：给 status 就是假开关。
        assert!(license(&sv(&["status", "--db", d, "--force"])).is_err());
        // dry-run：Ok、归约出声、零写。
        let mut dry = sync_args(d, "manifest_grant.json");
        dry.push("--dry-run".into());
        assert_eq!(license(&dry), Ok(()));
        let s = Store::open(&db).unwrap();
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM entitlements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "上面每一档都必须一个字节没写");
        assert!(
            petstore::licenses::license_state_get(s.conn(), "last_manifest_ts")
                .unwrap()
                .is_none(),
            "dry-run / 判红都不许推进水位线"
        );
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 未 link 的 sync：链条完好（验签过）、没人可对表 ⇒ 退 0、零写、点名。
    #[test]
    fn sync_without_link_is_announced_not_guessed() {
        let dir = lic_dir("nolink");
        let db = dir.join("opet.db");
        let d = db.to_str().unwrap();
        assert_eq!(license(&sync_args(d, "manifest_grant.json")), Ok(()));
        let s = Store::open(&db).unwrap();
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM entitlements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "没身份就落账 = 把权益发给猜出来的人");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ㊿ 登记这把锁的两半：**开关只在走到落账的远端拉取上**，bare sync 读的就是这一行。
    /// 决议本身走纯函数（`status_lines` 同族的理由：命令本体的播报在测例里读不回来），
    /// 所以这一格**不碰网络**——"够不够格去取"由形制尺与登记行判，取不取得到不是这里的宾语。
    #[test]
    fn the_watch_key_is_the_source_bare_sync_reads_and_unwatch_closes_it() {
        use petstore::entitlements as ent;
        const REMOTE: &str = "https://opet.invalid/manifest.json";
        let dir = lic_dir("watch");
        let db = dir.join("opet.db");
        let d = db.to_str().unwrap();

        // ---- 纯函数五格（三档来源 + 两种错形） ----
        let nf: Option<&std::path::Path> = None;
        let nu: Option<&str> = None;
        assert!(
            sync_source(nf, nu, None).is_err(),
            "本机没登记地址时 bare sync 必须点名（不许猜，也不许静默退 0）"
        );
        assert!(
            sync_source(Some(std::path::Path::new("/a")), REMOTE.into(), None).is_err(),
            "--file 与 --url 同时在场 = 吃哪份？当场拒"
        );
        assert!(
            matches!(
                sync_source(nf, REMOTE.into(), None),
                Ok(Source::Remote {
                    from_registry: false,
                    ..
                })
            ),
            "显式 --url 不该被读成登记来的"
        );
        assert!(
            matches!(
                sync_source(Some(std::path::Path::new("/a")), nu, REMOTE.into()),
                Ok(Source::File(_))
            ),
            "给了 --file 就不该去看登记的那一行"
        );
        assert!(
            matches!(
                sync_source(nf, nu, REMOTE.into()),
                Ok(Source::Remote {
                    from_registry: true,
                    ..
                })
            ),
            "登记那一行就是 bare sync 的地址来源"
        );

        // ---- 归属闸：清单来源旗只属于 sync ----
        // 给别的子命令带地址 = 用户以为登记上了，而那条路根本不读它 ⇒ 静默忽略比当场点名坏。
        assert!(
            license(&sv(&["link", "--db", d, "--url", REMOTE])).is_err(),
            "来源旗进了别的子命令 ⇒ 登记语义分了家"
        );
        assert!(
            license(&sv(&["unwatch", "--db", d, "--file", "/nope/a.json"])).is_err(),
            "unwatch 不取清单，带来源旗 = 那句话是假的"
        );

        // 没 watch 过的 unwatch = 幂等，退 0（不是错）。
        assert_eq!(license(&sv(&["unwatch", "--db", d])), Ok(()));

        // 成功那一次才登记：`--file` 走到落账也不会偷偷开那扇窗（窗只能由地址来源开）。
        // 先绑身份：不绑的话 apply 走的是"没人可对表"那一格 ⇒ 零写，下面的水位线证人就没了。
        assert_eq!(
            license(&sv(&[
                "link",
                "--db",
                d,
                "--itch",
                "Tester",
                "--email",
                "tester@example.com"
            ])),
            Ok(())
        );
        assert_eq!(license(&sync_args(d, "manifest_grant.json")), Ok(()));
        let s = Store::open(&db).unwrap();
        assert_eq!(
            ent::watch_read(s.conn()).unwrap(),
            None,
            "本地文件来源写进登记表 ⇒ 下次 bare sync 去打一个本机从没验证过的地址"
        );
        ent::watch_open(s.conn(), REMOTE).unwrap();
        drop(s);

        // 关窗 = 那一行没了，水位线照旧在场（证明它只删登记）。
        assert_eq!(license(&sv(&["unwatch", "--db", d])), Ok(()));
        let s = Store::open(&db).unwrap();
        assert_eq!(ent::watch_read(s.conn()).unwrap(), None);
        assert!(
            petstore::licenses::license_state_get(s.conn(), ent::LAST_MANIFEST_TS_KEY)
                .unwrap()
                .is_some(),
            "unwatch 只该删登记，不该动水位线"
        );
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM entitlements", [], |r| r.get(0))
            .unwrap();
        assert!(n > 0, "关那扇窗不该把已经落账的权益一起撤掉");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ㊿ 开机顺带那一格在 Linux 侧是**同步**跑的（`opet overlay` 在 dispatch 之前敲它），
    /// 所以它拿到的每一条错都必须自己咽下：不 panic、不改走向、账面一字节不动。
    /// 地址 = RFC 2606 的保留域（`.invalid` 按定义解析不到）⇒ "这一发必败" 是确定读数，
    /// 不是对这台机器网络的赌注。水位线不推 = 失败不把顺带压成 48 h（下次开机还会试）。
    #[test]
    fn the_startup_tick_survives_a_dead_address_and_writes_nothing() {
        use petstore::entitlements as ent;
        let dir = lic_dir("tick");
        let db = dir.join("opet.db");
        let d = db.to_str().unwrap();
        // 先绑身份：不绑的话落账走"没人可对表"那一格，"什么都没写"这条证人就成了假绿。
        assert_eq!(
            license(&sv(&[
                "link",
                "--db",
                d,
                "--itch",
                "Tester",
                "--email",
                "tester@example.com"
            ])),
            Ok(())
        );
        // **没登记过 = 连尝试都不留**（"默认零联网"那条承诺的账面形态；也是 ㊿ 那把尺的缺省态）。
        startup_license_tick(Some(d));
        let s = Store::open(&db).unwrap();
        assert_eq!(
            ent::auto_sync_attempt(s.conn()).unwrap(),
            None,
            "没开窗却留下尝试记录 ⇒ 缺省档在发包"
        );
        assert_eq!(ent::watch_read(s.conn()).unwrap(), None);
        drop(s);

        let s = Store::open(&db).unwrap();
        ent::watch_open(s.conn(), "https://opet.invalid/m.json").unwrap();
        assert_eq!(ent::auto_sync_last(s.conn()).unwrap(), None);
        drop(s);

        // 没给 --db 的那一档：直接返回，一个字节都不碰（默认存档那条红线）。
        startup_license_tick(None);
        let s = Store::open(&db).unwrap();
        assert_eq!(
            ent::auto_sync_attempt(s.conn()).unwrap(),
            None,
            "没给存档就没什么可试的 ⇒ 尝试那一格也不该动"
        );
        drop(s);
        let t0 = petstore::clock::now_secs();
        startup_license_tick(Some(d));

        let s = Store::open(&db).unwrap();
        // 这一行是**动态证人**：它证明这一格真的走到过发包那一步（而不是提前悄悄返回）。
        // 地址按定义解析不到 ⇒ 成功那一格照旧空着，两把尺各说各的话。
        let tried = ent::auto_sync_attempt(s.conn()).unwrap();
        assert!(
            tried.is_some() && tried.unwrap() >= t0,
            "顺带那一格没留下尝试记录 ⇒ 它到底是没跑还是没成，status 答不出（实读 {tried:?}）"
        );
        assert_eq!(
            ent::auto_sync_last(s.conn()).unwrap(),
            None,
            "失败把顺带记成\"跑过了\" ⇒ 一次断网就把下一格推到 24 h 之后"
        );
        assert_eq!(
            ent::watch_read(s.conn()).unwrap().as_deref(),
            Some("https://opet.invalid/m.json"),
            "地址解析不到不该顺手把窗关了（用户没要求过这个）"
        );
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM entitlements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "没拿到清单就不该有权益落账");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ㊾ 形状针①：落账嘴**一处** —— app 面只许 `license_sync` 调它；needle 拆写防自数，
    /// 断言消息避开 needle 全词（㊽⑤① 的口径）。
    #[test]
    fn the_entitlement_apply_has_exactly_one_mouth_in_cli() {
        let needle = concat!("entitlements::", "apply(");
        let me = include_str!("gacha_cmd.rs");
        assert_eq!(
            me.matches(needle).count(),
            1,
            "落账在 opet-cli 出现第二个调用点 ⇒ 归约口径分了家"
        );
        for other in ["main.rs", "pack_cmd.rs", "ctl_cmd.rs"] {
            let src = std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src")
                    .join(other),
            )
            .unwrap();
            assert!(!src.contains(needle), "{other} 不许有第二张嘴");
        }
    }

    /// ㊾ 形状针②：HTTP 栈**只进 opet-cli**（D8 分层 = 根 Cargo.toml 第六次真加依赖那段）。
    /// 跑的是全 crates 目录扫描而非点名清单 ⇒ 新 crate 一沾就红（表不用人记得改）。
    #[test]
    fn the_http_stack_lives_only_in_opet_cli() {
        let needle = concat!("ur", "eq");
        let mut hits: Vec<String> = Vec::new();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for e in std::fs::read_dir(dir).expect("crates 目录必须在仓库里") {
            let manifest = e.unwrap().path().join("Cargo.toml");
            if !manifest.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&manifest).unwrap();
            let has = text
                .lines()
                .filter(|l| !l.trim().starts_with('#'))
                .any(|l| l.split(['=']).next().unwrap_or("").trim() == needle);
            if has {
                let name = manifest
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                hits.push(name);
            }
        }
        assert_eq!(
            hits,
            vec!["opet-cli".to_string()],
            "HTTP 栈出了 opet-cli ⇒ D8 分层破了"
        );
    }
}

//! `opet` 命令行入口。M1 = headless 模拟与吞吐基准；
//! M3 起加 `gacha-sim`/`catalog`/`pull`/`redeem`/`starter`/`audit`（盲盒引擎与存档，见 [`gacha_cmd`]）；
//! ㉚ 起同一条道再加 `license`（版本事实：标记 / 权益 / 渠道文件）；
//! M4 起加 `overlay`（Wayland 宠物客户端，与 `opet-overlay-wayland` 共用参数口径）；
//! P1（FLOW §9）加 `pack`（内容包装/卸/预览/校验，见 [`pack_cmd`]）。
//! §3.12 加 `ctl`（控制套接字客户端，与 overlay 的 `--ipc` 配对，见 [`ctl_cmd`]）。

mod ctl_cmd;
mod gacha_cmd;
mod pack_cmd;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use petcore::assets::Manifest;
use petcore::behavior::BehaviorConfig;
use petcore::sim::{Sim, TICK_HZ, run_headless};
use petcore::world::World;

const USAGE: &str = "\
opet <子命令>

M1 可用：
  opet sim headless [--hours H] [--seed S] [--width W] [--height H] [--monitor NAME] [--manifest FILE]
      固定步长跑内核模拟，每 tick 校验世界不变量（§6.1 验收：8h 无位置漂移）
  opet sim bench [--ticks N]
      纯逻辑吞吐（§6.1 验收：≥ 1_000_000 tick/s，release 构建）
  opet sim table
      打印 §3.3 迁移表的 Markdown（改状态机后用它回写设计书）

M3 可用（headless，完整参数：`opet gacha-sim --usage`）：
  opet gacha-sim [--pulls N] [--seed S] [--seeds K]
      100 万次抽样的概率门禁（实测 vs 公示，末行 GATE … result=PASS/FAIL）
  opet catalog rates|validate
      生成/校验概率公示与抽取目录（公示由引擎推导，不是手写的字符串）
  opet pull --count N [--dry-run]
      抽取并落账本；--dry-run 走内存库，不写盘不扣币
  opet redeem --item ID
      碎片商店自选 SSR（不掷骰 ⇒ 不进审计链）
  opet starter --db FILE
      开箱赠送（渠道感知）：免费档 9 件（3 本体 + 6 配件），否则 full 15 件（5 本体 + 10 配件）；幂等；不掷骰 ⇒ 不进审计链
  opet audit verify|export
      审计链校验与导出（第三方只需导出文件 + seed + 公示参数）
  opet license status --db FILE
      只读三行 + 结论：账本里的 edition 标记 / opet_full 权益 / 同目录那枚渠道文件
      一个字都不写 ⇒ 查版本不会把免费档账本改脏（D17）
  opet license mark-free --db FILE
      把这份账本标成免费版（幂等：已有标记 ⇒ 打「照旧」不改写、退 0）
      只有向下方向：标 free = 锁住落盘，解锁走 opet_full 权益行，不走这条
  opet license link --db FILE [--itch USER] [--email EMAIL]
      绑定 itch 身份（权益清单的对表键）。邮箱只现算哈希即丢弃，明文不落盘（㊾）
  opet license sync --db FILE [--file MANIFEST | --url URL] [--dry-run] [--force]
      吃签名权益清单：购买 ⇒ opet_full active，退款 ⇒ 撤销（「立刻撤」的知悉渠道）
      --url 是本机 CLI 唯一的联网点（https-only；Windows 装机面的自动拉取走 GUI 那扇系统窗）
      --force 越过旧清单重放闸（点名用，别当日常）
      成功（非 --dry-run）且来源是 --url ⇒ 顺手把这个地址登记为本机的清单来源
  opet license unwatch --db FILE
      取消那份登记（此后 bare sync 回到「必须重新给地址」，启动顺带/自动拉取都没得跑）
      只删登记：水位线与权益账一字不动，退款链照旧认清单里的时序

M4 可用（完整参数：`opet overlay --help`）：
  opet overlay --probe
      只读打印 Wayland registry 与显示器几何，不映射任何 surface
  opet overlay --manifest FILE [--seconds N] [--monitor NAME] [--panel-top N] [--lang CODE] [--motion TIER]
      前台起宠物 overlay。默认 3 秒自动退出 ⇒ live 桌面上安全。
      ㊿ 启动顺带：带 --db 且本机登记过清单地址、且距上次自动拉取已过 24 h ⇒ 起窗口前先跑一发
      sync（默认仍零外联；登记 = opet license sync --url 成功那一次，关它 = opet license unwatch）
      --panel-top = 顶部栏高度（逻辑像素）：layer-shell 的 margin 从可用区量起，
      不给这个值整只宠物会被下推一个栏高、脚掉到屏幕外
      --lang = zh/en/ja/ko；不写这个开关时依次看 ~/.config/opet/config.toml 的 [ui] lang、
      再看 LC_ALL/LANG，最后默认 en。写错值直接报错退出，不静默退回默认
      --motion = full/reduce/off（判据②「抽卡动画强度可关 / 闪烁可关」，**不碰本体动画**）：reduce 把开箱扩散
      缩到 1/4 并关掉 SSR 白闪，off 整个跳过扩散；两档都不动结果卡停留时间与稀有度色带
  opet overlay --test-rect
      不接内核，画纯色矩形，只验 surface 映射与点击穿透

P1 可用（内容包，完整参数：`opet pack --usage`）：
  opet pack show|verify FILE
      只读预览与逐件预检（不解压、不开库）；verify 末行 GATE … result=PASS/FAIL
  opet pack install FILE [--force] [--max-mb N] [--verify-signature]
      装包并落盘到资产根 + 写库存（obtained_from='pack:<id>'）；被拒绝的包一个字都不留
      附署 = 门禁零：坏签/表外钥/回执不符必拒；缺附署 warn 后照装，--verify-signature 翻成也拒
  opet pack list
      账本侧与磁盘侧并排 + 点名两侧差异（§9.2 第 20 条那条「互不相认」）
  opet pack uninstall PACK_ID
      按归属清单删，别人手工放的一律保留
  opet pack sign FILE.petpack [--key PATH]
      产官方形 detached 附署 .minisign + 打 keyid + 立刻自验；私钥未被 gitignore 命中 ⇒ 拒绝

§3.12 控制套接字（完整参数：`opet ctl --usage`）：
  opet ctl [--socket PATH] [--timeout MS] <method> [json-params]
      给**在跑的**宠物（overlay 带 `--ipc` 起的那只）发一条 NDJSON 控制请求，一行一答，
      应答原文进 stdout。方法白名单九条（pet.status/stop/pause/resume/pull/swap/equip/oneshot、
      lang.set），每一条都汇入既有点位的同一条路径 ⇒ ctl 能做的不超出鼠标能做的。
      退出码 0/1/2/3 = 应答 ok / 宠物答了而拒绝 / 用法错（没上 socket）/ 连不上在跑的实例
      —— 3 那一档就是设计书 §10.2 给插件 widget 读的「没在跑」信号，200 ms 超时。

  opet --help
";

/// M1 门槛：每秒至少这么多 tick。
const TICK_RATE_GATE: f64 = 1_000_000.0;

/// M3 的子命令名。放在这里而不是 `gacha_cmd` 里，是因为**路由**发生在 `main`；
/// 两处共用这一张表，就不会出现"加了一个命令但忘了进 usage"。
///
/// ㉚ `license` 也走这条道：它读的是同一张账本（`license_state` / `entitlements`），
/// 而"版本"这个事实在 CLI 上只有抽卡那一条消费者 ⇒ 分两张表就是分两个入口去漂移。
const GACHA_CMDS: [&str; 7] = [
    "gacha-sim",
    "catalog",
    "pull",
    "redeem",
    "starter",
    "audit",
    "license",
];

#[derive(Debug)]
pub struct Opts {
    hours: f32,
    ticks: Option<u64>,
    seed: u64,
    width: f32,
    height: f32,
    monitor: String,
    manifest: Option<PathBuf>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            hours: 8.0,
            ticks: None,
            seed: 1,
            width: 1920.0,
            height: 1080.0,
            monitor: "DP-1".into(),
            manifest: None,
        }
    }
}

pub(crate) fn num(args: &[String], i: &mut usize, name: &str) -> Result<f64, String> {
    *i += 1;
    let raw = args.get(*i).ok_or_else(|| format!("{name} 缺少参数值"))?;
    raw.parse::<f64>()
        .map_err(|e| format!("{name} 不是数字: {e}"))
}

/// 整数选项专用：**不能走 [`num`]**。f64 只有 53 位有效位，而 seed 是 u64
/// （实测 `7377030585196009423` 经 f64 变成 `…472`），用浮点接它会让
/// `audit verify --file … --seed …` 重放出另一个哈希 ⇒ 好账本被验成"骰子被动过"。
pub(crate) fn ints(args: &[String], i: &mut usize, name: &str) -> Result<u64, String> {
    *i += 1;
    let raw = args.get(*i).ok_or_else(|| format!("{name} 缺少参数值"))?;
    raw.trim()
        .parse::<u64>()
        .map_err(|e| format!("{name} 不是非负整数: {e}"))
}

pub(crate) fn word(args: &[String], i: &mut usize, name: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("{name} 缺少参数值"))
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--hours" => o.hours = num(args, &mut i, "--hours")? as f32,
            "--width" => o.width = num(args, &mut i, "--width")? as f32,
            "--height" => o.height = num(args, &mut i, "--height")? as f32,
            "--seed" => o.seed = ints(args, &mut i, "--seed")?,
            "--ticks" => o.ticks = Some(ints(args, &mut i, "--ticks")?),
            "--monitor" => o.monitor = word(args, &mut i, "--monitor")?,
            "--manifest" => o.manifest = Some(PathBuf::from(word(args, &mut i, "--manifest")?)),
            other => return Err(format!("未知选项: {other}")),
        }
        i += 1;
    }
    Ok(o)
}

fn load_manifest(path: Option<&PathBuf>) -> Result<Manifest, String> {
    match path {
        None => Ok(petcore::assets::default_manifest()),
        Some(p) => {
            let s = p
                .to_str()
                .ok_or_else(|| "清单路径不是合法 UTF-8".to_string())?;
            Manifest::load(s).map_err(|e| format!("清单加载失败: {e}"))
        }
    }
}

fn sim_from<'m>(o: &Opts, manifest: &'m Manifest) -> Sim<'m> {
    let world = World::single(&o.monitor, o.width, o.height, 1.0);
    Sim::new(world, manifest, o.seed, BehaviorConfig::default())
}

fn headless(o: &Opts) -> Result<(), String> {
    let manifest = load_manifest(o.manifest.as_ref())?;
    let ticks = (o.hours as f64 * 3600.0 * TICK_HZ as f64).round() as u64;
    let sim = sim_from(o, &manifest);
    let started = Instant::now();
    let (stats, fingerprint) =
        run_headless(sim, ticks).map_err(|e| format!("漂移/不变量失败: {e}"))?;
    let wall = started.elapsed().as_secs_f64().max(1.0 / 1_000_000.0);

    println!(
        "headless: {} tick（{} 小时模拟时间）seed={} 指纹={:016x}",
        stats.ticks, o.hours, o.seed, fingerprint
    );
    println!(
        "  实速 {:.0} tick/s，墙钟 {:.1}s",
        stats.ticks as f64 / wall,
        wall
    );
    let ticks = stats.ticks.max(1) as f64;
    println!(
        "  迁移 {} 次；新 buffer {}（{:.1}%）、仅移动 surface {}（{:.1}%）、无事 {}（{:.1}%）",
        stats.transitions,
        stats.frames_presented,
        100.0 * stats.frames_presented as f64 / ticks,
        stats.surface_moves,
        100.0 * stats.surface_moves as f64 / ticks,
        stats.frames_skipped,
        100.0 * stats.frames_skipped as f64 / ticks,
    );
    for (state, n) in stats.state_ticks.iter().filter(|(_, n)| *n > 0) {
        let name = format!("{state:?}");
        println!(
            "  {name:<9} {n:>10} tick  {:.2}%",
            *n as f64 * 100.0 / stats.ticks as f64
        );
    }
    Ok(())
}

fn bench(o: &Opts) -> Result<(), String> {
    let manifest = load_manifest(o.manifest.as_ref())?;
    let ticks = o.ticks.unwrap_or(3_000_000);
    let mut sim = sim_from(o, &manifest);
    // 吞吐数字不含不变量校验，和 §6.1 的"纯逻辑"口径一致
    let started = Instant::now();
    sim.run(ticks);
    let secs = started.elapsed().as_secs_f64().max(1.0 / 1_000_000.0);
    let rate = ticks as f64 / secs;
    println!(
        "bench: {ticks} tick 用时 {:.3}s ⇒ {:.0} tick/s（门槛 {TICK_RATE_GATE:.0}）",
        secs, rate
    );
    if rate < TICK_RATE_GATE {
        return Err(format!(
            "吞吐未达标：{rate:.0} tick/s < {TICK_RATE_GATE:.0}。请用 --release 构建。"
        ));
    }
    println!("  通过 §6.1 吞吐门禁");
    Ok(())
}

/// `opet overlay`：解析与运行环都取自 [`overlay_wayland::cli`]，与独立二进制
/// `opet-overlay-wayland` 一字不差（D3 要的是"宠物不在常驻 shell 进程里"，
/// 前台命令本身就是一个独立进程，systemd 服务则直接起那个二进制）。
fn overlay(args: &[String]) -> ExitCode {
    use overlay_wayland::cli::{Outcome, USAGE};
    // ㊿ 启动顺带（Linux 侧的自动那一格）：**只有 `--db` 在场、且这一条是要真起窗口的那一路**
    // 才可能出网，且要过 24 h 那把尺（判定与播报都在 `gacha_cmd::startup_license_tick` 里）。
    // 诊断档（`--probe` / `--audio-ping` / `--test-rect`）与 `--help` 一律跳过：那些路本来
    // 就不碰存档，让它们去联网 = "只读探测"那句承诺变谎。解析失败也跳过（错误归 dispatch 报）。
    if !args.iter().any(|a| a == "--help" || a == "-h") {
        if let Ok(p) = overlay_wayland::cli::parse(args) {
            if !p.probe && !p.audio_ping && !p.test_rect {
                gacha_cmd::startup_license_tick(p.db.as_deref());
            }
        }
    }
    match overlay_wayland::cli::dispatch(args) {
        Ok(Outcome::Help(usage)) => {
            print!("{usage}");
            ExitCode::SUCCESS
        }
        Ok(Outcome::Ran) | Ok(Outcome::Probed(true)) => ExitCode::SUCCESS,
        // 探测没通过：报告已经打出来了，非零退出给 Phase B 脚本判定用
        Ok(Outcome::Probed(false)) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("错误: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn ctl(args: &[String]) -> ExitCode {
    match ctl_cmd::talk(args) {
        // 应答原文进 stdout（脚本自己 jq），退出码由 `ok` 字段决定 ⇒ 两件事各归一处。
        Ok((reply, code)) => {
            println!("{reply}");
            ExitCode::from(code)
        }
        Err(ctl_cmd::CtlError::Usage(e)) => {
            eprintln!("opet ctl: {e}（完整参数：opet ctl --usage）");
            ExitCode::from(2)
        }
        Err(ctl_cmd::CtlError::Unreachable(e)) => {
            // §10.2 那一档：widget 与脚本都读退出码 3，这句话给人看、带上原因。
            eprintln!("opet: 没有在跑的宠物（overlay 需带 --ipc）: {e}");
            ExitCode::from(3)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // overlay 与 M3 的退出码自成一套，不进下面的 Ok/Err 通道：
    // 它们的"非零"是**门禁判红**（已经打过 k=v 了），不该再附一坨 usage。
    if args.first().map(String::as_str) == Some("overlay") {
        return overlay(&args[1..]);
    }
    if let Some(cmd) = args.first().map(String::as_str) {
        if GACHA_CMDS.contains(&cmd) {
            if args.get(1).map(String::as_str) == Some("--usage") {
                print!("{}", gacha_cmd::USAGE);
                return ExitCode::SUCCESS;
            }
            return gacha_cmd::dispatch(&args);
        }
    }
    // `pack` 与上面同一形状（判红/拒绝已经打过原因）。裸 `opet pack` 打完整参数而不是报错：
    // 六个子命令的名字就在 USAGE 里，"忘了参数"比"参数写错"更常见。
    if args.first().map(String::as_str) == Some("pack") {
        if args.len() == 1 || args.get(1).map(String::as_str) == Some("--usage") {
            print!("{}", pack_cmd::USAGE);
            return ExitCode::SUCCESS;
        }
        return pack_cmd::dispatch(&args[1..]);
    }
    // `ctl` 与 overlay/gacha 同一形状：退出码自己的一套（0/1/2/3），不进 Ok/Err 通道、
    // 不附 usage 全文 —— 脚本读 $? 就行，而 §10.2 把 3 定义成了 widget 的判据。
    // 裸 `opet ctl` 打完整参数（与 `opet pack` 同一惯例：忘参数比写错参数常见）。
    if args.first().map(String::as_str) == Some("ctl") {
        if args.len() == 1 || args.get(1).map(String::as_str) == Some("--usage") {
            print!("{}", ctl_cmd::USAGE);
            return ExitCode::SUCCESS;
        }
        return ctl(&args[1..]);
    }
    let result = match args.first().map(String::as_str) {
        Some("sim") => {
            let sub = args.get(1).map(String::as_str).unwrap_or("");
            let rest: Vec<String> = args.iter().skip(2).cloned().collect();
            match parse_opts(&rest) {
                Err(e) => Err(e),
                Ok(o) => match sub {
                    "headless" => headless(&o),
                    "bench" => bench(&o),
                    "table" => {
                        print!("{}", petcore::behavior::transition_table_markdown());
                        Ok(())
                    }
                    other => Err(format!(
                        "未知的 sim 子命令: {other}（可用：headless, bench, table）"
                    )),
                },
            }
        }
        Some("-h") | Some("--help") | Some("help") => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => Err(format!("未知子命令: {other}")),
        None => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("错误: {e}");
            eprintln!("\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

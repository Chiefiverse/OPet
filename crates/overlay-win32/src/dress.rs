//! 换装的**资产**那一半：落库、扫盘、解码（第二批 M5e）。
//!
//! ## M7-b0（2026-11-24）从这里拿走了什么
//!
//! 原来标题里还有"连库"两个字：`Gacha`（连库 + 装目录 + `balance` + `pull`）当时是本文件里
//! 手写的一份，注释写着"与 Wayland `Gacha::pull` 同一份语义，逐条对齐"。**对齐是人做的事**，
//! 而分叉的症状先出现在屏上、不报在编译器上 ⇒ 那一份已删，两家现在点同一个
//! [`overlay_report::Gacha`]。同一层还带上了收藏册的行生产者、本体库扫盘（
//! [`overlay_report::bodies::check_body`]）与「概率」那五行，Windows 侧 M7 的面板直接复用。
//!
//! ⚠️ 下面"两处平台形状差异"讲的都是**配件**（本文件仍自己扫），而**配件与本体在这一格上
//! 不对称是有意的**：配件侧本平台确实没有独立轮廓对象（第 1 条），所以那边是 3 道；本体侧的
//! 扫盘要产出 `regions` 给 Wayland 用，Windows 只是**读不到它**而不是不需要它 ⇒ 共用的那一份
//! 保留第 ④ 道（取舍与理由写在 `overlay-report/src/bodies.rs` 模块头）。
//!
//! ## 为什么这个模块不带 `#[cfg(windows)]`
//!
//! [`crate::app`] 顶上那一节解释了"Windows 那一整块收进 `#[cfg(windows)] mod win`"：宿主上
//! 看不见的代码必须在类型系统层面也不存在，否则 clippy 的未使用导入会红。那个理由在这里
//! **不成立**，因为这一文件用到的类型没有一个是 Windows 的：
//! `AccessoryManifest` / [`Atlas`] / [`Worn`] / [`Gacha`] 全跨平台（`Gacha` 来自
//! `overlay-report`，M7-b0 之后它是**两家共用**的那一份，本文件只留调用点）。
//!
//! 于是这一层是**唯一能把换装判据打到红的地方**。`App` 要连 Windows 才构造得起来（`Client::open`
//! 是第一步），而本项目对"屏上 A、记忆里 B"这一族形状的取证手段从来是**自动化断言 + 源级门禁**
//! （`overlay-wayland` 那五条 `demo_mode_*` / `pixels_and_the_ledger_*`），cross-compile 只证类型
//! 与链接、不跑一行。所以"演示态一个字都不写""穿上必然同时改像素与那一行账"这两条判据
//! 在这里拆成自由函数 —— 与 [`overlay_common::dress`] 头里那条先例同一条：**纯决策在共用层，
//! IO 与像素留在各家**，而各家那份 IO 也得能在宿主上红。
//!
//! ## 与 Wayland 那一份的两处**平台形状**差异（不是两套判据）
//!
//! 1. **门禁 3 道而不是 5 道**：那边是 `load` / `validate_against` / `polygon.json` 装载 /
//!    逐格轮廓齐不齐 / 解码。本平台**没有独立轮廓对象** —— `WM_NCHITTEST` 读的就是叠完之后的
//!    那份像素（[`crate::stage`] 模块头"为什么 Windows 读像素、Wayland 读 `polygon.json`"），
//!    所以"帽子画出来了而点不到"这一族在结构上不存在：画上了就点得到，没画上就点不到。
//!    剩下两道 = 启动的 `load` + `validate_against`，第五道（解码）排在穿上那一刻，同那边。
//! 2. **没有 `merged` 并集**：[`Candidate`] 因此只有元数据，穿上不需要"换一份轮廓对象"这一步。

use std::path::{Path, PathBuf};

use petcore::assets::{AccessoryManifest, Manifest};
use petcore::behavior::AssetKey;
use petcore::gacha::ItemKind;
use petstore::paths::AssetRoot;

use overlay_common::atlas::Atlas;
use overlay_common::dress::coverage_report;

use overlay_report::Gacha;

use crate::stage::Worn;

/// 穿着这件事**落不落库**的唯一判据（P3）。两个动作共用一条理由：屏上穿的与库里记着的
/// 必须是同一件事，否则重启回到另一顶帽子，而"重启后还穿着"（J3）就成了一句注释。
///
/// `enum` 而不是 `bool`：这一处有三个**互斥**的结论，而两个布尔量能表示 4 种、其中 2 种
/// 是没人能解释的（本项目"能表示就迟早会被表示错"那一族）。
pub enum WornWrite {
    /// 真写进库了（`--db` 且连得上）。
    Written,
    /// **演示态一个字都不写**，也不报错 —— 但调用方必须打一行，否则用户会以为记下了。
    DemoSkipped,
    /// 给了 `--db` 而这一轮连不上库 ⇒ 没地方可写。错误只是一行字（硬约束 3）。
    NoStore,
}

/// 穿上 = 把"这一格现在穿这件"写进 `equipped`。**自由函数而不是 `App` 的方法**，同 Wayland
/// 那条理由（`App` 离开 Windows 构造不起来，而这一句只吃一个 `Option<Gacha>` ⇒ 拆出来才打得红），
/// 在本平台还要多一层：`App` 整个在 `#[cfg(windows)]` 里，不拆就**一条宿主断言都写不出**。
///
/// `dry_run` 排在最前且**不调** `ensure_gacha`：演示态连"顺手把内存库那一行写上"都不该做，
/// 因为那行永远不可能在重启后还在，而屏上没有这件事。
pub fn write_equip(
    gacha: &mut Option<Gacha>,
    dry_run: bool,
    slot: &str,
    item_id: &str,
) -> Result<WornWrite, String> {
    if dry_run {
        return Ok(WornWrite::DemoSkipped);
    }
    let Some(g) = gacha.as_mut() else {
        return Ok(WornWrite::NoStore);
    };
    g.store
        .equip(petstore::DEFAULT_PROFILE, slot, item_id)
        .map_err(|e| format!("equipped 写入失败: {e}"))?;
    Ok(WornWrite::Written)
}

/// 脱下 = 删掉那一格。与 [`write_equip`] 同一条演示态判据，同拆法。
pub fn clear_equip(
    gacha: &mut Option<Gacha>,
    dry_run: bool,
    slot: &str,
) -> Result<WornWrite, String> {
    if dry_run {
        return Ok(WornWrite::DemoSkipped);
    }
    let Some(g) = gacha.as_mut() else {
        return Ok(WornWrite::NoStore);
    };
    g.store
        .unequip(petstore::DEFAULT_PROFILE, slot)
        .map_err(|e| format!("equipped 删除失败: {e}"))?;
    Ok(WornWrite::Written)
}

/// 一件**磁盘上合格**的配件：元数据 + 所在目录，**一像素未解**。
///
/// `merged` 在这一族里不存在（本平台没有独立轮廓对象，见模块头差异 1），所以启动门禁交出的
/// 就是纯元数据 ⇒ [`crate::app`] 里"穿上"的唯一失败模式只剩"sheet 解不开"。把一件坏配件的
/// 判定推迟到用户点下那一行，等于让屏上一个能点而没有反馈的控件（本项目对假按钮的一贯立场）。
#[derive(Debug)]
pub struct Candidate {
    /// **库存那一侧的身份** = 库目录名。`owned()` 过滤、`inventory.item_id`、恢复那一行的比对
    /// 认的都是这一个（`AssetDir` 的 `id` 也是目录名）⇒ 三条路必须同一个键。
    pub id: String,
    /// 清单里写的 slug（`accessory.json` 的 `slug`，也是 `fits` 比的那个名字）。
    ///
    /// ⚠️ 它与 [`Self::id`] **可以不相等**（生产者 `pack.py --accessory` 让两者相等，手工塞进库的
    /// 未必），而不相等就是"屏上这件叫 A、库存记的是 B"。[`discover_accessories`] 为此专门打一行。
    pub slug: String,
    /// 三件套所在目录（`sheet.webp` 与 `accessory.json` 同目录 = 生产者 `pack.py --accessory` 的约定；
    /// 第三件 `polygon.json` 本平台**不读**，但包里有它，所以那句话仍然写"三件套"）。
    pub dir: PathBuf,
    pub manifest: AccessoryManifest,
}

/// 配件库在哪 —— **只由环境决定，命令行没有第二个入口**（Wayland 同一条裁定）。
///
/// 规则本身不在这里：它在 [`petstore::paths::AssetRoot`]，与本体侧那一根、与安装器写入的那一根
/// 同源（M5d 把 Windows 那条链补上：`%LOCALAPPDATA%\opet\accessories` 那一族）。
///
/// 返回 `Option` 而不是直接 `PathBuf`：`%USERPROFILE%` 与 `$HOME` 都读不到时**没有库**，
/// 不去猜一个根目录下的 `/.local/share`。那一档下换装页三行照样画出来、照样点得到，
/// 只是"穿上"打一行"库里没有可用配件"——**没有东西可穿不等于没有这个功能**。
pub fn accessory_root() -> Option<PathBuf> {
    AssetRoot::resolve(ItemKind::Accessory).map(|r| r.path)
}

/// [`discover_accessories`] 的内层：一个目录 → 一件候选，或一句点名它错在哪的说明。
///
/// 单列成函数有两个理由，原样继承 Wayland：① `dir` 在这里只被**借走**（`&Path`），调用方随后
/// 还要拿它打"跳过谁"那行。② 真产物那一轮（`tests/accessory_product.rs` 的 Windows 等价物）
/// 照同一套顺序走时，收一个 `&Path` 比收一整个库目录更好摆。
pub fn check_accessory(dir: &Path, body: &Manifest) -> Result<Candidate, String> {
    let path = dir.join("accessory.json");
    let name = path.to_str().ok_or("配件清单路径不是 UTF-8")?;
    let acc = AccessoryManifest::load(name).map_err(|e| format!("清单 {name} 加载失败: {e}"))?;
    // 这道比对是 D16 路线 B 唯一真正防的东西：配件与本体**不是同一份网格**时，叠加不会报错，
    // 只会把帽子画歪 —— 而屏上画歪的帽子没有任何门禁看得见。
    acc.validate_against(body)
        .map_err(|e| format!("拒绝配件 {}（{e}）", acc.slug))?;
    Ok(Candidate {
        // 身份 = **目录名**，不是 slug：库存的 `item_id` 与安装器落盘的 `<id>/` 认的都是这一级。
        id: dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("{} 的目录名不是合法 UTF-8 ⇒ 无法与库存对齐", dir.display()))?
            .to_string(),
        slug: acc.slug.clone(),
        dir: dir.to_path_buf(),
        manifest: acc,
    })
}

/// 启动时扫一遍配件库 ⇒ 换装页能选的那张表（**只有元数据，一像素未解**）。
///
/// 解码为什么必须留到穿上那一刻，同 Wayland 那条字面理由：`VmHWM` 是**高水位**，启动时
/// "每件解码一次再丢掉"与"全部常驻"给出同一个峰值（那边实测 59,164 kB 越过用户签的 57,344 kB）。
/// 顺序也是同一件事：`validate_against` 是纯元数据比对，而 sheet 解码是几十毫秒和几 MiB。
///
/// ⚠️ **这里一个 `Err` 都不出**：库里一个坏文件的后果是"少一件可穿"，不是"宠物起不来"
/// （硬约束 3）。每条跳过打一行**点名是哪件、错在哪一道**的 stderr ⇒ 少了什么用户看得见。
pub fn discover_accessories(root: &Path, body: &Manifest) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(rd) => rd,
        Err(e) => {
            eprintln!(
                "accessories: 库 {} 打不开（{e}）⇒ 换装页「穿上」点了不会有效果",
                root.display()
            );
            return found;
        }
    };
    // 目录名参与排序：`read_dir` 的顺序由文件系统给，同一台机器上两次启动可能不同 ⇒
    // 换装页的"换一件"循环会把用户从一个配件直接跳到另一个不相干的配件。
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("accessory.json").is_file())
        .collect();
    dirs.sort();
    for dir in dirs {
        match check_accessory(&dir, body) {
            Ok(cand) => {
                // 两个名字不一致 ⇒ 库存那本账（认目录名）与屏上那件（叫 slug）会对不上，而
                // "为什么这件我抽到了却不出现"是问不出来的。
                if cand.id != cand.slug {
                    eprintln!(
                        "accessories:   ⚠ 目录名 {} 与清单 slug {} 不一致 ⇒ 库存按 {} 记账、屏上叫 {}",
                        cand.id, cand.slug, cand.id, cand.slug
                    );
                }
                // **覆盖哪些底盘状态**必须打出来，而且缺的时候要把缺的点名。这条行是本轮唯一的
                // "为什么有些动作看不到帽子"的出口：清单只声明 `idle` 是一件**合法**的配件
                // （`covers()` 为假 ⇒ `blit_over` 按设计不叠），而它上屏后的形状与"叠加坏了"
                // 一模一样，只有这一行分得开两者。措辞出口 = `dress::coverage_report`（三家
                // 共用一份）；分母 = 底盘九档，dance 是叠层、绝不计入"缺"（S5 修的那句谎）。
                eprintln!(
                    "accessories:   {} 叠 {:?} 档 · {} · sheet 未解（穿上才读）",
                    cand.slug,
                    cand.manifest.slot,
                    coverage_report(|k| cand.manifest.covers(k), body.has(AssetKey::Dance)),
                );
                found.push(cand);
            }
            Err(err) => eprintln!(
                "accessories: 跳过 {}（{}）⇒ 这一件不进换装页，其余不受影响",
                dir.display(),
                err
            ),
        }
    }
    eprintln!(
        "accessories: 库 {} ⇒ {} 件可用{}",
        root.display(),
        found.len(),
        if found.is_empty() {
            "（「穿上」不会有效果；把 `pack.py --accessory` 的三件套放进这里）"
        } else {
            ""
        }
    );
    found
}

/// 起点本体的身份 = `--manifest` 那个路径的**目录名**（`id = 目录名`那条既有裁定 ⇒
/// `split_body_row` 剥下来的那一行与它比才有读数）。
///
/// 矩形档不读盘，内置 fixture 也没有目录名可取 ⇒ 退化成清单 `slug`，而且**在这里**说清，
/// 不留到屏上去猜。
pub fn start_body_id(manifest_path: Option<&Path>, slug: &str) -> String {
    manifest_path
        .and_then(|p| p.parent())
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
        .map(String::from)
        .unwrap_or_else(|| slug.to_string())
}

/// **到这一步才解码**第二张 sheet ⇒ 换装的唯一内存执行点。
///
/// 只剩一道可能失败 = sheet 读不开，而它的产物是一个 `Err` 字符串（调用方打一行、停在未穿），
/// 不是 panic。Wayland 那一份在这里多一步"取并集轮廓"，本平台没有那个对象（模块头差异 2）。
pub fn decode(cand: &Candidate) -> Result<Worn, String> {
    let acc = &cand.manifest;
    let sheet = cand.dir.join(acc.sheet.as_str());
    let atlas = Atlas::load(
        sheet.to_str().ok_or("配件 sheet 路径不是 UTF-8")?,
        acc.grid.cols as u32,
        acc.grid.rows as u32,
        acc.grid.w,
        acc.grid.h,
    )
    .map_err(|e| format!("{}: {e}", sheet.display()))?;
    eprintln!(
        "accessory: 穿上 {}（{}x{} {} KB → 解码 {} ms / {:.3} MiB）",
        acc.slug,
        atlas.width,
        atlas.height,
        atlas.encoded_bytes / 1024,
        atlas.decode_ms,
        atlas.decoded_bytes() as f64 / (1024.0 * 1024.0),
    );
    Ok(Worn {
        manifest: acc.clone(),
        atlas,
    })
}

#[cfg(test)]
mod tests {
    use overlay_common::dress::plan_restore;
    use overlay_common::l10n::Key;
    // `Gacha` 上提 `overlay-report`（M7-b0）之后，这几个名字只剩**测试**在读：生产行的路
    // 径在共用层，本文件的 lib 侧不点名它们 ⇒ 显式提到这里而不是顶层。
    use overlay_common::l10n::Lang;
    use petcore::gacha::{Catalog, Currency, Rarity};
    use petstore::Store;

    use super::*;

    /// 本体清单（16 px 格 / 8 列 / 4 行，两档状态）。与 `overlay-wayland` 那条 `BODY_JSON`
    /// **同一份字面量**：两平台拿同一份输入比，`validate_against` 的结论才不许分叉。
    const BODY_JSON: &str = r#"{"format":2,"slug":"tiny","sheet":"sheet.webp","grid":{"cols":8,"rows":4,"w":16,"h":16},"states":{"idle":{"rows":[0,1],"fps":8,"loop":true},"run":{"rows":[2,3],"fps":16,"loop":true}},"anchor":{"feet":[8,15]}}"#;

    /// 全过的帽子：`fits` 指得上面的本体，`idle` 的 rows/fps/loop 与本体**逐位**相等。
    const HAT_JSON: &str = r#"{"format":2,"slug":"cap","display_name":"蓝帽","slot":"head","fits":["tiny"],"sheet":"sheet.webp","grid":{"cols":8,"rows":4,"w":16,"h":16},"states":{"idle":{"rows":[0,1],"fps":8,"loop":true}}}"#;

    const CELL: u32 = 16;
    const COLS: u32 = 8;
    const ROWS: u32 = 4;

    fn body() -> Manifest {
        Manifest::parse(BODY_JSON).expect("本体清单该合法")
    }

    /// 往库里落一件配件的**清单**（像素由各个测例自己决定要不要给）。
    fn hat_in(dir: &Path, name: &str, json: &str) {
        let path = dir.join(name).join("accessory.json");
        std::fs::create_dir_all(path.parent().expect("有父目录")).expect("建目录");
        std::fs::write(&path, json.as_bytes()).expect("写清单");
    }

    /// `rows` 行全不透明像素的 lossless webp（**只给 `decode` 那一条测例用**）。
    fn sheet_bytes(rows: u32) -> Vec<u8> {
        let w = COLS * CELL;
        let h = rows * CELL;
        let rgba = vec![255u8; (w * h * 4) as usize];
        overlay_common::atlas::encode_lossless_rgba(&rgba, w, h).expect("lossless webp 该编得出来")
    }

    fn sole(dir: &Path, body: &Manifest) -> Candidate {
        let found = discover_accessories(dir, body);
        assert_eq!(found.len(), 1, "这套资产该恰好产出一件候选，实际 {found:?}");
        found.into_iter().next().expect("上面查过 len == 1")
    }

    // ── ① 落库那三档：演示态一个字都不写（P3；overlay-common 头里点名要 Win32 自带这条）───

    /// **演示态一个字都不落库**（FLOW §9 P3 明写"这条要写进测试，防顺手修好"）。
    ///
    /// ⚠️ 这条不是 Wayland 那条的复制粘贴就完事：共用层只放**纯判据**，而 `write_equip` 是 IO，
    /// 今天全网有两份实现（`overlay_common::dress` 模块头最后一段把这笔债写在了明面上）。
    /// 两份实现 ⇒ 两份都得有同一组断言，否则 Win32 侧那份改了没人知道。
    ///
    /// 三档顺序 = 危险程度：① 库就在手边也不许写（拿**真好用的**内存库测，`None` 那一档证不了
    /// `dry_run` 起了作用）② 同一只库同一个动作，只是这轮不是演示态 ⇒ 必须真写得进去
    /// ③ 连不上库不许 panic、也不许编出"写好了"的结论。
    #[test]
    fn demo_mode_writes_nothing_while_a_real_store_keeps_the_row() {
        let mut gacha = Some(Gacha::connect(None).expect("内存库该建得起来"));
        let read = |g: &Option<Gacha>| {
            g.as_ref()
                .unwrap()
                .store
                .equipped(petstore::DEFAULT_PROFILE)
        };
        assert!(
            matches!(
                write_equip(&mut gacha, true, "head", "cap").unwrap(),
                WornWrite::DemoSkipped
            ),
            "演示态要的是 DemoSkipped 这个**结论**，不是 Ok(())（调用方按结论决定打哪一行）"
        );
        assert!(
            read(&gacha).unwrap().is_empty(),
            "无 `--db` 那一轮写进内存库 = 对用户说「记下了」而它必然不还在"
        );
        assert!(matches!(
            write_equip(&mut gacha, false, "head", "cap").unwrap(),
            WornWrite::Written
        ));
        assert_eq!(
            read(&gacha).unwrap(),
            vec![("head".to_string(), "cap".to_string())],
            "①②合起来才证明拦下来的是 `dry_run` 这个条件本身"
        );
        let mut none = None;
        assert!(matches!(
            write_equip(&mut none, false, "head", "cap").unwrap(),
            WornWrite::NoStore
        ));
    }

    /// 脱下 = 删那一格。同上一条的三档，方向反过来（"删不掉"的后果是重启帽子自己回来）。
    #[test]
    fn unworn_clears_the_row_and_demo_has_nothing_to_clear() {
        let mut gacha = Some(Gacha::connect(None).expect("内存库该建得起来"));
        write_equip(&mut gacha, false, "head", "cap").unwrap();
        assert!(matches!(
            clear_equip(&mut gacha, true, "head").unwrap(),
            WornWrite::DemoSkipped
        ));
        assert!(
            !gacha
                .as_ref()
                .unwrap()
                .store
                .equipped(petstore::DEFAULT_PROFILE)
                .unwrap()
                .is_empty(),
            "演示态的「脱下」也不许动库：屏上没了而库里还记着，是**另一种**谎，不是同一种"
        );
        assert!(matches!(
            clear_equip(&mut gacha, false, "head").unwrap(),
            WornWrite::Written
        ));
        assert!(
            gacha
                .as_ref()
                .unwrap()
                .store
                .equipped(petstore::DEFAULT_PROFILE)
                .unwrap()
                .is_empty()
        );
        let mut none = None;
        assert!(matches!(
            clear_equip(&mut none, false, "head").unwrap(),
            WornWrite::NoStore
        ));
    }

    /// **UI 那两个写函数写的，就是下一个进程要打开的那只文件**（P3 唯一一条走完的写链）。
    ///
    /// 上面两条用内存库，`petstore/tests/equipped_roundtrip.rs` 测 `Store` 本体 ⇒ 两边都绿而
    /// 中间没接上，是本项目"两个事实源互不相认"那一族的真实形状。这里走**文件**：写四轮 →
    ///  drop → 第二个 `Gacha` 开同一路径 → 读回来的必须是最后一笔，且那一笔必须还能被
    /// [`plan_restore`] 走回 `wear`（否则 J3"重启还穿着"只在库里成立、在屏上不成立）。
    #[test]
    fn the_ui_writes_the_very_file_the_next_process_opens() {
        let dir = tempfile::tempdir().expect("临时目录该建得起来");
        let path = dir.path().join("opet.db");
        let path_str = path.to_str().expect("临时路径该是 UTF-8");

        let mut a = Some(Gacha::connect(Some(path_str)).expect("带 `--db` 那条路该连得上文件库"));
        for id in ["cap", "beanie"] {
            assert!(matches!(
                write_equip(&mut a, false, "head", id).unwrap(),
                WornWrite::Written
            ));
        }
        assert!(matches!(
            clear_equip(&mut a, false, "head").unwrap(),
            WornWrite::Written
        ));
        assert!(matches!(
            write_equip(&mut a, false, "head", "cap").unwrap(),
            WornWrite::Written
        ));
        drop(a);

        let b = Gacha::connect(Some(path_str)).expect("第二个进程该开得了同一只文件");
        let rows = b
            .store
            .equipped(petstore::DEFAULT_PROFILE)
            .expect("读 equipped 不该失败");
        assert_eq!(
            rows,
            vec![("head".to_string(), "cap".to_string())],
            "写了四轮而文件里没有净效果 ⇒ 那些笔只活在进程 A 的连接上（J3 必然红）"
        );
        let ids: Vec<String> = vec!["cap".into()];
        let slots: Vec<String> = vec!["head".into()];
        let plan = plan_restore(&rows, &ids, &slots, &[0]);
        assert_eq!(
            plan.wear,
            Some(0),
            "文件里那一行必须能走回 `wear`：{:?}",
            plan.notes
        );
    }

    // ── ② 扫盘：一件坏文件的后果是"少一件可穿"，不是"宠物起不来"（硬约束 3）───

    /// 三个方向的空库都必须是**空表**而不是错误：① 目录不存在 ② 目录存在而空
    /// ③ 目录里有子目录而**没有** `accessory.json`。
    ///
    /// 第 ③ 档最容易被写错：拿 `read_dir` 的每一项直接当候选，那么用户手放的 `README/`
    /// 会变成换装页里一行点了必然失败的配件（本项目对假按钮的一贯立场）。
    /// 本平台这里没有"轮廓被改动"可断（Wayland 那一条断的是本体 `Regions` 逐位不变）⇒
    /// 断言只剩候选表本身。
    #[test]
    fn an_empty_library_yields_no_candidates() {
        let dir = tempfile::tempdir().expect("临时目录");
        let m = body();
        let missing = dir.path().join("nope");
        assert!(
            discover_accessories(&missing, &m).is_empty(),
            "库不存在 ⇒ 应当是「没有可穿」，不是错误、更不是 panic"
        );
        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).expect("建空库");
        assert!(
            discover_accessories(&empty, &m).is_empty(),
            "空目录 ⇒ 零候选"
        );
        std::fs::create_dir(dir.path().join("notes")).expect("建无关目录");
        assert!(
            discover_accessories(dir.path(), &m).is_empty(),
            "没有 accessory.json 的目录不该被当成一件配件"
        );
    }

    /// **启动这条路根本不打开 `sheet.webp`** —— 库里把像素文件删掉，候选照样产出。
    ///
    /// 断的不是健壮性而是**内存档 M1 的字面含义**：`VmHWM` 是**高水位**，"每件解码一次再丢掉"
    /// 与"全部常驻"给出同一个峰值（Wayland 那边实测 59,164 kB 越过用户签的 57,344 kB）。
    /// 哪天有人把 [`Atlas::load`] 挪回 [`check_accessory`]，这份没有像素的库会立刻让它红。
    #[test]
    fn discovery_never_touches_the_sheet_so_a_pixel_less_library_still_lists_it() {
        let dir = tempfile::tempdir().expect("临时目录");
        hat_in(dir.path(), "cap", HAT_JSON);
        let cand = sole(dir.path(), &body());
        assert_eq!(cand.id, "cap");
        assert!(
            !cand.dir.join("sheet.webp").exists(),
            "前提没成立：这件居然有像素文件，那这条什么都没断"
        );
    }

    /// 顺序由**目录名**给，不由文件系统给 ⇒ "换一件"的循环在同一份库上可重放。
    ///
    /// `read_dir` 的返回顺序是实现细节（同一台机器两次启动都可能不同），不排序的话
    /// 用户连点两次"换一件"会在两个不相干的配件之间跳。写盘顺序**故意**与字典序相反，
    /// 这样"没排序"必然读出 `[zeta, alpha]` 而不是碰巧绿。
    #[test]
    fn discovery_sorts_by_dir_name_so_the_cycle_is_replayable() {
        let dir = tempfile::tempdir().expect("临时目录");
        hat_in(dir.path(), "zeta_hat", HAT_JSON);
        hat_in(dir.path(), "alpha_hat", HAT_JSON);
        let found = discover_accessories(dir.path(), &body());
        let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["alpha_hat", "zeta_hat"],
            "换装页的循环序没按目录名排"
        );
    }

    /// 坏的那一件**只亏它自己**：格子尺寸漂了一档 ⇒ 被跳过，同一库里好的那件照常产出。
    ///
    /// `validate_against` 是 D16 路线 B 唯一真正防住"帽子画歪"的一道，而画歪的帽子在屏上
    /// 没有任何门禁看得见 ⇒ 这一条的红必须能区分"门禁松了"（`found.len()==2`）与
    /// "门禁太狠"（`found.is_empty()`），所以库里必须同时放一件好的。
    #[test]
    fn a_rejected_accessory_only_costs_itself() {
        let dir = tempfile::tempdir().expect("临时目录");
        hat_in(dir.path(), "cap", HAT_JSON);
        let drifted = HAT_JSON.replace(r#""w":16,"h":16"#, r#""w":32,"h":32"#);
        assert_ne!(drifted, HAT_JSON, "替换没生效 ⇒ 这条测试什么也没测");
        hat_in(dir.path(), "wide_hat", &drifted);
        let found = discover_accessories(dir.path(), &body());
        let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["cap"],
            "格子漂移的那件必须出局，而它同库那件必须留下"
        );
    }

    /// **分段本体不再拒配件**（2026-11-29 解锁批，DESIGN §6.1.26 ⑰）：拆张只改像素归属、
    /// 不改逻辑行号（§6.1.27），同一件单张帽子照常进换装页。这条是 petcore 那条删臂在
    /// **链路这一层**的守卫：哪天"分段 ⇒ 拒装"从别处再长回来，红的是这里。
    #[test]
    fn a_split_body_still_lists_the_hat() {
        let dir = tempfile::tempdir().expect("临时目录");
        let split = BODY_JSON.replace(r#""format":2"#, r#""format":3"#).replace(
            r#""sheet":"sheet.webp""#,
            r#""sheets":[{"file":"a.webp","rows":2},{"file":"b.webp","rows":2}]"#,
        );
        assert!(split.contains("sheets"), "替换没生效 ⇒ 这条测试什么也没测");
        let body = Manifest::parse(&split).expect("同一份 4 行拆成两张该合法");
        hat_in(dir.path(), "cap", HAT_JSON);
        let found = discover_accessories(dir.path(), &body);
        let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["cap"],
            "分段本体产出了拒绝 ⇒ 帽子被踢出换装页（旧『还没有分段装载』那条臂的形状）"
        );
    }

    /// 目录名 ≠ 清单 slug 时**两个名字都留着**，而且各归各用。
    ///
    /// `pack.py --accessory` 让两者相等，手工塞进库的未必。库存那本账认目录名（`item_id`），
    /// 屏上那件叫 slug ⇒ 只留一个就会在恢复那一刻对不上，而 [`Candidate`] 为此专门打一行 ⚠️。
    /// 这一条钉的是"两个字段真的分开了"，不是"那行日志打了"（stderr 在测例里不可 grep）。
    #[test]
    fn a_dir_name_that_is_not_the_slug_keeps_both_names() {
        let dir = tempfile::tempdir().expect("临时目录");
        let renamed = HAT_JSON.replace(r#""slug":"cap""#, r#""slug":"blue_cap""#);
        assert_ne!(renamed, HAT_JSON, "替换没生效 ⇒ 这条测试什么也没测");
        hat_in(dir.path(), "cap", &renamed);
        let cand = sole(dir.path(), &body());
        assert_eq!(cand.id, "cap", "库存那侧的键必须是目录名");
        assert_eq!(cand.slug, "blue_cap", "屏上那侧的名字必须是清单 slug");
    }

    // ── ③ 解码：扫盘之后**只剩**这一道可能失败，且它是 `Err` 不是 panic ────────────

    /// [`decode`] 的两档：有像素 ⇒ `Worn`（尺寸来自清单，不是来自文件）；没像素 ⇒ `Err`
    /// **点名是哪个文件**（调用方打一行、停在未穿，屏上不变）。
    #[test]
    fn decode_is_the_only_remaining_failure_and_it_names_the_file() {
        let dir = tempfile::tempdir().expect("临时目录");
        hat_in(dir.path(), "cap", HAT_JSON);
        let cand = sole(dir.path(), &body());

        // `Worn` 没有 `Debug`（`Atlas` 扛着整张解码位图，派生它等于给 panic 路径准备一份
        // 几百 KB 的打印）⇒ 这一条不用 `expect_err`，用 `match`。
        let worn = match decode(&cand) {
            Err(e) => e,
            Ok(_) => panic!("这件没有 sheet.webp，应当失败而不是解出个东西"),
        };
        assert!(
            worn.contains("sheet.webp"),
            "失败行不点文件名 ⇒ 用户无法区分「路径不对」与「清单坏了」: {worn}"
        );

        std::fs::write(cand.dir.join("sheet.webp"), sheet_bytes(ROWS)).expect("写像素");
        let worn = decode(&cand).expect("有像素就该解得开");
        assert_eq!(worn.atlas.width, COLS * CELL, "宽度该按清单的 cols×w");
        assert_eq!(worn.atlas.height, ROWS * CELL, "高度该按清单的 rows");
        assert_eq!(worn.manifest.slug, "cap", "Worn 带的必须是这一件自己的清单");
    }

    // ── ④ 起点本体的身份 ────────────────────────────────────────────────────────

    /// 恢复那一条要把库里 `body=` 那一行与"本轮起点本体"比对，而**身份 = 目录名**。
    /// 矩形档不读盘、内置 fixture 也没有目录名 ⇒ 退化成 slug，这一条钉住退化分支真的会退化。
    #[test]
    fn start_body_id_reads_the_directory_and_falls_back_to_the_slug() {
        assert_eq!(
            start_body_id(
                Some(Path::new("/x/assets/pets/tiger/pet.json")),
                "cat_shiro"
            ),
            "tiger",
            "`--manifest` 在位时身份是**清单往上那一级目录名**，不是清单里的 slug"
        );
        assert_eq!(
            start_body_id(None, "cat_shiro"),
            "cat_shiro",
            "没有清单路径（矩形档 / 内置 fixture）才允许退化成 slug"
        );
        // 根目录下的清单没有父级 ⇒ 同样退化，而不是 panic 或空串。
        assert_eq!(start_body_id(Some(Path::new("pet.json")), "cap"), "cap");
    }

    // ── ⑤ 源级门禁：像素与账在两家客户端里各只有一个落点 ──────────────────────────

    /// `app.rs` 的**非测试**部分，两条源级门禁共用。
    ///
    /// 本平台今天没有 `mod tests`（`App` 构造不起来 ⇒ 写了也跑不了），但门禁自己的字面量
    /// 就写在下面这些函数里 ⇒ 切掉测试模块才不数到自己（以后谁给 `app.rs` 加测例，这条照旧成立）。
    fn app_code() -> &'static str {
        let src = include_str!("app.rs");
        match src.find("\nmod tests {") {
            Some(at) => &src[..at],
            None => src,
        }
    }

    /// 取某个函数的**体**（从 `fn name(` 起，到下一个同级 `fn` 或本函数收尾的 `}`）。
    ///
    /// 缩进 8 空格 = `#[cfg(windows)] mod win { impl App { … } }` 三层之内。找不到就 panic
    /// "这条门禁白跑" —— 门禁自己必须能被"函数改名/搬走"这件事打断，否则它断言的是一个
    /// 已经不存在的形状（同族：`cli.rs` 的 `every_flag_advertised_in_usage_exists`）。
    fn fn_body(code: &str, name: &str) -> String {
        let at = format!("fn {name}(");
        let start = code
            .find(&at)
            .unwrap_or_else(|| panic!("找不到 `{at}` ⇒ 这条门禁白跑"));
        let rest = &code[start..];
        let end = rest[at.len()..]
            .find("\n        fn ")
            .or_else(|| rest[at.len()..].find("\n        }"))
            .map(|d| at.len() + d)
            .unwrap_or(rest.len());
        rest[..end].to_string()
    }

    /// **"改了像素"与"记进 equipped"在源码里必须是同一个动作**（P3 的接线门禁）。
    ///
    /// Wayland 那一条（`pixels_and_the_ledger_are_written_by_one_function_only`）不是洁癖，是
    /// 变异实测逼出来的：删掉 `equip` 里那句 `persist_worn`，那边 526 条全绿 —— 因为 `App` 在
    /// 没有 compositor 的机器上构造不起来。本平台**更极端**：`App` 整个在 `#[cfg(windows)]` 里，
    /// 宿主上一条构造测例都写不出来 ⇒ 这一族唯一的防线就是读源码文本。
    ///
    /// 与 `cli.rs` 的 `every_flag_advertised_in_usage_exists` 同族。**读源码文本的门禁天生脆**，
    /// 所以只数最小的几件事，每条都带"为什么是这一条"；重构改名会红，那是**要人来看一眼**的红。
    ///
    /// ⚠️ 数的是**代码形状**而不是散文：needle 一律带上 `(` 或 `=`，注释里提到同一个函数名
    /// 不会被数进来（这一条在 M7b 那扇门上差点踩到 —— 面板的字段注释里就写着
    /// `panel::rects(kind, rows)`）。
    #[test]
    fn the_pixels_and_the_ledger_are_written_by_one_function_each() {
        let code = app_code();
        let body = |name: &str| -> String { fn_body(code, name) };

        // ① 把配件放上身的赋值**全文件只许有一处**，而那一处必须在 `wear` 里。
        let worn_some = code.matches("self.worn = Some(").count();
        assert_eq!(
            worn_some, 1,
            "把配件放上身写了 {worn_some} 处 ⇒ 有一处绕过了 `wear`，而它不会记 equipped"
        );
        let wears = body("wear");
        assert!(
            wears.contains("self.worn = Some("),
            "唯一那处上身必须在 `wear` 里，不然它就不在记账的那条路上"
        );

        // ② `wear` 自己必须带那句记账（① 只保证"别处没有"，不保证"这里有"）。
        assert!(
            wears.contains("persist_worn"),
            "`wear` 里没有 `persist_worn` ⇒ 三处装载全都不记账，而宿主测不出来"
        );

        // ③ 五个装载点都真的走 `wear`：穿上（`equip`）/ 换一件（`cycle_accessory`）/ 启动恢复
        //    （`restore_worn`）/ 收藏册点名（`pick_and_wear`，M7c）/ 换本体后重穿幸存那件
        //    （`swap_body`，M7d）。少一个 = 那条路又自己写了一遍像素。
        //    ⚠️ **4 → 5 是 P5（换本体）那一格逼出来的，与 Wayland 那个 5 同一条理由**：换完本体后
        //    `candidates` 是**新可见集**，旧帽子如果还在里面，它的下标已经不是身上那格的旧下标
        //    ⇒ 只能按 id 重认一次再走 `wear`。在这条路上自己写那四行赋值 = 屏上戴着帽子而
        //    `equipped` 记的是上一只本体的那一件（= 变异 G 那一族，只是换了主语）。
        let calls = code.matches("self.wear(").count();
        assert_eq!(
            calls, 5,
            "`wear` 应当被 穿上 / 换一件 / 启动恢复 / 收藏册点名 / 换本体后重穿幸存那件 五处共用，\
             实际调用点 {calls} 个"
        );

        // ④ 释放像素也只有一个落点（`take_worn`），而"脱下"必须把账一起删掉。
        let takes = code.matches("self.worn.take()").count();
        assert_eq!(
            takes, 1,
            "`self.worn.take()` 写了 {takes} 处 ⇒ 有一处会留下'库里还穿着而屏上没了'那一半"
        );
        let unwears = body("unwear");
        assert!(
            unwears.contains("self.take_worn(") && unwears.contains("persist_unworn"),
            "`unwear` 必须同时是「释放」与「删那一行账」，拆开了就是变异 G 的镜像形状"
        );

        // ⑤ 落库那两个 IO 各只有一个调用者（`persist_worn` / `persist_unworn`）⇒ 演示态那一档
        //    不可能被某条新路径绕过去。
        //    ⚠️ **`write_equip` 从 1 变 2 是 M7d 的 `persist_body`**（本体那一行也走同一个 IO），
        //    两处的形状必须仍是"只有一行 `match write_equip(…)`、三档结论各自出声" ⇒ 判据仍然只有一份。
        //    Wayland 那侧同一条计数也是 2（`persist_body` + `persist_worn`），两家用同一判据不靠约定。
        assert_eq!(
            code.matches("write_equip(").count(),
            2,
            "`write_equip` 的调用者不是恰好 `persist_worn` + `persist_body` 这两个转发 ⇒ \
             有人在函数外自己落库，演示态那一档就有了第二份实现"
        );
        let persist_worn = fn_body(code, "persist_worn");
        let persist_body = fn_body(code, "persist_body");
        assert!(
            persist_worn.contains("write_equip(") && persist_body.contains("write_equip("),
            "那两处都必须在 `persist_*` 里面（在外面 = `dress_exempt_for` 那三档结论被复制了一份）"
        );
        assert_eq!(
            code.matches("clear_equip(").count(),
            1,
            "`clear_equip` 有了第二个调用者 ⇒ 同上，方向反过来"
        );
    }

    /// ㉚ 的音频接线门禁（与 `the_tray_is_wired_through_the_same_door` 同一族：宿主够不着
    /// `#[cfg(windows)]` 里的 `App`，所以这一族只能读源码文本）。
    ///
    /// 它防的是本批自己立的那条原则被回退掉的那一种形状 —— **静默可以是行为，不许是事实源**：
    /// 收工报表里的 `audio:` 那一格必须读**真在放音的那只播放器**（`self.audio`），而不是另建
    /// 一份"看起来有声"的账。接线一旦被删，那一行永远走 `None` 臂 = 屏幕上的宠物到底有没有
    /// 交过音频，盘上再没有人知道；而宿主 800 多条一条都不会红（`App` 构造不起来）。
    ///
    /// 计数口径与 ⑤ 全族一致：needle 带 `(` 或 `{`，注释里的同一个词不算。
    #[test]
    fn the_audio_face_reports_the_player_it_plays_with() {
        let code = app_code();
        assert_eq!(
            code.matches("summary::Audio {").count(),
            1,
            "收工报表那一格的输入出现了第二处 ⇒ 有一处不在读 self.audio 的那本账"
        );
        // `.tally()` 只许在报表那一处被问 ⇒ 别处再问一次 = 第二份账本读数源。
        assert_eq!(
            code.matches(".tally()").count(),
            1,
            "`AudioTally` 的读数点不止一处"
        );
        let report = fn_body(code, "report");
        assert!(
            report.contains("self.audio")
                && report.contains("a.device()")
                && report.contains("a.tally()"),
            "`report()` 必须同时带上设备身份与那本账 ⇒ 少任何一半，那一行就退成空白格"
        );
    }

    // ── ⑤b 面板接线（M7b）源级门禁：每件事只有一扇门 ──────────────────────────────

    /// 第三块 surface 的接线门禁。
    ///
    /// **为什么必须有、而且必须读源码文本**：`App` 整个在 `#[cfg(windows)]` 里 ⇒ 宿主写不出
    /// 构造测例，交叉编译只证类型与链接（"能编译"不许被引用成"通过"，D5）。面板比菜单多的
    /// 风险恰好是三件"错了也不会红"的事：① 建窗/关窗各只有一扇门（多一扇 = 有一处绕开互斥，
    /// 屏上两块面而 `panel_commits` 只数其中一块）；② 派发期间不许碰 `Client`（`Events` 回调
    /// 发生在 `pump` 内部，那时 client 正被借用 —— 那是 UB 边界，不是风格）；③ 命中表与行
    /// 同生同改（`69fd158` 那一族：点的是这一屏的行、画的是另一屏的字）。
    ///
    /// ⚠️ ⑧/⑨ 两族里那些"恰好是 N"的计数是**约定而不是测量**：M7c 落地时 ⑧ 从欠账变成正向断言，
    /// M7d 落地时 ⑨ 从 0 改成 1（同时 `self.wear(` 4 → 5、`write_equip(` 1 → 2）。以后每接一块
    /// 面就同一处置：**把数改对并写下为什么**，不许删断言。
    #[test]
    fn the_panel_is_wired_through_one_door_each() {
        let code = app_code();

        // ① 建窗与关窗各一处，而且各自落在该落的那个函数里。
        assert_eq!(
            code.matches("spawn(SurfaceKind::Panel").count(),
            1,
            "面板建窗有第二处 ⇒ 有一处绕开 `apply_panel`，而互斥（开面板先关菜单）只写在那里"
        );
        assert_eq!(
            code.matches("close(SurfaceKind::Panel").count(),
            1,
            "面板关窗有第二处 ⇒ `panel: Option<…>` 会与真实窗口分家"
        );
        let apply = fn_body(code, "apply_panel");
        let close_now = fn_body(code, "close_panel_now");
        assert!(
            apply.contains("spawn(SurfaceKind::Panel")
                && close_now.contains("close(SurfaceKind::Panel"),
            "两处窗口动作必须分别在 `apply_panel`（环外落地）与 `close_panel_now` 里"
        );

        // ② 互斥的唯一守卫在 `apply_panel`：开那一面之前先关菜单。
        assert!(
            apply.contains("self.close_menu(client)"),
            "`apply_panel` 不再先关菜单 ⇒ 同层两块面同屏，而它们的堆叠序没有任何定义"
        );

        // ③ 派发侧不许碰窗口：回调在 `pump` 里跑，那时没有安全的 `&mut Client`。
        for name in ["dispatch_menu", "dispatch_panel"] {
            let body = fn_body(code, name);
            assert!(
                !body.contains("client"),
                "`{name}` 里出现了 client ⇒ 有人在派发期间动窗口（`App` 文档头那条线性借用纪律）。\
                 正解是记旗，由 `round` 落地"
            );
        }
        // 旗必须被 `round` 落地，否则"记了旗而没人办"就是点了没反应的假按钮。
        let round = fn_body(code, "round");
        assert_eq!(
            round.matches("self.apply_panel(client)").count(),
            1,
            "`pending_panel` 没有在事件环里落地 ⇒ 面板永远开不出来"
        );
        assert_eq!(
            round.matches("self.update_panel(client)").count(),
            1,
            "`update_panel` 没被每轮调 ⇒ 面板建了窗却一帧都不画"
        );

        // ④ present 与计数器各一个落点（`panel_commits` 必须与 `menu_commits` 分开数）。
        assert_eq!(
            code.matches("present(SurfaceKind::Panel").count(),
            1,
            "面板 present 有第二处 ⇒ 有一处绕过 `panel::content_sig` 那道闸门（静止恒 1 提交的判据作废）"
        );
        assert_eq!(
            code.matches("counters.panel_commits += 1").count(),
            1,
            "`panel_commits` 有两个 +1 ⇒ 摘要里那一行不再说明任何事"
        );
        assert!(
            fn_body(code, "update_panel").contains("counters.panel_commits += 1"),
            "那个 +1 必须在 `update_panel` 里（与 `draw` 的返回值同处），别处记都是双记"
        );

        // ⑤ 命中表只有两个出生地：`PanelState::new` 的字段初始化、`set_lines` 的换行。
        assert_eq!(
            code.matches("items: panel::rects(").count()
                + code.matches("self.items = panel::rects(").count(),
            2,
            "命中表的出生地不是恰好两处（`PanelState::new` 的字段初始化 + `set_lines`）⇒\
             多一处 = 有人绕过换行入口，少一处 = 有一条路只改 `rows`/`kind` 不改表（`69fd158`）"
        );
        let set_lines = fn_body(code, "set_lines");
        assert!(
            set_lines.contains("self.items = panel::rects(")
                && set_lines.contains("self.rows = rows")
                && set_lines.contains("self.kind = kind"),
            "`set_lines` 必须一次改齐 kind/rows/items（少一样 = 屏上与命中表分家）"
        );
        assert!(
            !set_lines.contains("force_draw"),
            "原地换行不该置 `force_draw`：kind/lang/行文本/错误行全进 `panel::content_sig`"
        );

        // ⑥ 分派只走 `panel::press`（把关在命中侧），摆位只走 `panel::placement`。
        assert_eq!(
            code.matches("panel::press(").count(),
            1,
            "第二处命中判定 ⇒ 有人在客户端自己实现「actionable」，共用层那条门禁就管不到这里了"
        );
        assert_eq!(
            code.matches("panel::placement(").count(),
            1,
            "第二处摆位 ⇒ 面板与菜单不再共享「placement」那一份\"屏上装得下\"的保证"
        );

        // ⑦ 右键的第三臂：面板开着时右键**关面板**，不是去开菜单。
        assert!(
            fn_body(code, "toggle_menu").contains("} else if self.panel.is_some()"),
            "第三臂掉了 ⇒ 面板开着时右键会去开菜单，正好把互斥破掉（症状：右键面板弹出菜单）"
        );

        // ⑧ 收藏册那一本（M7c 落地）：逐件屏只有一个生产者，而点名的那一臂只有一条路。
        //    `album_screen` 的两个调用者是**有意的两份**（`panel_rows` 给"面板已经开着、跟着
        //    语言/动画档重算"，`collection_album` 给"从菜单或翻页进来、顺带把同一批字打进
        //    stderr"），第三个调用者就意味着有人绕过了页码归一。
        assert_eq!(
            code.matches("self.album_screen(").count(),
            2,
            "逐件屏的生产者不是两处（实际 {} 处）⇒ 多出来的那一处绕过 `album_page` 的页码归一，\
             屏上会漂页；少掉的那一处意味着有一本退回汇总行",
            code.matches("self.album_screen(").count()
        );
        assert!(
            fn_body(code, "collection_panel").contains("self.collection_album(page)"),
            "Owned 那一本没有岔给 `collection_album` ⇒ 菜单进来的收藏册又是汇总行，\
             而 `panel::PanelItem::More` 与 `Wear(i)` 从此产不出来"
        );
        assert!(
            fn_body(code, "dispatch_panel").contains("self.pick_and_wear(i)"),
            "`Wear(i)` 那一臂没有走 `pick_and_wear` ⇒ 点名要么静默不动，要么自己实现了一遍穿法"
        );
        assert_eq!(
            code.matches("self.pick_and_wear(").count(),
            1,
            "点名的调用点不是 1 处 ⇒ 有第二条路在写 `picked` 而它不经那道所有权闸"
        );

        // ⑨ P5（M7d 落地）：换本体这一族的"唯一落点 + 九步次序"，逐条照 Wayland
        //    `pixels_and_the_ledger_are_written_by_one_function_only` 的 ⑥/⑦/⑥′，只改两处主语：
        //    · `self.swap_body(` 那边是 **2**（`on_panel_press` 的 `Body` 臂 + §3.12 的
        //      `ipc_apply`），本平台是 **1** —— 控制套接字仍在 `cli::REFUSED`（第三批），
        //      **接它那天这个数要跟着涨**，与上面 `self.wear(` 那条同一族约定；
        //    · 母本第 3 步"换穿透轮廓"在这里不存在（本平台没有 `Regions` 消费者），所以那条
        //      半换形状不需要断言，而 `self.manifest = ` 那一处仍然是唯一写入点。
        assert_eq!(
            code.matches("self.swap_body(").count(),
            1,
            "`swap_body` 只许有 `dispatch_panel` 的 `Body` 臂这一个调用点（§3.12 接进来时改成 2），\
             实际 {} 处 ⇒ 多出来的那份会自己决定这八步的次序",
            code.matches("self.swap_body(").count()
        );
        assert_eq!(
            code.matches("self.persist_body(").count(),
            1,
            "`equipped` 的 `body` 行只许在 `swap_body` 末尾写一次（先像素后账），实际 {} 处",
            code.matches("self.persist_body(").count()
        );
        assert_eq!(
            code.matches("self.manifest = ").count(),
            1,
            "本体清单只有一个写入点（`swap_body` 第 4 步）⇒ 第二处赋值就是\"清单是新的而 atlas \
             是旧的\"那个半换状态的另一半（实际 {} 处）",
            code.matches("self.manifest = ").count()
        );
        // ⚠️ **计数口径自多 sheet 起换了 = 是新缝进来了，不是放宽**（与 Wayland 那条同一处改动、
        // 同一句理由）。单张时代那"唯一一处" `atlas.reload(&` 现在是两臂（`set.reload_segments(`
        // 原地 + `AtlasSet::load(` 整只），而它们仍是**同一条缝**：像素落进内存的位置在 `AtlasSet`
        // 里只有一处。原来那句杀的是"load-then-swap ⇒ 峰值两只本体而 ≤340 MiB 门禁抓不到"；今天
        // 照旧杀它，只多认一条**合法**例外（段形不同接不住），代价 = 那一臂必须自己打一行读数。
        assert_eq!(
            code.matches(".reload(").count(),
            0,
            "客户端绕过 `AtlasSet` 去解单张 = 第二个像素写入点（段序在那一层之外，实际 {} 处）",
            code.matches(".reload(").count()
        );
        assert_eq!(
            code.matches("set.reload_segments(").count(),
            1,
            "原地逐段重载只许有一处 ⇒ 两处就会有两个\"哪一段坏了\"的答案（实际 {} 处）",
            code.matches("set.reload_segments(").count()
        );
        assert_eq!(
            code.matches("AtlasSet::load(").count(),
            2,
            "`AtlasSet::load` 只有两个落点：`load_atlas`（起点本体）+ `swap_body` 的段形不同那臂\
             （峰值两只本体，必须自带那行日志）。多出来的第三处 = 有人又在别处装像素（实际 {} 处）",
            code.matches("AtlasSet::load(").count()
        );
        // 那一臂的**唯一**读数就是这行日志（≤340 MiB 门禁抓不到 147 MB，没有任何测例会为它红）
        // ⇒ 计数对而句子被删 = 屏幕后面偷偷多了一只本体，而盘上看不出来。
        let swap_arm = fn_body(code, "swap_body");
        assert!(
            swap_arm.contains("**峰值两只本体**"),
            "段形不同那一臂必须自带「峰值两只本体」那一行 ⇒ 它是那条合法例外唯一的读数"
        );

        // ⑨″ **换本体 = 换歌单**（2026-12-01，与 Wayland `⑥′` 同族同两条 needle）。本平台更极端：
        //    `App` 整个在 `#[cfg(windows)]` 里 ⇒ 宿主连一条构造测都写不出，运行期换本体切不切歌
        //    在盘上没有任何读得出它的行为测例 ⇒ 这条 textual 是唯一防线。
        //    · `AudioPlayer::new(` 从 1 翻 **2**（startup 字段 `audio:` + swap_body 重建）；删回去掉到 1
        //      ⇒ 红。走启动同一个构造路径 = 唯一尺（新包没 sounds.json ⇒ None ⇒ 静音且面板行消失）。
        assert_eq!(
            code.matches("AudioPlayer::new(").count(),
            2,
            "`AudioPlayer::new` 只许两个落点：`startup` 建启动那一只 + `swap_body` 换本体重建（换歌单）\
             ⇒ 掉回 1 = 换本体不切歌的老洞回来了（实际 {} 处）",
            code.matches("AudioPlayer::new(").count()
        );
        assert_eq!(
            code.matches("self.audio = ").count(),
            1,
            "`self.audio` 的重指派只许 `swap_body` 那一处（启动是字段初始化 `audio:`，不写 `self.audio =`）\
             ⇒ 第二处 = 有人在别处偷改音频层（实际 {} 处）",
            code.matches("self.audio = ").count()
        );
        assert!(
            swap_arm.contains("self.audio = crate::audio::AudioPlayer::new(dir"),
            "重建必须发生在 `swap_body` 里、且吃换进来那一只的 `dir`（不是启动 manifest 目录）"
        );

        // ⑨′ **八步的次序**（本轮最承重的一族）。换像素是不可回头的那一条线，所以：
        //    判定与"卸下旧帽"排在它**前**（失败时屏上还是原来那只、账一个字不动），
        //    记账、`drawn_cell = None`、`candidates` 重跑排在它**后**。
        //    · 删掉 `drawn_cell = None` = 那边变异 G 的 P5 版：四份产物的行表逐字节相同 ⇒
        //      `cell != drawn_cell` 那道门永不开 ⇒ 五百多条全绿而真机失败（屏上静默不变）。
        //      ⇒ 这一行**只有**下面这条 textual 读数，真机上唯一的读数是一张截图。
        //    ·  needle 用 `set.reload_segments(`：它是那两臂里**排在前面**的一臂（`if` 支），所以
        //      它的位置 = 旧 needle `atlas.reload(&` 的位置，"不可回头的那一条线"含义没变。
        let swap = fn_body(code, "swap_body");
        let said = |needle: &str| {
            swap.find(needle)
                .unwrap_or_else(|| panic!("`swap_body` 里没有 `{needle}` ⇒ 那八步被拆了"))
        };
        assert!(
            said("plan_swap_body(") < said("set.reload_segments("),
            "判定排在解像素之后 ⇒ 被拒的那一次已经改过图集，而日志说的是\"没换\""
        );
        assert!(
            said("self.take_worn()") < said("set.reload_segments("),
            "旧帽没先卸下就去解新本体 ⇒ 峰值 = 本体 + 旧帽 + 新本体（那边 M1 档的 148,076 kB）"
        );
        assert!(
            said("set.fits(") < said("set.reload_segments("),
            "原地那一臂没排在 `fits` 之后 ⇒ 两臂不再互斥，段形不同会被硬塞进原地换"
        );
        assert!(
            said("set.reload_segments(") < said("self.persist_body("),
            "账排在像素之前 ⇒ 解码失败那一轮库里记着一只屏上没有的本体"
        );
        assert!(
            said("set.reload_segments(") < said("self.drawn_cell = None"),
            "`drawn_cell` 的复位没排在换像素之后 ⇒ 换本体是一次屏上静默不变（变异 G 的 P5 版）"
        );
        assert!(
            said("discover_accessories(") < said("let fresh = self.dress_view()"),
            "`picked` 在 `candidates` 重跑之前被改写 ⇒ 拿旧下标去索引新表，点下去是另一件"
        );
        // 母本 ⑥′：**第 5 步那个库位置**。11-07 那边交互主轮实测抓到的一刀，而它**不在**上面任何
        // 一条的射程里（次序全对、只是根取错了）：`swap_body` 写成 `pet_root()` ⇒ 配件库被扫成
        // 本体库那个目录 ⇒ 换完本体帽子当场掉。它连注释都不许出现那个函数名 = 这一刀在文本里的
        // 形状就是"有人准备这么写"，而注释是给人看的，判据不区分注释与代码。
        assert!(
            !swap.contains("pet_root(") && !swap.contains("discover_pets("),
            "`swap_body` 里出现了本体库的扫盘调用 ⇒ 重扫配件用的是本体库的根，换完本体配件全灭"
        );

        // ⑩ 收藏册**接线**（不是判据）：`album_screen` 必须把两张表都交给共用层。
        //     这一条防的是 M7c 那一批的中间形状悄悄回来 —— 本体那两参写成 `&[], &[]` 时屏上
        //     宠物行全部退化成只读，而宿主这 76 条与共用层几百条**一条都不会红**（那边同一格的
        //     读数 `the_album_routes_pets_to_the_body_index_space` 测的是**判据**，这条测**接线**）。
        let album = fn_body(code, "album_screen");
        // 空白折叠 + 去掉拆行才有的尾逗号后再比：调用超过一行时 `cargo fmt` 会把实参拆行并补
        // `,` ⇒ 这条判的是"接线喂了谁"，不是"源码排了几行"（2026-11-26 加 `lang` 形参后 fmt
        // 拆行，曾把这条顶成假红）。
        let flat: String = album
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .replace(",)", ")");
        assert!(
            flat.contains("letpet_view=self.pet_view();")
                && flat.contains(
                    "&g.album_entries(&owned,&ids,&view.visible,&pet_ids,&pet_view.visible,lang)"
                ),
            "`album_screen` 没有把本体那两张表喂进 `album_entries` ⇒ 收藏册的宠物行又变回只读\
             （屏上看不出、测例读不到，只有这一条有读数）"
        );
        assert!(
            !flat.contains("&[],&[]"),
            "`album_screen` 里出现了空表实参 ⇒ 就是上面那条恒空的写法回来了"
        );
        assert!(
            fn_body(code, "dispatch_panel").contains("self.swap_body(i)"),
            "`Body(i)` 那一臂没有走 `swap_body` ⇒ 点名本体要么静默不动，要么自己实现了一遍换法"
        );
        assert!(
            !code.contains("M7 面板接线"),
            "菜单那六行的占位臂（\"点了只出声\"）不许复活：入口现在真的开面板"
        );
    }

    /// `window.rs` 的**非测试**部分，㉗ 托盘那条门禁要读它（`app_code()` 只覆盖 `app.rs`）。
    ///
    /// 与 [`app_code`] 同一条切法：本平台 `window.rs` 也没有 `mod tests`（要真窗口），
    /// 但切这一刀是为了"以后谁在那里加测例，门禁不数到自己"。
    fn window_code() -> &'static str {
        let src = include_str!("window.rs");
        match src.find("\nmod tests {") {
            Some(at) => &src[..at],
            None => src,
        }
    }

    /// ㉒ 源级门禁（与 Wayland `app.rs` 的 `the_double_tap_ruler_is_only_in_gesture`
    /// 一条断言）：**双击链只许走 `overlay_common::gesture` 那一把尺**。
    /// 判定本体（320ms/24px/拖过断链）与行为测例都在共用层，本平台只许有接线；
    /// 任何一侧把手写比较式抄回来，"拖过的手"就会两平台各说一套（本平台历史上
    /// 那份 `last_press` 就是逐字双抄，headless 一条测例都写不出）。
    #[test]
    fn the_double_tap_ruler_is_only_in_gesture() {
        let code = app_code();
        for (needle, want) in [
            ("dbl_gate.press(", 1usize),
            ("dbl_gate.motion(", 1),
            ("dbl_gate.release(", 1),
        ] {
            let n = code.matches(needle).count();
            assert_eq!(
                n, want,
                "`{needle}` 出现 {n} 处（期望 {want}）⇒ 双击链漏了一条接线，\
                 或多开了一条不报断链的路径"
            );
        }
        let old = code.matches("now - t <=").count();
        assert_eq!(
            old, 0,
            "旧式内联时距比较还剩 {old} 处 ⇒ 判定被抄回了平台侧，共用尺正在变成第二事实源"
        );
    }

    /// **拍点台账（`prev_sprite`）只许由 `note_frame` 写**——与 Wayland `app.rs` 的同名门禁
    /// 一条断言：裸赋值 `self.prev_sprite = intent.sprite` 在"本 tick 没有新帧"时把台账覆成
    /// `None`（scheduler 只在帧变化 tick 发 `Some`）⇒ 叠层装上误判冷启，第二次跳舞不响
    /// （真机 2026-11-28 判词 ③ 的形状；Wine 无声，这一格只有源码读得出）。
    #[test]
    fn the_beat_ledger_is_written_only_by_note_frame() {
        let code = app_code();
        assert_eq!(
            code.matches("self.prev_sprite =").count(),
            0,
            "拍点台账又出现了 {} 处裸赋值 ⇒ 无新帧的 tick 会把它打回 None，装上那一格误判冷启",
            code.matches("self.prev_sprite =").count()
        );
        assert_eq!(
            code.matches("note_frame").count(),
            1,
            "台账口在 tick 环里恰好一次调用（实际 {} 处）；成 0 = 缝被拆了，成 2 = 有第二条台账",
            code.matches("note_frame").count()
        );
    }

    // ── ㉗ 托盘：一扇门、三个 op、一条派发 ─────────────────────────────────────
    //
    // 为什么这一族又只能读源码文本：`Client` 与 `App` 都要真窗口才构造得起来 ⇒ 宿主上一条
    // 托盘接线测例都写不出来（`tray.rs` 那 18 条判的是**决策与像素**，判不了"谁调了
    // `Shell_NotifyIconW`"）。这与 `#[cfg(windows)]` 那片构造不起来的老账同族：交叉 clippy 只证
    // 类型与链接，"能编译"不许被引用成"通过"。
    //
    /// **托盘只许有一扇门**（㉗）。三条断言各对一个"只有真机看得见"的症状：
    ///
    /// * 每次调用都要自带 `cbSize`/`hWnd`/`uID`/`uCallbackMessage` ⇒ 三份字段填充迟早漂移，
    ///   而漂移的形态是"`NIM_MODIFY` 静默退 `false`"（屏幕上什么都没发生）。所以实现是
    ///   **一处 `Shell_NotifyIconW` 调用点（`Client::notify`）+ 三个 op 各一次**，不是三处调用。
    ///   ⚠️ 这是对批准计划那句"`Shell_NotifyIconW(` = 3（ADD/MODIFY/DELETE 各一）"的**有意偏离**：
    ///   判据意图（一扇门 + 三个 op 各一次）不变，形状换了 ⇒ 登记进 DESIGN §6.1.26 ㉗。
    /// * 托盘那一行与屏上菜单同一行必须逐字同效 ⇒ 派发只有 `dispatch_menu` 一条门，调用方两个。
    /// * 图标只从 exe 资源表来（㉘ 翻向：派生路已删）⇒ 两个 `TrayIcon::` 构造口都关在
    ///   `sync_tray` 里，而 `sync_tray` 里不许再有任何像素/出图闸；重派旗只有三个写入者
    ///   （启动 = 构造函数的字段初值、换本体、换 DPI）。
    ///
    /// `tray.rs` 零 `HWND` / 零 `windows_sys` / 零 `unsafe` 由它自己的
    /// `tray_names_no_window_type` 钉着，这里**不重数**（同一条判据数两遍 = 第二个可撒谎源）。
    #[test]
    fn the_tray_is_wired_through_the_same_door() {
        let code = app_code();
        let win = window_code();

        // ① 一扇门（`Client::notify`）+ 三个 op 各一次，全在 `window.rs`。
        assert_eq!(
            code.matches("Shell_NotifyIcon").count(),
            0,
            "`app.rs` 里出现了 OS 调用名 ⇒ 托盘那一层不该越过 `Client` 直接打 shell32"
        );
        assert_eq!(
            code.matches("NIM_").count(),
            0,
            "`app.rs` 里出现了 `NIM_*` ⇒ 有人在本体侧自开了一条注册路径"
        );
        assert_eq!(
            win.matches("unsafe { Shell_NotifyIconW(").count(),
            1,
            "`Shell_NotifyIconW` 的直接调用点应当只有一处（`Client::notify`）⇒ 多一处 = 多一份字段填充"
        );
        for op in ["NIM_ADD", "NIM_MODIFY", "NIM_DELETE"] {
            let needle = format!("notify({op},");
            assert_eq!(
                win.matches(&needle).count(),
                1,
                "`{needle}` 应当恰好一次 ⇒ 0 = 那一档没接线（挂不上图标 / 退出留鬼图标），\
                 ≥2 = 有人绕开薄封装直接调 `notify`（字段填错的机会回来了）"
            );
        }

        // ② 消息臂与事件出口各一条（`WM_APP+1` 的定义只许在 `tray.rs`，见那条测例）。
        assert_eq!(
            win.matches("crate::tray::TRAY_MESSAGE =>").count(),
            1,
            "`wnd_proc` 里托盘那一臂应当恰好一处 ⇒ 两处 = 同一个点击办两遍（模态菜单会叠开）"
        );
        assert_eq!(
            win.matches("ev.tray_tapped();").count(),
            1,
            "回调出 `wnd_proc` 只走 `Events::tray_tapped` 一条缝 ⇒ 在臂里直接办事就是第二个执行点"
        );

        // ③ 派发只有一条门，两个调用方（屏上菜单的 `press` 臂 + 托盘原生菜单）。
        let dispatch = code.matches("self.dispatch_menu(").count();
        assert_eq!(
            dispatch, 2,
            "`self.dispatch_menu(` 期望 2（屏上 + 托盘各一处，实际 {dispatch}）⇒ 3 = 又开了一张菜单\
             一条自己的派发；1 = 托盘那一面绕开共用的门另办了一遍事"
        );
        assert!(
            fn_body(code, "open_tray_menu").contains("client.tray_menu(&rows)"),
            "`open_tray_menu` 没有走 `Client::tray_menu` ⇒ 原生菜单被挪到了别处（第二个建菜单的地方）"
        );
        assert_eq!(
            fn_body(code, "open_tray_menu")
                .matches("self.exit_requested = true")
                .count(),
            0,
            "托盘那侧不许自己置退出旗：退出只有 `dispatch_menu` 的 `Quit` 那一臂一条路"
        );

        // ④ 资源图标与旗的三个写入者（㉘ 起图标源 = exe 的 .rsrc，屏上像素那条路已删净）。
        // ⚠️ needle **带左括号**：`sync_tray` 上方的文档注释里就写着
        // [`TrayIcon::fallback`]，不带括号会把它数进来（批1 那条"文档同张纸"的教训，同形复发一次）。
        for ctor in ["TrayIcon::from_resource(", "TrayIcon::fallback("] {
            assert_eq!(
                code.matches(ctor).count(),
                1,
                "`{ctor}` 全文件只许一次 ⇒ 两处构造 = 图标有了第二个来源"
            );
            assert_eq!(
                fn_body(code, "sync_tray").matches(ctor).count(),
                1,
                "`{ctor}` 应当在 `sync_tray` 里 ⇒ 挪出去 = 注册/修改绕开了旗的唯一安全点"
            );
        }
        // 反向闸（"像素派生已删"这条决定的盘上形状）：`sync_tray` 里不许再出现任何像素/出图
        // 依赖。写回来 = 时序病（"托盘没有 logo"，2026-12-02 真机轮）连同第二道闸一起回潮。
        for gone in ["force_draw", "stage_buf", "from_cell"] {
            assert_eq!(
                fn_body(code, "sync_tray").matches(gone).count(),
                0,
                "`sync_tray` 里出现了 `{gone}` ⇒ 托盘又挂回屏上像素那条时序线了"
            );
        }
        assert_eq!(
            code.matches("TrayIcon::from_resource(crate::tray::ICON_RESOURCE_ID)")
                .count(),
            1,
            "资源号必须走 `tray.rs` 那个常量（字面量 = 与 .rc 对表测例管不到的第二份编号）"
        );
        assert_eq!(
            code.matches("self.tray_pending = true;").count(),
            2,
            "重派旗只许两个写入者（换本体、换 DPI）⇒ 启动那一次是构造函数的字段初值，不算写入者"
        );
        assert_eq!(
            code.matches("tray_pending: true,").count(),
            1,
            "启动那一航只写在构造函数里一处"
        );
        assert_eq!(
            fn_body(code, "sync_tray")
                .matches("self.tray_pending = false;")
                .count(),
            1,
            "唯一的吃旗处在 `sync_tray` 里 ⇒ 别处吃掉它 = 图标不再跟随本体/DPI"
        );
        assert_eq!(
            code.matches("std::mem::take(&mut self.pending_tray_menu)")
                .count(),
            1,
            "托盘那面旗在 `round` 里只被消费一次（与 `pending_menu_toggle`/`pending_menu_close` 同形）"
        );
        assert_eq!(
            fn_body(code, "tray_tapped")
                .matches("self.pending_tray_menu = true;")
                .count(),
            1,
            "`Events::tray_tapped` 只置旗不办事 ⇒ 回调手里没有 `&mut Client`，办事要等到环外那一格"
        );
    }

    // ── ⑥ 抽卡（M6）：与 Wayland `app.rs` 那四条**同一条断言**，一条都不许改弱 ─────────
    //
    // 为什么这一节必须存在，而不是"反正共用 `menu::report_lines`，那边绿就等于这边绿"：
    // `Gacha::pull` 是**两份实现**（各家一份，与本文件头的 [`write_equip`] 同族），共用的只有
    // 下面那层几何与词表。而 Win32 侧唯一能打到它红的地方就是这里 —— `app::win` 整个在
    // `#[cfg(windows)]` 里，交叉 clippy 只证类型与链接、不跑一行 ⇒ "能编译"不许被引用成"通过"。

    /// 从结果卡的明细行里切出**名字那一段**，切不出来返回 `None`。
    ///
    /// 行形状 = `"{档} {name} {tag}"`（[`overlay_common::l10n::line_item`]），而
    /// [`overlay_common::menu::fit`] 可能把尾巴截成一个 `…` ⇒ 截断时 tag 已经不在，剩下的就是
    /// 名字。**为什么不直接判整行非 ASCII**：zh/ja/ko 的 tag（「新」「重复」「신규」）本身就是
    /// 非 ASCII，判整行会把"名字退回 `item_id`"当成通过 —— 变异实测（2026-11-24，把
    /// [`Gacha::pull`] 的 catalog 查名换成 `item_id` 后本文件 15 条**全绿**，打出来的是
    /// `"SR panda 新"`）。Wayland 那条同名的测例原本也在这个洞里，已一起改成判名字段。
    fn item_name_field(line: &str, lang: Lang) -> Option<&str> {
        let rest = Rarity::ALL
            .iter()
            .find_map(|r| line.strip_prefix(r.as_str()))?
            .strip_prefix(' ')?;
        [lang.t(Key::New), lang.t(Key::Dup)]
            .iter()
            .find_map(|t| rest.strip_suffix(t))
            .unwrap_or(rest)
            .strip_suffix(' ')
            .filter(|n| !n.is_empty() && *n != "…")
    }

    /// **内存库十连**：连路径都没有 ⇒ 一个字节都不产生；标题行同时说出抽了几次与最高档；
    /// 结果行的名字段必须是**目录里的中文名**而不是 `item_id`；余额只加不减（D2）。
    #[test]
    fn memory_store_pulls_and_bakes_the_locale_into_the_report() {
        let mut g = Gacha::connect(None).expect("内存库该建得起来");
        assert!(
            g.store.path().is_none(),
            "内存库必须连路径都没有 ⇒ 一条文件都不会产生"
        );
        let before = g.balance();
        let (lines, best, balance) = g.pull(10, true, Lang::Zh, 1.5).expect("十连该成功");
        assert!(
            lines[0].starts_with("10 抽") && lines[0].contains(best.as_str()),
            "默认档的标题行要同时说出抽了几次和最高档：{lines:?}"
        );
        // 名字段的判据是"能在目录里对上"（前缀，耐截断），不是"看起来像中文"——后者会把任何一个
        // 非 ASCII 的坏值都放过，而这一处要防的正是"卡片还在打 slug"。
        let named = lines
            .iter()
            .skip(1)
            .filter_map(|l| item_name_field(l, Lang::Zh))
            .filter(|f| {
                g.catalog
                    .items
                    .iter()
                    .any(|i| i.name_for("zh").starts_with(f))
            })
            .count();
        assert!(
            named > 0,
            "结果行的名字段对不上目录里的中文名 ⇒ catalog 查找没接上，卡片还在打 slug：{lines:?}"
        );
        // §7-R12 翻向（2026-11-26）：en 档必须打出**译名**，而"是 ASCII"从来不是判据。
        // 退回 slug（`rabbit`）或中文（`兔`）都在这条上对不上 `name_for("en")` 的前缀。
        let (en_lines, _best, _bb) = g
            .pull(10, true, Lang::En, 1.5)
            .expect("同一座内存库的第二轮 en 十连该成功");
        let named_en = en_lines
            .iter()
            .skip(1)
            .filter_map(|l| item_name_field(l, Lang::En))
            .filter(|f| {
                g.catalog
                    .items
                    .iter()
                    .any(|i| i.name_for("en").starts_with(f))
            })
            .count();
        assert!(
            named_en > 0,
            "en 结果行的名字段对不上目录译名 ⇒ 本地化名没走到卡面：{en_lines:?}"
        );
        assert!(
            balance >= before,
            "抽取只加碎片（v1 免费软通货，D2），余额倒退说明扣了不该扣的钱"
        );
        // 演示标**不在这些行里**（它由 `card.rs` 的标题行徽标承担）：这里钉住的是"内存库这条路
        // 确实一个字节都没写盘"。
        // ㉜ 同族一句：**「不保存」标也不在这些行里**（它在 `paint_footer` 的左格），所以这条
        // 断言不认得那枚新字 —— 它的证人在 `card.rs` 的
        // `unsaved_stamp_changes_the_result_card_pixels`。
        assert!(
            !lines.iter().any(|l| l.contains("DRYRUN")),
            "演示标跑进结果行了 ⇒ 卡片上会有两处，而只有一处是签收过的"
        );
    }

    /// **卡面名字必须与 `name_en` 逐字相等**（M6 假绿一族的形状：`!is_ascii`/"像英文"这类
    /// 观感判据会被 slug 与 tag 双向糊弄）。这里的目录刻意让 `id`、中文 `name`、`name_en`
    /// 三者互不相同且都不作彼此的开头 ⇒ 接线坏了打出的是 `zq1` 或「甲一」，**逐字**对不上。
    /// 与 Wayland 侧 `en_line_carries_the_exact_english_name` 同一条断言，一家都不许改弱。
    #[test]
    fn en_line_carries_the_exact_english_name() {
        let catalog = Catalog::from_json(
            r#"{"format":1,"id":"t_names","banner_id":"cat_series","items":[
                {"id":"zq1","name":"甲一","name_en":"Alpha One","kind":"pet","rarity":"N","weight":10},
                {"id":"zq2","name":"乙二","name_en":"Beta Two","kind":"pet","rarity":"R","weight":10},
                {"id":"zq3","name":"丙三","name_en":"Gamma Three","kind":"pet","rarity":"SR","weight":10},
                {"id":"zq4","name":"丁四","name_en":"Delta Four","kind":"pet","rarity":"SSR","weight":10}]}"#,
        )
        .expect("四语齐的构造目录该装载得起来");
        catalog.validate().expect("构造目录该合法");
        let mut store = Store::in_memory().expect("内存库该建得起来");
        store.install_catalog(&catalog).expect("构造目录该装得进库");
        // 直构绕开 connect（构造目录测的老形状）⇒ dry_run 手动与 `Store::in_memory` 对齐。
        let mut g = Gacha {
            store,
            catalog,
            dry_run: true,
        };
        let (lines, _best, _b) = g.pull(12, true, Lang::En, 1.0).expect("构造目录十连该成功");
        // 卡面只摊前几条明细（其余并成 "+N more"），且截断行（尾巴是 `…`）会被
        // [`item_name_field`] 判 None ⇒ 判据形状 = "**显示的每一条**名字段逐字等于 name_en"，
        // 不是"12 抽各有 12 行"。
        let named: Vec<&str> = lines
            .iter()
            .skip(1)
            .filter_map(|l| item_name_field(l, Lang::En))
            .collect();
        assert!(
            !named.is_empty(),
            "一行明细都没显示 ⇒ 这条门禁测的是空东西：{lines:?}"
        );
        for f in &named {
            assert!(
                g.catalog
                    .items
                    .iter()
                    .any(|i| i.name_en.as_deref() == Some(*f)),
                "en 档名字段「{f}」不是任何一件的 name_en（退回 slug/中文？）：{lines:?}"
            );
        }
    }

    /// 逐 locale 真抽十连，每一行过一遍字体子集。这条抓的是"某个 locale 的模板里有一个没进
    /// 子集的字"，而物品名来自目录、不在 `ui_strings` 里 ⇒ **缺字只有这里能红**（画布上它只会
    /// 变成一个 `?` 或方框）。尺 = [`overlay_common::text::missing`]，与栅格化那条路同源。
    #[test]
    fn every_locale_pull_line_is_sayable_with_the_bundled_font() {
        let mut g = Gacha::connect(None).expect("内存库该建得起来");
        for l in Lang::ALL {
            let (lines, _best, _b) = g.pull(10, true, l, 1.5).expect("十连该成功");
            for line in &lines {
                if let Some(c) = overlay_common::text::missing(line) {
                    panic!("{l:?} 的结果行「{line}」里的 {c:?} 不在字体子集里");
                }
            }
        }
    }

    /// **整链重放**（本文件 [`Gacha::pull`] 头登记的那条替代仪器）：真落库 → 换一条连接重开 →
    /// `Store::verify` 从磁盘上那 10 行重算哈希链与 `verify_replay`。
    ///
    /// ⚠️ 这条**不是**"同 `--seed` 跑两次 ⇒ 卡面逐同"（计划里那句已被否证：`--seed` 喂行为内核，
    /// 库里 `meta.seed` 首次播种走系统随机源，接 `Store::reseed` = 清空账本）。确定性在这里的
    /// 含义是"账本能被重放"，不是"下一次抽取可预测"。
    #[test]
    fn real_archive_is_written_and_replays_the_chain() {
        let dir = tempfile::tempdir().expect("临时目录");
        let path = dir.path().join("opet.db");
        let mut g = Gacha::connect(path.to_str()).expect("--db 指向可写路径就该建库");
        // 这次传 `en`：既验"落库这条路"，也验 `lang` 参数真的走到底（默认档在上一条测过了）。
        let (lines, _best, balance) = g.pull(10, false, Lang::En, 1.5).expect("十连该成功");
        assert!(
            lines[0].starts_with("10 pulled"),
            "英文标题行没按 locale 走（`lang` 参数没接上）：{lines:?}"
        );
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("DRYRUN") || l.contains(Lang::En.t(Key::DryRun))),
            "真落库不许打演示标（否则用户不知道哪次真的写进了存档）"
        );
        // 换一条连接重开：只有磁盘上真有东西，才认得这 10 条、链才验得过
        let reopened = Store::open(&path).expect("重开存档");
        let catalog = Catalog::default_v1().unwrap();
        let rep = reopened
            .verify(
                &catalog,
                petstore::DEFAULT_PROFILE,
                petstore::DEFAULT_BANNER,
            )
            .expect("账本该自洽");
        assert_eq!(rep.len, 10, "落库条数");
        assert_eq!(
            balance,
            i64::try_from(reopened.shards(Currency::Shards).unwrap()).unwrap(),
            "菜单显示的余额必须就是库里那个数"
        );
    }

    /// 相对路径取决于 cwd，而宠物可能被服务起 ⇒ **只能拒绝，不能猜**；拒绝必须发生在一笔写之前。
    ///
    /// 这一条在 Windows 侧比 Linux 侧更值得钉：`Store::open` 用的是平台的 `is_absolute`，所以在
    /// windows target 上 `C:\…` 与 `\\srv\share\…` 算绝对、`X:foo`（**盘相对**）不算 —— 与
    /// [`petstore::paths`] 里那个纯字符串的 `is_windows_absolute` 同一套规则，两边各测各的矩阵。
    #[test]
    fn a_relative_path_is_refused_before_anything_is_written() {
        let Err(err) = Gacha::connect(Some("opet_m5_relative.db")) else {
            panic!("相对路径该被拒绝");
        };
        assert!(err.contains("绝对路径"), "错误要读得懂: {err}");
        assert!(
            !std::path::Path::new("opet_m5_relative.db").exists(),
            "拒绝就该一个字都没写"
        );
    }

    /// ㉙ D17 win32 侧同族测（现场事实 #16：win32 的 App 宿主构造不起来 ⇒ 这一族的判卷
    /// 就是源形状 + 交叉 check）。needle 不带左括号 = 批1 教训（`app_code` 砍 `mod tests`
    /// 之前，注释同张纸被数进去 ⇒ 本文件与 app.rs 的注释都不许出现这两个 needle）。
    /// ㉜ 加同族反向闸 = **`self.demo =` 这一侧 0 次**：`demo` 只在构造时写一次，运行期谁都不
    /// 许改；它一旦能被翻，「演示」标就和「不保存」标共用一个事实源 = 本批修掉的那句谎。
    /// 两家同形（Wayland 母本那条测里同一条断言）。
    #[test]
    fn the_dry_run_flip_lives_only_in_ensure_gacha() {
        let code = app_code();
        assert_eq!(
            code.matches("self.dry_run =").count(),
            1,
            "dry_run 旗出现第二个赋值点 ⇒ 免费版谁说了算多了个可撒谎源"
        );
        assert_eq!(
            code.matches("self.demo =").count(),
            0,
            "demo 旗在运行期被写了 ⇒ 两枚标又并回一个事实源（正解 = 只在 `App` 构造里写一次）"
        );
        assert_eq!(
            code.matches("pull_persist_locked").count(),
            0,
            "判定属于 Gacha::connect；客户端再调一次 = 第二个翻点"
        );
    }

    /// ㉟ 首启自动送 = 共享嘴纪律的 win32 侧证人：赠送判定在 petstore 的 `auto_grant_starter`
    /// 里只有一张嘴，而 app.rs 对它的调用点**恰好一处**（冒烟 else 分支）。第二处 = 有人
    /// 在别的路径上也送了一遍（幂等兜得住库存，兜不住「谁决定送」这件事分了家）。
    /// needle 带点带括号 = 只有真调用能命中；本批 app.rs 注释写的是裸方法名，不数。
    #[test]
    fn the_starter_grant_has_exactly_one_mouth_in_app() {
        assert_eq!(
            app_code().matches(".auto_grant_starter(").count(),
            1,
            "首启赠送出现第二个调用点 ⇒ 名单分流不再是单一事实源"
        );
    }

    /// ㊱ 爬墙贴边的 win32 侧证人：换算唯一住在 `overlay_common::wall_snap`，app.rs 对它的
    /// 调用点**恰好一处**（present 的窗口定位前）。第二处 = "窗口画在哪"分了家，而窗口外的
    /// 缓冲/命中仍读同一块像素 ⇒ 症状恰好是点得到而看不见（或反之）。
    #[test]
    fn the_climb_snap_has_exactly_one_mouth_in_app() {
        assert_eq!(
            app_code().matches("climb_snap_dx(").count(),
            1,
            "贴边平移出现第二个调用点 ⇒ present 里有了两份窗口位置口径"
        );
    }
}

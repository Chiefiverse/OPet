//! `polygon.json`（schema v2，逐列多条闭区间 run）→ `wl_region` 能吃的矩形列表。
//!
//! 内核的 [`petcore::intent::InputRegion`] 是**多边形**，且 `Sim::intent()` 只给整格粗近似；
//! Wayland 的点击穿透靠 `wl_surface.set_input_region`，而 `wl_region` **只接受矩形**，
//! 所以逐帧精确轮廓必须在客户端从 `pack.py` 产的 runs 表还原。
//!
//! ⚠️ **本模块的调用方只有 Wayland 客户端**（分区查询两家共用的尺在 [`crate::zone`]），
//! 这不是遗漏而是分工：Windows 的 `WM_NCHITTEST` 是逐点同步回答的，它直接读**刚交给
//! `UpdateLayeredWindow` 那块 buffer 的 alpha 字节**（阈值 = [`crate::atlas::ALPHA_HIT_THRESHOLD`]），
//! 读的是屏上像素本身。v2 之前这里的矩形是那份像素的**包络近似**（列内透明缝被当成可命中区，
//! tiger 实测假可命中 9.0%）；schema v2 起 `runs` 是逐列精确形状，近似只剩 webp/帧源差异。
//!
//! `polygon.json` 的 `runs` 是 `[[x, y_top, y_bottom], …]`，两端**闭区间**、一列可多条
//! （`tools/pack.py:column_runs`）。`alpha_threshold` 由本模块**真读真比**（v1 里 `threshold`
//! 是写了没人看的谎字段，批3 起阈值由 Rust 反向钉住 pack.py）。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use petcore::intent::SURFACE_MARGIN;
use serde::Deserialize;

use crate::zone::Bands;

/// surface 局部坐标里的一个矩形，整数像素（`wl_region` 的口径）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl CellRect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        CellRect { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// 一列的一段 y 覆盖区间（闭区间）。v2 起同一列可以有多条，段与段之间至少隔 1 个空行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub x: u32,
    pub y0: u32,
    pub y1: u32,
}

/// 把 run 表合并成矩形 `(x, y, w, h)`（**格子局部**，`h` 已按闭区间 +1）。
///
/// 输入可以不有序（`pack.py` 是有序的，但这里不依赖它）：
/// - **列内**只合并重叠或紧邻（`next.y0 <= cur.y1 + 1`）的区间；
/// - **横向**只并"相邻列且区间列表完全相同"的列（加宽）。
///
/// ⚠️ v1 的老语义是"同列取 `(min,max)` 包络并集"——那一步会把真 runs **重新压回包络**，
/// 正是 9% 假可命中区的成因，2026-11-30 批3 出局（测例
/// `duplicate_columns_merge_only_when_the_intervals_overlap` 钉着新语义）。
/// 畸形区间（`y1 < y0`）仍先摆正，否则 `y1 - y0 + 1` 在 debug 下 panic、release 下回绕成
/// 一个巨高矩形 ⇒ 整列可点、穿透失效。
pub fn coalesce_runs(runs: &[Run]) -> Vec<(u32, u32, u32, u32)> {
    if runs.is_empty() {
        return Vec::new();
    }
    // 按列分组（BTreeMap 保证 x 升序），列内摆正 + 排序 + 合并重叠/紧邻
    let mut by_x: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for s in runs {
        let (lo, hi) = (s.y0.min(s.y1), s.y0.max(s.y1));
        by_x.entry(s.x).or_default().push((lo, hi));
    }
    let cols = by_x.into_iter().map(|(x, mut iv)| {
        iv.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::new();
        for (lo, hi) in iv {
            match merged.last_mut() {
                Some(last) if lo <= last.1 + 1 => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        (x, merged)
    });

    // 横向加宽：相邻列且整个区间列表逐位相同，才把这一组的矩形一起加宽
    /// 一条横向组记录：(该组第一个矩形在 out 的下标, 矩形条数, 组覆盖到的最后一个 x, 区间表)
    type Group = (usize, usize, u32, Vec<(u32, u32)>);
    let mut out: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    for (x, ivs) in cols {
        match groups.last_mut() {
            Some((start, n, last_x, last_ivs)) if *last_x + 1 == x && last_ivs == &ivs => {
                *last_x = x;
                for rect in &mut out[*start..*start + *n] {
                    rect.2 += 1;
                }
            }
            _ => {
                let start = out.len();
                for (lo, hi) in &ivs {
                    out.push((x, *lo, 1, hi - lo + 1));
                }
                let n = ivs.len();
                groups.push((start, n, x, ivs));
            }
        }
    }
    out
}

/// run + 边距 → surface 局部矩形，并 clamp 进 `[0, surface_w] × [0, surface_h]`。
///
/// 越界的 run 会被裁掉而不是报错：`polygon.json` 是烘焙产物，一列超出格子说明上游 bug，
/// 但穿透区域宁可少一点也不能让 `wl_region` 收到负尺寸（协议层会直接杀连接）。
pub fn rects_with_margin(
    runs: &[Run],
    margin: i32,
    surface_w: i32,
    surface_h: i32,
) -> Vec<CellRect> {
    coalesce_runs(runs)
        .into_iter()
        .filter_map(|(x, y, w, h)| {
            let mut rr = CellRect::new(x as i32 + margin, y as i32 + margin, w as i32, h as i32);
            if rr.is_empty() {
                return None;
            }
            // clamp 左/上
            if rr.x < 0 {
                rr.w += rr.x;
                rr.x = 0;
            }
            if rr.y < 0 {
                rr.h += rr.y;
                rr.y = 0;
            }
            // clamp 右/下
            if rr.x + rr.w > surface_w {
                rr.w = surface_w - rr.x;
            }
            if rr.y + rr.h > surface_h {
                rr.h = surface_h - rr.y;
            }
            (!rr.is_empty()).then_some(rr)
        })
        .collect()
}

/// 剪影矩形 + 边距 → 格内纵向极值（分区尺的输入）。
///
/// 从 **clamp 之后的矩形**算：bands 回答的是"实际点得到的范围"，与越界裁掉的像素无关。
/// 空矩形（全透明格）⇒ `None`，分不出就不分。
fn bands_of(rects: &[CellRect], margin: i32) -> Option<Bands> {
    let mut top = i32::MAX;
    let mut bottom = i32::MIN;
    for rr in rects {
        top = top.min(rr.y);
        bottom = bottom.max(rr.y + rr.h - 1);
    }
    if top > bottom {
        return None;
    }
    Some(Bands::new(
        (top - margin).max(0) as u32,
        (bottom - margin).max(0) as u32,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolygonFile {
    // Option + 显式判：缺 `schema` 的 v1 产物要**点名**指路 `--repolygon`，
    // 而不是让 serde 抛一句没人看得懂的 "missing field"。
    schema: Option<u32>,
    alpha_threshold: Option<u32>,
    cell: CellJson,
    frames: Vec<FrameJson>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellJson {
    w: u32,
    h: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameJson {
    row: u32,
    col: u32,
    runs: Vec<[u32; 3]>,
}

/// 一格：wl_region 矩形（surface 局部）+ 格内剪影纵界（分区用）。
#[derive(Clone, Debug)]
struct CellData {
    rects: Vec<CellRect>,
    bands: Option<Bands>,
}

/// 全部格子的穿透矩形，按 `(row, col)` 索引。
///
/// `Clone` 是运行时换装要的：本体那份要留着，脱装时把 `App::regions` 换回去（并集是一次性的
/// 事实，不能靠"再算一遍"复原 —— 那要求配件那份一直在内存里，而 M1 档脱装就是把 sheet 丢掉）。
/// 一张 320 条 × 几条矩形的表，几 KB。
#[derive(Clone, Debug)]
pub struct Regions {
    pub cell_w: u32,
    pub cell_h: u32,
    frames: BTreeMap<(u32, u32), CellData>,
    margin: i32,
    surface_w: i32,
    surface_h: i32,
}

impl Regions {
    /// 读 `polygon.json`（**只认 schema v2**，不留 v1 兼容支路：在册 31 件随批3 一次性
    /// `pack.py --repolygon` 重打；双读 = 一条永远测不到的支路，它的失效形态正是批3 修的病）。
    /// `grid_*` 与清单必须一致，否则说明资产不同批产出。
    pub fn load(path: &str, grid_w: u32, grid_h: u32, margin: f32) -> Result<Regions, String> {
        let mut buf = Vec::new();
        std::fs::File::open(path)
            .map_err(|e| format!("读 {path} 失败: {e}"))?
            .read_to_end(&mut buf)
            .map_err(|e| format!("读 {path} 失败: {e}"))?;
        let dir = std::path::Path::new(path)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| ".".into());
        let file: PolygonFile = serde_json::from_slice(&buf).map_err(|e| {
            format!(
                "解析 {path} 失败: {e}（若这是 v1 包络产物 ⇒ 跑 python3 tools/pack.py --repolygon {dir}）"
            )
        })?;
        match file.schema {
            None => {
                return Err(format!(
                    "{path} 没有 schema 字段（= v1 包络产物，列内透明缝会被当成可命中区）⇒ \
                     跑 python3 tools/pack.py --repolygon {dir} 重出"
                ));
            }
            Some(2) => {}
            Some(other) => {
                return Err(format!("{path} 的 schema={other}，本客户端只认 2"));
            }
        }
        match file.alpha_threshold {
            Some(t) if t == crate::atlas::ALPHA_HIT_THRESHOLD => {}
            other => {
                return Err(format!(
                    "{path} 的 alpha_threshold={other:?} != 运行时 ALPHA_HIT_THRESHOLD={} \
                     ⇒ 阈值两家必须同数，重打或改常数，不许静默错档",
                    crate::atlas::ALPHA_HIT_THRESHOLD
                ));
            }
        }
        if file.cell.w != grid_w || file.cell.h != grid_h {
            return Err(format!(
                "{path} 的 cell {}x{} 与清单 grid {grid_w}x{grid_h} 不一致",
                file.cell.w, file.cell.h
            ));
        }
        let margin = margin.round() as i32;
        // surface = 格子 + 四边余量（内核 sim.rs:195-201 的口径）
        let surface_w = grid_w as i32 + margin * 2;
        let surface_h = grid_h as i32 + margin * 2;
        let mut frames: BTreeMap<(u32, u32), CellData> = BTreeMap::new();
        for f in file.frames {
            let runs: Vec<Run> = f
                .runs
                .iter()
                .map(|[x, y0, y1]| Run {
                    x: *x,
                    y0: *y0,
                    y1: *y1,
                })
                .collect();
            let rects = rects_with_margin(&runs, margin, surface_w, surface_h);
            let bands = bands_of(&rects, margin);
            frames.insert((f.row, f.col), CellData { rects, bands });
        }
        Ok(Regions {
            cell_w: grid_w,
            cell_h: grid_h,
            frames,
            margin,
            surface_w,
            surface_h,
        })
    }

    /// 该格的矩形列表。`None` = 资产里没有这格（调用方退化成整格区域，**必须点名**，
    /// 见 [`RegionGaps`]）。全透明帧给的是 `Some(空)`：此时应当**什么都不遮**，
    /// 即空 region = 完全穿透。
    pub fn rects(&self, row: u32, col: u32) -> Option<&[CellRect]> {
        self.frames.get(&(row, col)).map(|c| &c.rects[..])
    }

    /// 该格剪影在**格内坐标**的纵向极值（[`crate::zone::zone_at`] 的输入）。
    /// 缺格或全透明格 ⇒ `None`（分不出就不分，不许猜）。
    pub fn bands(&self, row: u32, col: u32) -> Option<Bands> {
        self.frames.get(&(row, col)).and_then(|c| c.bands)
    }

    /// 这些格里第一个**没有条目**的格（按传入顺序）；全部有 ⇒ `None`。
    ///
    /// 只查"有没有 key"而不是"矩形非空"：全透明帧本来就该是 `Some(空)`（= 那一格完全穿透），
    /// 把它当缺格拒绝会误红。
    pub fn first_missing(&self, cells: &[(u32, u32)]) -> Option<(u32, u32)> {
        cells.iter().copied().find(|c| !self.frames.contains_key(c))
    }

    /// 把配件的逐格矩形并到本体上，返回一块新的 `Regions`（`self` 不被改动 ⇒ 无配件路径
    /// 用的还是原来那份，逐位不变）。
    ///
    /// **为什么"两份列表直接拼接"就是并集**：`wl_region` 吃的就是矩形的并，而它的语义就是这些
    /// 矩形的并（`app.rs::set_input_region` 逐条 `region.add`）。⇒ 不需要先把两边的 run
    /// 合成一份再重新裁矩形 —— 那一步各自 `load` 时已经做过，且带各自的边距与 clamp。
    ///
    /// `bands` 取两方的 min(top)/max(bottom) = 并集剪影的精确界（分区尺读的是合成后的剪影）。
    ///
    /// 逐格语义（一条：画出来的必须点得到，点不到的必须是透明的）：
    /// - 两边都有这格 ⇒ 本体矩形 ++ 配件矩形。
    /// - **只有本体有** ⇒ 只取本体的。配件在这格根本不画（装备前已用
    ///   [`petcore::assets::AccessoryManifest::drawn_cells`] 逐格验过轮廓），所以并集本来
    ///   就是本体 —— 这不是退化。
    /// - **只有配件有** ⇒ 拒绝并点名那一格。本体没有这格 = 本体资产缺格，而调用方对缺格的
    ///   处理是**退化成整格**；让配件把这一格变成 `Some` 会取消那次退化 ⇒ 本体像素画出来却
    ///   点不到。宁可拒绝启动，也不要静默改掉穿透语义（那是三条真机人工门禁守的东西）。
    /// - 两边都没有 ⇒ `None`，与无配件路径完全一致。
    pub fn merged_with(&self, acc: &Regions) -> Result<Regions, String> {
        let geom = |r: &Regions| (r.cell_w, r.cell_h, r.margin, r.surface_w, r.surface_h);
        if geom(self) != geom(acc) {
            let (a, b) = (geom(self), geom(acc));
            return Err(format!(
                "配件区域是 格{}x{} 边距{} surface{}x{}，本体是 格{}x{} 边距{} surface{}x{} \
                 ⇒ 同一格在两块 surface 上落在不同坐标，并不了",
                b.0, b.1, b.2, b.3, b.4, a.0, a.1, a.2, a.3, a.4
            ));
        }
        let mut frames = self.frames.clone();
        for (cell, acc_cell) in &acc.frames {
            match frames.get_mut(cell) {
                Some(body) => {
                    body.rects.extend_from_slice(&acc_cell.rects);
                    body.bands = match (body.bands, acc_cell.bands) {
                        (Some(a), Some(b)) => {
                            Some(Bands::new(a.top.min(b.top), a.bottom.max(b.bottom)))
                        }
                        (a, b) => a.or(b),
                    };
                }
                None => {
                    return Err(format!(
                        "配件轮廓里有格 ({},{}) 而本体没有 ⇒ 那一格本来会退化成整格，\
                         并进来会让画出的本体点不到",
                        cell.0, cell.1
                    ));
                }
            }
        }
        Ok(Regions {
            cell_w: self.cell_w,
            cell_h: self.cell_h,
            frames,
            margin: self.margin,
            surface_w: self.surface_w,
            surface_h: self.surface_h,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// 整块 surface（拖拽期间用：快速甩动会让指针滑出剪影，滑出去就丢 pointer focus，
    /// `Release` 永不到达 ⇒ 卡在 `Dragged`）。
    pub fn full_surface(&self) -> Vec<CellRect> {
        vec![CellRect::new(0, 0, self.surface_w, self.surface_h)]
    }

    pub fn surface_size(&self) -> (i32, i32) {
        (self.surface_w, self.surface_h)
    }

    pub fn margin(&self) -> i32 {
        self.margin
    }
}

/// "缺格退化成整格"这条**沉默降级**的点名器（v1 时代它连一行日志都没有，现场事实第 9 条同族）。
///
/// 纯状态壳，无 compositor ⇒ 注入式测例。首次遇到某格返回 `true`（调用方据此打一次告警），
/// 计数进收尾报表：**屏上"点这里不穿透"必须能从日志里对上号**。
#[derive(Clone, Debug, Default)]
pub struct RegionGaps {
    warned: BTreeSet<(u32, u32)>,
    pub count: u64,
}

impl RegionGaps {
    /// 记一次缺格；**首次**见到该格返回 `true`。
    pub fn note(&mut self, row: u32, col: u32) -> bool {
        self.count += 1;
        self.warned.insert((row, col))
    }

    /// 被点过名的不同格数。
    pub fn cells(&self) -> usize {
        self.warned.len()
    }
}

/// 缺省边距：与内核同源。
pub const DEFAULT_MARGIN: f32 = SURFACE_MARGIN;

#[cfg(test)]
mod tests {
    use super::*;

    fn run(x: u32, y0: u32, y1: u32) -> Run {
        Run { x, y0, y1 }
    }

    /// v2 文档头（schema + alpha_threshold），测试只改 frames 那一段。
    fn v2(frames: &str) -> String {
        format!(
            "{{\"schema\":2,\"cell\":{{\"w\":96,\"h\":96}},\"alpha_threshold\":{},\"frames\":{frames}}}",
            crate::atlas::ALPHA_HIT_THRESHOLD
        )
    }

    fn load_str(dir_name: &str, body: &str) -> Result<Regions, String> {
        let dir =
            std::env::temp_dir().join(format!("opet-region-{dir_name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("polygon.json");
        std::fs::write(&path, body).unwrap();
        let r = Regions::load(path.to_str().unwrap(), 96, 96, DEFAULT_MARGIN);
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    #[test]
    fn adjacent_same_run_columns_merge_into_one_rect() {
        // 闭区间 10..20 ⇒ 高 11
        let runs = coalesce_runs(&[run(3, 10, 20), run(4, 10, 20), run(5, 10, 20)]);
        assert_eq!(runs, vec![(3, 10, 3, 11)]);
    }

    #[test]
    fn differing_y_range_starts_a_new_run() {
        let runs = coalesce_runs(&[run(0, 5, 9), run(1, 5, 8)]);
        assert_eq!(runs, vec![(0, 5, 1, 5), (1, 5, 1, 4)]);
    }

    #[test]
    fn gap_between_columns_breaks_the_run() {
        let runs = coalesce_runs(&[run(0, 5, 9), run(2, 5, 9)]);
        assert_eq!(runs, vec![(0, 5, 1, 5), (2, 5, 1, 5)]);
    }

    #[test]
    fn duplicate_columns_merge_only_when_the_intervals_overlap() {
        // 乱序 + 同列重复：x=1 的 (8,12) 与 (6,9) 重叠 ⇒ 并成 6..12。
        // ⚠️ 语义翻向记录：v1 叫 "duplicated_columns_unioned"，那一步取的是 (min,max) 包络
        // ——正是 9% 假可命中区的成因，2026-11-30 批3 出局；**不重叠**的两条从此各留各的
        // （见 two_runs_in_one_column_become_two_rects）。
        let runs = coalesce_runs(&[run(1, 8, 12), run(0, 8, 12), run(1, 6, 9)]);
        assert_eq!(runs, vec![(0, 8, 1, 5), (1, 6, 1, 7)]);
    }

    #[test]
    fn two_runs_in_one_column_become_two_rects() {
        // **本批核心判据**：一列两条不相邻的 run（中间隔着透明缝）必须原样给两个矩形。
        // 包络语义会把它们压成 (5..24)，那一格的缝就"能吃点击"了。
        let runs = coalesce_runs(&[run(0, 5, 9), run(0, 20, 24)]);
        assert_eq!(runs, vec![(0, 5, 1, 5), (0, 20, 1, 5)]);
        // 邻列只有一条时**不许**跨列并包络
        let two_cols = coalesce_runs(&[run(0, 5, 9), run(0, 20, 24), run(1, 5, 9)]);
        assert_eq!(two_cols, vec![(0, 5, 1, 5), (0, 20, 1, 5), (1, 5, 1, 5)]);
    }

    #[test]
    fn touching_runs_in_one_column_still_merge() {
        // 紧邻（10 <= 9+1）说明两行都实打实命中，合并不改变命中集合
        let runs = coalesce_runs(&[run(0, 5, 9), run(0, 10, 14)]);
        assert_eq!(runs, vec![(0, 5, 1, 10)]);
    }

    #[test]
    fn identical_neighbouring_columns_still_widen_the_run() {
        // 区间列表逐位相同的相邻列 ⇒ 每个区间各自加宽（多段也可以横向并）
        let runs = coalesce_runs(&[run(0, 5, 9), run(0, 20, 24), run(1, 5, 9), run(1, 20, 24)]);
        assert_eq!(runs, vec![(0, 5, 2, 5), (0, 20, 2, 5)]);
    }

    #[test]
    fn empty_runs_give_no_rects() {
        assert!(coalesce_runs(&[]).is_empty());
        assert!(rects_with_margin(&[], 16, 128, 128).is_empty());
    }

    #[test]
    fn margin_offsets_cell_local_to_surface_local() {
        let r = rects_with_margin(&[run(0, 0, 0)], 16, 128, 128);
        assert_eq!(r, vec![CellRect::new(16, 16, 1, 1)]);
    }

    #[test]
    fn closed_interval_run_becomes_height_one_longer() {
        // y0=10,y1=20 闭区间 ⇒ 覆盖 11 行
        let r = rects_with_margin(&[run(2, 10, 20)], 0, 96, 96);
        assert_eq!(r, vec![CellRect::new(2, 10, 1, 11)]);
    }

    #[test]
    fn reversed_run_is_sorted_instead_of_underflowing() {
        // 畸形产物 `y1 < y0`：不摆正的话 `y1 - y0 + 1` 在 debug 下 panic、release 下回绕
        // 成一个巨高矩形 ⇒ 整列可点、穿透失效。这里只允许"摆正"。
        let r = rects_with_margin(&[run(2, 20, 10)], 0, 96, 96);
        assert_eq!(r, vec![CellRect::new(2, 10, 1, 11)]);
        let mixed = rects_with_margin(&[run(2, 20, 10), run(3, 10, 20)], 0, 96, 96);
        assert_eq!(
            mixed,
            vec![CellRect::new(2, 10, 2, 11)],
            "摆正后应与正序结果合并"
        );
    }

    #[test]
    fn rects_are_clamped_into_surface_and_dropped_if_empty() {
        // 格子 96 + 边距 16 ⇒ surface 128。一列伸到 x=200 必须被裁进 surface 内。
        let r = rects_with_margin(&[run(200, 0, 50)], 16, 128, 128);
        assert!(
            r.is_empty(),
            "完全在 surface 外的列应被丢弃，不能给 wl_region 负尺寸"
        );
        // y 方向越界 ⇒ 裁短
        let r = rects_with_margin(&[run(10, 100, 400)], 16, 128, 128);
        assert_eq!(r, vec![CellRect::new(26, 116, 1, 12)]);
    }

    #[test]
    fn full_surface_covers_the_whole_surface() {
        let runs: Vec<[u32; 3]> = (0..96).map(|x| [x, 0, 95]).collect();
        let file = v2(&format!(
            "[{{\"row\":0,\"col\":0,\"runs\":{}}}]",
            serde_json::to_string(&runs).unwrap()
        ));
        let reg = load_str("full", &file).unwrap();
        assert_eq!(reg.frame_count(), 1);
        assert_eq!(reg.surface_size(), (128, 128));
        // 一整列连续的格子被合成一个矩形，且整体加了边距
        assert_eq!(reg.rects(0, 0), Some(&[CellRect::new(16, 16, 96, 96)][..]));
        assert_eq!(reg.rects(9, 9), None, "资产里没有的格要退化成整格");
        assert_eq!(reg.full_surface(), vec![CellRect::new(0, 0, 128, 128)]);
    }

    #[test]
    fn load_rejects_cell_size_mismatch() {
        let e = load_str(
            "badcell",
            &v2(r#"[{"row":0,"col":0,"runs":[[0,0,1]]}]"#)
                .replace("\"w\":96,\"h\":96", "\"w\":128,\"h\":128"),
        )
        .unwrap_err();
        assert!(e.contains("不一致"), "{e}");
    }

    #[test]
    fn schema_v1_is_refused_by_name() {
        // v1 文档（无 schema、spans 键）⇒ 拒绝且指路 --repolygon
        let e = load_str(
            "v1",
            r#"{"cell":{"w":96,"h":96},"threshold":8,"frames":[{"row":0,"col":0,"spans":[[0,0,1]]}]}"#,
        )
        .unwrap_err();
        assert!(e.contains("schema") && e.contains("--repolygon"), "{e}");
        // 认得下别的版本号也要点名（不许静默按 v2 读）
        let e = load_str("v3", &v2("[]").replace("\"schema\":2", "\"schema\":3")).unwrap_err();
        assert!(e.contains("schema=3"), "{e}");
    }

    #[test]
    fn unknown_field_is_refused() {
        // deny_unknown_fields：多一个键 = 第二个事实源想进产物，拒（Petdex 第三方口径同钉）。
        let e = load_str(
            "unknown",
            &v2("[{\"row\":0,\"col\":0,\"runs\":[[0,0,1]],\"extra\":1}]"),
        )
        .unwrap_err();
        assert!(e.contains("extra"), "{e}");
        let e = load_str(
            "unknown_top",
            &v2("[]").replace("\"schema\":2,", "\"schema\":2,\"future\":true,"),
        )
        .unwrap_err();
        assert!(e.contains("future"), "{e}");
    }

    #[test]
    fn threshold_mismatch_is_refused() {
        // 阈值自此由 Rust 反向钉住 pack.py（v1 的 `threshold` 是写了没人看的谎字段）。
        let e = load_str(
            "thresh",
            &v2("[]").replace("\"alpha_threshold\":8", "\"alpha_threshold\":9"),
        )
        .unwrap_err();
        assert!(e.contains("alpha_threshold"), "{e}");
        let e = load_str("thresh0", &v2("[]").replace("\"alpha_threshold\":8,", "")).unwrap_err();
        assert!(e.contains("alpha_threshold"), "{e}");
    }

    #[test]
    fn bands_are_the_cell_local_silhouette_extent() {
        let runs = "[[4,10,20],[4,30,40],[9,12,15]]";
        let reg = load_str(
            "bands",
            &v2(&format!("[{{\"row\":0,\"col\":0,\"runs\":{runs}}}]")),
        )
        .unwrap();
        // 格内坐标（边距 SURFACE_MARGIN=16 已从 surface 局部折回去）
        assert_eq!(
            reg.bands(0, 0),
            Some(Bands::new(10, 40)),
            "bands = 剪影（含缝）的纵向极值"
        );
        assert_eq!(reg.bands(9, 9), None, "缺格给 None，不许猜");
        // 全透明格：有条目、无矩形 ⇒ 无 bands
        let reg = load_str("bands0", &v2("[{\"row\":0,\"col\":0,\"runs\":[]}]")).unwrap();
        assert_eq!(reg.rects(0, 0), Some(&[][..]));
        assert_eq!(reg.bands(0, 0), None);
    }

    #[test]
    fn merged_bands_are_the_union() {
        let body = load_str("mb", &v2("[{\"row\":0,\"col\":0,\"runs\":[[4,30,40]]}]")).unwrap();
        let acc = load_str("ma", &v2("[{\"row\":0,\"col\":0,\"runs\":[[4,10,20]]}]")).unwrap();
        let m = body.merged_with(&acc).expect("同几何要能并");
        assert_eq!(m.bands(0, 0), Some(Bands::new(10, 40)), "并集剪影的精确界");
        // 配件全透明（有格无矩形）⇒ 本体 bands 原样
        let acc0 = load_str("ma0", &v2("[{\"row\":0,\"col\":0,\"runs\":[]}]")).unwrap();
        let m = body.merged_with(&acc0).unwrap();
        assert_eq!(m.bands(0, 0), Some(Bands::new(30, 40)));
    }

    #[test]
    fn region_gaps_names_a_missing_cell_only_once() {
        let mut g = RegionGaps::default();
        assert!(g.note(7, 3), "首次点名");
        assert!(!g.note(7, 3), "同格第二次不重复点名");
        assert!(g.note(7, 4), "换格再点名");
        assert_eq!(g.count, 3, "次数要全记（报表口径 = 次数/格数）");
        assert_eq!(g.cells(), 2);
    }

    /// 一条帧记录 = 格键 + 它的矩形集合 + 剪影界（`Option` 的两种形状见 [`made_of`]）。
    type Frame = ((u32, u32), Option<Vec<CellRect>>);

    /// 直接造 `Regions`（不经过文件）。`None` = 这份资产里**没有**那一格的条目，
    /// `Some(vec![])` = 有条目但那一格全透明 —— 两者在并集里走向完全不同，必须分得开。
    /// bands 与 `load` 同式（从矩形反推），不留第二条算法。
    fn made_of(entries: &[Frame]) -> Regions {
        let mut frames = BTreeMap::new();
        for (cell, rects) in entries {
            if let Some(r) = rects {
                frames.insert(
                    *cell,
                    CellData {
                        rects: r.clone(),
                        bands: bands_of(r, 16),
                    },
                );
            }
        }
        Regions {
            cell_w: 96,
            cell_h: 96,
            frames,
            margin: 16,
            surface_w: 128,
            surface_h: 128,
        }
    }

    fn r(x: i32, y: i32, w: i32, h: i32) -> CellRect {
        CellRect::new(x, y, w, h)
    }

    #[test]
    fn merging_concatenates_both_silhouettes_per_cell() {
        // `wl_region` 吃的就是矩形的并 ⇒ 拼接两份列表 == 两块剪影的并，不必重新合 run。
        let body = made_of(&[((0, 0), Some(vec![r(16, 16, 40, 60)]))]);
        let acc = made_of(&[((0, 0), Some(vec![r(30, 4, 36, 12)]))]);
        let m = body.merged_with(&acc).expect("同几何要能并");
        assert_eq!(
            m.rects(0, 0),
            Some(&[r(16, 16, 40, 60), r(30, 4, 36, 12)][..])
        );
        // 本体那份不许被改动（无配件路径共用同一个 `Regions`）
        assert_eq!(body.rects(0, 0), Some(&[r(16, 16, 40, 60)][..]));
    }

    #[test]
    fn a_cell_only_the_body_has_keeps_the_body_alone() {
        // 配件覆盖的状态比本体少 ⇒ 那些格配件根本不画，并集本来就是本体。
        let body = made_of(&[
            ((0, 0), Some(vec![r(1, 1, 2, 2)])),
            ((7, 3), Some(vec![r(5, 5, 6, 6)])),
        ]);
        let acc = made_of(&[((0, 0), Some(vec![r(9, 9, 1, 1)]))]);
        let m = body.merged_with(&acc).expect("配件只碰一部分格要能并");
        assert_eq!(
            m.rects(7, 3),
            Some(&[r(5, 5, 6, 6)][..]),
            "本体的格不能被配件改掉"
        );
        assert_eq!(m.rects(0, 0), Some(&[r(1, 1, 2, 2), r(9, 9, 1, 1)][..]));
    }

    #[test]
    fn an_all_transparent_accessory_cell_contributes_no_rects_but_is_not_missing() {
        // 全透明帧 = `Some(空)`：并进去一个矩形都不加，但它**不是**缺格。
        let body = made_of(&[((2, 2), Some(vec![r(1, 1, 2, 2)]))]);
        let acc = made_of(&[((2, 2), Some(vec![]))]);
        let m = body.merged_with(&acc).expect("空轮廓也是有条目");
        assert_eq!(m.rects(2, 2), Some(&[r(1, 1, 2, 2)][..]));
        assert!(m.first_missing(&[(2, 2)]).is_none(), "全透明不能被报成缺格");
    }

    #[test]
    fn merging_refuses_a_cell_the_body_does_not_have() {
        // 本体缺那格 ⇒ 调用方本来会退化成整格；配件把它变成 `Some` 就取消了那次退化，
        // 于是**画出来的本体点不到**。这条必须拒绝，而不是静默按配件的轮廓走。
        let body = made_of(&[((0, 0), Some(vec![r(1, 1, 2, 2)]))]);
        let acc = made_of(&[((9, 9), Some(vec![r(3, 3, 4, 4)]))]);
        let e = body.merged_with(&acc).unwrap_err();
        assert!(e.contains("(9,9)"), "报错要点名那一格：{e}");
    }

    #[test]
    fn merging_refuses_a_differently_sized_grid() {
        // ⚠️ 装备路径上这条**够不到**：`AccessoryManifest::validate_against` 先拒了 `w/h`
        // 不同的配件。留它是防"绕过清单校验直接调 `merged_with`"的调用方（同 `first_missing`
        // 那一族的口径：判据不成立的后果是穿透错位，静默比拒绝危险得多）。
        let body = made_of(&[((0, 0), Some(vec![r(1, 1, 2, 2)]))]);
        let mut acc = made_of(&[((0, 0), Some(vec![r(3, 3, 4, 4)]))]);
        acc.cell_w = 192;
        let e = body.merged_with(&acc).unwrap_err();
        assert!(e.contains("并不了"), "{e}");
    }

    #[test]
    fn first_missing_reports_only_absent_keys_in_the_given_order() {
        let reg = made_of(&[((0, 0), Some(vec![])), ((1, 1), Some(vec![r(0, 0, 1, 1)]))]);
        assert_eq!(reg.first_missing(&[]), None);
        assert_eq!(reg.first_missing(&[(0, 0), (1, 1)]), None);
        assert_eq!(reg.first_missing(&[(1, 1), (5, 5)]), Some((5, 5)));
        // 顺序敏感：报的是**传入顺序**里第一个缺的，不是键序里最小的
        assert_eq!(reg.first_missing(&[(9, 9), (5, 5)]), Some((9, 9)));
    }
}

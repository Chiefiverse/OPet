//! 分区命中的**唯一一把尺**：格内坐标 → 部位（头 / 身 / 四肢）。
//!
//! 挠痒痒（PAID-EDITION §g）需要"分得出点按在哪个部位"。像素只回答"剪影从哪到哪"，
//! **部位语义是运行时约定，不是资产事实** ⇒ 不往 manifest 加分区登记表（40 行 × 11 只
//! 的手抄表 = 第二个可撒谎源，`§9.2` 第 17 条挂点账同族）。约定三条（2026-11-30 拍板）：
//!
//! 1. 剪影纵向**上 1/3 = Head，下 1/3 = Limb，其余 = Torso**——三段全用整数比，
//!    与缩放无关、跨平台逐位同结果（确定性红线，不许浮点）。
//! 2. 剪影高度 < [`ZONE_MIN_BAND_PX`] ⇒ [`Zone::Indeterminate`]：一格的剪影矮到分不出
//!    三段时**不许猜成头**（项目对"沉默降级"的固定口径：分不出就明说分不出）。
//! 3. **睡姿/爬姿下"剪影上 1/3"不等于解剖头部**——本批只登记，不裁决；内容批必须按
//!    (`State`, `Zone`) 组合判定，而不是裸 `Zone`。
//!
//! 两家的输入形状不同但**判据同源**：Wayland 喂 `polygon.json` 的 runs（经
//! [`crate::region::Regions`]），Windows 喂合成 canvas 的 alpha 列扫；只要两边的
//! "剪影边界 + 命中与否"一致，`zone_at` 给的答案逐位一致（测例
//! `both_rulers_agree_on_the_same_cell` 是这条的盘上证人）。

/// 分区结果。`Off` 的唯一来源 = 该点不命中剪影（透明），不是第三档位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// 没点在身上
    Off,
    /// 剪影上 1/3（约定，见模块头第 1 条）
    Head,
    /// 剪影中段
    Torso,
    /// 剪影下 1/3
    Limb,
    /// 剪影太矮分不出，或调用方语境分不出（如拖拽中的整块 full_surface）
    Indeterminate,
}

/// 一格剪影在**格内坐标**的纵向极值（闭区间）。来自 runs 表或 alpha 列扫，两家同式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bands {
    pub top: u32,
    pub bottom: u32,
}

impl Bands {
    pub fn new(top: u32, bottom: u32) -> Self {
        Bands { top, bottom }
    }

    /// 剪影像素高度（闭区间 +1）。
    pub fn band(&self) -> u32 {
        self.bottom - self.top + 1
    }
}

/// 分母恒 3（上/中/下三段）。
pub const ZONE_DEN: u32 = 3;
/// 四肢段的下界比例 = `2/3`（与 `ZONE_DEN` 同把尺的分子）。
pub const ZONE_LIMB_NUM: u32 = 2;
/// 低于这个剪影高度就分不出三段 ⇒ `Indeterminate`，不许静默算头。
pub const ZONE_MIN_BAND_PX: u32 = 6;

/// `on_pet` = 该点在剪影上（Wayland：矩形包含；Windows：alpha > 阈值）；
/// `y` = 格内纵坐标。要求 `on_pet ⇒ bands.top <= y <= bands.bottom`
/// （bands 由命中矩形算出，结构上成立——测例 `off_is_only_reachable…` 钉这一侧）。
pub fn zone_at(on_pet: bool, bands: Bands, y: u32) -> Zone {
    if !on_pet {
        return Zone::Off;
    }
    let band = bands.band();
    if band < ZONE_MIN_BAND_PX {
        return Zone::Indeterminate;
    }
    let rel = y - bands.top;
    // 整数三段：3·rel < band ⇔ rel < band/3；3·rel ≥ 2·band ⇔ rel ≥ 2·band/3
    if ZONE_DEN * rel < band {
        Zone::Head
    } else if ZONE_DEN * rel >= ZONE_LIMB_NUM * band {
        Zone::Limb
    } else {
        Zone::Torso
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas::ALPHA_HIT_THRESHOLD;
    use crate::region::Regions;

    #[test]
    fn top_third_of_a_hundred_pixel_silhouette_is_head() {
        let b = Bands::new(10, 109); // band = 100
        assert_eq!(zone_at(true, b, 10), Zone::Head);
        assert_eq!(zone_at(true, b, 42), Zone::Head); // 3*32=96 < 100
        assert_eq!(zone_at(true, b, 43), Zone::Head); // 3*33=99 < 100（1/3 线以下都算头）
        assert_eq!(zone_at(true, b, 44), Zone::Torso); // 3*34=102 ≥ 100
    }

    #[test]
    fn bottom_third_is_limb_middle_is_torso() {
        let b = Bands::new(0, 95); // band = 96
        assert_eq!(zone_at(true, b, 32), Zone::Torso); // 96 ≥ 96 且 < 192
        assert_eq!(zone_at(true, b, 63), Zone::Torso); // 189 < 192
        assert_eq!(zone_at(true, b, 64), Zone::Limb); // 192 ≥ 192
        assert_eq!(zone_at(true, b, 95), Zone::Limb);
    }

    #[test]
    fn a_degenerate_band_is_indeterminate_not_head() {
        let thin = Bands::new(50, 50 + ZONE_MIN_BAND_PX - 2);
        assert_eq!(zone_at(true, thin, 50), Zone::Indeterminate);
        // 恰好到线：分得开了
        let edge = Bands::new(50, 50 + ZONE_MIN_BAND_PX - 1);
        assert_eq!(zone_at(true, edge, edge.top), Zone::Head);
    }

    #[test]
    fn off_is_only_reachable_when_the_point_is_transparent() {
        // Off 不来自位置、只来自"这点不在剪影上"；带内任何 y 都归入三段之一。
        let b = Bands::new(0, 99);
        let zones: Vec<Zone> = (0..100).map(|y| zone_at(true, b, y)).collect();
        assert!(!zones.contains(&Zone::Off));
        assert_eq!(zone_at(false, b, 50), Zone::Off);
    }

    #[test]
    fn zone_is_scale_invariant() {
        // 同一形状 ×3（像素更粗但比例相同）⇒ 对应格点逐位同判。整数比 ⇒ 与档位无关。
        for y in 0..60u32 {
            let small = Bands::new(0, 59);
            let big = Bands::new(0, 3 * 60 - 1);
            assert_eq!(
                zone_at(true, small, y),
                zone_at(true, big, 3 * y),
                "y={y} 在 ×3 后判词漂移"
            );
        }
    }

    /// 本批"同一把尺"判据：一份合成格像素，分别走 **runs 表（Wayland 形制）** 与
    /// **alpha 列扫（Windows 形制）** 两条口，逐格点断言 `Zone` 全等。
    /// 合成内容刻意带列内透明缝（正是 v1 包络吃点击的那类形状）。
    #[test]
    fn both_rulers_agree_on_the_same_cell() {
        const W: usize = 24;
        const H: usize = 48;
        let alpha = make_gapped_silhouette(W, H);

        // 尺 B：alpha 直扫（win32 `Stage::zone` 的形状）
        let col_runs = |x: usize| -> Vec<(u32, u32)> {
            let mut out = Vec::new();
            let mut y = 0usize;
            while y < H {
                if alpha[y * W + x] > ALPHA_HIT_THRESHOLD as u8 {
                    let s = y;
                    while y < H && alpha[y * W + x] > ALPHA_HIT_THRESHOLD as u8 {
                        y += 1;
                    }
                    out.push((s as u32, (y - 1) as u32));
                } else {
                    y += 1;
                }
            }
            out
        };
        let hit = |x: usize, y: usize| alpha[y * W + x] > ALPHA_HIT_THRESHOLD as u8;
        let ys: Vec<u32> = (0..W).flat_map(col_runs).flat_map(|(a, b)| a..=b).collect();
        let bands_b = Bands::new(*ys.iter().min().unwrap(), *ys.iter().max().unwrap());

        // 尺 A：同一批 runs 写成 v2 polygon.json，走 Regions::load（wayland 的形状）
        let runs: Vec<[u32; 3]> = (0..W)
            .flat_map(|x| col_runs(x).into_iter().map(move |r| [x as u32, r.0, r.1]))
            .collect();
        let file = format!(
            "{{\"schema\":2,\"cell\":{{\"w\":{W},\"h\":{H}}},\"alpha_threshold\":{ALPHA_HIT_THRESHOLD},\
             \"frames\":[{{\"row\":0,\"col\":0,\"runs\":{}}} ]}}",
            serde_json::to_string(&runs).unwrap()
        );
        let dir = std::env::temp_dir().join(format!("opet-zone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("polygon.json");
        std::fs::write(&path, &file).unwrap();
        let reg = Regions::load(path.to_str().unwrap(), W as u32, H as u32, 0.0).unwrap();
        let bands_a = reg.bands(0, 0).expect("同一格在 runs 表里必须给得出 bands");
        let rects = reg.rects(0, 0).expect("有条目");
        let hit_a = |x: usize, y: usize| {
            rects.iter().any(|r| {
                (r.x..r.x + r.w).contains(&(x as i32)) && (r.y..r.y + r.h).contains(&(y as i32))
            })
        };
        assert_eq!(bands_a, bands_b, "两家尺的剪影界先要一致");

        for y in 0..H {
            for x in 0..W {
                let za = zone_at(hit_a(x, y), bands_a, y as u32);
                let zb = zone_at(hit(x, y), bands_b, y as u32);
                assert_eq!(za, zb, "({x},{y}) 两家判词分叉");
            }
        }
        // 至少真的存在"列内缝"（x=6：头 0..11，缝 12..13，身+腿 14..47 ⇒ v1 包络会把缝吃掉）
        assert!(hit_a(6, 0) && hit_a(6, H - 1) && !hit_a(6, 12) && !hit_a(6, 13));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 上 blob（头）+ 中段 + 两条腿，腿之间有整列宽的透明缝；头与身之间也隔两行空。
    fn make_gapped_silhouette(w: usize, h: usize) -> Vec<u8> {
        let mut a = vec![0u8; w * h];
        let opaque = 255u8;
        for y in 0..h {
            for x in 0..w {
                let head = y < h / 4 && (4..w - 4).contains(&x);
                let torso = (h / 4 + 2..h / 2).contains(&y) && (6..w - 6).contains(&x);
                let leg = y >= h / 2 && ((6..10).contains(&x) || (w - 10..w - 6).contains(&x));
                if head || torso || leg {
                    a[y * w + x] = opaque;
                }
            }
        }
        a
    }
}

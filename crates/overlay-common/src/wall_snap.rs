//! 爬墙贴边（§6.1.26 ㊱）：Climb 时把**绘制窗口**往贴着的墙平移格内留白量。
//!
//! 为什么在渲染侧而不在物理：物理把 192px **格子**钳到贴墙（`World::wall_anchor_x`
//! 那把尺），而爬墙行素材在格内有 43–61 px 水平透明留白（PIL 实测）⇒ 可见身体悬空。
//! 动 `body.pos` = 改内核行为 = 付指纹税；而这本来就是"画的位置"不是"在的位置"，
//! 落在客户端 present 一行注入里，fingerprint / SimStats 结构上不可达。
//!
//! 两家客户端各调一次 [`climb_snap_dx`]，形状针各钉一次"恰一口"（先例 =
//! `the_starter_grant_has_exactly_one_mouth_in_app`）。命中测试读同一块窗口缓冲/
//! 同一份 per-cell input region ⇒ click=look 随窗口一起走，不需要第二处换算。

use petcore::assets::Manifest;
use petcore::behavior::State;
use petcore::intent::PresentationIntent;
use petcore::world::World;

use crate::atlas::AtlasSet;

/// 判定"锚点贴这面墙"允许的最大偏差（逻辑 px）。钳位落点精确等于 lo/hi；
/// 拖拽放行进入 Climb 只保证 `near_any_wall`（容差 SUPPORT_EPS 级）⇒ 留 2 px 容差。
/// 素材留白 ≥ 43 px，这个容差在正常舞台宽度上不可能选错墙。
pub const CLAMP_TOL: f32 = 2.0;

/// Climb 贴墙时窗口应平移的水平量（逻辑 px，正 = 向右）。非 Climb / 无图集 /
/// 无 climb 轨 / 不贴墙 / 爬墙格全透明 ⇒ `0.0`。
///
/// 平移量取 **climb 轨全部格该侧留白的 max** ⇒ Climb 期间逐帧恒定（零窗口抖动），
/// 且剪影绝不越过墙线；低留白帧最多多悬 (max−min) px，仍小于现状。
/// 位移 ≤ 格宽且只推向正在贴的墙 ⇒ 不需要第二道出屏钳制（透明留白出屏的字节
/// 本来就在屏外，系统照裁）。
pub fn climb_snap_dx(
    intent: &PresentationIntent,
    atlas: Option<&AtlasSet>,
    manifest: &Manifest,
    world: &World,
) -> f32 {
    if intent.state != State::Climb {
        return 0.0;
    }
    let Some(atlas) = atlas else { return 0.0 };
    let half_w = manifest.grid.w as f32 / 2.0;
    let Some((lo, hi)) = world.wall_anchor_x(half_w) else {
        return 0.0;
    };
    let dl = (intent.anchor.x - lo).abs();
    let dr = (intent.anchor.x - hi).abs();
    // 平局（只可能在退化窄舞台上）⇒ 不 snap：猜错方向的悬空比多悬 61 px 更难看。
    let left = dl <= CLAMP_TOL && dl < dr;
    let right = dr <= CLAMP_TOL && dr < dl;
    if !left && !right {
        return 0.0;
    }
    let Some(track) = manifest.states.get("climb") else {
        return 0.0;
    };
    let mut max_left = 0u16;
    let mut max_right = 0u16;
    let mut any = false;
    for &row in &track.rows {
        for col in 0..manifest.grid.cols {
            if let Some(p) = atlas.pad(manifest, row as u32, col as u32) {
                any = true;
                max_left = max_left.max(p.left);
                max_right = max_right.max(p.right);
            }
        }
    }
    if !any {
        return 0.0;
    }
    if left {
        -(max_left as f32)
    } else {
        max_right as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petcore::geom::{Facing, Rect, Vec2};
    use petcore::intent::InputRegion;

    /// 8 列 × 2 行、格 8×8；climb 轨 = 两行都算。
    fn manifest() -> Manifest {
        Manifest::parse(
            r#"{
  "format": 1,
  "slug": "snap",
  "sheet": "sheet.webp",
  "grid": {"cols": 8, "rows": 2, "w": 8, "h": 8},
  "states": {
    "idle": {"rows": [0], "fps": 2},
    "climb": {"rows": [0, 1], "fps": 6, "loop": true}
  },
  "anchor": {"feet": [4, 8]}
}"#,
        )
        .expect("fixture 清单")
    }

    /// 每格 (row) 不透明竖条：左边距 `left[row]`、右边距 `right[row]`（列方向整行同形）。
    fn sheet_bytes(left: [u32; 2], right: [u32; 2]) -> Vec<u8> {
        let (w, h) = (64u32, 16u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for r in 0..2u32 {
            for c in 0..8u32 {
                for y in 0..8u32 {
                    for x in left[r as usize]..(8 - right[r as usize]) {
                        let i = (((r * 8 + y) * w + c * 8 + x) * 4) as usize;
                        rgba[i..i + 4].copy_from_slice(&[200, 100, 50, 255]);
                    }
                }
            }
        }
        rgba
    }

    fn atlas_set(dir: &std::path::Path, left: [u32; 2], right: [u32; 2]) -> AtlasSet {
        let webp =
            crate::atlas::encode_lossless_rgba(&sheet_bytes(left, right), 64, 16).expect("encode");
        std::fs::write(dir.join("sheet.webp"), webp).expect("write");
        AtlasSet::load(dir, &manifest()).expect("load")
    }

    fn intent(state: State, anchor_x: f32) -> PresentationIntent {
        PresentationIntent {
            tick: 0,
            state,
            facing: Facing::South,
            sprite: None,
            anchor: Vec2::new(anchor_x, 100.0),
            surface: Rect {
                pos: Vec2::new(anchor_x - 4.0 - 16.0, 100.0 - 8.0 - 16.0),
                size: Vec2::new(8.0 + 32.0, 8.0 + 32.0),
            },
            input_region: InputRegion::rect(8.0, 8.0, 16.0),
            needs_redraw: true,
        }
    }

    fn world_single(w: f32) -> World {
        World::single("m0", w, 400.0, 1.0)
    }

    #[test]
    fn climb_snap_is_zero_outside_climb_and_away_from_walls() {
        let dir = tempfile::tempdir().expect("tempdir");
        let set = atlas_set(dir.path(), [1, 2], [3, 5]);
        let m = manifest();
        // 非 Climb：贴右墙也不动（只管用户报的那一态）。
        let w = world_single(400.0);
        let hi = w.right_wall() - 4.0;
        assert_eq!(
            climb_snap_dx(&intent(State::Idle, hi), Some(&set), &m, &w),
            0.0
        );
        // Climb 但站中央：不贴任何墙。
        assert_eq!(
            climb_snap_dx(&intent(State::Climb, 200.0), Some(&set), &m, &w),
            0.0
        );
        // Climb 贴墙但无图集（锁盘/降级路径）⇒ 0，不许 panic。
        assert_eq!(climb_snap_dx(&intent(State::Climb, hi), None, &m, &w), 0.0);
    }

    #[test]
    fn climb_snap_pushes_the_visible_edge_to_the_wall() {
        let dir = tempfile::tempdir().expect("tempdir");
        // 右留白 {3,5}、左留白 {1,2} ⇒ max 右 5、max 左 2。
        let set = atlas_set(dir.path(), [1, 2], [3, 5]);
        let m = manifest();
        let w = world_single(400.0);
        let hi = w.right_wall() - 4.0;
        let lo = w.left_wall() + 4.0;
        assert_eq!(
            climb_snap_dx(&intent(State::Climb, hi), Some(&set), &m, &w),
            5.0
        );
        assert_eq!(
            climb_snap_dx(&intent(State::Climb, lo), Some(&set), &m, &w),
            -2.0
        );
        // 容差边缘内仍算贴墙；越出 2 px 就不贴。
        assert_eq!(
            climb_snap_dx(&intent(State::Climb, hi - CLAMP_TOL), Some(&set), &m, &w),
            5.0
        );
        assert_eq!(
            climb_snap_dx(
                &intent(State::Climb, hi - CLAMP_TOL - 1.0),
                Some(&set),
                &m,
                &w
            ),
            0.0
        );
    }

    #[test]
    fn climb_snap_is_constant_across_every_climb_frame() {
        let dir = tempfile::tempdir().expect("tempdir");
        let set = atlas_set(dir.path(), [1, 2], [3, 5]);
        let m = manifest();
        let w = world_single(400.0);
        let hi = w.right_wall() - 4.0;
        let dx = climb_snap_dx(&intent(State::Climb, hi), Some(&set), &m, &w);
        // 尺取 max ⇒ 与当前帧选哪行哪列无关（窗口零抖动的数值证人）。
        assert_eq!(dx, 5.0);
        assert_eq!(
            dx,
            climb_snap_dx(&intent(State::Climb, hi + 0.5), Some(&set), &m, &w)
        );
    }

    #[test]
    fn climb_snap_handles_negative_stage_origins() {
        // 第二显示器：舞台 x ∈ [-1280, -640] ⇒ 贴左墙应向左 snap，不许被 abs 距离骗到右。
        let world = World::new(vec![petcore::world::Monitor {
            name: "left".into(),
            rect: Rect {
                pos: Vec2::new(-1280.0, 0.0),
                size: Vec2::new(640.0, 400.0),
            },
            scale: 1.0,
            primary: true,
            panel_bottom: 0.0,
        }])
        .expect("world");
        let dir = tempfile::tempdir().expect("tempdir");
        let set = atlas_set(dir.path(), [1, 2], [3, 5]);
        let m = manifest();
        let lo = world.left_wall() + 4.0;
        assert_eq!(
            climb_snap_dx(&intent(State::Climb, lo), Some(&set), &m, &world),
            -2.0
        );
    }

    #[test]
    fn fully_transparent_climb_cells_snap_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        // 全透 sheet：每格 pad = None ⇒ 无"可见边"可贴，不许凭空平移。
        let webp =
            crate::atlas::encode_lossless_rgba(&vec![0u8; 64 * 16 * 4], 64, 16).expect("encode");
        std::fs::write(dir.path().join("sheet.webp"), webp).expect("write");
        let set = AtlasSet::load(dir.path(), &manifest()).expect("load");
        let m = manifest();
        let w = world_single(400.0);
        let hi = w.right_wall() - 4.0;
        assert_eq!(
            climb_snap_dx(&intent(State::Climb, hi), Some(&set), &m, &w),
            0.0
        );
    }
}

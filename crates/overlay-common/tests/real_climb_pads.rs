//! ㊱ 爬墙贴边的**真产物**证人（DESIGN §6.1.26 ㊱）。
//!
//! 单元测试那族全拿合成图集跑；真机反馈说的是 tiger 的爬墙行悬空 43–61 px（PIL 实测，
//! alpha>0 口径），而产品的尺是 `ALPHA_HIT_THRESHOLD`（alpha>8）。这条把两件事钉在一起：
//! **真实 sheet 字节走真实 `Atlas::pad` 出来必须是正留白**，否则 `climb_snap_dx` 在线上
//! 恒 0 = 修了个寂寞。缺件 = `panic`，口径同 `overlay-wayland/tests/accessory_product.rs`。
//!
//! 本机跑：
//! ```sh
//! cargo test -p overlay-common --test real_climb_pads -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};

use overlay_common::atlas::AtlasSet;
use petcore::assets::Manifest;

fn repo_assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/pets/tiger")
        .canonicalize()
        .expect("缺 assets/pets/tiger = 失败，不是 SKIP（assets/ 是烘焙产物，本机必须有）")
}

#[test]
#[ignore = "读真产物 assets/；显式 --ignored 才跑"]
fn real_tiger_climb_track_has_side_pads_on_every_cell() {
    let dir = repo_assets();
    let json = std::fs::read_to_string(dir.join("pet.json")).expect("读 pet.json");
    let m = Manifest::parse(&json).expect("解析 tiger 清单");
    let set = AtlasSet::load(&dir, &m).expect("装载 tiger 图集");
    let track = m.states.get("climb").expect("tiger 清单有 climb 轨");

    let mut max_left = 0u16;
    let mut max_right = 0u16;
    for &row in &track.rows {
        for col in 0..m.grid.cols {
            let p = set
                .pad(&m, row as u32, col as u32)
                .unwrap_or_else(|| panic!("row{row} col{col} 无留白读数 ⇒ 该格全透明？贴边尺失效"));
            assert!(
                p.left >= 10 && p.right >= 10,
                "row{row} col{col} 留白 {:?} 低于真机悬空下限（PIL 口径 18–76 的一半）",
                p
            );
            println!(
                "tiger row{row} col{col}: leftpad={} rightpad={}（尺 = alpha>{}）",
                p.left,
                p.right,
                overlay_common::atlas::ALPHA_HIT_THRESHOLD
            );
            max_left = max_left.max(p.left);
            max_right = max_right.max(p.right);
        }
    }
    // 用户报的悬空就是"max 侧留白"这个数：右墙贴边窗口要平移 max_right px 才 hug。
    // PIL（alpha>0）在 climb 四行量到两侧 max = 76；产品的尺更严，读数只会更小 ⇒
    // 断一个宽下界，证明窗口真的会被推过去，而不是钉一个会随重烘漂移的精确值。
    assert!(
        max_left >= 40 && max_right >= 40,
        "climb 轨两侧 max 留白 = ({max_left},{max_right})，贴边平移量必须看得见（PIL max 76）"
    );
    println!("climb 轨 max: left={max_left} right={max_right}");
}

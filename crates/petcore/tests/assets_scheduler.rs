//! 帧调度器契约（M2 的 bake.py 必须产出满足这些断言的图集布局）。

use petcore::assets::{Manifest, Scheduler};
use petcore::behavior::{AssetKey, State};
use petcore::geom::Facing;
use petcore::sim::{DT, Sim};

fn manifest() -> &'static Manifest {
    use std::sync::OnceLock;
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(petcore::assets::default_manifest)
}

const TICKS_PER_SEC: u32 = (1.0 / DT) as u32;

/// 统计 `seconds` 秒内真正"变了"的帧数 = 渲染层需要 commit 的次数。
fn committed(s: &mut Scheduler<'_>, state: State, facing: Facing, seconds: u32) -> usize {
    (0..TICKS_PER_SEC * seconds)
        .filter(|_| s.advance(DT, state, facing, None).is_some())
        .count()
}

#[test]
fn first_tick_emits_frame_zero_of_the_state() {
    let mut s = Scheduler::new(manifest(), Facing::East);
    let f = s
        .advance(DT, State::Idle, Facing::East, None)
        .expect("首帧必须有");
    assert_eq!((f.key, f.frame, f.row, f.col), (AssetKey::Idle, 0, 0, 0));
    assert_eq!(f.frame_count, 4);
}

#[test]
fn facing_selects_the_atlas_column() {
    for facing in Facing::ALL {
        let mut s = Scheduler::new(manifest(), facing);
        let f = s
            .advance(DT, State::Walk, facing, None)
            .expect("walk 首帧必须有");
        assert_eq!(
            f.col,
            facing.index() as usize,
            "{facing:?} 应落在第 {} 列",
            facing.index()
        );
        assert_eq!(f.row, 4, "walk 行组从第 4 行开始");
    }
}

#[test]
fn idle_is_capped_to_fps_idle() {
    // 待机轨道本身 8fps，但 [render] fps_idle=5 封顶 ⇒ 10 秒约 50 帧
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(30.0, 5.0);
    let n = committed(&mut s, State::Idle, Facing::East, 10);
    assert!((49..=52).contains(&n), "Idle 10 秒提交 {n} 帧，应约 50 帧");
}

#[test]
fn walk_uses_track_fps_when_under_the_active_cap() {
    // walk 轨道 12fps < fps_active=30 ⇒ 10 秒约 120 帧
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(30.0, 5.0);
    let n = committed(&mut s, State::Walk, Facing::East, 10);
    assert!(
        (119..=122).contains(&n),
        "Walk 10 秒提交 {n} 帧，应约 120 帧"
    );
}

#[test]
fn active_cap_clamps_fast_tracks() {
    // run 轨道 16fps，把 fps_active 压到 8 ⇒ 10 秒约 80 帧
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(8.0, 5.0);
    let n = committed(&mut s, State::Run, Facing::East, 10);
    assert!(
        (79..=82).contains(&n),
        "Run 10 秒提交 {n} 帧，应约 80 帧（cap=8）"
    );
}

#[test]
fn looping_tracks_wrap_around_their_row_group() {
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(30.0, 5.0);
    let seen: Vec<usize> = (0..TICKS_PER_SEC * 4)
        .filter_map(|_| s.advance(DT, State::Walk, Facing::East, None))
        .map(|f| f.frame)
        .collect();
    assert!(seen.iter().all(|f| *f < 8), "帧号越界: {seen:?}");
    assert!(
        seen.windows(2).any(|w| w == [7, 0]),
        "循环动画应能从最后一帧回到第 0 帧: {seen:?}"
    );
}

#[test]
fn one_shot_plays_every_frame_then_returns_to_idle() {
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(30.0, 5.0);
    s.advance(DT, State::Idle, Facing::East, None);
    let react = s
        .advance(DT, State::Idle, Facing::East, Some(AssetKey::React))
        .expect("react 首帧");
    assert_eq!((react.key, react.frame), (AssetKey::React, 0));

    let mut played = vec![react.frame];
    let mut back_to_idle = false;
    for _ in 0..60 {
        if let Some(f) = s.advance(0.05, State::Idle, Facing::East, None) {
            match f.key {
                AssetKey::React => played.push(f.frame),
                AssetKey::Idle => {
                    back_to_idle = true;
                    break;
                }
                k => panic!("不该出现 {k:?}"),
            }
        }
    }
    assert!(
        played.iter().all(|f| *f <= 2),
        "一次性动画只有 3 帧，越界: {played:?}"
    );
    assert!(played.contains(&2), "最后一帧被跳过: {played:?}");
    assert!(back_to_idle, "放完应回到 idle");
}

#[test]
fn facing_change_plays_the_turn_row_group_when_present() {
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(30.0, 5.0);
    s.advance(DT, State::Idle, Facing::East, None);
    let turn = s
        .advance(DT, State::Idle, Facing::South, None)
        .expect("转身帧");
    assert_eq!(turn.key, AssetKey::Turn);
    assert_eq!(
        turn.col,
        Facing::South.index() as usize,
        "转身也用新朝向的列"
    );
}

#[test]
fn sleep_commits_exactly_one_frame_then_freezes() {
    let mut s = Scheduler::new(manifest(), Facing::East);
    s.set_fps_caps(30.0, 5.0);
    assert!(
        s.advance(DT, State::Sleep, Facing::East, None).is_some(),
        "刚入睡要提交一次睡姿帧"
    );
    for _ in 0..TICKS_PER_SEC * 600 {
        assert!(
            s.advance(DT, State::Sleep, Facing::East, None).is_none(),
            "硬约束 5：Sleep 期间不得再产出新帧"
        );
    }
}

/// **批1 的地基判据**：把像素拆成两张存放（`format = 3` + `sheets`），行表 `states.*.rows`
/// 与 `grid.rows` 逐字不动 ⇒ 内核每 tick 交出来的格子必须**与单张时代完全相同**
/// （含"这格没变所以不提交"的 `None`）。这条等式成立，才允许说"行号空间与像素存放解耦"。
///
/// 反向对照 = 把每档行表整体右移一行 ⇒ 序列必须不同。没有这一句，上面的等式可能
/// 只是"两边都算了同一个错数"（本轮已抓到过两次假绿，见 DESIGN §6.1.27）。
#[test]
fn a_split_sheet_yields_the_same_sprite_stream() {
    use petcore::assets::DEFAULT_MANIFEST_JSON;
    use petcore::sim::Sim;
    use petcore::world::World;
    use std::collections::BTreeSet;

    /// 十只本体的行表都是"一格一行、首尾相接"，40 行拆 20+20 是拆分彩排的最小形状。
    fn split(json: &str, half: usize) -> String {
        json.replace("\"format\": 2", "\"format\": 3").replace(
            "\"sheet\": \"sheet.webp\",",
            &format!(
                "\"sheets\": [ {{ \"file\": \"sheet_0.webp\", \"rows\": {half} }}, \
                 {{ \"file\": \"sheet_1.webp\", \"rows\": {half} }} ],"
            ),
        )
    }

    fn stream(m: &Manifest, ticks: u64) -> Vec<Option<petcore::assets::SpriteFrame>> {
        let mut sim = Sim::new(
            World::single("m", 1920.0, 1080.0, 1.0),
            m,
            24,
            petcore::behavior::BehaviorConfig::default(),
        );
        (0..ticks).map(|_| sim.step().1.sprite).collect()
    }

    let ticks = 6_000;
    let single = Manifest::parse(DEFAULT_MANIFEST_JSON).unwrap();
    let split = Manifest::parse(&split(DEFAULT_MANIFEST_JSON, 20)).unwrap();

    // 拆分确实改了归属，没改行号
    assert_eq!(single.locate(25), Some((0, 25)));
    assert_eq!(split.locate(25), Some((1, 5)));
    for key in AssetKey::ALL {
        assert_eq!(
            single.track(key).map(|t| t.rows.clone()),
            split.track(key).map(|t| t.rows.clone()),
            "{key:?} 的行表被拆分改动了"
        );
    }

    let base = stream(&single, ticks);
    let got = stream(&split, ticks);
    assert_eq!(
        base, got,
        "分段存放改变了内核交出来的格子 ⇒ 行号空间没有被真正解耦"
    );

    // 覆盖面：样本必须真的走过第二段的行，否则上面那条等式是空的
    let rows: BTreeSet<usize> = base.iter().flatten().map(|f| f.row).collect();
    assert!(
        rows.iter().any(|&r| r < 20) && rows.iter().any(|&r| r >= 20),
        "{ticks} tick 只走到这些行 {rows:?} ⇒ 样本没跨进第二段，这条对照不作数"
    );
    assert!(
        base.iter().flatten().count() > 100 && base.iter().any(|f| f.is_none()),
        "样本里既要有提交的格子，也要有『没变所以不提交』的 tick，否则等式退化成比空表"
    );

    // 反向对照：行表整体右移一行（仍然合法，因为平铺没动）
    let mut shifted = split.clone();
    for track in shifted.states.values_mut() {
        for row in &mut track.rows {
            *row = (*row + 1) % shifted.grid.rows;
        }
    }
    shifted.validate().expect("右移后的行表本身仍应合法");
    let moved = stream(&shifted, ticks);
    assert_ne!(
        base, moved,
        "行表动了，格子序列却一模一样 ⇒ 这条等式测的是别的东西，不是寻址"
    );
}

/// 批2：舞步叠加 = 一次性，走 `one_shot` 通道，放完交还基底。
fn dance_manifest(rows: usize) -> Manifest {
    let json = format!(
        r#"{{
  "format": 2,
  "slug": "test_dance",
  "sheet": "sheet.webp",
  "grid": {{ "cols": 8, "rows": {rows}, "w": 192, "h": 192 }},
  "states": {{
    "idle":  {{ "rows": [0,1,2,3], "fps": 8, "loop": true }},
    "walk":  {{ "rows": [4,5,6,7,8,9,10,11], "fps": 12, "loop": true }},
    "run":   {{ "rows": [12,13,14,15,16,17,18,19], "fps": 16, "loop": true }},
    "stop":  {{ "rows": [20,21,22], "fps": 12, "loop": false }},
    "jump":  {{ "rows": [23,24,25,26], "fps": 14, "loop": false }},
    "climb": {{ "rows": [27,28,29,30], "fps": 10, "loop": true }},
    "sleep": {{ "rows": [31,32], "fps": 4, "loop": true }},
    "turn":  {{ "rows": [33,34,35,36], "fps": 12, "loop": false }},
    "react": {{ "rows": [37,38,39], "fps": 12, "loop": false }},
    "dance": {{ "rows": [40,41], "fps": 8, "loop": false }}
  }},
  "anchor": {{ "feet": [96, 180] }},
  "facing": "sprite_rows_are_right_facing",
  "input_polygon": "auto_from_alpha"
}}"#
    );
    Manifest::parse(&json).expect("dance manifest must be valid")
}

#[test]
fn dance_plays_over_the_base_and_hands_back() {
    let m = dance_manifest(42);
    assert!(m.has(AssetKey::Dance));
    assert_eq!(m.track(AssetKey::Dance).unwrap().rows, vec![40, 41]);
    assert!(!m.loops(AssetKey::Dance));

    let mut s = Scheduler::new(&m, Facing::East);
    s.set_fps_caps(30.0, 5.0);
    let step = 0.1;
    s.advance(step, State::Idle, Facing::East, None);
    let d0 = s
        .advance(step, State::Idle, Facing::East, Some(AssetKey::Dance))
        .expect("dance frame 0");
    assert_eq!((d0.key, d0.frame, d0.row), (AssetKey::Dance, 0, 40));

    let d1 = s
        .advance(step, State::Idle, Facing::East, None)
        .expect("dance frame 1");
    assert_eq!((d1.key, d1.frame, d1.row), (AssetKey::Dance, 1, 41));

    let back = s
        .advance(step, State::Idle, Facing::East, None)
        .expect("after dance: idle");
    assert_eq!(back.key, AssetKey::Idle, "dance 放完必须交还基底");
}

#[test]
fn a_dance_spanning_two_sheets_streams_correct_cells() {
    let split_json = r#"{
  "format": 3,
  "slug": "test_dance",
  "sheets": [
    { "file": "sheet_0.webp", "rows": 20 },
    { "file": "sheet_1.webp", "rows": 22 }
  ],
  "grid": { "cols": 8, "rows": 42, "w": 192, "h": 192 },
  "states": {
    "idle":  { "rows": [0,1,2,3], "fps": 8, "loop": true },
    "walk":  { "rows": [4,5,6,7,8,9,10,11], "fps": 12, "loop": true },
    "run":   { "rows": [12,13,14,15,16,17,18,19], "fps": 16, "loop": true },
    "stop":  { "rows": [20,21,22], "fps": 12, "loop": false },
    "jump":  { "rows": [23,24,25,26], "fps": 14, "loop": false },
    "climb": { "rows": [27,28,29,30], "fps": 10, "loop": true },
    "sleep": { "rows": [31,32], "fps": 4, "loop": true },
    "turn":  { "rows": [33,34,35,36], "fps": 12, "loop": false },
    "react": { "rows": [37,38,39], "fps": 12, "loop": false },
    "dance": { "rows": [40,41], "fps": 8, "loop": false }
  },
  "anchor": { "feet": [96, 180] },
  "facing": "sprite_rows_are_right_facing",
  "input_polygon": "auto_from_alpha"
}"#
    .to_string();
    let split = Manifest::parse(&split_json).unwrap();

    assert_eq!(split.locate(40), Some((1, 20)));
    assert_eq!(split.locate(41), Some((1, 21)));

    let mut s = Scheduler::new(&split, Facing::East);
    s.set_fps_caps(30.0, 5.0);
    let step = 0.1;
    s.advance(step, State::Idle, Facing::East, None);
    let d0 = s
        .advance(step, State::Idle, Facing::East, Some(AssetKey::Dance))
        .expect("dance frame 0");
    assert_eq!((d0.key, d0.frame, d0.row), (AssetKey::Dance, 0, 40));
    let d1 = s
        .advance(step, State::Idle, Facing::East, None)
        .expect("dance frame 1");
    assert_eq!((d1.key, d1.frame, d1.row), (AssetKey::Dance, 1, 41));
}

#[test]
fn a_pack_without_dance_never_touches_the_overlay() {
    let m = manifest();
    assert!(!m.has(AssetKey::Dance));
    let mut s = Scheduler::new(m, Facing::East);
    s.set_fps_caps(30.0, 5.0);
    for _ in 0..200 {
        if let Some(f) = s.advance(DT, State::Idle, Facing::East, Some(AssetKey::Dance)) {
            assert_ne!(f.key, AssetKey::Dance, "无 dance 行的包不该产出 Dance 帧");
        }
    }
}

/// ⑳ 裁决（用户判词「我给的舞蹈动作都是正面的」）：dance 叠层的列钉正面 col2，
/// 底盘朝向不参与；放完交还基底后，底盘列立刻回到原朝向。
#[test]
fn dance_plays_in_the_front_column_regardless_of_the_body_facing() {
    let m = dance_manifest(42);
    let front = Facing::South.index() as usize;
    for facing in [Facing::East, Facing::West] {
        let mut s = Scheduler::new(&m, facing);
        s.set_fps_caps(30.0, 5.0);
        let base = s
            .advance(0.05, State::Walk, facing, None)
            .expect("底盘 walk 首帧");
        assert_eq!(
            base.col,
            facing.index() as usize,
            "底盘列不许被 ⑳ 改动（facing {facing:?}）"
        );
        let d0 = s
            .advance(0.05, State::Walk, facing, Some(AssetKey::Dance))
            .expect("dance 首帧");
        assert_eq!((d0.key, d0.row, d0.col), (AssetKey::Dance, 40, front));
        // 8fps ⇒ 0.05 s 一格仍不到帧界，属正常（同帧不重发）
        assert!(
            s.advance(0.05, State::Walk, facing, None).is_none(),
            "叠层钟未到帧界不许重发同帧"
        );
        let d1 = s
            .advance(0.05, State::Walk, facing, None)
            .expect("dance 次帧");
        assert_eq!((d1.key, d1.row, d1.col), (AssetKey::Dance, 41, front));
        assert!(
            s.advance(0.05, State::Walk, facing, None).is_none(),
            "帧 1 的第二拍同样不到界"
        );
        let back = s
            .advance(0.05, State::Walk, facing, None)
            .expect("放完交还基底");
        assert_eq!(back.key, AssetKey::Walk, "无舞时底盘流不许断档");
        assert_eq!(
            back.col,
            facing.index() as usize,
            "舞毕列必须回到底盘朝向（不改写朝向，只在叠层窗口里锁列）"
        );
    }
}

/// ⑳ 护舞：舞在放时，turn（朝向变化自动插入）与 react（双击）都不许顶掉叠层；
/// 唯一的换舞方式 = 再点一次 dance = 从第 0 帧重播。
#[test]
fn nothing_cuts_a_playing_dance() {
    let m = dance_manifest(42);
    let mut s = Scheduler::new(&m, Facing::East);
    s.set_fps_caps(30.0, 5.0);
    s.advance(0.05, State::Idle, Facing::East, None);
    let d = s
        .advance(0.05, State::Idle, Facing::East, Some(AssetKey::Dance))
        .expect("dance 装上");
    assert_eq!((d.key, d.frame), (AssetKey::Dance, 0));
    assert!(s.dance_active(), "叠层窗口内 dance_active 必须为真");

    // 朝向翻（旧行为 = turn 顶舞）：0.05 s 未到帧界同帧不重发，但叠层键必须还是舞
    let mid = s.advance(0.05, State::Walk, Facing::West, None);
    assert!(
        mid.is_none() || mid.unwrap().key == AssetKey::Dance,
        "朝向翻的那一格不许冒出 turn 帧: {mid:?}"
    );
    assert!(s.dance_active(), "turn 不许顶舞");
    let d = s
        .advance(0.05, State::Walk, Facing::West, None)
        .expect("舞帧 1");
    assert_eq!(
        (d.key, d.frame, d.col),
        (AssetKey::Dance, 1, Facing::South.index() as usize),
        "帧界到时必须还是舞帧 1（正面列）"
    );
    // react（双击）顶舞：若顶了，这一格会交回 React 帧 0；挡下则同帧无变化
    let d = s.advance(0.05, State::Walk, Facing::West, Some(AssetKey::React));
    assert!(
        d.is_none() || d.unwrap().key == AssetKey::Dance,
        "react 不许顶舞: {d:?}"
    );
    // 舞按自己的两帧日程放完交还基底 = react 没有劫持叠层的实证
    let back = s
        .advance(0.05, State::Walk, Facing::West, None)
        .expect("舞窗 0.25 s 到点交还基底");
    assert_eq!(back.key, AssetKey::Walk, "交还的是底盘流，不是 React 残影");
    // 二次 dance = 重播（第 0 帧重来），这是唯一合法的叠层替换
    let d = s
        .advance(0.05, State::Walk, Facing::West, Some(AssetKey::Dance))
        .expect("重播帧 0");
    assert_eq!(
        (d.key, d.frame, d.row),
        (AssetKey::Dance, 0, 40),
        "二次 dance 必须从第 0 帧重播"
    );
}

/// ⑳ 定身（用户拍板「完全定住」）：舞在放的整窗内位置逐 tick 恒定、速度为零；
/// 叠层交还基底自动放锁，行走从定格位置继续。时长事实只来自清单（0.25 s = 2 帧 @8fps）。
#[test]
fn a_playing_dance_pins_the_body_until_the_overlay_hands_back() {
    use petcore::behavior::{BehaviorConfig, Command};
    use petcore::world::World;

    let m = dance_manifest(42);
    let mut sim = Sim::new(
        World::single("m", 1920.0, 1080.0, 1.0),
        &m,
        24,
        BehaviorConfig::default(),
    );
    sim.run(120); // 落定
    let x = sim.body.pos.x;
    sim.send(Command::WalkTo { x: x + 300.0 });
    sim.run(10); // 走进"边跳边走"的病发形状

    sim.send(Command::OneShot(AssetKey::Dance));
    let (_, intent) = sim.step();
    assert!(
        intent.sprite.is_some_and(|f| f.key == AssetKey::Dance),
        "OneShot 那一 tick 就该出舞帧 0"
    );
    assert!(
        sim.machine.dance_lock(),
        "叠层装上的那一 tick 锁必须扣上（快照 = 此刻位置）"
    );
    let pinned = sim.body.pos;
    // 舞窗 = 2 帧 @8fps = 0.25 s = 15 tick；第 1 格已跳过，第 2…14 格必须在窗内纹丝不动
    for i in 2..15 {
        let (_, intent) = sim.step();
        assert_eq!(
            sim.body.pos, pinned,
            "舞帧第 {i} 格位置动了 ⇒ ⑳ 定身失效（这是用户点名的病）"
        );
        assert_eq!(
            (sim.body.vel.x, sim.body.vel.y),
            (0.0, 0.0),
            "定住期间速度必须为零"
        );
        assert!(
            intent.sprite.is_none() || intent.sprite.is_some_and(|f| f.key == AssetKey::Dance),
            "定身窗口内呈现的不许是别的键: {:?}",
            intent.sprite.map(|f| f.key)
        );
        assert!(
            sim.machine.dance_lock(),
            "第 {i} 格仍在舞窗内，锁不许提前松"
        );
    }
    let (_, intent) = sim.step();
    assert!(
        !sim.machine.dance_lock(),
        "0.25 s 舞窗（2 帧 @8fps）放完，锁必须自动交还"
    );
    assert_eq!(
        intent.sprite.map(|f| f.key),
        Some(AssetKey::Walk),
        "交还基底 = 底盘流从定格位置继续"
    );
    assert_eq!(sim.body.pos, pinned, "交还那一格仍在锁支路里，位置不该跳");
    sim.run(30);
    assert_ne!(
        sim.body.pos, pinned,
        "放锁后行走应从定格位置恢复（target 还在，300 px 一趟没走完）"
    );
}

/// ⑳ 抓手放锁：跳舞中被 DragStart = 位置控制权交还给手（用户判词形状 = "能抓"），
/// 但叠层照旧是舞（不夺舞）。
#[test]
fn grabbing_the_dancer_releases_the_lock_but_not_the_dance() {
    use petcore::behavior::{BehaviorConfig, Command};
    use petcore::world::World;

    let m = dance_manifest(42);
    let mut sim = Sim::new(
        World::single("m", 1920.0, 1080.0, 1.0),
        &m,
        24,
        BehaviorConfig::default(),
    );
    sim.run(120);
    sim.send(Command::OneShot(AssetKey::Dance));
    let (_, intent) = sim.step();
    assert!(intent.sprite.is_some_and(|f| f.key == AssetKey::Dance));
    assert!(sim.machine.dance_lock());
    sim.send(Command::DragStart);
    sim.step();
    assert!(
        !sim.machine.dance_lock(),
        "DragStart 必须放锁 —— 不许和用户的手抢位置"
    );
    let p0 = sim.body.pos;
    sim.send(Command::DragMove {
        to: petcore::geom::Vec2 {
            x: p0.x + 80.0,
            y: p0.y,
        },
    });
    let mut moved = false;
    let mut saw_dance_frame = false;
    for _ in 0..10 {
        let (_, intent) = sim.step();
        if let Some(f) = intent.sprite {
            assert_eq!(
                f.key,
                AssetKey::Dance,
                "放了锁，不许顺手夺舞（拖拽中呈现的必须是舞格）"
            );
            saw_dance_frame = true;
        }
        if sim.body.pos.x > p0.x + 1.0 {
            moved = true;
        }
    }
    assert!(
        moved,
        "放锁后拖拽要真的能把跳舞的宠物搬走（当前位置 {:?}）",
        sim.body.pos
    );
    assert!(
        saw_dance_frame,
        "拖拽的 10 拍里舞窗（0.25 s）还没到帧界 = 仪器问题，不是护舞判据"
    );
}

/// ⑳×㉒ 交互：跳舞中被快甩松手 = 舞照叠、人不钉、重力照收。
/// 判词形状 =「甩跳舞的宠物：抛物线落回，落地后回正常生活」。
#[test]
fn flinging_a_dancing_pet_falls_under_gravity() {
    use petcore::behavior::{BehaviorConfig, Command, State, Trigger};
    use petcore::geom::Vec2;
    use petcore::world::World;

    let m = dance_manifest(42);
    let mut sim = Sim::new(
        World::single("m", 1920.0, 1080.0, 1.0),
        &m,
        24,
        BehaviorConfig::default(),
    );
    sim.run(120);
    sim.send(Command::OneShot(AssetKey::Dance));
    sim.step();
    assert!(sim.machine.dance_lock());
    sim.send(Command::DragStart);
    sim.step();
    assert!(!sim.machine.dance_lock(), "前置：DragStart 已放锁");

    // 向舞台中心、斜上 20px/tick 连甩 4 格（屏幕坐标 y 向下 ⇒ -y = 往上甩）。
    let sgn = (960.0 - sim.body.pos.x).signum();
    for _ in 0..4 {
        let q = sim.body.pos;
        sim.send(Command::DragMove {
            to: Vec2 {
                x: q.x + sgn * 40.0,
                y: q.y - 20.0,
            },
        });
        sim.step();
    }
    assert!(
        sim.body.vel.length() >= 1000.0,
        "甩速该破 fling 阈值，否则抛支没被触达: vel={:?}",
        sim.body.vel
    );
    sim.send(Command::DragEnd);
    let (trans, _intent) = sim.step();
    assert!(
        trans.iter().any(|t| t.from == State::Dragged
            && t.to == State::Fall
            && t.trigger == Trigger::PointerUp),
        "甩放必须走 (Dragged,Fall,PointerUp)，实际 {trans:?}"
    );
    assert!(!sim.machine.pinned(), "舞中快甩不许钉");
    assert!(
        sim.body.vel.x.signum() == sgn && sim.body.vel.x != 0.0,
        "抛速要带进 Fall: vel={:?}",
        sim.body.vel
    );
    // 放锁不夺舞：落回前的舞窗剩余拍里，scheduler 发出的任何格都必须是舞格
    // （8fps = 每 7.5 tick 到一次帧界，窗内至少发一格）。
    let mut saw_air_dance = false;
    for _ in 0..6 {
        let (_, intent) = sim.step();
        if let Some(f) = intent.sprite {
            assert_eq!(
                f.key,
                AssetKey::Dance,
                "舞窗未断，空中发格只许是舞格（放锁不夺舞）"
            );
            assert!(!sim.body.grounded_at(), "发舞格这格应仍在空中");
            saw_air_dance = true;
        }
    }
    assert!(saw_air_dance, "6 tick 没到帧界 = 仪器问题，不是护舞判据");
    // 落回地面、回正常生活（Land→Idle 链），全程没有钉旗。
    let mut landed = false;
    for _ in 0..600 {
        let (trans, _) = sim.step();
        if trans.iter().any(|t| {
            t.from == State::Fall && t.to == State::Land && t.trigger == Trigger::TouchedDown
        }) {
            landed = true;
            break;
        }
    }
    assert!(landed, "600 tick 没看到 (Fall,Land,TouchedDown)");
    assert!(!sim.machine.pinned(), "落地后也不许留钉");
}

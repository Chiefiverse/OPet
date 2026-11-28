//! 音效映射与触发决策（PAID-EDITION §3.5-d/b）。
//!
//! 本模块**不链 `rodio`**——它是纯数据 + 纯函数：给定一份 `sounds.json`、本轮 `Vec<Transition>`
//! 和前后两格 `SpriteFrame`，返回"该播哪些裸名文件"。各平台客户端拿到文件名列表后自行解码/播放。
//!
//! 落点纪律 = `overlay-common` 的立身之本：三平台共用、零平台绑定（D12/D13/D8）。
//! 实际播放 = `overlay-wayland/src/audio.rs` 和 `overlay-win32/src/app.rs` 里 `rodio` 那一层。

use std::collections::HashMap;
use std::path::Path;

use petcore::assets::SpriteFrame;
use petcore::behavior::{State, Transition};
use serde::Deserialize;

/// 一份 `sounds.json` 的解析结果。
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundMap {
    /// 键 = `State` 变体名（"Jump"/"Land"/"Sleep"…），值 = 裸文件名（"sfx_jump.ogg"）。
    /// 进入该状态时触发一次。
    #[serde(default)]
    pub transitions: HashMap<String, String>,
    /// 键 = `AssetKey::as_str()`（"dance"/"react"…），值 = 按帧号排的拍点列表。
    /// 触发窗口见 [`sounds_for_tick`] 第②段：帧前进落在 `(prev, cur]`、叠层装上与循环回卷
    /// 落在 `[0, cur]`。
    #[serde(default)]
    pub beats: HashMap<String, Vec<BeatEntry>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeatEntry {
    /// 目标帧号（0-based，对应 SpriteFrame.frame）
    pub frame: usize,
    /// 裸文件名
    pub sound: String,
}

impl SoundMap {
    /// 从资产目录读 `sounds.json`。文件不存在 = `None`（静默无音，不是错误）。
    /// 读到了但解析失败 = `None` + 调用方应打一行 stderr（与 polygon.json 同族处理）。
    pub fn load(dir: &Path) -> Option<Self> {
        let path = dir.join("sounds.json");
        let text = std::fs::read_to_string(&path).ok()?;
        match serde_json::from_str::<Self>(&text) {
            Ok(map) => {
                if let Err(bad) = validate_bare_names(&map) {
                    eprintln!("audio: sounds.json 引用了非法文件名 {bad:?} ⇒ 整份忽略");
                    return None;
                }
                Some(map)
            }
            Err(e) => {
                eprintln!("audio: 读 sounds.json 失败（{e}）⇒ 无音效");
                None
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.transitions.is_empty() && self.beats.is_empty()
    }
}

/// 所有引用的文件名必须是裸名（无 `/`、无 `..`、不以 `.` 开头），与 `Manifest::validate`
/// 对 `sheets[].file` 的 `is_bare_name` 闸同一条规则。
fn validate_bare_names(map: &SoundMap) -> Result<(), Vec<String>> {
    let mut bad = Vec::new();
    for v in map.transitions.values() {
        if !is_bare_name(v) {
            bad.push(v.clone());
        }
    }
    for entries in map.beats.values() {
        for e in entries {
            if !is_bare_name(&e.sound) {
                bad.push(e.sound.clone());
            }
        }
    }
    if bad.is_empty() { Ok(()) } else { Err(bad) }
}

fn is_bare_name(s: &str) -> bool {
    !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.starts_with('.') && s != ".."
}

/// 给定本轮的 transitions、前后 sprite 格，返回该播的裸文件名列表（去重前）。
///
/// 调用方（各平台客户端的 tick loop）拿到非空结果后逐个 `dir.join(name)` → 解码 → 入混音器。
/// 文件不存在（打包时遗漏）在客户端播放层静默跳过，不 panic。
pub fn sounds_for_tick<'a>(
    map: &'a SoundMap,
    transitions: &[Transition],
    sprite: Option<&SpriteFrame>,
    prev_sprite: Option<&SpriteFrame>,
) -> Vec<&'a str> {
    let mut out = Vec::new();

    // ① 状态进入触发
    for t in transitions {
        let state_name = state_to_key(&t.to);
        if let Some(name) = map.transitions.get(&state_name) {
            out.push(name.as_str());
        }
    }

    // ② 拍点触发。三个窗口，同一把尺（下界 `lower`）：
    //    - 同键帧前进：`(prev.frame, cur.frame]`（既有口径）；
    //    - 叠层装上（key 变了）：只查 **cur.key** 的、`frame ≤ cur.frame` 的拍点——正常落在
    //      frame 0。旧动画的拍点不许跨界（换上新舞不该播旧舞的鼓点）；
    //    - 循环回卷（同键、帧号倒退，如 idle 4 帧 3→0）：同样 `[0, cur.frame]`——否则
    //      循环动画的 frame-0 拍点永远是哑的（与"叠层装上"同族的 bug 形状，一并修）。
    //    `prev_sprite == None`（冷启首帧）⇒ 不播：出生即出声是噪声不是节拍。
    if let (Some(cur), Some(prev)) = (sprite, prev_sprite) {
        let retargeted = cur.key != prev.key || cur.frame < prev.frame;
        let lower = if retargeted { 0 } else { prev.frame + 1 };
        if cur.frame >= lower {
            if let Some(entries) = map.beats.get(cur.key.as_str()) {
                for e in entries {
                    if e.frame >= lower && e.frame <= cur.frame {
                        out.push(e.sound.as_str());
                    }
                }
            }
        }
    }

    out
}

/// 更新「上一格 sprite」台账：**只在新帧来时覆写**。
///
/// `scheduler.advance()` 只在帧号变化的 tick 返回 `Some`，中间返回 `None` = "本 tick 没有新帧"，
/// **不是** "没有帧"。拿 `intent.sprite` 直接赋值会把台账打成 `None` ⇒ 叠层装上那一格被
/// [`sounds_for_tick`] 误判成冷启首帧（"出生即出声是噪声"那条闸反过来吃掉了真拍点）：60 Hz tick
/// 对 12 fps 舞行，六个 tick 里五个发 `None`，装上恰好落进哑区的概率是 5/6。
/// 真机 2026-11-28 第一轮踩实：只有第一次跳舞响，之后都不响。
pub fn note_frame(ledger: &mut Option<SpriteFrame>, cur: Option<&SpriteFrame>) {
    if let Some(c) = cur {
        *ledger = Some(*c);
    }
}

/// `State` → `sounds.json` 里 transitions 段的键名。用 Debug 格式的前缀（变体名 = PascalCase），
/// 与 `State::ALL` 逐一对应。
fn state_to_key(s: &State) -> String {
    format!("{s:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_map_roundtrips_and_names_keys() {
        let json = r#"{
            "transitions": {"Jump": "sfx_jump.ogg", "Land": "sfx_land.ogg"},
            "beats": {"dance": [{"frame": 0, "sound": "beat1.ogg"}, {"frame": 1, "sound": "beat2.ogg"}]}
        }"#;
        let map: SoundMap = serde_json::from_str(json).unwrap();
        assert_eq!(map.transitions.len(), 2);
        assert_eq!(map.transitions["Jump"], "sfx_jump.ogg");
        assert_eq!(map.beats["dance"].len(), 2);
        assert_eq!(map.beats["dance"][1].frame, 1);
        assert!(!map.is_empty());
    }

    #[test]
    fn a_missing_sounds_json_is_absence_not_a_crash() {
        let dir = Path::new("/nonexistent-path-for-testing-xyz");
        assert!(SoundMap::load(dir).is_none());
    }

    #[test]
    fn transitions_map_to_named_sounds() {
        let mut map = SoundMap::default();
        map.transitions.insert("Jump".into(), "sfx_jump.ogg".into());
        map.transitions
            .insert("Sleep".into(), "sfx_yawn.ogg".into());

        let transitions = vec![Transition {
            from: State::Idle,
            to: State::Jump,
            trigger: petcore::behavior::Trigger::Command,
            tick: 100,
        }];
        let got = sounds_for_tick(&map, &transitions, None, None);
        assert_eq!(got, vec!["sfx_jump.ogg"]);
    }

    #[test]
    fn beats_fire_only_on_the_frame_they_name() {
        let mut map = SoundMap::default();
        map.beats.insert(
            "dance".into(),
            vec![
                BeatEntry {
                    frame: 1,
                    sound: "beat_a.ogg".into(),
                },
                BeatEntry {
                    frame: 3,
                    sound: "beat_b.ogg".into(),
                },
            ],
        );

        use petcore::behavior::AssetKey;
        let prev = SpriteFrame {
            key: AssetKey::Dance,
            frame: 0,
            frame_count: 4,
            row: 40,
            col: 0,
        };
        // 前进到 frame 1 → 触发 beat_a
        let cur1 = SpriteFrame { frame: 1, ..prev };
        let got = sounds_for_tick(&map, &[], Some(&cur1), Some(&prev));
        assert_eq!(got, vec!["beat_a.ogg"]);

        // 前进到 frame 2 → 不触发（没 beat 在 2）
        let cur2 = SpriteFrame { frame: 2, ..prev };
        let got = sounds_for_tick(&map, &[], Some(&cur2), Some(&cur1));
        assert!(got.is_empty());

        // 跳帧 2→3 → 触发 beat_b
        let cur3 = SpriteFrame { frame: 3, ..prev };
        let got = sounds_for_tick(&map, &[], Some(&cur3), Some(&cur2));
        assert_eq!(got, vec!["beat_b.ogg"]);
    }

    #[test]
    fn an_animation_without_beats_emits_no_sounds() {
        let mut map = SoundMap::default();
        map.beats.insert(
            "dance".into(),
            vec![BeatEntry {
                frame: 1,
                sound: "beat.ogg".into(),
            }],
        );
        use petcore::behavior::AssetKey;
        let prev = SpriteFrame {
            key: AssetKey::Walk,
            frame: 0,
            frame_count: 4,
            row: 10,
            col: 0,
        };
        let cur = SpriteFrame {
            key: AssetKey::Walk,
            frame: 1,
            ..prev
        };
        let got = sounds_for_tick(&map, &[], Some(&cur), Some(&prev));
        assert!(got.is_empty(), "Walk 不在 beats 表里，不该出声：{got:?}");
    }

    /// 本批主修：叠层装上的那一 tick key 变了 ⇒ 旧判据 `cur.key==prev.key && frame 递增`
    /// 把它整个吃掉，dance 的 frame-0 拍点永远哑。
    #[test]
    fn a_frame_zero_beat_fires_when_the_overlay_is_installed() {
        let mut map = SoundMap::default();
        map.beats.insert(
            "dance".into(),
            vec![
                BeatEntry {
                    frame: 0,
                    sound: "beat1.ogg".into(),
                },
                BeatEntry {
                    frame: 3,
                    sound: "beat2.ogg".into(),
                },
            ],
        );
        use petcore::behavior::AssetKey;
        let prev = SpriteFrame {
            key: AssetKey::Walk,
            frame: 2,
            frame_count: 4,
            row: 10,
            col: 0,
        };
        let cur = SpriteFrame {
            key: AssetKey::Dance,
            frame: 0,
            frame_count: 6,
            row: 40,
            col: 0,
        };
        let got = sounds_for_tick(&map, &[], Some(&cur), Some(&prev));
        assert_eq!(got, vec!["beat1.ogg"]);
    }

    #[test]
    fn a_key_change_does_not_play_the_old_animations_beats() {
        let mut map = SoundMap::default();
        for key in ["walk", "dance"] {
            map.beats.insert(
                key.into(),
                vec![BeatEntry {
                    frame: 0,
                    sound: format!("beat_{key}.ogg"),
                }],
            );
        }
        use petcore::behavior::AssetKey;
        let prev = SpriteFrame {
            key: AssetKey::Walk,
            frame: 0,
            frame_count: 4,
            row: 10,
            col: 0,
        };
        let cur = SpriteFrame {
            key: AssetKey::Dance,
            frame: 0,
            frame_count: 6,
            row: 40,
            col: 0,
        };
        let got = sounds_for_tick(&map, &[], Some(&cur), Some(&prev));
        assert_eq!(got, vec!["beat_dance.ogg"], "换上新动画只许播新动画的拍点");
    }

    #[test]
    fn a_cold_first_frame_emits_no_beats() {
        let mut map = SoundMap::default();
        map.beats.insert(
            "idle".into(),
            vec![BeatEntry {
                frame: 0,
                sound: "beat.ogg".into(),
            }],
        );
        use petcore::behavior::AssetKey;
        let cur = SpriteFrame {
            key: AssetKey::Idle,
            frame: 0,
            frame_count: 4,
            row: 0,
            col: 0,
        };
        let got = sounds_for_tick(&map, &[], Some(&cur), None);
        assert!(got.is_empty(), "冷启首帧不许出声：{got:?}");
    }

    /// 同族第二个哑点：循环动画回卷（4 帧 3→0）时旧判据看的是"帧递增"⇒ frame-0 拍点永哑。
    #[test]
    fn a_looping_wrap_replays_the_frame_zero_beat() {
        let mut map = SoundMap::default();
        map.beats.insert(
            "walk".into(),
            vec![
                BeatEntry {
                    frame: 0,
                    sound: "downbeat.ogg".into(),
                },
                BeatEntry {
                    frame: 2,
                    sound: "off.ogg".into(),
                },
            ],
        );
        use petcore::behavior::AssetKey;
        let prev = SpriteFrame {
            key: AssetKey::Walk,
            frame: 3,
            frame_count: 4,
            row: 10,
            col: 0,
        };
        let cur = SpriteFrame { frame: 0, ..prev };
        let got = sounds_for_tick(&map, &[], Some(&cur), Some(&prev));
        assert_eq!(
            got,
            vec!["downbeat.ogg"],
            "回卷只落在 [0, cur]，frame-2 不该补播"
        );
    }

    /// 真机 2026-11-28 判词 ③ 红的形状（"之后再点跳舞都不响"）：scheduler 只在帧变化 tick 发
    /// `Some`，中间连发 `None`。台账若是裸赋值就被打空 ⇒ 装上那一格误判冷启 ⇒ frame-0 拍点哑、
    /// 叠层内的后续拍点同样哑。`note_frame` 的"只在新帧来时覆写"就是这一族的缝。
    #[test]
    fn sparse_ticks_do_not_silence_the_overlay_beats() {
        let mut map = SoundMap::default();
        map.beats.insert(
            "dance".into(),
            vec![
                BeatEntry {
                    frame: 0,
                    sound: "beat1.ogg".into(),
                },
                BeatEntry {
                    frame: 3,
                    sound: "beat2.ogg".into(),
                },
            ],
        );
        use petcore::behavior::AssetKey;
        let walk2 = SpriteFrame {
            key: AssetKey::Walk,
            frame: 2,
            frame_count: 4,
            row: 10,
            col: 0,
        };
        let mut ledger = Some(walk2);
        // 舞装上前连吃 4 个无新帧 tick（60 Hz tick vs 12 fps 舞行的真实形状）
        for _ in 0..4 {
            note_frame(&mut ledger, None);
        }
        assert_eq!(ledger, Some(walk2), "None tick 不许把台账打空");
        let dance0 = SpriteFrame {
            key: AssetKey::Dance,
            frame: 0,
            frame_count: 6,
            row: 40,
            col: 0,
        };
        let got = sounds_for_tick(&map, &[], Some(&dance0), ledger.as_ref());
        assert_eq!(
            got,
            vec!["beat1.ogg"],
            "稀疏 tick 之后装上的那一格仍须响 frame-0 拍点"
        );
        note_frame(&mut ledger, Some(&dance0));
        for _ in 0..4 {
            note_frame(&mut ledger, None);
        }
        let dance3 = SpriteFrame { frame: 3, ..dance0 };
        let got = sounds_for_tick(&map, &[], Some(&dance3), ledger.as_ref());
        assert_eq!(got, vec!["beat2.ogg"], "frame-3 的拍点不被中间的 None 吃掉");
        // 放完交还基底，第二次装上照响（判词 ③ 的原话形状）
        let walk3 = SpriteFrame {
            key: AssetKey::Walk,
            frame: 3,
            ..walk2
        };
        note_frame(&mut ledger, Some(&walk3));
        note_frame(&mut ledger, None);
        let got = sounds_for_tick(&map, &[], Some(&dance0), ledger.as_ref());
        assert_eq!(got, vec!["beat1.ogg"], "第二次装上同样须响 frame-0 拍点");
    }
}

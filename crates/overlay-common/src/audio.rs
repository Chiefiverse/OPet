//! 音效映射与触发决策（PAID-EDITION §3.5-d/b）。
//!
//! 本模块**不链 `rodio`**——它是纯数据 + 纯函数：给定一份 `sounds.json`、本轮 `Vec<Transition>`
//! 和前后两格 `SpriteFrame`，返回"该播哪些裸名文件"。各平台客户端拿到文件名列表后自行解码/播放。
//!
//! 落点纪律 = `overlay-common` 的立身之本：三平台共用、零平台绑定（D12/D13/D8）。
//! 实际播放 = `overlay-wayland/src/audio.rs` 与 `overlay-win32/src/audio.rs`（各持 `rodio`
//! 或子进程那一层）。**出声档位也共用这一份**（㉚ 起：`Witness` / `AudioTally` / `PingReport`
//! 都是纯数与措辞，两家各写一遍 = 两张脸必然漂）。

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

/// 同一类事件的**出声档位**：前 `FIRST_WINDOWS` 次逐次点名，此后只在累计数进到
/// `FIRST_WINDOWS` 的整数倍时报一行。**两家客户端共用这一份实现**（㉚ 起从 win32 上提）：
/// 两张脸必然漂（一边改了窗口、一边没改 ⇒ 同一轮真机两家的可归因度不同），而这条存在的
/// 理由就是"可归因"。
///
/// 为什么必须限流而不是全打：一次舞蹈 84 帧里坏文件每帧来一遍 ⇒ 全打 = 刷屏（没人读），
/// 全吞 = 2026-12-02「四闸全绿而听不见」的原病。
pub struct Witness {
    seen: u32,
    first_windows: u32,
}

impl Witness {
    pub fn new(first_windows: u32) -> Self {
        Self {
            seen: 0,
            first_windows: first_windows.max(1),
        }
    }

    /// 记下一次事件，返回 `(该不该出声, 累计第几次)`。
    pub fn bump(&mut self) -> (bool, u32) {
        self.seen += 1;
        if self.seen <= self.first_windows {
            (true, self.seen)
        } else {
            (self.seen % self.first_windows == 0, self.seen)
        }
    }

    pub fn seen(&self) -> u32 {
        self.seen
    }
}

/// 一条音频面的**收工账**：每一格都要落在某一档里，且各档**互不重叠、加起来闭合**。
///
/// 这条存在的理由 = 2026-12-02 真机那句「舞蹈声音没播放出来」而四道闸全静默 ——
/// 无声有好几种成因，只有"投出去"这件事被数过，才分得开"没决策 / 被音量吃 / 尺子没点名 /
/// 文件不在 / 交不出去 / 交了没听见"。两家同形：`file_fail` 与 `submit_fail` 的**宾语**
/// 按平台不同（win32 = 开文件 / 解码；wayland = 文件在不在 / 播放器进程起不起来），
/// 档位名与措辞是同一份。
///
/// ⚠️ 单位必须一致，否则数不平：**`taps` 数"次调用"，其余四档数"个文件"** —— 所以
/// `taps` 单列（不进 `decisions` 的加法），一次调用可以点 0 个、1 个或几个文件。
/// 两式恒等（由 `balances()` 与测例钉着）：
/// `taps = swallowed_volume0 + nothing_named + 有投递的调用数`（最后一项**不单列**，
/// 它 = "至少投过一个文件的 taps 数"，本账不数它，数的是文件），
/// `decisions = played + file_fail + submit_fail`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioTally {
    /// `play_for_tick` 被叫且输入非空（`transitions` 与 `sprite` 至少有一样）= 有东西可决策。
    pub taps: u64,
    /// 其中**共用层的尺子真点了名**的文件数（= 下面三档之和）。
    pub decisions: u64,
    /// 真投出去的文件数（win32 = `mixer().add()`；wayland = `spawn()` 成功）。
    pub played: u64,
    /// **被下游取走的样本数**（㉛）。单位与前几档不同（样本不是文件），所以它**不进**
    /// 上面那两式恒等，单列在最后。三档读法：
    /// · `Some(n>0)` = 混音器/播放器真的在拉这条流；
    /// · `Some(0)` 而 `played>0` = **投了但没人取**（2026-12-04 那枚 rodio `Take{0}` 病的形状）；
    /// · `None` = 这一家结构上数不到（wayland 交给子进程，样本由 `paplay` 自己拉走）。
    /// 「数不到」必须与「读到 0」长成两个样子，否则收工行自己就是第二个静默闸。
    pub pulled: Option<u64>,
    /// 因音量为 0 被吞掉的调用（静默是**行为**，这一档给它名字）。
    pub swallowed_volume0: u64,
    /// 输入非空、但尺子返回空集（这一格没配音效 = 现物的常态，也必须有名 ——
    /// 没这一档，`taps` 与 `played` 之间就有一段没人认领的差额）。
    pub nothing_named: u64,
    /// 文件层失败（开不了 / 不存在）。
    pub file_fail: u64,
    /// 交接层失败（解码不了 / 播放器进程起不来）。
    pub submit_fail: u64,
}

impl AudioTally {
    /// 收工报表那一行的**唯一措辞出口**（`summary.rs` 与两家 `report()` 都从这里拿；
    /// 别处再手写一遍 = 两个事实源，同一族：`Verdict::gate_name()`）。
    /// 顺序 = 账的流向：进（taps）→ 决策（decisions）→ 出（played）→ 被取走（pulled）→
    /// 三档吞掉的原因。`pulled=?` 那一格是"这一家结构上数不到"，不是"数到 0"。
    pub fn line(&self) -> String {
        let pulled = match self.pulled {
            Some(n) => n.to_string(),
            None => "?".to_string(),
        };
        format!(
            "taps={} decisions={} played={} pulled={} volume0={} unnamed={} file_fail={} submit_fail={}",
            self.taps,
            self.decisions,
            self.played,
            pulled,
            self.swallowed_volume0,
            self.nothing_named,
            self.file_fail,
            self.submit_fail
        )
    }

    /// 账平不平 = 仪器自己会不会撒谎。对不上 ⇒ 有一格无声的原因没被数到
    /// （不是"阈值太严"，是真有一条支路没记账）⇒ 真机轮第一件要看这个。
    pub fn balances(&self) -> bool {
        self.decisions == self.played + self.file_fail + self.submit_fail
    }

    /// 「一条都没投出去」= 无声的几种成因合起来的样子（人读的那一句，不是判据）。
    pub fn speaks(&self) -> bool {
        self.played > 0
    }

    /// **「投了，但一个样本都没被取走」** = ㉛ 那枚病的名字。
    ///
    /// 为什么要有这一格：2026-12-02 与 12-04 两轮真机都是「四闸全绿、`played` 非零、屏上就是
    /// 没声」——因为在 `submit()` 与"出声"之间还有一整段（谁把样本从源里拉走）从来没人数过。
    /// `pulled` 把那一段变成读数，`submitted_but_unconsumed()` 给它一个名字。
    /// `None`（数不到那一臂）**一律判 false**：数不到不是"确认没被取走"，不许伪装成病名。
    pub fn submitted_but_unconsumed(&self) -> bool {
        self.played > 0 && self.pulled == Some(0)
    }
}

/// 收工报表里 `audio:` 那一行的**唯一措辞出口**（两家共用，㉚）。
///
/// `via` = 这一家的投递出口：win32 给设备身份（含采样率与声道），wayland 给播放器程序名。
/// 两家各写一句"audio: …" = 同一轮真机两家的报告长得不一样，而读报告的人拿的是同一张表
/// （同一族：[`AudioTally::line`] 与 `pack_sig::Verdict::gate_name()`）。
/// 后面那半句读法是刻意带上的：只有数没有"怎么读"，下一轮还是会被问"投了没响算哪一档"。
pub fn audio_report_line(via: &str, tally: &AudioTally) -> String {
    format!(
        "audio: 出口 = {via}；{}｜投了没响看 played/submit_fail，投了没人取看 pulled（? = 这一家数不到），没投看 decisions/unnamed",
        tally.line()
    )
}

/// 没有音频面那一臂，同一家族共用一句。⚠️ 这一行**不许缺席**：缺行 = "无声"在收工报表里
/// 长成一块空白，而"读不出是没面还是没数"正是 2026-12-02 那一轮的病。
pub const NO_AUDIO_FACE_LINE: &str = "audio: 无音频面（sounds.json 或开设备那两闸在启动时已\
     逐条点名）⇒ 无声是事实，不是这一行没数；本进程整轮不会有音效";

/// `--audio-ping` 投完之后**留给耳朵的那扇窗**（两家同一个数，㉛）。
///
/// 为什么必须有：㉚ 交付时 ping 是「投完就返回 ⇒ 调用方立刻退进程」。进程一退，混音器与
/// 子进程一起没 ⇒ 这条旗**结构上不可能让人听见**，而它唯一要回答的问题就是"这台机器响不响"。
/// 4 s 的取法 = 在册十段真乐都是 7.000 s，半程足够分辨"响 / 不响 / 只响一下"；
/// 窗口开更长只是让人多等，不增加任何读数。
pub const PING_LISTEN_WINDOW: std::time::Duration = std::time::Duration::from_millis(4000);

/// `--audio-ping` 的返回：**试过**哪几段，与**投出去**几段。
///
/// 两个数都要在场：「一个候选都没有」与「投了但听不见」是两种病，合成一个数就分不开
/// —— 而分不开正是 2026-12-02 那一轮的病（四闸全绿 = 一个数说了三件事）。
/// ㉛ 起第三个数也在场：`pulled` = 那扇窗里**被下游取走的样本数**（`None` = 这一家数不到，
/// 与"数到 0"是两个不同的答案）。有了它，「ping 绿而听不见」第一次分成两档。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PingReport {
    /// 试过的裸文件名（按候选序）。
    pub attempted: Vec<String>,
    /// 真投出去几段（win32 = 入混音器；wayland = 播放器进程起来）。
    pub played: u64,
    /// 投递窗里被取走的样本数（`None` = 子进程那家结构上数不到）。
    pub pulled: Option<u64>,
}

impl PingReport {
    /// 措辞的**唯一出口**（同 [`AudioTally::line`]）。`via` = 这一家的投递通道：
    /// win32 给设备身份，wayland 给播放器程序名。⚠️ 这一行**不是判据** ——
    /// 它只证明"交出去了、有人在拉"，响不响由人耳判（D5 同族：Wine 与脚本都判不了耳朵）。
    pub fn line(&self, via: &str) -> String {
        let names = if self.attempted.is_empty() {
            "无候选".to_string()
        } else {
            self.attempted.join(",")
        };
        let pulled = match self.pulled {
            Some(n) => n.to_string(),
            None => "?".to_string(),
        };
        format!(
            "audio-ping: 已投递 {} 段／试了 {} 段／等 {:?}／取走 {pulled} 样本 [{names}]／通道 {via}",
            self.played,
            self.attempted.len(),
            PING_LISTEN_WINDOW,
        )
    }
}

/// `--audio-ping` 的候选序（两家共用，㉚）：**跳舞那段真乐在最前**（2026-12-02 的病就是它没响），
/// 其次任一在册转场音效。名字全部来自清单 ⇒ 不引入第二个事实源。
///
/// ⚠️ 转场那一支**先排序**再取首个：`SoundMap::transitions` 是 `HashMap`，直接
/// `values().next()` 的话同一条命令跑两遍可能投不同的文件 ⇒ **诊断仪器自己不可重放**，
/// 下一轮就没法对照（红线 8 的仪器侧同族）。
pub fn ping_candidates(map: &SoundMap) -> Vec<String> {
    if let Some(beat) = map.beats.get("dance").and_then(|b| b.first()) {
        return vec![beat.sound.clone()];
    }
    let mut names: Vec<&str> = map.transitions.values().map(String::as_str).collect();
    names.sort_unstable();
    names
        .first()
        .map(|n| vec![(*n).to_string()])
        .unwrap_or_default()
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

    // ---- ㉚ 从 win32 上提的两条限流测 + 一条措辞测（**一家一份，不许照抄第二份**）----

    /// 首窗逐次点名、此后每满一窗报一行累计 —— 两个方向都要钉：全打 = 84 帧舞蹈刷屏，
    /// 全吞 = 2026-12-02「不知道是哪条闸红」的原病复发。预期表是手写的（不在测例里
    /// 重放实现规则，否则这条测例对 `n % w == 0` 改成任何别的公式都照样绿）。
    #[test]
    fn witness_names_the_first_window_then_folds_to_counts() {
        let mut w = Witness::new(3);
        let got: Vec<(bool, u32)> = (0..10).map(|_| w.bump()).collect();
        assert_eq!(
            got,
            vec![
                (true, 1),
                (true, 2),
                (true, 3), // 首窗：三次全点名
                (false, 4),
                (false, 5),
                (true, 6), // 此后每满 3 报一行累计
                (false, 7),
                (false, 8),
                (true, 9),
                (false, 10),
            ]
        );
        assert_eq!(w.seen(), 10, "限流不许吃掉计数本身（出声少 = 数还是全数）");
    }

    /// 首窗 = 1 时不许出现「一次都不点名」的档位（证人最低配也得开口）；
    /// 首窗 = 0 更不许退化成"永远不出声" ⇒ `new` 把它抬到 1。
    #[test]
    fn a_one_shot_window_still_speaks() {
        let mut w = Witness::new(1);
        assert_eq!(
            (0..4).map(|_| w.bump().0).collect::<Vec<_>>(),
            vec![true, true, true, true]
        );
        let mut zero = Witness::new(0);
        assert_eq!(
            (0..3).map(|_| zero.bump().0).collect::<Vec<_>>(),
            vec![true, true, true],
            "窗口 0 不许变成静音档"
        );
    }

    /// 收工那一行的措辞是**唯一出口**：字段序、键名、以及"全 0 也照样打得出"这三件事
    /// 都钉在这里。真机轮靠这一行分「没决策 / 被音量吃 / 没点名 / 文件不在 / 交不出去」，
    /// 措辞漂了 = 上一轮的日志读不出（同一族：`Verdict::gate_name()`）。
    #[test]
    fn the_tally_line_is_the_only_wording_mouth() {
        let t = AudioTally {
            taps: 20,
            decisions: 12,
            played: 3,
            pulled: Some(302_400),
            swallowed_volume0: 4,
            nothing_named: 4,
            file_fail: 5,
            submit_fail: 4,
        };
        assert_eq!(
            t.line(),
            "taps=20 decisions=12 played=3 pulled=302400 volume0=4 unnamed=4 file_fail=5 submit_fail=4"
        );
        assert!(
            AudioTally::default().line().contains("pulled=?"),
            "缺省的 `pulled` 是 `None`（数不到那一臂），那一格必须打 `?` 而不是 `0`"
        );
        assert!(
            AudioTally::default().line().starts_with("taps=0"),
            "全 0 也要打得出一行（无声那一轮最需要这行）"
        );
        assert!(
            !AudioTally::default().speaks(),
            "全 0 = 没投出去过（不是「投了没响」）"
        );
        assert!(t.speaks());
    }

    /// 账必须闭合：`decisions = played + file_fail + submit_fail`。这条不是装饰 ——
    /// 它是"每一格无声都有人认领"的形式化。少记一档（比如把 volume0 那支忘了）
    /// 就红，而红的是仪器，不是阈值。
    #[test]
    fn the_tally_only_balances_when_every_silence_has_a_name() {
        let ok = AudioTally {
            taps: 10,
            decisions: 6,
            played: 2,
            pulled: Some(141_744),
            swallowed_volume0: 1,
            nothing_named: 3,
            file_fail: 2,
            submit_fail: 2,
        };
        assert!(ok.balances(), "{ok:?} 每一档都记到了");
        // 差一格：投出去 3 个而只记了 2 个 ⇒ 数不平 = 有一格没人认领。
        let off = AudioTally { played: 3, ..ok };
        assert!(
            !off.balances(),
            "decisions 少了 played 一档还被判平 = 账本形同虚设"
        );
        // taps 与 decisions 是**不同单位**（调用 vs 文件），所以 5 次调用点 12 个文件合法：
        let many_files_per_call = AudioTally {
            taps: 5,
            decisions: 12,
            played: 12,
            ..Default::default()
        };
        assert!(
            many_files_per_call.balances(),
            "一次调用投多个文件（拍点叠转场）不许被判成账不平"
        );
    }

    /// ping 那一行必须**同时**带"试了几段""投了几段""窗内被取走几个样本"：只回一个数，
    /// 「没候选」「投了没响」「投了没人取」就又是同一格（本批要拆开的正是它）。措辞也是唯一出口。
    /// ⚠️ 这一行自己也得防一种漂移：`pulled = None` 打 `?` 而**不许**打 `0` —— wayland 那家
    /// 结构上数不到，写成 0 就等于对人说"这台机器一个样本都没被取走"。
    #[test]
    fn the_ping_line_names_both_the_try_and_the_hit() {
        let hit = PingReport {
            attempted: vec!["dance_music.ogg".into(), "sfx_jump.ogg".into()],
            played: 2,
            pulled: Some(353_742),
        };
        assert_eq!(
            hit.line("Speakers (Realtek) @48000/2"),
            "audio-ping: 已投递 2 段／试了 2 段／等 4s／取走 353742 样本 [dance_music.ogg,sfx_jump.ogg]／通道 Speakers (Realtek) @48000/2"
        );
        let empty = PingReport::default();
        assert_eq!(
            empty.line("paplay"),
            "audio-ping: 已投递 0 段／试了 0 段／等 4s／取走 ? 样本 [无候选]／通道 paplay"
        );
    }

    /// ㉛ 那枚病名必须在账本里数得出来（**投了而一个样本都没被取走**），且三种"数不到"的形态
    /// 不许混成一格：`pulled = None`（子进程那家）≠ `Some(0)`（本轮抓到的静默投递）≠
    /// `played = 0`（根本没投）。四格真值表 + 一条"pulled 不进恒等式"：它是**样本**不是**文件**，
    /// 塞进 `decisions = played + …` 那式会把账本自己弄成假的。
    #[test]
    fn submitted_but_unconsumed_is_a_distinct_tier() {
        let silent_submit = AudioTally {
            taps: 8,
            decisions: 2,
            played: 2,
            pulled: Some(0),
            ..Default::default()
        };
        assert!(
            silent_submit.submitted_but_unconsumed(),
            "投了而零样本被取走 = 本轮的病名，必须数得出来"
        );
        let flowing = AudioTally {
            pulled: Some(353_742),
            ..silent_submit
        };
        assert!(
            !flowing.submitted_but_unconsumed(),
            "有样本被取走还报病 ⇒ 这一格以后没人信"
        );
        // 数不到那一臂（wayland 的 paplay 自取）不许冒充病名。
        let unmeasurable = AudioTally {
            pulled: None,
            ..silent_submit
        };
        assert!(!unmeasurable.submitted_but_unconsumed());
        // 根本没投出去 = 另一档，不是这一档。
        let no_submit = AudioTally {
            played: 0,
            file_fail: 2,
            decisions: 2,
            pulled: Some(0),
            taps: 8,
            ..Default::default()
        };
        assert!(!no_submit.submitted_but_unconsumed());
        // pulled 不进恒等式：同一份账多一格样本数，账照旧平。
        assert!(silent_submit.balances() && flowing.balances());
        assert!(flowing.line().contains("pulled=353742"));
        assert!(unmeasurable.line().contains("pulled=?"));
    }

    /// 候选序上提到共用层（㉚）：两家的 ping 必须问**同一段文件**，否则"这家绿那家红"读不出
    /// 是平台差还是候选差。三档各防一种漂移：舞段优先（要证的正是它）/ 无舞时退到**排序后**
    /// 首个（`transitions` 是 `HashMap`，取 `next()` 的话同一份清单两次跑投不同文件 = 仪器自己
    /// 不可重放）/ 空清单给空候选（调用方据此点名退 1，不许"投了 0 段"当成功）。
    #[test]
    fn the_ping_candidate_is_the_dance_track_and_never_invents_a_file() {
        let mut beats = HashMap::new();
        beats.insert(
            "dance".to_string(),
            vec![
                BeatEntry {
                    frame: 0,
                    sound: "dance_music.ogg".to_string(),
                },
                BeatEntry {
                    frame: 21,
                    sound: "dance_music.ogg".to_string(),
                },
            ],
        );
        let mut transitions = HashMap::new();
        for (k, v) in [("Land", "sfx_land.ogg"), ("Jump", "sfx_jump.ogg")] {
            transitions.insert(k.to_string(), v.to_string());
        }
        let with_dance = SoundMap {
            transitions: transitions.clone(),
            beats: beats.clone(),
        };
        assert_eq!(
            ping_candidates(&with_dance),
            ["dance_music.ogg".to_string()]
        );

        let no_dance = SoundMap {
            transitions,
            beats: HashMap::new(),
        };
        assert_eq!(ping_candidates(&no_dance), ["sfx_jump.ogg".to_string()]);
        // 排序那一半：同一份清单连取二十次必须永远是同一个名字（HashMap 迭代序会换）。
        for _ in 0..20 {
            assert_eq!(ping_candidates(&no_dance), ["sfx_jump.ogg".to_string()]);
        }
        assert_eq!(ping_candidates(&SoundMap::default()), Vec::<String>::new());
    }

    /// 收工报表那一行：两臂的措辞都在共用层，且**账本部分逐字**取自 [`AudioTally::line`]。
    /// 这一条是"两家一份"的证人：客户端只要各自把 `via` 换成自己那枚通道名，任何一家私自
    /// 改字段名或顺序都会让**它自己那份**报告与这里对不上（客户端侧的接线测例读的是这个出口）。
    #[test]
    fn the_report_line_has_two_arms_and_one_mouth() {
        let t = AudioTally {
            taps: 20,
            decisions: 12,
            played: 3,
            pulled: Some(302_400),
            swallowed_volume0: 4,
            nothing_named: 4,
            file_fail: 5,
            submit_fail: 4,
        };
        let line = audio_report_line("Speakers (Realtek) ＠48000 Hz·2 ch", &t);
        assert!(line.starts_with("audio: 出口 = Speakers"), "{line}");
        assert!(line.contains(&t.line()), "账本那半句被改写过: {line}");
        assert!(line.contains("投了没响看 played/submit_fail"), "{line}");
        assert!(
            line.contains("投了没人取看 pulled"),
            "㉛ 那一档的读法没了 ⇒ 日志里 pulled=0 又变成没人认得的一格: {line}"
        );
        assert_eq!(
            audio_report_line("paplay", &AudioTally::default()),
            "audio: 出口 = paplay；taps=0 decisions=0 played=0 pulled=? volume0=0 unnamed=0 \
             file_fail=0 submit_fail=0｜投了没响看 played/submit_fail，投了没人取看 pulled\
             （? = 这一家数不到），没投看 decisions/unnamed"
        );
        // 缺面那一臂：必须点名"两闸"与"无声是事实"，否则它与"这格没数"同形。
        assert!(NO_AUDIO_FACE_LINE.starts_with("audio: 无音频面"));
        assert!(NO_AUDIO_FACE_LINE.contains("无声是事实"));
    }

    /// 反向闸：本模块**不许读墙钟、不许碰 stdio 之外的 IO**（共用层的立身之本 = 三平台
    /// 零平台绑定）。限流器与账本都是纯数 —— 一旦这里长出 `SystemTime`/`Command`，
    /// 「一家一份」就从纪律变成事实源的漂移。
    #[test]
    fn the_shared_audio_layer_stays_io_and_clock_free() {
        let code = include_str!("audio.rs");
        let body = code.split("\nmod tests").next().unwrap_or(code);
        for needle in ["SystemTime", "Instant::now", "Command::new", "std::process"] {
            assert!(
                !body.contains(needle),
                "共用层出现了 {needle} ⇒ 平台绑定或墙钟漏进纯决策层"
            );
        }
        // 唯一读文件的那一处 = SoundMap::load（它读的是用户资产，不是设备）
        assert_eq!(body.matches("std::fs::read_to_string").count(), 1);
    }
}

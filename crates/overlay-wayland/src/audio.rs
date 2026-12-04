//! 音频播放层（Wayland）：按 [`overlay_common::audio`] 的决策结果，通过 `paplay`/`pw-play`
//! 子进程播放 `.ogg` 文件。
//!
//! 设备不可用（CI、无 PipeWire/Pulse 的 headless 环境）⇒ `AudioPlayer::new` 返回 `None`，
//! tick loop 跳过。**但每一道早退现在有名字**（㉚，与 win32 一家同一批）：
//! 原则 = **静默可以是行为，不许是事实源** —— 2026-12-02 真机那句「舞蹈声音没播放出来」
//! 是 win32 报的，而这一家同样有四道静默闸（清单读不出 / 空表 / 没有播放器程序 / 文件不在 /
//! 进程起不来），全都出声过才是仪器，只有一半出声过 = 两家的可归因度不同。
//!
//! 档位、限流器与收工账**三家共用同一份实现**（`overlay_common::audio` 的
//! [`Witness`] / [`AudioTally`] / [`PingReport`]）：两家各写一遍必然漂，而这条存在的理由
//! 就是"可归因"。`file_fail` 与 `submit_fail` 的**宾语**按平台不同（这一家 = 文件在不在 /
//! 播放器进程起不起来；那一家 = 开文件 / 解码），档位名与措辞是同一份。
//!
//! `panic = "abort"` profile 下不允许任何 unwrap 走到这里。

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use overlay_common::audio::{
    AudioTally, NO_AUDIO_FACE_LINE, PING_LISTEN_WINDOW, PingReport, SoundMap, Witness,
    audio_report_line, ping_candidates,
};
use petcore::behavior::Transition;

pub struct AudioPlayer {
    map: SoundMap,
    dir: PathBuf,
    volume: u8,
    player: &'static str,
    /// 三类事件各一只证人（文件不在 / 进程起不来 / 真起来），首窗 3 次点名后限流。
    /// **成功也限流**：一次舞蹈 84 帧每帧可能投一段，全打 = 刷屏 = 没人读。
    file_fail: RefCell<Witness>,
    submit_fail: RefCell<Witness>,
    played: RefCell<Witness>,
    tally: RefCell<AudioTally>,
}

impl AudioPlayer {
    /// 加载 `dir` 下的 `sounds.json`，确认系统有 `paplay` 或 `pw-play`。
    ///
    /// 三条早退**逐条点名**（返回 `None` 是行为，说一句为什么是仪器）：读不出/空表/没有程序。
    pub fn new(dir: PathBuf, volume: u8) -> Option<Self> {
        let Some(map) = SoundMap::load(&dir) else {
            eprintln!(
                "audio: {}/sounds.json 读不出（缺失或非法）⇒ 本进程无声",
                dir.display()
            );
            return None;
        };
        if map.is_empty() {
            eprintln!(
                "audio: {} 的 sounds.json 是空的 ⇒ 本进程无声",
                dir.display()
            );
            return None;
        }
        let paplay = Self::which("paplay");
        let pw_play = Self::which("pw-play");
        let player = if paplay {
            "paplay"
        } else if pw_play {
            "pw-play"
        } else {
            // 这一档是**致命臂**，所以它不占收工账的一格，它占这一行：
            // 判据 = 从这一行读得出"这台机器上有没有播放器程序"。
            eprintln!(
                "audio: 没有可用的播放器程序（paplay={} pw-play={}）⇒ 本进程无声",
                yes_no(paplay),
                yes_no(pw_play)
            );
            return None;
        };
        eprintln!(
            "audio: 播放器 = {player}；曲库 {} 段（转场 {} / 节拍 {}）；音量 {volume}%；目录 {}",
            map.transitions.len() + map.beats.len(),
            map.transitions.len(),
            map.beats.len(),
            dir.display(),
        );
        if player == "pw-play" {
            // 只陈述本进程做了什么，不断言 pw-play 支持什么：这一路不带音量参数 ⇒
            // 「面板上音量 30 而耳朵里是系统音量」在这台机器上是真的，得写在启动行里。
            eprintln!("audio: ⚠️ 这一路不给播放器传音量（paplay 才带 --volume）⇒ 实际响度按系统档");
        }
        Some(Self {
            map,
            dir,
            volume,
            player,
            file_fail: RefCell::new(Witness::new(3)),
            submit_fail: RefCell::new(Witness::new(3)),
            played: RefCell::new(Witness::new(3)),
            tally: RefCell::new(AudioTally::default()),
        })
    }

    fn which(cmd: &str) -> bool {
        Command::new("sh")
            .args(["-c", &format!("command -v {cmd}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn dir(&self) -> &PathBuf {
        &self.dir
    }

    /// 这一路的投递出口名（`--audio-ping` 与收工报表的 `出口 =` 那一格读同一个字符串）。
    pub fn player(&self) -> &str {
        self.player
    }

    /// 收工账的快照（`Copy` ⇒ 不必持有借用）。
    pub fn tally(&self) -> AudioTally {
        *self.tally.borrow()
    }

    /// 收工报表里那一行（措辞唯一出口在共用层，本函数只做音量分岔之外的取数）。
    pub fn report_line(&self) -> String {
        audio_report_line(self.player, &self.tally())
    }

    /// 没有音频面时那一行（两家同一句 ⇒ 见 `overlay_common::audio`）。
    pub const NO_FACE_LINE: &'static str = NO_AUDIO_FACE_LINE;

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume;
    }

    /// 每 tick 调用一次：拿到 transitions 和前后 sprite，问共用层"该播什么"，逐个投递。
    pub fn play_for_tick(
        &self,
        transitions: &[Transition],
        sprite: Option<&petcore::assets::SpriteFrame>,
        prev_sprite: Option<&petcore::assets::SpriteFrame>,
    ) {
        if transitions.is_empty() && sprite.is_none() {
            return; // 本 tick 没东西可决策 ⇒ 不进账（否则 taps = tick 数，读不出舞蹈有几拍）
        }
        self.tally.borrow_mut().taps += 1;
        if self.volume == 0 {
            // 静默是**用户选的行为**，不是病；但它得在收工行里有名字（不逐次刷屏：
            // 静音跑一小时 = 二十万格）。
            self.tally.borrow_mut().swallowed_volume0 += 1;
            return;
        }
        let names =
            overlay_common::audio::sounds_for_tick(&self.map, transitions, sprite, prev_sprite);
        if names.is_empty() {
            // 决策落在没配音效的格子上（现物的常态）。没这一档，`taps` 与 `played` 之间
            // 就有一段谁都不认领的差额 = 「四闸全绿而听不见」的原形状。
            self.tally.borrow_mut().nothing_named += 1;
            return;
        }
        for name in names {
            self.submit(name);
        }
    }

    /// `--audio-ping`：走**与跳舞同一条 [`submit`]** 投一段真文件，**等满 [`PING_LISTEN_WINDOW`]**
    /// （两家同一个窗，㉛），回数试了几段、投了几段。
    ///
    /// "同一条路"是这条开关唯一的存在理由：另开一条投递支路 ⇒ ping 绿而跳舞红时读不出。
    /// 候选序也在共用层（两家问同一段文件）。
    ///
    /// `pulled` 这一格本家给 `None` 而不是 `Some(0)`：样本是**播放器子进程**从文件里拉的，
    /// 我们这一侧没有任何缝能数到它。`None` = "这一家结构上数不到"，与"数到 0 = 投了没人取"
    /// 必须长两个样子 —— 否则这条旗自己就变成一个新的静默事实源。
    pub fn ping(&self) -> PingReport {
        if self.volume == 0 {
            // 投照投（要证的正是播放器进程起不起来），但**同句说出交出去的是 0 音量**：
            // 静音档上的一个绿 ping 与一段无声的跳舞并存 = 这条旗自己推翻自己的存在理由。
            eprintln!(
                "audio: ⚠️ 生效音量 0 ⇒ 下面这几段即使交给播放器也不会有声（这是设置，不是病）"
            );
        }
        let attempted = ping_candidates(&self.map);
        let played = attempted.iter().filter(|name| self.submit(name)).count() as u64;
        std::thread::sleep(PING_LISTEN_WINDOW);
        PingReport {
            attempted,
            played,
            pulled: None,
        }
    }

    /// 投递的**唯一入口**（`play_for_tick` 与 `ping` 共用）。三档计数与三档证人都在这里，
    /// 所以账恒等式 `decisions = played + file_fail + submit_fail` 由结构成立，不靠自觉。
    fn submit(&self, name: &str) -> bool {
        self.tally.borrow_mut().decisions += 1;
        let path = self.dir.join(name);
        if !path.exists() {
            self.tally.borrow_mut().file_fail += 1;
            let (tell, n) = self.file_fail.borrow_mut().bump();
            if tell {
                eprintln!("audio: 第 {n} 次开文件失败：{} ⇒ 这格无声", path.display());
            }
            return false;
        }
        let mut cmd = Command::new(self.player);
        if self.player == "paplay" {
            cmd.arg("--volume");
            cmd.arg((self.volume as u32 * 655).to_string());
        }
        let spawned = cmd
            .arg(&path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(child) = spawned else {
            // 旧代码这里是 `let _ = …spawn()` = 第四道静默闸。进程起不来的原因（ENOENT、
            // EAGAIN、参数被拒）本来就在 `io::Error` 里，扔掉它等于把病名扔了。
            self.tally.borrow_mut().submit_fail += 1;
            let (tell, n) = self.submit_fail.borrow_mut().bump();
            if tell {
                eprintln!(
                    "audio: 第 {n} 次起不了 {}：{} ⇒ 这格无声",
                    self.player,
                    spawned.err().map(|e| e.to_string()).unwrap_or_default(),
                );
            }
            return false;
        };
        // 不等它：播放器自己活到放完，本进程继续 tick（硬约束 5 ⇒ 不做轮询回收）。
        drop(child);
        self.tally.borrow_mut().played += 1;
        // 成功也出声（㉚ 第②条）：「交了」与「听见」之间还差一对耳朵，但差多少已经可读。
        let (tell, n) = self.played.borrow_mut().bump();
        if tell {
            eprintln!("audio: 第 {n} 次交给 {}（{}）", self.player, path.display());
        }
        true
    }
}

fn yes_no(b: bool) -> &'static str {
    if b { "在" } else { "不在" }
}

#[cfg(test)]
mod tests {
    /// 与 win32 那家**同族**的形状闸（`the_submit_door_is_the_only_place_sound_is_made`）：
    /// ① 起播放器的 `Command::new(self.player)` 全文件只许一处 ⇒ 投递只有一个入口，
    ///    `--audio-ping` 不许另开一支（另开 = "ping 绿而跳舞红"读不出，正是本批要治的病）；
    /// ② `self.submit(` 的调用者恰好两个（`play_for_tick` + `ping`）；
    /// ③ 反向：`let _ = ` 那种"扔掉了错误"的写法不许再回到投递那条路上（本批把
    ///    `let _ = cmd…spawn()` 换成了点名失败 —— 数的是它，不是散文）。
    ///
    /// ⚠️ 计数面**先剥注释行再切测试模块**（同族教训：解释病名的那句话自己把反向闸判红）。
    #[test]
    fn the_submit_door_is_the_only_place_sound_is_made() {
        let raw = include_str!("audio.rs");
        let body: String = raw
            .split("\nmod tests")
            .next()
            .unwrap_or(raw)
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            body.matches("Command::new(self.player)").count(),
            1,
            "投递出现了第 2 个入口 ⇒ ping 与跳舞不再是同一条路"
        );
        assert_eq!(
            body.matches("self.submit(").count(),
            2,
            "submit 的调用者不是恰好两个（play_for_tick + ping）⇒ 有一条路绕开了账本"
        );
        assert!(
            !body.contains("let _ = cmd"),
            "spawn 的错误又被扔掉了 ⇒ 播放器起不来重新变成读不出（本批的根修被回退）"
        );
        // 措辞只从共用层拿：这一家不许自己写 `audio: 出口 =` 那一行。
        assert!(
            !body.contains("audio: 出口 ="),
            "收工行在本家重写了 ⇒ 两家的报告开始分叉（唯一出口 = audio_report_line）"
        );
    }
}

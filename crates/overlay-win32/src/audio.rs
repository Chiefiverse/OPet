//! 音频播放层（Windows）：接 `rodio`、持有设备输出流、按 [`overlay_common::audio`] 的决策结果播放文件。
//!
//! 设备不可用 ⇒ `AudioPlayer::new` 返回 `None`，tick loop 跳过（**但那一格现在有名字**：
//! 它打一行点名每一台为什么开不了的 stderr，见 [`open_sink`]）。
//!
//! ⚠️ 2026-12-02 真机轮（Win11，批 ㉗ 交付包）报「舞蹈声音没播放出来」，而四条静默闸
//! （无 sounds.json / 无设备 / 文件开不了 / 解码不了）**一个都不出声** ⇒ 无从定位是哪一条。
//! 本文件的原则（㉘ 立、㉚ 补全）：**静默可以是行为，不许是事实源**。㉚ 补的三条：
//! ① 开设备**自己走两步**（缺省 → 枚举）且逐台点名为什么败 ——
//!    `DeviceSinkBuilder::open_default_sink()` 那条退路把 `driver == "null"` 的设备**静默滤掉**、
//!    每台失败只 `continue`，最后只回一枚「Could not start playing the stream」；
//! ② **成功投递也出声**（首窗点名、此后限流）——「四闸全绿而听不见」的另一半病因是"绿了没人知道"；
//! ③ 收工一行 [`AudioTally`]：`taps`（有输入的调用）／`swallowed_volume0`／`nothing_named`（尺子没点名）／
//!    `decisions`（点了名的文件）／`played`／`file_fail`／`submit_fail` 各占一格，
//!    且 `decisions = played + file_fail + submit_fail` 恒等（账不平 = 有一格没人认领）。
//! 两道**静默早退**（音量 0、决策空集）自此在收工行里各有自己的档。
//!
//! Wayland 一家走 paplay/pw-play 子进程（真机有声），档位与措辞共用 [`overlay_common::audio`]
//! 那一份（㉚ 起 `Witness` 上提，不再两张脸）。

use std::cell::RefCell;
use std::io::BufReader;
use std::path::PathBuf;

use overlay_common::audio::{AudioTally, PingReport, SoundMap, Witness, ping_candidates};
use petcore::behavior::Transition;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{Decoder, Device, DeviceSinkBuilder, MixerDeviceSink, Source};

/// 开设备成功后的三件事：混音器、这台设备的身份、这一路是怎么走到它的（含前科）。
struct Opened {
    sink: MixerDeviceSink,
    /// 设备身份 + 流参数（启动行与收工行读**同一个字符串** = 一个事实源）。
    ident: String,
    /// 走到这一步的通道 = 「缺省设备一击」／「枚举第 N 台」。
    route: String,
    /// 在此之前的失败点名（一击即中 = 空表）。
    tried: Vec<String>,
}

/// 一台设备的身份串。**只用来给人读**：判据是人耳（D5 同族），这一行不是判据。
/// `description()` 自己也可能失败 ⇒ 失败要有名字，不许 `?` 掉变成空白格。
fn describe(dev: &Device) -> String {
    match dev.description() {
        Ok(d) => format!(
            "{}（厂 {}／驱动 {}／型 {:?}）",
            d.name(),
            d.manufacturer().unwrap_or("<未报>"),
            d.driver().unwrap_or("<未报>"),
            d.device_type(),
        ),
        Err(e) => format!("<未名设备：description 失败 {e}>"),
    }
}

/// 两步开设备（㉚）：先 OS 缺省那台，败了再逐台枚举，**每一台的失败原因都留名**。
///
/// 为什么不复用 `open_default_sink()`：它的退路是一道看不见的闸（滤掉 `driver == "null"`
/// 的台子）加一堆 `continue`（每台的真实败因被丢），调用方只拿到最初那枚错误 ⇒
/// "这台机器上有哪几台、为什么都不行"在日志里读不出来。本函数的返回值就是那句话。
fn open_sink() -> Result<Opened, Vec<String>> {
    let host = rodio::cpal::default_host();
    let mut tried: Vec<String> = Vec::new();

    // 第 1 步：OS 缺省输出设备。一击即中是常态 ⇒ 成功就直接返回，不做多余枚举。
    let default_dev = host.default_output_device();
    match default_dev {
        None => tried.push("缺省设备：这台机器没有（default_output_device 给了空）".to_string()),
        Some(dev) => {
            let who = describe(&dev);
            match DeviceSinkBuilder::from_device(dev).and_then(|b| b.open_stream()) {
                Ok(sink) => return Ok(Opened::new(sink, who, "缺省设备一击", tried)),
                Err(e) => tried.push(format!("{who}：{e}")),
            }
        }
    }

    // 第 2 步：逐台试。这里用 `open_sink_or_fallback`（它自己会换该设备支持别的配置），
    // 与 rodio 那条退路的**能力**相同，差别只在败了要说出来、且不滤任何台子。
    let devices = match host.output_devices() {
        Ok(d) => d,
        Err(e) => {
            tried.push(format!("枚举输出设备：{e}"));
            return Err(tried);
        }
    };
    let mut n = 0;
    for dev in devices {
        n += 1;
        let who = describe(&dev);
        // 缺省那台在第 1 步已经点过名（同一台设备的 description 相同）⇒ 不重复试、不重复记。
        if tried.iter().any(|t| t.starts_with(&who)) {
            continue;
        }
        match DeviceSinkBuilder::from_device(dev.clone()).and_then(|b| b.open_sink_or_fallback()) {
            Ok(sink) => {
                return Ok(Opened::new(sink, who, &format!("枚举第 {n} 台"), tried));
            }
            Err(e) => tried.push(format!("{who}：{e}")),
        }
    }
    if n == 0 {
        tried.push("枚举输出设备：这台机器一台都没有".to_string());
    }
    Err(tried)
}

impl Opened {
    fn new(sink: MixerDeviceSink, who: String, route: &str, tried: Vec<String>) -> Self {
        // 先取数再搬走 `sink`：`config()` 借的是这台设备**开出来的那份**（不是清单里写的
        // 期望值）⇒ 48k/2ch 与 44.1k 之争在这一行就有证人。
        let (rate, chans) = {
            let cfg = sink.config();
            (cfg.sample_rate(), cfg.channel_count())
        };
        Self {
            sink,
            ident: format!("{who} ＠{rate} Hz·{chans} ch"),
            route: route.to_string(),
            tried,
        }
    }
}

pub struct AudioPlayer {
    _device: MixerDeviceSink,
    map: SoundMap,
    dir: PathBuf,
    volume: f32,
    /// 开到的那台设备（启动行与 `summary.rs` 的 `audio:` 行读同一枚）。
    device: String,
    /// 三类事件各一只证人（开不了文件 / 交不出去 / 真投出去），首窗 3 次点名。
    /// **成功也限流**：一次舞蹈 84 帧每帧可能投一段，全打 = 刷屏 = 没人读。
    file_fail: RefCell<Witness>,
    submit_fail: RefCell<Witness>,
    played: RefCell<Witness>,
    tally: RefCell<AudioTally>,
}

impl AudioPlayer {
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
        let opened = match open_sink() {
            Ok(o) => o,
            Err(reasons) => {
                // 开设备是**致命臂**，所以它不占收工账的一格 —— 它占这一行：
                // 有几台、各为什么败、缺省那台在不在，全点出来（判据 = 这一行读得出病名）。
                eprintln!(
                    "audio: 开设备全败 ⇒ 本进程无声（{} 条点名）：{}",
                    reasons.len(),
                    reasons.join(" ｜ ")
                );
                return None;
            }
        };
        // 启动状态行：下一轮真机靠它把「哪台设备 / 怎么走到它 / 曲库进没进来 / 音量几档」一次定死。
        eprintln!(
            "audio: 设备 = {}；通道 = {}；曲库 {} 段（转场 {} / 节拍 {}）；音量 {}%；目录 {}",
            opened.ident,
            opened.route,
            map.transitions.len() + map.beats.len(),
            map.transitions.len(),
            map.beats.len(),
            volume,
            dir.display(),
        );
        if !opened.tried.is_empty() {
            eprintln!(
                "audio: ⚠️ 到位之前有 {} 条失败前科：{}",
                opened.tried.len(),
                opened.tried.join(" ｜ ")
            );
        }
        Some(Self {
            _device: opened.sink,
            map,
            dir,
            volume: volume as f32 / 100.0,
            device: opened.ident,
            file_fail: RefCell::new(Witness::new(3)),
            submit_fail: RefCell::new(Witness::new(3)),
            played: RefCell::new(Witness::new(3)),
            tally: RefCell::new(AudioTally::default()),
        })
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume as f32 / 100.0;
    }

    /// 开到的设备身份（`summary.rs` 的 `audio:` 行要用；同一个字符串 = 不会漂）。
    pub fn device(&self) -> &str {
        &self.device
    }

    /// 收工账的快照（`Copy` ⇒ 不必持有借用）。
    pub fn tally(&self) -> AudioTally {
        *self.tally.borrow()
    }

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
        if self.volume == 0.0 {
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

    /// `--audio-ping`：走**与跳舞同一条 [`submit`]** 投一段真文件，回数试了几段、投了几段。
    ///
    /// "同一条路"是这条开关唯一的存在理由：另开一条投递支路 ⇒ ping 绿而跳舞红时读不出，
    /// 那正是本批要治的病（同一族：`dispatch_menu` 只许一张门）。测例
    /// `the_submit_door_is_the_only_place_sound_is_made` 钉着这件事。
    pub fn ping(&self) -> PingReport {
        if self.volume == 0.0 {
            // 投照投（要证的正是设备与解码那两闸通不通），但**同句说出交出去的是 0 增益**：
            // 静音档上的一个绿 ping 与一段无声的跳舞并存 = 这条旗自己推翻自己的存在理由。
            // 这条与 `play_for_tick` 的 `swallowed_volume0` 是同一件事的两面：那边不投，这边投。
            eprintln!(
                "audio: ⚠️ 生效音量 0 ⇒ 下面这几段即使投进混音器也不会有声（这是设置，不是病）"
            );
        }
        let attempted = ping_candidates(&self.map);
        let played = attempted
            .iter()
            .filter(|name| self.submit(name.as_str()))
            .count() as u64;
        PingReport { attempted, played }
    }

    /// 投递的**唯一入口**（`play_for_tick` 与 `ping` 共用）。三档计数与三档证人都在这里，
    /// 所以账恒等式 `decisions = played + file_fail + submit_fail` 由结构成立，不靠自觉。
    fn submit(&self, name: &str) -> bool {
        self.tally.borrow_mut().decisions += 1;
        let path = self.dir.join(name);
        let Ok(file) = std::fs::File::open(&path) else {
            self.tally.borrow_mut().file_fail += 1;
            let (tell, n) = self.file_fail.borrow_mut().bump();
            if tell {
                eprintln!("audio: 第 {n} 次开文件失败：{} ⇒ 这格无声", path.display());
            }
            return false;
        };
        let Ok(source) = Decoder::try_from(BufReader::new(file)) else {
            self.tally.borrow_mut().submit_fail += 1;
            let (tell, n) = self.submit_fail.borrow_mut().bump();
            if tell {
                eprintln!("audio: 第 {n} 次解码失败：{} ⇒ 这格无声", path.display());
            }
            return false;
        };
        // 写成两行是有原因的：needle = `mixer().add(`，而 rustfmt 会把过长的链拆成
        // `.mixer()\n.add(` ⇒ 拆了就永远数不到（同族：`self.audio` 被换行拆开那次）。
        let mixed = source.amplify_normalized(self.volume);
        self._device.mixer().add(mixed);
        self.tally.borrow_mut().played += 1;
        // 成功也出声（㉚ 第②条）：「投了」与「听见」之间还差一对耳朵，但差多少已经可读。
        let (tell, n) = self.played.borrow_mut().bump();
        if tell {
            eprintln!("audio: 第 {n} 次入混音器（{}）", path.display());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    // 候选序（舞段优先、无舞时取排序后的首个）已上提到
    // [`overlay_common::audio::ping_candidates`]，测例同批搬去共用层：两家的 ping 必须问
    // **同一段文件**，否则"这家绿那家红"读不出是平台差还是候选差。

    /// 反向 + 形状闸（本批那条"同一条门"的纪律）：
    /// ① `mixer().add(` 在整个文件只许出现 1 次 ⇒ 投递只有一个入口，ping 不许另开一支；
    /// ② `self.submit(` 的调用者恰好两个（`play_for_tick` + `ping`）；
    /// ③ `open_default_sink` 一次都不许出现 —— 那条静默退路（滤掉 null 驱动 + 吞掉每台败因）
    ///    被本批换掉，谁把它请回来谁红。
    ///
    /// ⚠️ 计数面**先剥注释行**：本文件的文档注释里**必须**出现 `open_default_sink` 这个名字
    /// （它就是被否证的那条），拿原文数 = 解释病名的那句话自己把反向闸判红。
    /// 同族一条（批1 已登记）：`app_code()` 那类 needle 不带左括号才有同样效果 ——
    /// **仪器的计数面要和被数的对象分开**。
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
            body.matches("mixer().add(").count(),
            1,
            "投递出现了第 2 个入口 ⇒ ping 与跳舞不再是同一条路"
        );
        assert_eq!(
            body.matches("self.submit(").count(),
            2,
            "submit 的调用者不是恰好两个（play_for_tick + ping）⇒ 有一条路绕开了账本"
        );
        assert!(
            !body.contains("open_default_sink"),
            "open_default_sink 回来了 ⇒ 设备失败重新变成读不出（本批的根修被回退）"
        );
    }
}

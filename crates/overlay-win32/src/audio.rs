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
//! ⚠️ ㉛ 把上面那三条全部照跑过、四道闸全部出声、`played` 非零，**两轮真机仍然没声**。
//! 病在投递门**之后**那一格：`rodio 0.23` 的 `Mixer::add()` 用 `current_span_len()` 给源套
//! `Take{n}`，而新建的 ogg 解码器报 `Some(0)` ⇒ 第一次拉取就交不出样本 ⇒ 混音器把这个源
//! **当场摘掉**。这一层的形状病，光靠"每道闸都出声"永远抓不到 ⇒ 本文件自此多两件事：
//! ④ 投递门前一枚 [`PullGauge`] 把 `current_span_len()` 定成 `None`（= 修法本体）；
//! ⑤ 同一枚包装数**被取走的样本数**，填进 [`AudioTally::pulled`]，于是
//!    「投了没人取」在收工行里第一次有自己的名字
//!    （[`AudioTally::submitted_but_unconsumed`]）。证人 = 本机 ALSA 与 Wine 各一轮：
//!    旧形状取走 **0**、新形状取走 **0.92**，且 Wine 侧录到的电平从 **−91 dB**（纯数字静音）
//!    变成 **−14.6 dB**（真信号到系统）。
//!
//! Wayland 一家走 paplay/pw-play 子进程（真机有声），档位与措辞共用 [`overlay_common::audio`]
//! 那一份（㉚ 起 `Witness` 上提，不再两张脸）。

use std::cell::RefCell;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use overlay_common::audio::{
    AudioTally, PING_LISTEN_WINDOW, PingReport, SoundMap, Witness, ping_candidates,
};
use petcore::behavior::Transition;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{
    ChannelCount, Decoder, Device, DeviceSinkBuilder, MixerDeviceSink, Sample, SampleRate, Source,
};

/// **投递门前的一层包装**：把 `current_span_len()` 报成 `None`，同时数"下游真取走了几个样本"。
///
/// ① 为什么必须报 `None`（㉛ 的病根，`rodio 0.23.0`）：`Mixer::add()` 恒把源包进
///    [`rodio::source::UniformSourceIterator`]，而它的 `bootstrap()` 拿
///    `input.current_span_len()` 给源套一枚 `Take { n }`（`src/source/uniform.rs:49`）。
///    刚建好的 symphonia ogg 解码器**从没被拉过** ⇒ 它这里报 `Some(0)` ⇒ `Take{0}` 的
///    `next()` 直接返回 `None`（同文件 `Take` 的实现：`n == 0` 分支不碰内层）⇒
///    `MixerSource::sum_current_sources()` 的 `retain_mut` 在**第一次拉取**就把这个源摘掉。
///    结果 = `submit()` 一路绿（文件开得到、解码得过、`add()` 调了）而**一个样本都不会被取**，
///    2026-12-02 与 12-04 两轮真机「四闸全绿而舞蹈没声」是这一句，不是音量、不是设备。
///    报 `None` ⇒ `Take { n: None }` = 不限长，源正常流动（本机 ALSA 与 Wine 的
///    WASAPI→PulseAudio 两条后端各实测一次：`Some(0)` 那臂取走 **0**，这臂取走 **0.92**）。
/// ② 为什么要数样本：「投出去了」与「有人来取」之间那段从来没人数过，所以那两轮四闸全绿
///    而病在门后。这一枚计数把段填进 [`AudioTally::pulled`]，于是
///    「投了没人取」第一次有名字（[`AudioTally::submitted_but_unconsumed`]）。
/// ③ EOF 安全：源到头后 `UniformSourceIterator` 会重新 bootstrap 一次并同样拿到 `None`
///    ⇒ 混音器照旧把它摘掉，不会留一枚永不结束的源（实测 7 s 文件在 11 s 窗口里恰好被取走
///    整段样本数，没有越界续拉）。
struct PullGauge<S> {
    inner: S,
    pulled: Arc<AtomicU64>,
}

impl<S: Source> Iterator for PullGauge<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let v = self.inner.next()?;
        self.pulled.fetch_add(1, Ordering::Relaxed);
        Some(v)
    }
}

impl<S: Source> Source for PullGauge<S> {
    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    /// 这一句就是 ㉛ 的修法本体（不许"顺手"改回转发的 `Some(0)`，那样整条投递链当场静音）。
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(pos)
    }
}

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
    /// 混音器**从我们这里取走的样本总数**（`PullGauge` 写、`tally()`/`ping()` 读）。
    /// 用 `Arc<AtomicU64>` 而不是 `RefCell`：写它的是 cpal 的音频回调线程，不是我们的 tick。
    pulled: Arc<AtomicU64>,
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
            pulled: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume as f32 / 100.0;
    }

    /// 开到的设备身份（`summary.rs` 的 `audio:` 行要用；同一个字符串 = 不会漂）。
    pub fn device(&self) -> &str {
        &self.device
    }

    /// 收工账的快照（`Copy` ⇒ 不必持有借用）。`pulled` 那一格读的是**回调线程写的那枚原子数**：
    /// 它是"投了没人取"与"投了也取了、只是耳朵没听见"之间唯一的分界。
    pub fn tally(&self) -> AudioTally {
        let mut tally = *self.tally.borrow();
        tally.pulled = Some(self.pulled.load(Ordering::Relaxed));
        tally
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

    /// `--audio-ping`：走**与跳舞同一条 [`submit`]** 投一段真文件，**等满 [`PING_LISTEN_WINDOW`]**
    /// 再回数试了几段、投了几段、窗内被取走几个样本。
    ///
    /// "同一条路"是这条开关唯一的存在理由：另开一条投递支路 ⇒ ping 绿而跳舞红时读不出，
    /// 那正是本批要治的病（同一族：`dispatch_menu` 只许一张门）。测例
    /// `the_submit_door_is_the_only_place_sound_is_made` 钉着这件事。
    ///
    /// ⚠️ 那扇窗是 ㉛ 加的：㉚ 版投完就返回，调用方随即退进程 ⇒ 混音器跟着析构 ⇒
    /// **这条旗结构上不可能让人听见**，而它要答的正是"这台机器响不响"。睡在调用线程上是
    /// 有意的：这条路不建窗口、不进 tick loop，没有别的东西要跑（`cli.rs::audio_ping`）。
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
        let before = self.pulled.load(Ordering::Relaxed);
        let played = attempted
            .iter()
            .filter(|name| self.submit(name.as_str()))
            .count() as u64;
        std::thread::sleep(PING_LISTEN_WINDOW);
        let pulled = self.pulled.load(Ordering::Relaxed) - before;
        PingReport {
            attempted,
            played,
            pulled: Some(pulled),
        }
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
        // 中间那一层 `PullGauge` 不是可省的记账：它把 `current_span_len()` 定成 `None`，
        // 摘掉 `UniformSourceIterator` 给新解码器套的那枚 `Take{0}`（见该结构的文档）。
        let mixed = source.amplify_normalized(self.volume);
        let gauged = PullGauge {
            inner: mixed,
            pulled: Arc::clone(&self.pulled),
        };
        self._device.mixer().add(gauged);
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
    use super::{AtomicU64, ChannelCount, Ordering, PullGauge, Sample, SampleRate, Source};
    use std::sync::Arc;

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
        // ㉛：唯一那枚 `add()` 的宾语必须是带计量的包装（换成裸源 = `Take{0}` 那条病原地回来，
        // 而这条测例是它唯一的源码级绊线 —— 宿主没有声卡判据，Wine 判不了耳朵）。
        assert_eq!(
            body.matches("mixer().add(gauged)").count(),
            1,
            "投递门的宾语不再是 PullGauge ⇒ 要么静默投递病回来了，要么没人数的源被请了回来"
        );
    }

    /// 病根本体的**行为**测（不要设备、不要声卡）：一枚「刚建好就报 `current_span_len() == Some(0)`」
    /// 的源 —— 那正是新建的 symphonia ogg 解码器的形状 —— 经 [`PullGauge`] 之后必须
    /// ①对外报 `None`、②样本真出得来、③计数器跟着涨。三条同时红 = 那枚 `Take{0}` 回来了。
    ///
    /// 为什么宿主测够得到这件事：`Take{n}` 的摘除发生在 `Mixer::add()` 内部，而**包装自己**
    /// 报什么、能不能吐出样本，是不需要混音器就能问的。真机上那两轮缺的正是这一格读数。
    #[test]
    fn a_zero_span_source_still_flows_through_the_gauge() {
        struct ZeroSpan {
            left: usize,
        }
        impl Iterator for ZeroSpan {
            type Item = Sample;
            fn next(&mut self) -> Option<Sample> {
                if self.left == 0 {
                    return None;
                }
                self.left -= 1;
                Some(0.5)
            }
        }
        impl Source for ZeroSpan {
            fn channels(&self) -> ChannelCount {
                std::num::NonZero::new(2).unwrap()
            }
            fn sample_rate(&self) -> SampleRate {
                std::num::NonZero::new(48000).unwrap()
            }
            /// 这就是病因：新建的解码器在这里给 `Some(0)`，而 `Take{0}` 一个样本都不交。
            fn current_span_len(&self) -> Option<usize> {
                Some(0)
            }
            fn total_duration(&self) -> Option<std::time::Duration> {
                None
            }
        }
        assert_eq!(
            ZeroSpan { left: 4 }.current_span_len(),
            Some(0),
            "样本源自己不报 Some(0) 了 ⇒ 这条测例在证伪别的东西"
        );
        let pulled = Arc::new(AtomicU64::new(0));
        let mut gauge = PullGauge {
            inner: ZeroSpan { left: 10 },
            pulled: Arc::clone(&pulled),
        };
        assert_eq!(
            gauge.current_span_len(),
            None,
            "包装把 Some(0) 透传出去了 ⇒ `Take{{0}}` 照样会把这个源摘掉"
        );
        assert_eq!(
            (&mut gauge).count(),
            10,
            "包装挡住样本了 ⇒ 计数与出声都会归零"
        );
        assert_eq!(pulled.load(Ordering::Relaxed), 10);
    }
}

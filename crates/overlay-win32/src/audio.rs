//! 音频播放层（Windows）：接 `rodio`、持有设备输出流、按 [`overlay_common::audio`] 的决策结果播放文件。
//!
//! 设备不可用 ⇒ `AudioPlayer::new` 返回 `None`，tick loop 静默跳过。
//!
//! ⚠️ 2026-12-02 真机轮（Win11，批 ㉗ 交付包）报「舞蹈声音没播放出来」，而本机四条静默闸
//! （无 sounds.json / 无设备 / 文件开不了 / 解码不了）**一个都不出声** ⇒ 无从定位是哪一条。
//! 本文件自此的原则：**静默可以是行为，不许是事实源** —— 每个 `return None` / `continue`
//! 都配一行 stderr 证人；逐文件失败走 [`Witness`]（首窗点名 + 此后只报累计数），因为一次舞蹈
//! 84 帧里坏文件会每帧来一遍，全打 = 刷屏，全吞 = 回到本次的病。Wayland 一家走
//! paplay/pw-play 子进程（真机有声），这条线是 win32 独有的四闸。

use std::cell::RefCell;
use std::io::BufReader;
use std::path::PathBuf;

use overlay_common::audio::SoundMap;
use petcore::behavior::Transition;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Source};

/// 同一类失败的出声档位：前 `FIRST_WINDOWS` 次逐次点名，此后只在累计数进到
/// `FIRST_WINDOWS` 的整数倍时报一行（幂等形状，纯函数 ⇒ 宿主可测）。
pub(crate) struct Witness {
    seen: u32,
    first_windows: u32,
}

impl Witness {
    pub(crate) fn new(first_windows: u32) -> Self {
        Self {
            seen: 0,
            first_windows,
        }
    }

    /// 记下一次失败，返回 `(该不该出声, 累计第几次)`。
    /// 出声条件：前 `first_windows` 次全点，之后每满 `first_windows` 报一行累计。
    pub(crate) fn bump(&mut self) -> (bool, u32) {
        self.seen += 1;
        if self.seen <= self.first_windows {
            (true, self.seen)
        } else {
            (self.seen % self.first_windows == 0, self.seen)
        }
    }
}

pub struct AudioPlayer {
    _device: MixerDeviceSink,
    map: SoundMap,
    dir: PathBuf,
    volume: f32,
    /// 两类静默失败各一只证人（开不了文件 / 解不了码），首窗 3 次点名。
    open_fail: RefCell<Witness>,
    decode_fail: RefCell<Witness>,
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
        let device = match DeviceSinkBuilder::open_default_sink() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("audio: 默认输出设备打不开（{e}）⇒ 本进程无声");
                return None;
            }
        };
        // 启动状态行：下一轮真机靠它把「有没有设备 / 曲库进没进来 / 音量几档」一次定死。
        eprintln!(
            "audio: 设备已开；曲库 {} 段（转场 {} / 节拍 {}）；音量 {}%；目录 {}",
            map.transitions.len() + map.beats.len(),
            map.transitions.len(),
            map.beats.len(),
            volume,
            dir.display(),
        );
        Some(Self {
            _device: device,
            map,
            dir,
            volume: volume as f32 / 100.0,
            open_fail: RefCell::new(Witness::new(3)),
            decode_fail: RefCell::new(Witness::new(3)),
        })
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume as f32 / 100.0;
    }

    pub fn play_for_tick(
        &self,
        transitions: &[Transition],
        sprite: Option<&petcore::assets::SpriteFrame>,
        prev_sprite: Option<&petcore::assets::SpriteFrame>,
    ) {
        if transitions.is_empty() && sprite.is_none() {
            return;
        }
        if self.volume == 0.0 {
            return;
        }
        let names =
            overlay_common::audio::sounds_for_tick(&self.map, transitions, sprite, prev_sprite);
        for name in names {
            let path = self.dir.join(name);
            let Ok(file) = std::fs::File::open(&path) else {
                let mut w = self.open_fail.borrow_mut();
                let (tell, n) = w.bump();
                if tell {
                    eprintln!("audio: 第 {n} 次开文件失败：{} ⇒ 这格无声", path.display());
                }
                continue;
            };
            let Ok(source) = Decoder::try_from(BufReader::new(file)) else {
                let mut w = self.decode_fail.borrow_mut();
                let (tell, n) = w.bump();
                if tell {
                    eprintln!("audio: 第 {n} 次解码失败：{} ⇒ 这格无声", path.display());
                }
                continue;
            };
            self._device
                .mixer()
                .add(source.amplify_normalized(self.volume));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Witness;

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
    }

    /// 首窗 = 1 时不许出现「一次都不点名」的档位（证人最低配也得开口）。
    #[test]
    fn a_one_shot_window_still_speaks() {
        let mut w = Witness::new(1);
        assert_eq!(
            (0..4).map(|_| w.bump().0).collect::<Vec<_>>(),
            vec![true, true, true, true]
        );
    }
}

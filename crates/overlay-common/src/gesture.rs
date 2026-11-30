//! 双击链的唯一一把尺（㉒）：两家客户端的"两次左键按下算不算双击"从来是逐字双抄的，
//! 而 `App` 在没有 compositor / 没有窗口的机器上构造不起来（AGENTS.md 现场事实 16）⇒
//! 双抄版在宿主写不出一条行为测例，唯一的防线只剩数文本。本模块把判定搬进共享层，
//! 判据变成宿主真跑的行为测例；平台侧退化为一条"有没有走这把尺"的形状门禁。
//!
//! 修的真洞 = 用户报的拖拽 footgun：按下→拖一段→松手→**很快同手再按**，旧形状里
//! `last_press` 每次按下刷新且 release 不清 ⇒ 短拖 + 快再按折叠成双击（Unpin+DoubleTap+Run），
//! 宠物从手里跑掉。新形状：这一"手"里拖得超过 [`DRAG_MOVE_EPS`] 就断链，再按 = 再抓。
//!
//! 不吃墙钟以外的任何东西：`Instant` 由调用方注入 ⇒ 本模块零平台依赖（`no_platform_deps.rs`
//! 的白名单不因它而涨），可测例可以造任意时距。

use std::time::{Duration, Instant};

use petcore::geom::Vec2;

/// 两次按下的最大时距（两平台同一把，历史上就是同值双抄）。
pub const DOUBLE_TAP_GAP: Duration = Duration::from_millis(320);
/// 两次按下的最大距离（逻辑像素）。
pub const DOUBLE_TAP_RADIUS: f32 = 24.0;
/// 判定松手前"手确实移动过"的距离闸 = 半径 24 的一半。
///
/// 取一半而不是贴边：正常点击落点自带几像素抖动（wayland 的 motion 在按下前后也会
/// 刷 `pointer_world`），贴着 `DOUBLE_TAP_RADIUS` 会把"原地轻点两下"误断成拖拽。
pub const DRAG_MOVE_EPS: f32 = 12.0;

/// 双击链状态机：`press`（判定 + 记起点）→ `motion`（拖拽期间每格报点）→ `release`（断链裁决）。
#[derive(Default)]
pub struct DoubleTapGate {
    /// 本轮按下的 (时刻, 世界坐标)。`None` = 链已断（拖过 / 冷启动）。
    last: Option<(Instant, Vec2)>,
    /// 本轮按下之后手是否移动超过 [`DRAG_MOVE_EPS`]。
    moved: bool,
}

impl DoubleTapGate {
    /// 左键按下：距上一按 ≤[`DOUBLE_TAP_GAP`] 且 <[`DOUBLE_TAP_RADIUS`] ⇒ 双击。
    /// **每一次按下都刷新起点**（含非双击的那次）—— 只在判成双击时刷新 = 三连击的
    /// 第三次永远不再算双击，那是两平台都不该有的形状（win32 旧注释原话）。
    /// 同时清 `moved`：新的一"手"从头算。
    pub fn press(&mut self, now: Instant, at: Vec2) -> bool {
        let dbl = match self.last {
            Some((t, p)) => {
                now - t <= DOUBLE_TAP_GAP
                    && ((p.x - at.x).powi(2) + (p.y - at.y).powi(2)).sqrt() < DOUBLE_TAP_RADIUS
            }
            None => false,
        };
        self.last = Some((now, at));
        self.moved = false;
        dbl
    }

    /// 拖拽期间的每一次报点。距本轮按下点超过 [`DRAG_MOVE_EPS`] ⇒ 这一手标记为"拖过"。
    pub fn motion(&mut self, at: Vec2) {
        if let Some((_, p)) = self.last {
            if ((p.x - at.x).powi(2) + (p.y - at.y).powi(2)).sqrt() > DRAG_MOVE_EPS {
                self.moved = true;
            }
        }
    }

    /// 松手裁决：这一手拖过 ⇒ 断链（清 `last`），快速同手再按就不许折叠成双击。
    /// 只在小位移松手后保留链 —— "轻点两下 = 双击"的旧语义原样保留（⑬ 裁决②）。
    pub fn release(&mut self) {
        if self.moved {
            self.last = None;
            self.moved = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    /// 基线形状（旧语义全保）：原地（或贴边抖动内）连点两下 = 双击；三连击折叠两次。
    #[test]
    fn clicks_without_motion_still_fold() {
        let t0 = Instant::now();
        let mut g = DoubleTapGate::default();
        assert!(!g.press(t0, at(100.0, 100.0)), "第一下不算");
        assert!(
            g.press(t0 + Duration::from_millis(120), at(104.0, 103.0)),
            "120ms / 离原点 5px 内该折叠成双击"
        );
        // 双击后的第三次：起点被每一次按下刷新 ⇒ 三连 = 两次双击（照旧）。
        assert!(g.press(t0 + Duration::from_millis(240), at(100.0, 100.0)));
        // 超过时距就不算（间隔从**上一次按下** t0+240ms 起算：460ms > 320ms）。
        assert!(!g.press(t0 + Duration::from_millis(700), at(100.0, 100.0)));
    }

    /// 本案主犯（用户形状「拖→松→快再按 = 解钉跑开」）：拖出 eps 后松手，链必须断。
    #[test]
    fn a_moved_drag_never_folds_into_a_double_tap() {
        let t0 = Instant::now();
        let mut g = DoubleTapGate::default();
        assert!(!g.press(t0, at(300.0, 300.0)));
        g.motion(at(305.0, 302.0)); // 5px = 点击抖动，不断链
        g.motion(at(330.0, 300.0)); // 30px = 拖过了
        g.release();
        assert!(
            !g.press(t0 + Duration::from_millis(60), at(330.0, 300.0)),
            "拖 30px 松手后 60ms 再按 = 再抓起，不是双击"
        );
        // 断的只是链，不是状态机：这次按下照常可以作为新一轮起点。
        assert!(g.press(t0 + Duration::from_millis(120), at(330.0, 300.0)));
    }

    /// eps 的边界必须干脆：≤12px 的松手保留链（轻点两下的抖动），>12px 断。
    #[test]
    fn the_chain_breaks_exactly_beyond_the_eps() {
        for (d, want_fold) in [(12.0_f32, true), (12.5, false)] {
            let t0 = Instant::now();
            let mut g = DoubleTapGate::default();
            assert!(!g.press(t0, at(0.0, 0.0)));
            g.motion(at(d, 0.0));
            g.release();
            assert_eq!(
                g.press(t0 + Duration::from_millis(80), at(d, 0.0)),
                want_fold,
                "位移 {d}px（eps={DRAG_MOVE_EPS}）的松手再按折叠 = {want_fold} 被违背"
            );
        }
    }

    /// 只在 motion 里判、release 不裁决的两半各自成立：**不松手直接再按**（合成器丢 Release
    /// 的失败路径）仍按旧语义走 —— 本尺不改双击本身，改的是"拖过的手"。
    /// 而拖拽没经历 release 时链也不该被 `motion` 单独掐断：断链动作只挂在松手上。
    #[test]
    fn motion_without_release_does_not_prematurely_break_the_chain() {
        let t0 = Instant::now();
        let mut g = DoubleTapGate::default();
        assert!(!g.press(t0, at(0.0, 0.0)));
        g.motion(at(50.0, 0.0)); // 拖很远，但没走到 release（如 Leave 路径后跟一次新 press）
        assert!(
            g.press(t0 + Duration::from_millis(100), at(0.0, 0.0)),
            "release 之前链不许自断 —— 两平台 Leave/capture_lost 都以 on_release 收尾，\
             真正的断链由那条路径上的 release() 执行"
        );
    }
}

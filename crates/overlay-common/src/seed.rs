//! 行为种子的决议：客户端层的唯一口径（§6.1.26 ㊱）。
//!
//! 为什么在这一层：petcore 禁墙钟（硬约束 #8），而"缺省种子 = 每次启动不同"是
//! **客户端呈现口径**，不是内核语义。内核只吃 `Sim::new(…, seed, …)` 递进来的 u64。
//!
//! 边界两条，都不从本函数走：
//! * `opet sim headless` 的基线缺省 seed 1 在 opet-cli（成对 8h 指纹的所在域）——不动。
//! * gacha 台账首次播种走 `petstore` 的 getrandom（`store.rs` 的注释警告"墙钟会让
//!   『同 seed 重放』变成『每次都不一样』，审计链当场作废"）——那是台账域的判据，
//!   行为种子要的就是"每次不一样"，显式 `--seed N` 仍逐位重放。

use std::time::{SystemTime, UNIX_EPOCH};

/// 行为种子的唯一决议口：显式给的一律赢；没给吃 `now` 的纳秒读数；
/// 早于 epoch（结构上不该发生）退回 0 —— 确定性退路，不装神秘数。
///
/// 时钟读取留在调用点（两家 CLI 各一处）⇒ 本函数可注入时刻做表测，测例不赌墙钟。
pub fn resolve_seed(explicit: Option<u64>, now: SystemTime) -> u64 {
    match explicit {
        Some(s) => s,
        None => now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn an_explicit_seed_always_wins() {
        let any = UNIX_EPOCH + Duration::from_nanos(123_456_789);
        assert_eq!(resolve_seed(Some(1), any), 1);
        assert_eq!(resolve_seed(Some(0), any), 0);
        assert_eq!(resolve_seed(Some(u64::MAX), any), u64::MAX);
    }

    #[test]
    fn the_clock_seed_is_the_nanosecond_reading() {
        assert_eq!(
            resolve_seed(None, UNIX_EPOCH + Duration::from_nanos(12_345)),
            12_345
        );
        let a = resolve_seed(None, UNIX_EPOCH + Duration::from_nanos(1_000));
        let b = resolve_seed(None, UNIX_EPOCH + Duration::from_nanos(2_000));
        assert_ne!(a, b, "两个不同时刻必须给两个种子");
    }

    #[test]
    fn a_pre_epoch_clock_falls_back_to_zero() {
        let early = UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(resolve_seed(None, early), 0);
        // 退路只吃"没给显式种子"这一支；显式值照旧赢。
        assert_eq!(resolve_seed(Some(7), early), 7);
    }
}

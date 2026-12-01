//! 托盘的**判定、菜单内容、图标像素**三样，全都不点名 OS 类型。
//!
//! ## 为什么单独一个文件，而不是塞进 `window.rs`
//!
//! 反过来的理由与 `summary.rs` / `probe.rs` 那两处同族：**这三样都能在宿主上跑**。
//!
//! - [`decode_hit`] 吃的是一条 `LPARAM` 里塞着的消息号。写错它（读 `wParam` 而不是
//!   `lParam`，或拿坐标那两个解包函数去读它）的症状是"托盘点了没反应"或"点两下才开"，
//!   而这两条在交叉编译里**都是绿**的 —— 只有把数值做成入参才能测。
//! - [`downsample_bgra`] 吃 `Vec<u8>` 吐 `Vec<u8>`，是本项目在 Windows 侧唯一一段**像素数学**
//!   能进宿主测例的地方（`stage.rs` 那条先例：图集换算一搬成纯字节函数，M5 那八例就有了家）。
//! - [`menu_rows`] / [`menu_item_from_id`] 决定"托盘上有哪些格子、按下第 3 格是哪个动作"，
//!   这是**内容**不是 API —— API 那三行（`Shell_NotifyIconW` / `TrackPopupMenu` /
//!   `CreateIconIndirect`）留在 `window.rs`，因为 `NOTIFYICONDATAW.hWnd` 是窗口句柄，
//!   而 `lib.rs` 那条规矩钉的是"窗口与合成那一族只许在 `window.rs`"。
//!
//! ⚠️ **本文件零 `HWND` 是一条可数的判据，不是排版偏好**：见 `tray_names_no_window_type`
//! （`dress.rs` 那边另有两条形状门禁管接线）。一旦有人为了方便把 `HWND` 递进来，
//! 这个文件就再也拿不回宿主测试，而"拿不回宿主"在本项目里的意思是：**下一个 bug 要等
//! 有人把 exe 拷到 Windows 机器上才现形**（M8 那两条"宿主绿、Wine 红"是同一句话的实证）。

use overlay_common::l10n::Lang;
use overlay_common::menu::MenuItem;

// ─────────────────────────── 消息号 ───────────────────────────

/// `WM_USER`：消息空间里"**窗口类**私有段"的下界（`0x0400..WM_APP-1`）。
/// **只用来把下面那条注释里的界线说清楚**，不作为分支出现。
pub const WM_USER: u32 = 0x0400;
/// `WM_APP`：消息空间里"**应用**私有段"的下界（`WM_APP..=0xBFFF`）。
/// 同样不作为分支出现，只定义 [`TRAY_MESSAGE`]。
pub const WM_APP: u32 = 0x8000;
/// 本托盘的回调消息 = `WM_APP + 1`。
///
/// 为什么自己编号，而不是抄教程里那条 `WM_USER + 1`（老代码常叫它
/// `WM_TRAYMESSAGEUSER`）：`WM_USER..WM_APP-1` 那一段的**所有权在窗口类**，而第三方注入
/// 与老工具最爱在那一段取值 ⇒ 撞号的概率结构上比应用私有段高。我们的类是自己注册的，
/// 所以两种写法今天都能跑；选私有段是为了"将来撞不上"，而且它不需要引一个我们看不见
/// 其定义的宏。
///
/// ⚠️ 全 crate 只许有这一处 `WM_APP` 算术（第二处 = 两个模块各自 `+1` 撞同一个号）。
pub const TRAY_MESSAGE: u32 = WM_APP + 1;

// 编译期而不是运行期：这几条是**常量之间的关系**，写成运行期断言只能靠"有人跑测试"才生效
// （而 `assertions_on_constants` 还会把它判成废话）。放这里 = 改动它就连编译都过不去。
const _: () = assert!(WM_APP > WM_USER);
const _: () = assert!(TRAY_MESSAGE > WM_APP && TRAY_MESSAGE <= 0xBFFF);

// 下面五个是**协议常量**，不是我们的编号：它们由 shell 放进回调消息的 `lParam` 低字。
// 为什么在本文件写字面量而不是 `use windows_sys::...::WM_LBUTTONUP`：`windows-sys` 只在
// `[target.'cfg(windows)'.dependencies]` 栏里（见 crate `Cargo.toml`），本文件要在
// **Linux 宿主上跑测例** ⇒ 拿不到那些符号。风险由 `window.rs` 末尾那组
// `const _: () = assert!(...)` 在 Windows 构建上逐条编译期对表（写不出"两边不同"的 exe）。
/// 右键松手。托盘右键的传统落点（不设 `NOTIFYICON_VERSION_4` 时 shell 发这一条）。
pub const WM_RBUTTONUP: u32 = 0x0205;
/// 左键松手。
pub const WM_LBUTTONUP: u32 = 0x0202;
/// 左键双击。⚠️ **本批故意不办**，理由见 [`decode_hit`] 里那一臂。
pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
/// 中键松手（与宠物本体那格"中键忽略"同一条口径）。
pub const WM_MBUTTONUP: u32 = 0x0208;
/// 上下文菜单消息。⚠️ **不办**，不是漏：见 [`decode_hit`] 里那一臂的理由（一条手开两个菜单）。
pub const WM_CONTEXTMENU: u32 = 0x007B;

/// 注册给 shell 的图标编号。`NOTIFYICONDATAW.uID` 与回调的 `wParam` 是同一个数。
///
/// 只有一个图标，所以只有一个编号 —— 但**判定要写**：`wParam` 是 shell 原样回传的，
/// 拿它做门卫比拿它当空气多一条"哪天真注册了第二枚，旧分支不会把两枚的点击混成一格"的防线。
pub const TRAY_ICON_ID: u32 = 1;

/// 一次托盘回调的**决策**（不是"发生了什么"，是"该做什么"）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayHit {
    /// 开那张菜单（左键松手与右键松手同一个结果，见 [`decode_hit`]）。
    Menu,
    /// 什么都不做。
    Ignore,
}

/// `LOWORD(lParam)`：取回调消息**号**。
///
/// ⚠️ 与 [`crate::windx::lparam_x`] 长得一样而意思不同 —— 那一只是 `(short)` 的**带符号**截，
/// 因为窗口坐标在副屏上是负的；消息号在 0..=0xFFFF 之内，带符号截会把 `WM_LBUTTONDBLCLK`
/// 之外的东西也当负数读。这一格用无符号截，`the_loword_is_not_the_coordinate_reader`
/// 用同一个数值把两只函数的差别钉住（没有反面对照的测例在验自己的假设）。
pub fn loword(value: isize) -> u32 {
    (value as u16) as u32
}

/// 回调判定。
///
/// **左与右都开同一张菜单**：托盘的两种点击语义在别的产品里是"左键主操作 / 右键菜单"，
/// 而这里没有"主操作" —— 唯一候选"显示/隐藏宠物"本批不做（理由在 DESIGN §6.1.26 ㉗
/// 那条登记里，它要同时回答五档记账、`--seconds` 与命中全透三件事）。于是两键同归 [`TrayHit::Menu`]，
/// **不引入"两种点击两种语义"**，也不引入第二个动作出口。
///
/// 三条明确 `Ignore` 的，每条都有名字：
/// - [`WM_LBUTTONDBLCLK`]：要办双击就要自造双击计时器 = **第二条时钟**，撞硬约束 #8
///   （确定性）与 `window.rs` 里 `Events::hit` 那段"不用系统双击判定"的既有论证。
///   而且 shell 在双击前**一定先发过一条 `WM_LBUTTONUP`** ⇒ 办了它只会让同一只手开两次菜单。
/// - [`WM_CONTEXTMENU`]：同上那条病的另一半。部分 shell 版本右键会**追加**这一条，而
///   `window.rs::Client::tray_menu`（接线在下一步）是 `TrackPopupMenu` —— **模态**嵌套消息环，
///   第二条会在第一个菜单关掉之后再弹一次，症状是"点一下出两个菜单、要关两次"。
///   不设 `NOTIFYICON_VERSION_4` 时 `WM_RBUTTONUP` 必然到达 ⇒ 少这一条不会丢右键。
/// - [`WM_MBUTTONUP`]：与宠物本体那格一致（中键没有语义）。
pub fn decode_hit(wparam: usize, lparam: isize) -> TrayHit {
    if (wparam as u32) != TRAY_ICON_ID {
        return TrayHit::Ignore;
    }
    match loword(lparam) {
        WM_LBUTTONUP | WM_RBUTTONUP => TrayHit::Menu,
        _ => TrayHit::Ignore,
    }
}

// ─────────────────────────── 菜单内容 ───────────────────────────

/// 托盘上那五行 = **现有 `MenuItem` 的一个子集**，不是新造的一批动作。
///
/// 挑选判据（两条，都写成测例）：
/// 1. **不依赖屏上菜单是否开着** —— `Close` 与 `Page` 出局：它们的语义是"那块面怎么变"，
///    从托盘点它们要么空转要么把没开的面当已开（见 `no_tray_row_needs_the_on_screen_menu_to_be_open`）。
/// 2. **点下去真办事且看得见** —— 跳舞（一次性叠层，`send_one_shot` 自己判有没有烘）、
///    收藏册（纯读面板）、语言（四档循环 + 当场写回 `config.toml`）、动画档（设置面板，
///    `full → reduce → off` 在面板里循环）、退出。抽卡两行**不在**这里：付费/概率的入口
///    留在屏上那块面里，菜单不该在桌面外壳上再开一格掷骰子的脸。
pub const MENU_ITEMS: [MenuItem; 5] = [
    MenuItem::Dance,
    MenuItem::Owned,
    MenuItem::Lang,
    MenuItem::MotionTier,
    MenuItem::Quit,
];

/// 分隔线插在第几行**之前**。
///
/// 为什么需要一个编号而不是"在 `Quit` 之前"这种写法：`AppendMenuW(MFS_SEPARATOR)` 不带文字，
/// 于是它在 `MENU_ID_BASE + index` 那张表里占一个格子却没有 id ⇒ 两边的行序必须有人钉着，
/// 否则第 5 行的命令号会指到第 6 行 = **点退出跳到设置面板**那种最难复现的错位。
pub const SEPARATOR_AT: usize = 4;

/// 菜单项命令号的下界（`WM_COMMAND` 的 `LOWORD(wParam)` 认得上的那一段里，避开 0）。
pub const MENU_ID_BASE: u32 = 0x0100;

/// 第 `index` 行（含分隔线占位）的命令号。
pub const fn menu_id(index: usize) -> u32 {
    MENU_ID_BASE.saturating_add(index as u32)
}

/// 菜单内容：`(哪一格, 显示的字)`。
///
/// 字**只由 [`MenuItem::label`] 给**，本文件一个字面量都不写 —— 与 `menu.rs` 那条立身之本同一条：
/// 写死字面量就绕过了 `everything_the_ui_can_render_is_in_the_codes_list` 那对字体门禁。
///
/// ⚠️ 但要知道那对门禁**看不见**这里：原生 `HMENU` 由 explorer 用系统字体画，不经过我们的
/// `text::draw` ⇒ "新字形会不会画不出来"在这一格不成立，而"新字形会不会漏进子集清单"
/// 也**不需要**成立。这一格真正在防的是第二件事：**两套菜单各自造词**，屏上写"跳舞"而托盘写
/// "跳一支舞"，同一个人的同一个动作就有了两个名字。
pub fn menu_rows(lang: Lang) -> Vec<(MenuItem, String)> {
    MENU_ITEMS
        .iter()
        .map(|item| (*item, item.label(lang)))
        .collect()
}

/// 命令号 → 哪一格动作。认不出来一律 `None`（**不许**回落成"最后一行"或"第一行"）。
///
/// 为什么要有这一只函数而不是 `(id - MENU_ID_BASE) as usize` 直接索引：越界与"分隔线那格"
/// 都要有人回答，而回答写在函数里才能被数出来（`menu_ids_round_trip_and_strangers_answer_none`）。
pub fn menu_item_from_id(id: u32) -> Option<MenuItem> {
    let offset = id.checked_sub(MENU_ID_BASE)? as usize;
    MENU_ITEMS.get(offset).copied()
}

// ─────────────────────────── 悬停文字 ───────────────────────────

/// 托盘悬停提示的前缀（纯 ASCII）。
pub const TIP_PREFIX: &str = "opet ";

/// `NOTIFYICONDATAW.szTip` 的内容。
///
/// 为什么是**库存身份**（目录名/slug）而不是 `display_name`：tooltip 由 explorer 画，
/// 我们的字体子集对它没有任何话语权，而"catalog 那些字已经在子集里"这条证据**属于另一件事**
/// （屏上那行字能不能画出来）。拿它当"这里也是免费的"的证据 = 把一条判据挪用它管不到的地方。
///
/// 长度：`szTip` 的容量在 shell 4.0+ 是 127 个字符，截断由调用方那侧的数组边界管；
/// 库存 id 由 `petcore::assets::zip::check_safe_name` 保证是短裸名 ⇒ 这里不做截断，
/// 因为"顺手截一下"会造出第二个人人可读而无人验证的形状。
pub fn tip(body_id: &str) -> String {
    format!("{TIP_PREFIX}{body_id}")
}

// ─────────────────────────── 图标像素 ───────────────────────────

/// `GetSystemMetrics(SM_CXSMICON)` 返回 0 时的兜底边长。
///
/// 0 是**合法返回值**（没有显示设备/还没进图形会话），不是错误码 ⇒ 传 0 给
/// `CreateIconIndirect` 得到的是一个空图标，而 shell 会照收：症状 = "进程活着、托盘里
/// 什么都没有"，正是 `window.rs` 里 `present` 那句"面没开 = 错误而不是静默"的同族。
pub const ICON_FALLBACK_PX: u32 = 32;

/// 边长上限。托盘图标没有理由超过它（`SM_CXSMICON` 在 800% 缩放下也只有个位数十倍），
/// 而**没有上限**意味着一张异常的度量能把降采样拉到几十万像素。
pub const ICON_MAX_PX: u32 = 64;

// 兜底值必须落在自己设的上限之内（否则 [`icon_edge`] 的钳位会把兜底又改回去 = 死循环式矛盾）。
const _: () = assert!(ICON_FALLBACK_PX <= ICON_MAX_PX);

/// 把系统问来的度量折成"我们要的边长"。
pub fn icon_edge(requested: u32) -> u32 {
    match requested {
        0 => ICON_FALLBACK_PX,
        n if n > ICON_MAX_PX => ICON_MAX_PX,
        n => n,
    }
}

/// 预乘 BGRA8 → **直通** BGRA8 的面积平均（降采样）。
///
/// 输入口径 = 图集解码那份（`overlay_common::atlas`：`wl_shm` 的 `Argb8888` 与本平台
/// `UpdateLayeredWindow` 都要**预乘** ⇒ 我们内存里只有预乘那一份）。输出必须是**直通**，
/// 因为 `CreateIconIndirect` 那条 32bpp 带 alpha 的写法读的是直通字节
/// （`ICONINFO.fIcon = FALSE` + 同尺寸掩码位图；写 `TRUE` 会把 alpha 丢掉变成硬边剪影）。
///
/// 为什么"平均四通道"就是 alpha 加权：**输入已经预乘**。预乘像素的 RGB 本身带着 alpha 权重
/// （全透明那颗的三个颜色通道就是 0），所以等权求和/求平均**等价于**按 alpha 加权，
/// 而"先反预乘再等权平均"会把全透明像素的黑色按满权重拉进结果 ⇒ 边缘染黑。
/// 这一条由 `transparent_neighbours_do_not_stain_the_average` 用一颗红像素钉住，
/// 反面对照（等权平均未反预乘的直通像素）写在那一例里。
///
/// 取格：目标第 `i` 格吃源 `[i*sw/dw, (i+1)*sw/dw)` ⇒ 这些区间**恰好铺满** `[0, sw)`
/// 且互不重叠，所以每个源像素**被数且只被数一次**（见 `every_source_pixel_is_counted_once`）。
/// 放大（`dw > sw`）时有的区间为空 ⇒ 退化成最近邻取该格所属源像素，**不是**丢弃。
///
/// 整数算术到底：`sw/sh/dw/dh` 全 `u32`，累加在 `u64`。放 float 进来（`src_x = i * sw as f32 / dw`）
/// 会引入"不同编译器/不同平台取整不同"的形状，虽然本函数不在行为内核的指纹路径上，
/// 但像素数学可复现是 M2 那一条"产物字节对得上"文化的延伸。
pub fn downsample_bgra(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Result<Vec<u8>, String> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return Err(format!(
            "降采样要四个正维度，拿到 sw={sw} sh={sh} dw={dw} dh={dh}"
        ));
    }
    let want = (sw * sh * 4) as usize;
    if src.len() != want {
        return Err(format!(
            "降采样的字节数与维度不符：{sw}×{sh} 要 {want} B，实得 {} B",
            src.len()
        ));
    }

    let mut out = vec![0u8; (dw * dh * 4) as usize];
    for oy in 0..dh {
        // 空区间（放大）⇒ 最近邻：取区间起点那颗源像素。起点用整除，空区间时
        // `(i+1)*sh/dh` 与 `i*sh/dh` 相等，所以 clamp 到 sw-1 只需对 x 做一次。
        let y0 = (oy as u64 * sh as u64 / dh as u64) as u32;
        let y1 = (((oy + 1) as u64 * sh as u64) / dh as u64) as u32;
        for ox in 0..dw {
            let x0 = (ox as u64 * sw as u64 / dw as u64) as u32;
            let x1 = (((ox + 1) as u64 * sw as u64) / dw as u64) as u32;
            let (sx0, sx1, sy0, sy1) = if x1 <= x0 || y1 <= y0 {
                (
                    x0.min(sw - 1),
                    x0.min(sw - 1) + 1,
                    y0.min(sh - 1),
                    y0.min(sh - 1) + 1,
                )
            } else {
                (x0, x1, y0, y1)
            };

            let mut acc = [0u64; 4];
            let mut n = 0u64;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let at = ((sy * sw + sx) * 4) as usize;
                    for ch in 0..4 {
                        acc[ch] += src[at + ch] as u64;
                    }
                    n += 1;
                }
            }
            // 区间非空是上面那段算式的构造保证（放大时走最近邻那一支）⇒ `n` 至少为 1。
            let inv = (1u64 << 32) / n;
            let mut px = [0u32; 4];
            for ch in 0..4 {
                // 定点四舍五入：`acc*inv` 右移 32 位 = acc/n，`+ 1<<31` 是加半个单位。
                px[ch] = ((acc[ch] * inv + (1 << 31)) >> 32) as u32;
            }

            // 预乘 → 直通。a = 0 时颜色必须是 0（除零的另一面是"留着预乘那份脏颜色"）。
            let a = px[3];
            let straight = if a == 0 {
                [0, 0, 0, 0]
            } else {
                let unpre = |c: u32| ((c * 255 + a / 2) / a).min(255);
                [unpre(px[0]), unpre(px[1]), unpre(px[2]), a]
            };

            let at = ((oy * dw + ox) * 4) as usize;
            for ch in 0..4 {
                out[at + ch] = straight[ch] as u8;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把 `(x, y)` 打包进一个 `LPARAM` 形状的值。**只为造反面对照**，真消息由系统给。
    fn pack_coords(x: i16, y: i16) -> isize {
        (((y as u16) as isize) << 16) | ((x as u16) as isize)
    }

    #[test]
    fn the_tray_message_is_ours_and_lives_in_the_private_range() {
        // 段界与取值本身在文件顶部是 `const _` 编译期钉的（改不动 = 编译不过）。这里判的是
        // **只有跑起来才回答的那一半**：我们的号不许撞上任何一个协议消息号，否则
        // `wnd_proc` 会把别的消息当托盘回调（或反过来）。
        assert_eq!(TRAY_MESSAGE, WM_APP + 1);
        // 五个协议常量不许互相撞上（撞上就是两个键同一个结果，且没有编译器会响）。
        let nums = [
            WM_RBUTTONUP,
            WM_LBUTTONUP,
            WM_LBUTTONDBLCLK,
            WM_MBUTTONUP,
            WM_CONTEXTMENU,
        ];
        for (i, a) in nums.iter().enumerate() {
            for b in &nums[i + 1..] {
                assert_ne!(a, b, "消息号撞车：{a:#X}");
            }
            assert_ne!(*a, TRAY_MESSAGE, "托盘回调号与协议消息号 {a:#X} 相同");
        }
    }

    #[test]
    fn a_left_or_right_release_opens_the_menu_and_everything_else_is_ignored() {
        let id = TRAY_ICON_ID as usize;
        assert_eq!(decode_hit(id, WM_LBUTTONUP as isize), TrayHit::Menu);
        assert_eq!(decode_hit(id, WM_RBUTTONUP as isize), TrayHit::Menu);

        // 三条"故意不办"的，逐条点名（写成 `_ => Ignore` 一句话就没人记得为什么）。
        assert_eq!(decode_hit(id, WM_LBUTTONDBLCLK as isize), TrayHit::Ignore);
        assert_eq!(decode_hit(id, WM_CONTEXTMENU as isize), TrayHit::Ignore);
        assert_eq!(decode_hit(id, WM_MBUTTONUP as isize), TrayHit::Ignore);
        // 没登记的消息号：段内另一格（我们只用 `+1`）、类私有段的号、以及 0。
        assert_eq!(decode_hit(id, (WM_APP + 2) as isize), TrayHit::Ignore);
        assert_eq!(decode_hit(id, WM_USER as isize), TrayHit::Ignore);
        assert_eq!(decode_hit(id, 0), TrayHit::Ignore);
    }

    #[test]
    fn a_second_icon_would_not_borrow_our_row() {
        // `wParam` = shell 回传的 uID。别的编号 = 别的图标，不该被我们这格接走。
        assert_eq!(
            decode_hit(TRAY_ICON_ID as usize + 1, WM_LBUTTONUP as isize),
            TrayHit::Ignore
        );
        assert_eq!(decode_hit(0, WM_RBUTTONUP as isize), TrayHit::Ignore);
    }

    #[test]
    fn the_loword_is_not_the_coordinate_reader() {
        // 同一条回调里，`lParam` 装的是**消息号**而不是坐标。用 `WM_LBUTTONUP` 那个数造一个
        // 坐标形状的值：低字 0x0202 → 消息读法 = 开菜单，坐标读法 = x=514。
        let value = WM_LBUTTONUP as isize;
        assert_eq!(loword(value), WM_LBUTTONUP);
        assert_eq!(crate::windx::lparam_x(value), 514);
        assert_eq!(crate::windx::lparam_y(value), 0);

        // 反面对照：坐标解包是**带符号**的。低字 > 0x7FFF 时它会翻负，而消息号不会。
        let high = 0x8000isize;
        assert_eq!(loword(high), 0x8000);
        assert_eq!(crate::windx::lparam_x(high), -32768);

        // 真坐标（负 x，副屏那一格）如果误进这只函数，得到的不是坐标而是"某个消息号"⇒
        // 必须落到 Ignore，而不是碰巧开着菜单。
        let negative = pack_coords(-300, 120);
        assert_eq!(decode_hit(TRAY_ICON_ID as usize, negative), TrayHit::Ignore);
    }

    #[test]
    fn no_tray_row_needs_the_on_screen_menu_to_be_open() {
        // `Close`/`Page` 的语义是"那块面怎么变"。托盘没有那块面 ⇒ 出局。
        for item in MENU_ITEMS {
            assert!(
                !matches!(item, MenuItem::Close | MenuItem::Page),
                "托盘行 {item:?} 依赖屏上菜单的状态"
            );
        }
        // 每一行都得在 `dispatch_menu` 里有一臂（穷尽 match ⇒ 编译期已保证，这里点名意图）。
        assert!(MENU_ITEMS.contains(&MenuItem::Quit));
    }

    #[test]
    fn the_menu_labels_come_from_the_on_screen_labels_only() {
        for lang in Lang::ALL {
            let rows = menu_rows(lang);
            assert_eq!(rows.len(), MENU_ITEMS.len());
            for (item, label) in &rows {
                assert!(!label.is_empty(), "{item:?} 在 {} 档没字", lang.code());
                assert_eq!(label, &item.label(lang), "{item:?} 的字被就地改写过");
            }
        }
        // 语言行自己会随语言变（`语言 中文` / `Language 日本語` 那种"标签 + 自名"）。
        // 它必须**真的**随语言变，否则托盘上那行字在四档里是同一个字 = 循环按钮。
        assert_ne!(
            menu_rows(Lang::Zh)[2].1,
            menu_rows(Lang::Ja)[2].1,
            "语言行不是由当前语言定的"
        );
        assert_eq!(MENU_ITEMS[2], MenuItem::Lang);
    }

    #[test]
    fn the_separator_row_belongs_to_quit_and_has_no_command_id() {
        assert_eq!(MENU_ITEMS[SEPARATOR_AT], MenuItem::Quit);
        // 分隔线占一个格子：它的命令号不许被解成任何一行动作（否则点分隔线会办 Quit 那一格）。
        let sep_id = menu_id(SEPARATOR_AT);
        assert_eq!(sep_id, MENU_ID_BASE + SEPARATOR_AT as u32);
        // 行序与 id 表必须一一对上（错位 = 点退出跳到设置面板那种病）。
        for (index, item) in MENU_ITEMS.iter().enumerate() {
            assert_eq!(menu_item_from_id(menu_id(index)), Some(*item));
        }
    }

    #[test]
    fn menu_ids_round_trip_and_strangers_answer_none() {
        assert_eq!(menu_item_from_id(0), None);
        assert_eq!(menu_item_from_id(MENU_ID_BASE - 1), None);
        assert_eq!(menu_item_from_id(u32::MAX), None);
        // 越界那一侧：最后一行之后一格。
        assert_eq!(
            menu_item_from_id(menu_id(MENU_ITEMS.len())),
            None,
            "越界命令号被接成了某一格"
        );
    }

    #[test]
    fn the_tip_is_the_stock_identity_not_the_display_name() {
        assert_eq!(tip("tiger"), "opet tiger");
        assert_eq!(tip("cat_shiro"), "opet cat_shiro");
        // 前缀带尾空格 ⇒ 拼出来不会粘连成 `opettiger`，也不会有第二个空格。
        assert_eq!(tip("").trim(), "opet");
        assert!(!tip("tiger").contains("  "));
    }

    #[test]
    fn a_broken_metric_falls_back_and_a_huge_one_is_capped() {
        assert_eq!(icon_edge(0), ICON_FALLBACK_PX);
        assert_eq!(icon_edge(16), 16);
        assert_eq!(icon_edge(400), ICON_MAX_PX);
    }

    #[test]
    fn transparent_neighbours_do_not_stain_the_average() {
        // 一颗不透明红像素 + 三颗全透明（2×2 → 1×1）。
        // 预乘口径下：不透明 = (B,G,R,A) = (0,0,255,255)；全透明 = (0,0,0,0)。
        let src: Vec<u8> = vec![
            0, 0, 255, 255, // 红
            0, 0, 0, 0, //
            0, 0, 0, 0, //
            0, 0, 0, 0,
        ];
        let got = downsample_bgra(&src, 2, 2, 1, 1).unwrap();
        // 等权平均（预乘）= (0,0,255/4,255/4) → 定点四舍五入 = (0,0,64,64)
        // ⇒ 反预乘回直通 = 纯红、alpha 64。
        assert_eq!(got.len(), 4);
        assert_eq!(got[2], 255, "R 被透明邻居拉暗了：{}", got[2]);
        assert_eq!(got[0], 0);
        assert_eq!(got[1], 0);
        assert_eq!(got[3], 64);

        // 反面对照：如果先反预乘再等权平均，三颗透明的 (0,0,0,0) 会把颜色拉成
        // R = 255/4 而 alpha 仍是 64 ⇒ 输出是**暗红**。这个断言就是那条错路的绊线。
        assert!(got[2] > 200, "这一格在验'预乘平均'而不是'直通平均'");
    }

    #[test]
    fn every_source_pixel_is_counted_once_when_the_ratio_is_integral() {
        // 4×4 → 2×2：每格吃 4 颗，全体同值时平均必须等于原值（区域和 = 全体一次）。
        // 用**不透明**的源（a = 255）⇒ 反预乘是恒等，结果才等于"平均"这件事本身。
        // （首版这里写 `vec![100; 64]` ⇒ alpha 也是 100，那是预乘下的三成白，
        // 反预乘成 (255,255,255,100) 才是对的 —— 断言错、函数对。）
        let mut src = vec![100u8; 4 * 4 * 4];
        for px in src.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let got = downsample_bgra(&src, 4, 4, 2, 2).unwrap();
        for cell in got.chunks_exact(4) {
            assert_eq!(
                &cell[..3],
                &[100, 100, 100],
                "等值不透明源被改写了：{cell:?}"
            );
            assert_eq!(cell[3], 255);
        }

        // 逐格核对"平均吃的是哪四颗"。**故意用全不透明的源**（a = 255）⇒ 直通 = 预乘，
        // 反预乘那一步是恒等，于是期望值就是四颗的算术平均，能手算、不需要照抄实现。
        // 每颗的字节值 = 像素序号 × 8 + 通道，四颗的平均与像素序号一一对应 ⇒
        // "把源像素取错位置"必然打到某个具体数字上（写错行列时平均值会偏 8 的整数倍）。
        let mut src = vec![0u8; 4 * 4 * 4];
        for (px, cell) in src.chunks_exact_mut(4).enumerate() {
            for (ch, b) in cell.iter_mut().enumerate() {
                *b = if ch == 3 { 255 } else { (px * 8 + ch) as u8 };
            }
        }
        let got = downsample_bgra(&src, 4, 4, 2, 2).unwrap();
        // 目标 (ox, oy) 吃源像素 {2ox, 2ox+1} × {2oy, 2oy+1}（源是 4 列一行）。
        // `(+2)/4` 是"四舍五入"，与实现里定点 `+ 1<<31` 那一支同一条舍入方向。
        for oy in 0..2u32 {
            for ox in 0..2u32 {
                let base = ((oy * 2 + ox) * 4) as usize;
                let mut want = [0u8; 4];
                for (ch, w) in want.iter_mut().enumerate() {
                    let mut sum = 0u32;
                    for dy in 0..2u32 {
                        for dx in 0..2u32 {
                            let px = (2 * oy + dy) * 4 + (2 * ox + dx);
                            sum += if ch == 3 { 255 } else { px * 8 + ch as u32 };
                        }
                    }
                    *w = ((sum + 2) / 4) as u8;
                }
                assert_eq!(
                    &got[base..base + 4],
                    want,
                    "第 ({ox},{oy}) 格平均吃错了源像素"
                );
            }
        }
    }

    #[test]
    fn an_upscale_repeats_rather_than_dropping() {
        // 1×1 → 2×2：区间为空 ⇒ 最近邻。断言四格都拿到那颗源像素（放大不许出黑格）。
        let src = vec![10, 20, 30, 200];
        let got = downsample_bgra(&src, 1, 1, 2, 2).unwrap();
        for cell in got.chunks_exact(4) {
            assert_eq!(cell[3], 200);
            // 直通：B = 10*255/200 = 12.75 → 13；G = 20*255/200 = 25.5 → 26；R = 30*255/200 = 38。
            assert_eq!(cell[0], 13, "B 通道反预乘错");
            assert_eq!(cell[1], 26);
            assert_eq!(cell[2], 38);
        }
    }

    #[test]
    fn a_fully_transparent_output_pixel_carries_no_color() {
        // 全透明的源 ⇒ alpha 0 而颜色是脏的（预乘下必须也是 0，但我们不许"留着"它）。
        let src = vec![99, 99, 99, 0];
        let got = downsample_bgra(&src, 1, 1, 1, 1).unwrap();
        assert_eq!(got, vec![0, 0, 0, 0], "a=0 时颜色没归零");
    }

    #[test]
    fn an_opaque_pixel_survives_unchanged() {
        // 直通 = 预乘（a = 255）⇒ 不透明那颗必须逐字节原样出去。
        let src = vec![12, 34, 56, 255];
        let got = downsample_bgra(&src, 1, 1, 1, 1).unwrap();
        assert_eq!(got, src);
    }

    #[test]
    fn wrong_input_shape_is_named_not_panicked() {
        // 维度为 0 与字节数不符，两条都要 Err 且**点名是哪个数**（"传错了"三个字没法定位）。
        let e = downsample_bgra(&[0u8; 16], 0, 2, 1, 1).unwrap_err();
        assert!(e.contains("sw=0"), "{e}");
        let e = downsample_bgra(&[0u8; 16], 2, 2, 0, 1).unwrap_err();
        assert!(e.contains("dw=0"), "{e}");
        let e = downsample_bgra(&[0u8; 15], 2, 2, 1, 1).unwrap_err();
        assert!(e.contains("16") && e.contains("15"), "{e}");
    }

    #[test]
    fn the_output_buffer_is_exactly_the_target_size() {
        let src = vec![5u8; 8 * 8 * 4];
        for (dw, dh) in [(1u32, 1u32), (3, 5), (8, 8), (16, 4)] {
            let got = downsample_bgra(&src, 8, 8, dw, dh).unwrap();
            assert_eq!(got.len(), (dw * dh * 4) as usize, "{dw}×{dh} 输出长度错");
        }
    }

    #[test]
    fn tray_names_no_window_type() {
        // 本文件的立身之本（模块头那条判据）：**零窗口句柄类型、零 OS 绑定、零 unsafe**。
        // 只数**代码行**：本文件的注释里"HWND / windows_sys"这些名字必须出现（不写下来，
        // 下一个人就不知道这条规矩存在），而把它们数进判据 = 一条永久假红。
        // 先砍 `mod tests` 之前那一段（同 `dress.rs` 的 `app_code()` 口径），再逐行滤注释。
        let code = include_str!("tray.rs");
        let head = code.split("\nmod tests").next().unwrap_or(code);
        let body: String = head
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            body.matches("HWND").count(),
            0,
            "托盘决策层点名的了窗口类型"
        );
        assert_eq!(
            body.matches("windows_sys").count(),
            0,
            "托盘决策层链了 OS 绑定"
        );
        assert_eq!(body.matches("unsafe").count(), 0, "纯函数层不需要 unsafe");
        // 反查仪器本身没数错东西：截完注释确实还剩可数的代码（空串会让三条断言全绿 = 假门禁）。
        assert!(
            body.matches("pub fn").count() >= 5,
            "注释过滤把代码也滤掉了"
        );

        // `WM_APP` 的算术只许出现在定义那一行（两处 `+1` = 两个模块可能撞同一个号）。
        assert_eq!(
            body.matches("WM_APP + 1").count(),
            1,
            "私有消息号的加法不止一处"
        );
    }
}

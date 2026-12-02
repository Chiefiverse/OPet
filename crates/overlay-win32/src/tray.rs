//! 托盘的**判定、菜单内容、图标度量与资源编号**，全都不点名 OS 类型。
//!
//! ## 为什么单独一个文件，而不是塞进 `window.rs`
//!
//! 反过来的理由与 `summary.rs` / `probe.rs` 那两处同族：**这四样都能在宿主上跑**。
//!
//! - [`decode_hit`] 吃的是一条 `LPARAM` 里塞着的消息号。写错它（读 `wParam` 而不是
//!   `lParam`，或拿坐标那两个解包函数去读它）的症状是"托盘点了没反应"或"点两下才开"，
//!   而这两条在交叉编译里**都是绿**的 —— 只有把数值做成入参才能测。
//! - [`icon_edge`] 与 [`ICON_RESOURCE_ID`] 是图标的两枚**纯判定**：度量钳位与资源编号。
//!   ㉘（2026-12-02）起托盘读 exe 内嵌 .ico，屏上像素的降采样数学随派生路删净 ——
//!   宿主侧因此失去七条像素测例，换来两条**资产测例**（`.rc`/`.ico` 都在仓库里，
//!   包含测试读盘上的真文件，判的是交付物本身而不是合成样本）。
//! - [`menu_rows`] / [`menu_item_from_id`] 决定"托盘上有哪些格子、按下第 3 格是哪个动作"，
//!   这是**内容**不是 API —— API 那三行（`Shell_NotifyIconW` / `TrackPopupMenu` /
//!   `LoadImageW`）留在 `window.rs`，因为 `NOTIFYICONDATAW.hWnd` 是窗口句柄，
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

/// 本 exe 资源表里那枚 `ICON` 的编号（㉘，2026-12-02：托盘改读 `packaging/windows/opet.rc`）。
///
/// ⚠️ 这个数在**另一张纸**上还有一份 —— `.rc` 第一列的字面量 `1`。两份没有类型系统相连，
/// 对不上时的症状是 `LoadImageW` 返回 null ⇒ 托盘退回系统方块（会出声，但装机版就白编了）。
/// 由宿主测例 `the_rc_file_and_the_rust_constant_agree` 逐字对表，`build_windows.sh` 第 5 步
/// 再用 objdump 验 `.rsrc` 段真在 exe 里（两道闸各挡一段：改常数忘改 rc / build.rs 没接线）。
pub const ICON_RESOURCE_ID: u16 = 1;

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
///    收藏册（纯读面板）、语言（四档循环 + 当场写回 `config.toml`）、设置（直接开设置面板；
///    2026-12-02 真机轮用户拍板「只改托盘第4行」，由 `MotionTier`「抽卡动画」翻为 `Settings`
///    「设置」—— 托盘没有翻页，那一格名不副实；屏上设置页那一行照旧是 `MotionTier`）、
///    退出。抽卡两行**不在**这里：付费/概率的入口
///    留在屏上那块面里，菜单不该在桌面外壳上再开一格掷骰子的脸。
pub const MENU_ITEMS: [MenuItem; 5] = [
    MenuItem::Dance,
    MenuItem::Owned,
    MenuItem::Lang,
    MenuItem::Settings,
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

// ─────────────────────────── 图标度量与资源 ───────────────────────────

/// `GetSystemMetrics(SM_CXSMICON)` 返回 0 时的兜底边长。
///
/// 0 是**合法返回值**（没有显示设备/还没进图形会话），不是错误码。㉘ 起托盘图标走
/// `LoadImageW`，拿 0 去问系统 = "把 .ico 里挑一档、缩到默认"，尺寸不再由我们定 ⇒ 传一个
/// 我们认得的边长，症状"进程活着、托盘里图标尺寸不对"少一个来源（派生年代那句"0 = 空图标"
/// 的靶子随 `CreateIconIndirect` 一起删了，靶子没了、纪律留着）。
pub const ICON_FALLBACK_PX: u32 = 32;

/// 边长上限。托盘图标没有理由超过它（`SM_CXSMICON` 在 800% 缩放下也只有个位数十倍），
/// 而**没有上限**意味着一张异常的度量会把缩放请求拉到离谱的数。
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

    /// `.rc` 第一行的资源号与 [`ICON_RESOURCE_ID`] 必须是同一个数（㉘）。对不上的形状不是崩：
    /// `LoadImageW` 返回 null ⇒ 托盘出声退系统方块，而**快捷方式与资源管理器还是好的** ——
    /// 一条只有托盘红的漂移最容易被"其他都正常"劝退。测例读的是仓库里的真 .rc（交付物本身）。
    #[test]
    fn the_rc_file_and_the_rust_constant_agree() {
        let rc = include_str!("../../../packaging/windows/opet.rc");
        // 注释行（`//`）与空行滤掉，剩下的**第一条**就是资源定义。
        let first = rc
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("//"))
            .expect(".rc 里一条资源都没有");
        let id = first
            .split_whitespace()
            .next()
            .and_then(|t| t.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("资源行读不出编号：{first:?}"));
        assert_eq!(
            id, ICON_RESOURCE_ID,
            ".rc 的 ICON 编号与 `ICON_RESOURCE_ID` 漂移（改一处忘一处）"
        );
        assert!(
            first.contains("ICON") && first.contains("\"opet.ico\""),
            "资源行不是 `ICON \"opet.ico\"`：{first:?}"
        );
    }

    /// .ico 必须自带 shell 会问到的四档（16/24/32/48）。少一档的病不是没有图标，而是
    /// `LoadImageW` **拿邻档缩放** —— 16 px 托盘用 24 档缩出来发糊，那种"能看见但难受"
    /// 只有真机目视抓得到（D5 一族），所以在本批把它压成一条盘上可数的断言。
    /// 解析走 ICO 目录的字节布局（header 6 B + 每项 16 B；宽/高字节的 **0 表示 256**）。
    #[test]
    fn the_ico_ships_the_sizes_the_shell_will_ask_for() {
        let raw = include_bytes!("../../../packaging/windows/opet.ico");
        assert!(raw.len() > 6, "ico 太小，连 header 都不齐");
        assert_eq!(&raw[0..2], &[0, 0], "ICO header 的 reserved 必须是 0");
        assert_eq!(&raw[2..4], &[1, 0], "资源类型必须是 1 = icon");
        let count = u16::from_le_bytes([raw[4], raw[5]]) as usize;
        assert!(
            raw.len() >= 6 + count * 16,
            "目录说有 {count} 项，文件装不下"
        );
        let mut sizes: Vec<u32> = (0..count)
            .map(|i| {
                let w = raw[6 + i * 16];
                let h = raw[6 + i * 16 + 1];
                // 方形图标：宽高等于源生成器的构造，若哪天不等，这一格必须有人来问为什么。
                assert_eq!(w, h, "第 {i} 项不是方形：{w}×{h}");
                u32::from(if w == 0 { 256u16 } else { w as u16 })
            })
            .collect();
        sizes.sort_unstable();
        for want in [16u32, 24, 32, 48] {
            assert!(
                sizes.contains(&want),
                "ico 缺 {want} px 档（实有 {sizes:?}）⇒ shell 那一档只能吃缩放"
            );
        }
    }
}

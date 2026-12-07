//! OPet 的 Windows 客户端（设计书 §3.7 / 里程碑 M5 第二批 = 宠物 + 菜单 + 换装）。
//!
//! ## 这一块在整体里的位置
//!
//! `petcore` 给的是**图集格坐标**（[`petcore::PresentationIntent`]），像素、窗口、
//! 光标、DPI 全在客户端（D12）。本 crate 与 `overlay-wayland` 是**并列的两个消费者**，
//! 不互相依赖，共用的是 [`overlay_common`]（`atlas` 预乘 BGRA8 + `accounting` 五档省电口径 +
//! `ui` 那一整层绘制数学 + `dress` 换装判据）—— 这些一旦各家写一份，两平台报出的
//! "这一轮省不省电""屏上这一格该画什么""这一件许不许穿"就不再是同一件事，
//! 而且没有任何东西会为此变红。
//!
//! ⚠️ **本 crate 不实现 [`petcore::render::OverlayBackend`]，而且这不是遗漏**（第 8 步接线时
//! 落实的判定，原先这里写的是"本 crate 是第一个真实现该 trait 的客户端"，那句话是错的）：
//! - `on_pointer(mpsc::Sender<PointerEvent>)` 要求指针事件**异步**投递，而本平台的命中判定
//!   必须**同步**回答（`WM_NCHITTEST` 的返回值就是答案）⇒ 那条签名结构上满足不了。
//! - trait 要求 `Self: Send`，而一个 `HWND` 属于建它的那条消息循环线程。
//! - `set_passthrough(bool)` 是**整窗**开关（设计书 §3.7 给 Win/mac 的那条近似），本平台有
//!   精确的一档（逐点 + alpha 阈值）⇒ 再挂 `WS_EX_TRANSPARENT` 严格更差，而且没有调用者
//!   （实测：整个仓库里 `set_passthrough` 除 `NullBackend` 自己的字段外**零消费者**，
//!   Wayland 客户端也没调）。
//!
//! 所以本平台走自己那条同步派发（[`window::Events`]），两平台共用的是 `overlay-common` 那两份
//! 数学。trait 与平台的这一格不匹配**登记给第 11 步的 §3.7 回写**（Wayland 侧绕开 trait 的
//! 那笔旧债是同一条线的另一端）。
//!
//! ## 模块切法：把 Linux 侧的证据最大化
//!
//! 交叉编译只能证"能编"，证不了"对"。所以能做成**在宿主上就跑**的数学，一律不放进
//! `#[cfg(windows)]`：
//!
//! | 模块 | 点名 OS 类型？ | 宿主上跑到什么程度 |
//! |---|---|---|
//! | [`cli`] | 否 | 全套单元测试（含 USAGE↔parser 双向平权） |
//! | [`stage`] | **否** —— 只碰 `Vec<u8>` | 预乘字节序、alpha 通道命中（阈值边界成对 + 通道错位的假阴性）、`backend_contract.rs` 那四个探针的移植、串格与拖影 |
//! | [`layout`] | 否 | 1.00 / 1.25 / 1.50 三档几何、留白"谁赢了"、px↔逻辑 两个方向的互逆性 |
//! | [`windx`] | 否（`lParam` 的打包与 UTF-16 都只碰 `isize` / `i32` / `Vec<u16>`；入口那个 `isize` 是 `LPARAM` 的本体，第 8 步实测：windows-sys 0.60 的 `LPARAM` **就是** `isize` 而不是指针） | 有符号 `GET_X_LPARAM`、NUL 终止符、零填充字段截断、坏码元 lossy 不 panic |
//! | [`dress`] | **否** —— `Store` / `AssetRoot` / `Atlas` 全跨平台 | **换装那一族的落库与扫盘**：演示态一个字都不写、真库写下而屏上是同一件、库里那一行被删/被手工塞坏的处置、配件三件套的门禁与排序（M5e 把 `Gacha` 从 `app::win` 搬进来，就是为了这一段有读数） |
//! | [`summary`] | **只在两个采集函数里**（`HANDLE` / `FILETIME` / `PROCESS_MEMORY_COUNTERS_EX`，都不点名窗口类型） | **摘要正文全套测例**：三根 grep token、恒 0 档的 inline 标注、"没链进来"不许写成 `0`、占比分母 |
//! | [`settings`] | **否** —— 只搬 `petstore::config` 的那两个字符串与两个环境变量 | **生效值链的装载面**：四个语言码 / 三个动画码写下去再读回来是不是同一个值、reader 落点是 Windows 那条三档阶梯而**不是** unix 链 |
//! | [`probe`] | **只在 `collect` 的 Windows 支里**（`GetModuleHandleW`/`GetProcAddress`/`GetDpiForSystem` + `monitor::enumerate`） | **报表正文与判据全套**：五节顺序、留白那一节复用启动自己那份数学、"读不到"不许写成 `0`、"没有读数"不许写成"解析不到"（托盘那一格的三档）、DPI 档由符号表而不版本号定、判定行那三个独立输入 |
//! | [`tray`] | **否** —— 判定吃 `isize`/`usize`，度量吃 `u32`，菜单吃 `Lang` | **托盘那几样能在宿主上判的部分**：哪个键该开菜单（左/右开，双击/中键/`WM_CONTEXTMENU` 不办）、菜单上是哪五行与它们的字从哪来、图标边长的度量钳位、`.rc`/`.ico` 两枚资产与 Rust 常数的对表（㉘ 起读盘上交付物，像素降采样路已删净）。**点窗口句柄的那一半在 `window.rs`**（`NOTIFYICONDATAW.hWnd`、`Shell_NotifyIconW` 三档、`LoadImageW`、`TrackPopupMenu` 那一带） |
//! | `window` / `monitor` / `app` | **是** | 只到 `cargo check --target x86_64-pc-windows-gnu` |
//!
//! ⚠️ [`dress`] 是这一张表**唯一因"测试看得见"而存在**的新块：`app.rs` 整块 `#[cfg(windows)]`
//! ⇒ 放进去就连一条宿主断言都写不出，而 M5e 那两条判据（"演示态不写库""像素与账同一个动作"）
//! 在 Wayland 侧是靠源级门禁 + 宿主测钉着的（`AGENTS.md` 现场事实第 16 条）。
//!
//! ⚠️ **坐标系这一格是本轮实测出来的平台差别，M6 会重新踩一遍如果我不写下来**：
//! Windows 只需要 px↔逻辑 换算的**一个方向**。命中判定读的是刚交给 `UpdateLayeredWindow`
//! 那块 buffer 的**物理**像素（[`stage::Stage::hit`] 直接收物理 px），拖拽要的是"**物理 →
//! 逻辑**"（[`layout::Frame::stage_to_local`]）；正方向"逻辑 → 物理"在本片
//! **没有生产调用方**，因此 `Frame::cell_to_stage` 立成 `#[cfg(test)]`，用途只有"与逆方向
//! 配成一对可往返验证的换算"。对照 Wayland：`app.rs:5331-5337` 的指针换算就是
//! `surface.pos + e.position`，而 `e.position` 本来就是逻辑 surface 坐标 ⇒ **那个平台
//! 从头到尾没有这一次乘除**。⇒ macOS 大概率与 Windows 同侧（`NSEvent` 给的是 point，
//! 而 point 在不同 API 上逻辑/物理混着），但**这条要 M6 自己量，不要照抄本段**。
//!
//! ⚠️ **规矩：`window.rs` 是本 crate 唯一点名 `HWND` / `UpdateLayeredWindow` 的文件。**
//! 同一条规矩预先写给 M6 的 `overlay-cocoa/src/ns.rs`。理由不是审美：OS 类型一旦散进
//! 业务模块，那些模块就再也拿不回宿主测试里跑，而"拿不回宿主"意味着下一个 bug 要等
//! 有人把它拷到 Windows 机器上才现形。
//!
//! 这一句的范围要读准，别扩大成"本 crate 只有一个文件碰 OS"：**它钉的是窗口与合成那一族**
//! （`HWND`/`UpdateLayeredWindow`/消息循环/`SetCapture`/DPI 上下文 ⇒ 全在 `window.rs`）。
//! `monitor.rs` 点的是 GDI 显示器结构（`HMONITOR`/`RECT`），`summary.rs` 的两个采集函数点的
//! 是进程计数（`HANDLE`/`FILETIME`）—— 两者都**不碰窗口**，且各自整个待在 `#[cfg(windows)]`
//! 里，所以"业务模块拿不回宿主"这条防线没有被削弱：`summary.rs` 的**格式化**部分照样在
//! Linux 上跑（上表那一行）。⇒ 判"有没有破规矩"的方法是问"这个 OS 类型是不是窗口/合成类的"，
//! 不是数文件名。`probe.rs` 同一条判据下是干净的：它查的是"`UpdateLayeredWindow` 这个名字在不在
//! `user32` 的导出表里"（`GetProcAddress` + 字节串）⇒ **读符号存在性，不链接它**，所以它既不碰
//! 窗口，也没有给 DLL 导入表添一个新名字。
//!
//! ⚠️ ㉗ 的托盘按同一条规矩切：[`tray`] 只放**判定与内容**（哪个键该办事、菜单哪几行、图标度量与
//! 资源编号、`.rc`/`.ico` 对表），`NOTIFYICONDATAW`/`HICON`/`Shell_NotifyIconW`/`LoadImageW`/
//! `TrackPopupMenu` 全在 `window.rs` —— 所以托盘这条路**确实**给导入表添了一个名字（`shell32.dll`），
//! 那是"挂得上系统图标"这件事的代价，走的是第 5 步"实测导入表 + 出处写进注释"那条既定流程，不是
//! 照表推算。㉘（2026-12-02）起图标源从屏上像素降采样翻为 exe 内嵌品牌 `.ico`（`LoadImageW` 走
//! 已有的 `user32.dll` ⇒ 导入表不加新名字），`tray.rs` 的降采样数学随之删净。`tray.rs` 里那条
//! `tray_names_no_window_type` 就是这条规矩的自查（零 `HWND` / 零 `windows_sys` / 零 `unsafe`），
//! 而接线那一侧的"一扇门 + 三个 op 各一次"由 `dress.rs` 的
//! `the_tray_is_wired_through_the_same_door` 钉着。
//!
//! ## 范围之外（别在这里找）
//!
//! 已经接进来的是：右键菜单（M5c）、配件换装（M5e）、抽卡 + 结果卡面（M6，见 [`dress`]）、
//! **面板那块面**（M7b：设置页 + 收藏册三本，与菜单互斥，`app.rs` 的 `PanelState` 那一节）、
//! 收藏册上那两格动作（M7c 点名 P4 = `pick_and_wear`、M7d 换本体 P5 = `swap_body` +
//! `--allow-unowned-pets` 转真），以及 **`--lang`/`--motion` 那一条配置链**（M7e：[`settings`]
//! 装载 → 共用层 [`overlay_common::settings`] 那条唯一优先级链 → 点一行当场 `write_ui_key` 写回
//! Windows 那条三档阶梯，退出摘要里那一行 `ui: lang = …` 就是它的生效值）、
//! **`--probe` 那份只读诊断**（M7f：[`probe`] 的五节 = 监视器 / DPI / 留白 / 分层窗口符号 / 托盘符号，
//! 答的是"这台机器画得出分层窗口的宠物吗"，而不是"这里有没有 layer-shell"）、
//! **托盘那面图标**（㉗ 落地、㉘ 换线：[`tray`] 的判定与资产 + `window.rs` 的注册与原生菜单，
//! 图标 = exe 内嵌品牌 `.ico`（与快捷方式 / 资源管理器同源），
//! 左/右键都开那张**只有现有标签**的菜单，动作与屏上菜单同一派发门）。
//! **屏上从此没有"点了不会办事"的格子。**
//! 剩下的是 [`probe`] 在真机上的那一轮读数（M7f 的**代码**已落地，四格读数在 Wine/Win11 上还欠）
//! 与安装面：NSIS 安装包、`opet ctl` 控制面、命中滞回
//! —— 用户 2026-11-21 第 2 条拍板把最后一族排除在那一批之外。它们的**命令行入口也没有**，而且不是
//! 忘了：[`cli`] 里那张 `REFUSED` 表逐条点名理由，绝不"能解析、没人读"
//! （`--cell` 那一族假开关是本项目登记过的债）。

pub mod app;
pub mod audio;
pub mod cli;
pub mod dress;
pub mod layout;
// ㊿ 装机面唯一的一扇网窗（系统 WinHTTP）。**不加 `#[cfg(windows)]`**：拆址与两条尺在宿主
// 也要能编能测（`cli.rs`/`stage.rs`/`layout.rs` 那条切模块的理由），FFI 那半在文件内部各归
// `#[cfg(windows)]`，宿主那边只剩一句会讲真话的桩。
pub mod net;
pub mod probe;
pub mod settings;
pub mod stage;
pub mod summary;
pub mod tray;
pub mod windx;

#[cfg(windows)]
pub mod monitor;
#[cfg(windows)]
pub mod window;

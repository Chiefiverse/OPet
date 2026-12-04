//! 菜单/结果卡的**纯逻辑**：布局、命中、定位、按钮分派、动画相位表、展示行。
//! 这里不许出现任何 wayland 类型 —— 全部函数吃整数/坐标、出矩形与表，headless CI 必绿。
//! 接线在 `app.rs`（`MenuState`），像素落在 `draw_menu`。

use petcore::gacha::Rarity;

use crate::l10n::{self, Key, Lang};
use crate::settings::Motion;
use crate::text;

/// 可点的菜单项。余额行是信息，不进命中表。
///
/// ⚠️ `Lang`（语言行）**不在任何一页的行带里**，但**能被命中** —— 它走 [`footer`] 那一块
/// 单独的矩形，好让"三行行带 + 缝隙不命中"那条证明一行不动（§4.4）。`Page`（标题条）同理
/// 走 [`header`]：它是**跨页的翻页控件**，不属于任何一页。
/// 新增项会让 `on_menu_press` 的 `match` 因穷尽性编译不过 ⇒ 漏分派不可能静默。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    // ── 盲盒页 ──
    Pull1,
    Pull10,
    Close,
    // ── 动作页 ──
    Walk,
    Run,
    Jump,
    // ── 其它页 ──
    Climb,
    /// 派发一次性叠层动画（真机 2026-11-28 判词后由「暂停」位替换而来，批2 简单档）：
    /// 走面板「跳舞」行同一个 `App::send_one_shot` 判定口 ⇒ 没烘 dance 的包点了静默不动作，
    /// 不产生假状态。以后升级 = 动作组 + 「更多…」子页（用户 2026-11-28 拍板「以后再升级」）。
    Dance,
    Quit,
    // ── 换装页 ──
    /// 换到配件库里的下一件。**只在内存里挪一个下标**：没穿 ⇒ 什么都不重画；穿着 ⇒ 当场
    /// 换成新选那件（一次释放 + 一次解码，内存档 M1 的"一次一件"不因此变成"一次两件"）。
    /// 配件**由菜单选**而不是由命令行选 ⇒ 命令行只说"用哪个库"，具体穿哪件是屏上的活。
    NextOutfit,
    /// 把当前选中的那件叠上去（内存档 M1 = 一次一件 ⇒ 配件 sheet 到这一步才解码）。
    Equip,
    /// 丢掉配件、把穿透轮廓换回本体那份。
    Unequip,
    // ── 收藏册页 ──
    /// 点它 = **开出收藏册面板的「已获得」那一屏**（"每档各拥有几种 / 共几种 + 重复 + 碎片"）。
    /// **纯读**：不掷骰、不花钱、不改库。stderr 逐字 echo 屏上那几行 ⇒ 屏与日志同一个口径。
    Owned,
    /// 点它 = 开出面板的「还缺」那一屏。名字来自 catalog ⇒ 这些字**已经在子集里**
    /// （`everything_the_ui_can_render_is_in_the_codes_list` 那条门禁把 catalog 也纳进去了）。
    /// 这一行的宽度是**量出来的**（`App::Gacha::missing_lines` + [`crate::panel::ROW_TEXT_W`]）：
    /// 装不下的名字折成 `+N 更多`，而不是让 `fit` 收成一个 `…` —— 那会让人以为"缺的就这些"。
    Missing,
    /// 点它 = 开出面板的「最近」那一屏（读 `gacha_pull`，一个字都不写）。条数 = 一屏装得下的
    /// 那五行（[`crate::panel::MAX_ROWS`] 减一，第六格固定是 `Close`）。
    Recent,
    // ── 设置页 ──
    /// 点它 = **开出设置面**。这一行自己的字不含档位，所以 `full → reduce → off` 那个循环
    /// 交给面板上的 `Motion` 格（它同时**写回 `config.toml`**，见 [`Self::Lang`] 那条）。
    MotionTier,
    /// 点它 = 把公示概率那五行送进面板。读的是 `rates.json` 那份**引擎推导**的公示（不掷骰 ⇒
    /// 这一行跟"这次抽到了什么"无关，它读的是"承诺了什么"），而且**不碰库**（`ensure_gacha`
    /// 都不需要 —— 内存档的玩家同样要看公示）。
    Rates,
    /// 点它 = 跑一遍审计链复核，把结论两行送进面板。`Store::verify` 只读 ⇒ 这一行不需要确认
    /// 步骤，这也是它进设置页而 `redeem_ssr` **不进**的唯一分界：后者花掉 120 碎片不可回退，
    /// 而这块 surface 没有对话框（D14）。⚠️ 链头在屏上只是**前缀**（64 位十六进制装不进
    /// 216 px 那一格），完整的那一份权威出处是 `opet audit verify`。
    Verify,
    // ── 不属于任何一页的控件 ──
    /// 标题条：点一下换到下一页。它画的字来自 [`MenuPage::header_text`]，不来自 [`Self::label`]。
    Page,
    /// Windows 托盘菜单第 4 行（2026-12-02 真机轮用户拍板「只改托盘第4行」）：点它 = 直接开
    /// 设置面板。它**不进任何屏上页**（屏上那条仍是 `MotionTier`「抽卡动画」—— 2026-11-04
    /// 判词口径），因为托盘没有翻页、一行就该说清"打开的是整个设置面"而不是其中一格。
    /// 标签复用 [`Key::PageSettings`] ⇒ 字体净 0；与页名同字不违
    /// `no_two_menu_names_are_the_same_word_in_any_locale`（那条只扫页行，这一项不在页行里）。
    Settings,
    /// 点一下循环 zh→en→ja→ko，**并且当场写回 `config.toml`**（拍板④「设置功能……并实现
    /// 功能」）。旧文档那句"只改本进程、不写回（§7-R15）"已作废：它说的是"只有自写的平坦
    /// reader"那个年代 —— 读改写会把用户注释刷平。`petstore::config::write_ui_key` 换掉了
    /// 那个前提（`toml_edit` 保住 decor 与不认识的段，落盘前后各用**我们自己的** reader
    /// 判一遍）。写回失败**不**回滚本进程已生效的那一档，只在错误行与 stderr 出声
    /// （`App::persist_ui_key`）；`--lang` 高于文件那条链一个字没改。
    Lang,
}

impl MenuItem {
    /// 卡片上显示的字。**唯一来源是 `l10n`**，这里一个字面量都不写（写了就绕过
    /// `everything_the_ui_can_render_is_in_the_codes_list` 那对字体门禁）。
    /// 语言行返回 `语言 中文` 这种"标签 + 当前语言的自名"（理由见 [`l10n::lang_row`]：
    /// 看不懂当前语言的人恰恰最需要点它）。
    pub fn label(self, lang: Lang) -> String {
        match self {
            Self::Pull1 => lang.t(Key::Pull1).to_string(),
            Self::Pull10 => lang.t(Key::Pull10).to_string(),
            Self::Close => lang.t(Key::Close).to_string(),
            Self::Walk => lang.t(Key::Walk).to_string(),
            Self::Run => lang.t(Key::Run).to_string(),
            Self::Jump => lang.t(Key::Jump).to_string(),
            Self::Climb => lang.t(Key::Climb).to_string(),
            Self::Dance => lang.t(Key::Dance).to_string(),
            Self::Quit => lang.t(Key::Quit).to_string(),
            Self::NextOutfit => lang.t(Key::NextOutfit).to_string(),
            Self::Equip => lang.t(Key::Equip).to_string(),
            Self::Unequip => lang.t(Key::Unequip).to_string(),
            Self::Owned => lang.t(Key::Owned).to_string(),
            Self::Missing => lang.t(Key::Missing).to_string(),
            Self::Recent => lang.t(Key::Recent).to_string(),
            Self::MotionTier => lang.t(Key::MotionTier).to_string(),
            Self::Rates => lang.t(Key::Rates).to_string(),
            Self::Verify => lang.t(Key::Verify).to_string(),
            Self::Lang => l10n::lang_row(lang),
            Self::Settings => lang.t(Key::PageSettings).to_string(),
            // **空串是故意的，不是一个待填的洞**：标题条上画的是"页名 + 页码"，那是**当前页**
            // 的函数而不是**这一项**的函数 ⇒ 正解在 [`MenuPage::header_text`]。这里随便返回
            // 一个页名就是在给一个并不存在的状态写字。行带循环只吃 [`layout`]，所以
            // [`crate::card::paint`] 从不走这条路 —— 真有人接上它，画出来是一行空白，
            // 出图过眼当场看得见，比"画出一个错页名"诚实。
            Self::Page => String::new(),
        }
    }
}

/// 菜单的页。**"每页恒三行"从此是类型层面的事实**（[`Self::rows`] 返回 `[MenuItem; 3]`），
/// 不再靠一条 `assert_eq!(rows.len(), 3)` 祈祷。
///
/// 为什么只能分页而不能加行：卡片是 **240×150 固定尺寸**（那两个数由结果卡的排版契约定，
/// 不是给菜单留的余地），而行带算术是 `ROW_STEP 30 × 3 + HEAD_H 22 + PAD 8 = 116`，footer 从
/// 124 起 ⇒ 只剩 8 px 气，**第四行物理放不下**（`footer_is_below_the_rows_and_inside_the_card`
/// 守的就是这个下界）。把卡片拉长会同时改 input region 与 `placement` ⇒ §4.4 那条硬约束。
///
/// [`Self::ALL`] 的顺序**就是**翻页顺序，也是标题条上页码的顺序（两处共用同一个
/// [`Self::index`]，所以改了顺序不会让"翻页指向哪儿"和"页码写着几"分家）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuPage {
    /// 盲盒：抽一次 / 十连 / 关闭。**右键落地的默认页** ⇒ "右键就想要抽卡"这个习惯没改。
    Gacha,
    /// 动作：走路 / 跑步 / 跳跃。
    Action,
    /// 其它：爬墙 / 跳舞 / 退出。退出不在第一页 ⇒ 误触退出至少要两次点击（翻页 + 点行），
    /// 而翻页本身点错免费（循环）。
    Misc,
    /// 换装：换一件 / 穿上 / 脱下。三行**都真做事**，而"回到第一页"这件事交给标题条
    /// ⇒ 不再占一行。
    /// ⚠️ 它**不再**是"下一页就是首页"的那一页（六页里那一格现在是 [`Self::Settings`]），
    /// 这句话的唯一用途曾经是解释"为什么没有第四行是返回"，而 `MenuItem::Back` 已经删了。
    Dress,
    /// 收藏册：已获得 / 还缺 / 最近。三行**全是读**（读 owned、读 catalog−owned、读账本尾 N 条），
    /// 所以这一页没有"要不要确认"这个问题：按下去只可能多打几行 stderr，不可能花钱、
    /// 不可能改库、不可能抽卡。
    Collection,
    /// 设置：动画 / 概率 / 复核。**明确不含**两件事，因为它们不是"一行字"能诚实表达的：
    /// ① 保存设置到 `config.toml`（要 `toml_edit` writer，§9.2 第 19 条，还没建）；
    /// ② 兑换 SSR（花 120 碎片不可回退，而这块 surface 没有对话框 ⇒ D14）。
    /// 语言**也不在这一页** —— 它在 footer（`MenuItem::Lang`），复制一份进 rows 就是
    /// `no_item_lives_on_two_pages` 那条门禁防的那个形状。
    Settings,
}

impl MenuPage {
    pub const ALL: [Self; 6] = [
        Self::Gacha,
        Self::Action,
        Self::Misc,
        Self::Dress,
        Self::Collection,
        Self::Settings,
    ];

    /// 循环到下一页（`Settings → Gacha` 回卷）。
    pub fn next(self) -> Self {
        match self {
            Self::Gacha => Self::Action,
            Self::Action => Self::Misc,
            Self::Misc => Self::Dress,
            Self::Dress => Self::Collection,
            Self::Collection => Self::Settings,
            Self::Settings => Self::Gacha,
        }
    }

    /// 在 [`Self::ALL`] 里的下标。页码 `n/N` 的 `n` 由它 + 1 得出 ⇒ 顺序与页码不可能漂移。
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&p| p == self)
            .expect("ALL 覆盖全部页")
    }

    /// 这一页的三行。长度 3 是**类型**，不是断言。
    pub fn rows(self) -> [MenuItem; 3] {
        match self {
            Self::Gacha => [MenuItem::Pull1, MenuItem::Pull10, MenuItem::Close],
            Self::Action => [MenuItem::Walk, MenuItem::Run, MenuItem::Jump],
            Self::Misc => [MenuItem::Climb, MenuItem::Dance, MenuItem::Quit],
            Self::Dress => [MenuItem::NextOutfit, MenuItem::Equip, MenuItem::Unequip],
            Self::Collection => [MenuItem::Owned, MenuItem::Missing, MenuItem::Recent],
            Self::Settings => [MenuItem::MotionTier, MenuItem::Rates, MenuItem::Verify],
        }
    }

    /// 页名的文案键。
    pub fn key(self) -> Key {
        match self {
            Self::Gacha => Key::PageGacha,
            Self::Action => Key::PageAction,
            Self::Misc => Key::PageMisc,
            Self::Dress => Key::PageDress,
            Self::Collection => Key::PageCollection,
            Self::Settings => Key::PageSettings,
        }
    }

    /// 标题条**左端**的字：页名 + ASCII 页码（`盲盒 1/6`）。分母取 [`Self::ALL`] 的长度 ⇒
    /// 加一页不会留下一个没人改的 `3`。
    ///
    /// 页码是"标题条是个控件"的**唯一**视觉线索 —— 这块 surface 不吃键盘、没有 hover、
    /// 换不了 cursor 形状（D14），所以只能把线索画在字上（§9.2 第 14 条那一族）。
    /// 右侧已被碎片/演示占住 ⇒ 页码跟在页名后面，不另起一行。
    /// `n/N` 全 ASCII ⇒ 零字体成本，这条由 `header_page_indicator_is_ascii_only` 钉住。
    pub fn header_text(self, lang: Lang) -> String {
        format!(
            "{} {}/{}",
            lang.t(self.key()),
            self.index() + 1,
            Self::ALL.len()
        )
    }

    /// [`Self::header_text`] 再加一枚**开发态豁免**记号（`帽子 4/6 *`）。
    ///
    /// 只有 [`Self::Dress`] 会画：豁免改变的是那一页的候选表，别的页挂星号等于撒谎。
    ///
    /// 为什么是一个 `*` 而不是一句四语文案：`*` = **U+002A 已在字体子集清单里**
    /// （`crates/overlay-common/assets/fonts/ui-codepoints.txt`）⇒ 零重裁成本，而新增非 ASCII
    /// 字要走那条"一处四常数联动"（`l10n.rs` → `subset_font.py` → `text.rs` 字节数 +
    /// `FONT_SHA256` + `NOTICE`，AGENTS.md 事实 8，历史上红过一次才看清）。
    /// 先例 = 页码 `n/N`：同一理由、同一条 ASCII 门禁（[`header_page_indicator_is_ascii_only`]）。
    pub fn header_text_marked(self, lang: Lang, marked: bool) -> String {
        match (self, marked) {
            (Self::Dress, true) => format!("{} *", self.header_text(lang)),
            _ => self.header_text(lang),
        }
    }
}

/// 一个可点矩形（菜单 surface 的 **logical** 坐标，与 margin/region 同口径，物理换算只在 draw 层）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemRect {
    pub item: MenuItem,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl ItemRect {
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x as f32
            && px < (self.x + self.w) as f32
            && py >= self.y as f32
            && py < (self.y + self.h) as f32
    }

    pub const fn as_rect(self) -> RectI {
        RectI::new(self.x, self.y, self.w, self.h)
    }
}

/// 卡片尺寸（logical px）。取菜单态与结果卡两者的最大需求，动画期不重建 surface。
///
/// 宽度由**排版契约**定，不是拍的：结果卡一行最宽的形状是"档位 + 物品名 + 尾标"，而物品名
/// 现在是 catalog 里的**中文名**（`SSR 蓝帽 新`），拉丁语系的标签更长（en 的
/// `+999999 shards`、`Balance 9,999,999`）。⇒ 预算单位必须是**像素**而不是字符数：
/// CJK 每字 ≈1 em、拉丁字母窄得多，按字数截必然一边宽一边窄（§4.5）。
/// 由 [`MAX_LINE_PX`] 与 [`line_width`] 给，逐 locale × 逐档由 `every_locale_fits_the_card` 量。
/// ⚠️ 上一版这里写的是 180 + 20 字符，证明用的是"物理 scale 2"，也就是**只在 1.5× 屏上**
/// 成立（270 物理像素刚好够）；换到 1× 屏就是 240 > 180 直接切字。排版预算必须和显示器
/// 缩放无关，否则门禁绿着、字却被裁了 —— 又是"看起来对、其实说谎"那一族。
/// 这条口径现在由 `report_budget_is_scale_independent` 钉住（同一句话在 1×/1.5×/2× 上
/// 截在同一个字上）。
pub const CARD_W: i32 = 240;
pub const CARD_H: i32 = 150;

/// 降级字模（`font.rs`，5×7 ASCII 位图）的逻辑字号：**逻辑**像素/字模像素。
/// 只有 [`crate::text::face`] 拿不到字体资产时才会用到它（那条路径在 CI 里被
/// `text.rs::face_is_available` 与 `tests/font_assets.rs::subset_is_within_budget_pinned_and_cff`
/// 拦住，永远不执行）。留着的理由不是整洁，
/// 是硬约束 3「宠物崩溃不能影响桌面」：字体资产出事只能不画字/画丑字，不能炸进程。
pub const TEXT_PX: i32 = 2;

/// 行几何：左右留边 8，顶部信息行占 22，行高 26，**行步进 30**（26 高 + 4 缝）。
/// 步进必须大于行高，否则相邻行矩形相交 ⇒ `hit_test` 的"缝隙不命中"与"两处重叠"全塌。
/// 这四个数是 `layout` 与 `draw_menu` 共用的唯一排版口径，draw 层不许再算一份。
pub const PAD: i32 = 8;
pub const HEAD_H: i32 = 22;
pub const ROW_H: i32 = 26;
pub const ROW_STEP: i32 = 30;
/// 结果卡行步进（logical）：字体度量给的行高是 16（`line_height(px) == px` 是 ab_glyph 的
/// 缩放语义恒等式，见 `text::LOGICAL_PX` 那段），留 2 leading。
pub const LINE_STEP: i32 = 18;

// ───────────────────────── 版式（`UI_REDESIGN_V2` §4.5） ─────────────────────────
//
// 这四个数**只在这里定义**：`card.rs` 画圆角/强调条/色带全部从这里取。理由与行带常量同源
// —— 画的圆角半径和断言里用的半径如果是两处各写一份，就会有一处改了另一处没改，而
// "卡片四角是圆的还是方的"这种事只有出图过眼才看得见（判据①）。

/// 底板与色带的圆角半径（logical px）。
pub const CORNER: i32 = 3;
/// 行底（菜单项 / 结果卡明细）的圆角半径（logical px）。
pub const ROW_CORNER: i32 = 2;
/// 菜单行左端的强调条宽（logical px）。它**挤占文字预算** ⇒ 标签要走 [`fit_to`]，
/// 这条由 `menu_row_labels_fit_the_accent_indent` 逐 locale 量。
pub const ACCENT_W: i32 = 3;
/// 强调条与标签之间的留白（logical px）。
pub const ACCENT_GAP: i32 = 4;

/// 结果卡的**档位色带**：满宽、贴卡片顶边，装第一行（`{n} 抽 最高 {tier}`）。
///
/// 为什么满宽而菜单标题行只到 `CARD_W − 2×PAD`：档位是这一屏唯一要一眼读出的东西，
/// 而"一条有底色的带"比"一行彩色字"读得快得多（N 与 R 的差别不该靠认字）。带色 =
/// `anim_spec(best).color`，**墨色由带色算**（`ink_on`），这是上一轮"白字压金底"那条坑的
/// 正面教训扩到 reveal 态。
///
/// 顶边的 1 px 描边由 `card.rs` **后画**（描边画在内容之上）⇒ 满宽不会把描边吃掉。
pub fn band() -> RectI {
    RectI::new(0, 0, CARD_W, HEAD_H)
}

/// 结果卡行高（logical）：等于字体行高，**不是**行步进（行步进是 18，含 2 leading）。
pub const REVEAL_ROW_H: i32 = LINE_STEP - 2;

/// 结果卡第一行明细的顶边（logical）= 色带底 + 4 px 气。
pub const REVEAL_TOP: i32 = HEAD_H + 4;

/// 结果卡的明细行矩形（**不含**色带）：`MAX_REPORT_LINES − 1` 行，从 [`REVEAL_TOP`] 起按
/// [`LINE_STEP`] 排。带 + 这些行 = `report_lines` 给出的全部行，一一对应。
///
/// 为什么 draw 层要从这里取而不是自己 `PAD + i*STEP` 循环：`report_lines` 在 `Burst` 相位
/// 也会被调用并随 `MenuAnim` 烤进字符串，而**色带只装第 0 行**这个约定一旦在两个模块各写
/// 一遍，就会出现"明细从第 0 行开始 ⇒ 第一行被画两次（一次带上一次行）"。
pub fn reveal_rows() -> Vec<RectI> {
    (0..MAX_REPORT_LINES - 1)
        .map(|i| {
            RectI::new(
                PAD,
                REVEAL_TOP + (i as i32) * LINE_STEP,
                CARD_W - 2 * PAD,
                REVEAL_ROW_H,
            )
        })
        .collect()
}

/// 底部语言行的几何：`124..140`，**右对齐**（`draw` 层按 `measure` 反推 x）。
///
/// 为什么是 16 高：`line_height(16) == 16`，而底部带 `116..150` 只有 34 px —— 两行加间隙要
/// 40 px 装不下。这是算术不是审美（§4.4）。为什么从 124 起：三行的最后一行底边在
/// `PAD + HEAD_H + 2*ROW_STEP + ROW_H = 116`，留 8 px 气 ⇒ 语言行与行带**不相交**，
/// 这条由 `footer_is_below_the_rows_and_inside_the_card` 钉住（写成 122 时那个"气"实测只有
/// 6 px，断言当场红了 ⇒ 常量按证明改，不是按记忆改）。
pub const FOOTER_Y: i32 = 124;
pub const FOOTER_H: i32 = 16;
/// 语言行与错误行同行带，两者之间必须留的气（logical）。错误行左对齐、语言行右对齐。
pub const FOOTER_GAP: i32 = 8;

/// 语言行的矩形（**不**在 [`layout`] 的三行里，但在 [`rects`] 的命中表里）。
pub fn footer() -> ItemRect {
    ItemRect {
        item: MenuItem::Lang,
        x: PAD,
        y: FOOTER_Y,
        w: CARD_W - 2 * PAD,
        h: FOOTER_H,
    }
}

/// 菜单行左端的**强调条**矩形（logical）。
///
/// 它画在行底块**内侧**、离左边 `ROW_CORNER` ⇒ 不与圆角弧相切，否则一根顶到边的方条会把
/// 圆角行底的左上/左下两个角填回直角（那种错只有出图过眼看得见，像素计数全绿）。
///
/// ⚠️ 这是 **draw 用的矩形，不是命中用的**：`rects()` / `hit_test` 仍然按整行算 ⇒
/// "点在强调条上"和"点在行里"是同一件事，input region 语义一个字都没变（§4.4 那条硬约束）。
pub fn accent_bar(row: RectI) -> RectI {
    RectI::new(
        row.x + ROW_CORNER,
        row.y + ROW_CORNER,
        ACCENT_W,
        row.h - 2 * ROW_CORNER,
    )
}

/// 行底**里面**的文字矩形（logical）：左右各 `PAD / 2` 的气。结果卡明细行用它。
///
/// 为什么气是 4 而不是 8：行底本身已经从 `PAD` 起，再来一个 `PAD` 会把 CJK 明细挤到
/// 208 逻辑 px，而 `every_locale_fits_the_card` 量过的最宽行是按 224 预算**预截**过的 ⇒
/// 再截一次会在本来放得下的行上凭空补一个 `…`。4 px 是"圆角行底不吞笔画"的最小气。
pub fn row_text(row: RectI) -> RectI {
    RectI::new(row.x + PAD / 2, row.y, (row.w - PAD).max(0), row.h)
}

/// 菜单行里**文字**的矩形（logical）= [`row_text`] 再让出左端的强调条。
///
/// 强调条挤占的是**文字预算**，所以标签必须按这个矩形走 [`fit_to`]，而
/// `menu_row_labels_fit_the_accent_indent` 逐 locale × 逐档量"最坏的那个标签还装得下吗"。
/// 这条是新几何**自己引入**的风险（§3 第 6 条：目录名字最长 3 字，但 en/ja/ko 的菜单项比中文宽），
/// 不量就是"版式改了、预算没改"那一族。
pub fn label_rect(row: RectI) -> RectI {
    let t = row_text(row);
    let indent = ACCENT_W + ACCENT_GAP;
    RectI::new(t.x + indent, t.y, (t.w - indent).max(0), t.h)
}

/// 第 `i` 行的矩形。**行带算术逐字从旧的 `MenuItem::rect()` 搬来** ⇒ 分页一个像素都没动
/// 行带几何，改的只是"哪三项占这三行"。`layout` / `hit_test` / `draw` 仍共用这一份真相源。
pub fn row_rect(i: usize, item: MenuItem) -> ItemRect {
    ItemRect {
        item,
        x: PAD,
        y: PAD + HEAD_H + (i as i32) * ROW_STEP,
        w: CARD_W - 2 * PAD,
        h: ROW_H,
    }
}

/// 标题条的矩形 = **翻页控件**。占的就是画标题的那一条（`PAD..PAD + HEAD_H`）。
///
/// 它能被点而 input region **一个字都不用改**：菜单整块 surface 的 region 一直是整张卡片
/// 矩形（`app.rs` 的 `region.add(0, 0, logical)`），标题条本来就在这块里面。
/// 与行带的关系是"恰好相接、不相交"（`header` 底边 = `PAD + HEAD_H` = 第 0 行顶边），
/// 这条由 `page_switch_is_the_header_and_hits_nothing_else` 用现成的 [`overlaps`] 量着。
pub fn header() -> ItemRect {
    ItemRect {
        item: MenuItem::Page,
        x: PAD,
        y: PAD,
        w: CARD_W - 2 * PAD,
        h: HEAD_H,
    }
}

/// 当前页的三行行带。`layout` 与 `hit_test` 是唯一的真相源，`card.rs` 画矩形、`app.rs`
/// 判命中都从这张表取，不许各处再算一份。
pub fn layout(page: MenuPage) -> Vec<ItemRect> {
    page.rows()
        .iter()
        .enumerate()
        .map(|(i, &it)| row_rect(i, it))
        .collect()
}

/// 命中表 = 三行 + 语言行 + 标题条。语言行走 [`footer`]、标题条走 [`header`]，所以行带的
/// 四个常量与"缝隙不命中"那条证明（`hit_test_hits_centers_and_misses_gaps_and_margins`）
/// 一行没动。
///
/// ⚠️ **顺序是有约束的：footer 必须留在下标 3**。`the_card_phase_opens_no_row_to_the_pointer`
/// 里那句 `centers[3] == 语言行` 是第五条缺陷验收的对照之一；把标题条插在中间会让那个索引
/// 漂移成"指向另一个东西"，而**断言照样绿**（它比的仍是 `centers[3]`）⇒ 新项一律**追加在尾**。
pub fn rects(page: MenuPage) -> Vec<ItemRect> {
    let mut v = layout(page);
    v.push(footer());
    v.push(header());
    v
}

/// 菜单-local logical 坐标 → 命中的项。缝隙、边距、行外一律 None。
/// 布局表由调用方持有（`MenuState` 建一次存着），不在热路径上反复重算。
///
/// ⚠️ **这是纯几何命中，不给相位把关** —— 分派点击的调用方要走 [`press`]，不然
/// "卡片挡在行带上那段时间"照样能点着底下的行（2026-10-28 真机报出来的缺陷，见那儿）。
pub fn hit_test(rects: &[ItemRect], at: (f32, f32)) -> Option<MenuItem> {
    rects
        .iter()
        .find(|r| r.contains(at.0, at.1))
        .map(|r| r.item)
}

/// **唯一许可分派点击的入口**：命中 + 相位把关。开箱（`Burst`/`Reveal`）那段时间返回 `None`。
///
/// 为什么必须在命中这一步、而不是在每个 `match` 分支里各问一遍：这块 surface 是**同一张
/// 240×150**，三个行项、语言行与标题条的命中矩形**整个落在结果卡底下**（reveal 态由
/// `card::paint` 重画全卡，那一屏上"抽一次/十连/关闭"和页名根本没被画出来）。而 [`hit_test`]
/// 用的是静态表 ⇒ 画不出来的东西照样能命中。真机症状（用户 2026-10-28 报）：**结果卡还没关
/// 就去点它，点的位置像哪一行就执行哪一行的功能 ⇒ 看着一张结果卡又能顺手抽掉十次**。
///
/// 这不是新立的规矩，是**补上一条已经写了但只执行了四分之一的规矩**：`MenuAnim::is_busy`
/// 的注释原话是"菜单项这段时间不该被点"，而落地时只有 `MenuItem::Lang` 那一路问了它
/// （当时的理由"画不出来的东西不许可点"对当时那四个矩形全都成立）。⇒ **一个"该不该"的判断
/// 放在分派侧 = 每加一项就要记得问一遍；放在命中侧 = 结构上问不到就点不着。**
/// 分页把命中表从 4 张加到 5 张（多了标题条）而这里**一个字没加**，正是这条修法买来的东西：
/// 新控件自动被同一个闸门管着，门禁 `the_card_phase_opens_no_row_to_the_pointer` 逐格验收。
///
/// 关菜单这段时间怎么走？两个既有路径都还在：**再右键**翻转菜单（D14）、或者等 dwell
/// 放完自动回到 `Menu` 相位（N/R/SR/SSR = 90/100/130/180 tick）。不加"点卡片跳过动画"，
/// 那是新功能、要另拍板。
pub fn press(rects: &[ItemRect], at: (f32, f32), anim: &MenuAnim) -> Option<MenuItem> {
    if anim.is_busy() {
        return None;
    }
    hit_test(rects, at)
}

/// 整数矩形（logical），用于定位与重叠判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
}

/// 同层两块 surface 的堆叠序在合成器侧不稳定 ⇒ 用"矩形不相交"消除命中歧义与视觉压盖。
pub fn overlaps(a: RectI, b: RectI) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// 菜单摆位：优先宠物右侧 → 左侧 → 上方 → 下方。每个候选**先 clamp 进 output**（保证出屏
/// 不可能），再判是否与宠物相交；第一个不相交的胜出。首选被 clamp 后仍与宠物重叠是常见情况
/// （宠物贴角时），所以"按原始坐标判 inside 再整体失败 → 退到 clamp 的首选"那种写法会留下
/// 重叠 —— 实测在 1280×720 的右下角宠物上就重叠了。
/// 四档 clamp 后全都避开不了（output 比宠物+菜单还小这类病态）才返回 clamp 后的首选：
/// 宁可短暂相交，也不许菜单出屏。
/// 返回值是菜单 surface 左上角的 output **局部 logical 坐标**（layer-shell margin 口径）。
pub fn placement(pet: RectI, out: RectI) -> (i32, i32) {
    const GAP: i32 = 6;
    let candidates = [
        RectI::new(pet.x + pet.w + GAP, pet.y, CARD_W, CARD_H),
        RectI::new(pet.x - GAP - CARD_W, pet.y, CARD_W, CARD_H),
        RectI::new(pet.x, pet.y - GAP - CARD_H, CARD_W, CARD_H),
        RectI::new(pet.x, pet.y + pet.h + GAP, CARD_W, CARD_H),
    ];
    let mut first = None;
    for c in candidates {
        let c = clamp(c, out);
        if first.is_none() {
            first = Some(c);
        }
        if !overlaps(c, pet) {
            return (c.x, c.y);
        }
    }
    let c = first.expect("candidates 非空");
    (c.x, c.y)
}

/// 把卡片矩形收进 output（output 比卡片小时左上角贴 output 原点，溢出不可避免）。
fn clamp(c: RectI, out: RectI) -> RectI {
    let x = c.x.min(out.x + out.w - CARD_W).max(out.x);
    let y = c.y.min(out.y + out.h - CARD_H).max(out.y);
    RectI::new(x, y, CARD_W, CARD_H)
}

/// `linux/input-event-codes.h` 的三个鼠标键。**顺序是 左→右→中**，不是"左中右"：
/// `BTN_LEFT=0x110`、`BTN_RIGHT=0x111`、`BTN_MIDDLE=0x112`。
/// 写成具名常量而不是把十六进制直接摊进 match，是因为本文件曾经把 0x111/0x112
/// 对调过 —— 真机上表现为"右键打不开菜单"，而单测当时**全绿**（测试和实现抄了
/// 同一份误解）。⇒ 键位这种外部 ABI 只能引用具名事实，不能凭印象排序。
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// 原始按键码 → 契约按钮（其余键不上报）。
pub fn button_from_raw(code: u32) -> Option<petcore::render::Button> {
    match code {
        BTN_LEFT => Some(petcore::render::Button::Left),
        BTN_RIGHT => Some(petcore::render::Button::Right),
        BTN_MIDDLE => Some(petcore::render::Button::Middle),
        _ => None,
    }
}

/// 宠物 surface 上一次 Press 该怎么处置。右键**绝不进双击计时**（那会污染左键 `DoubleTap`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetPressAction {
    /// 记时并可能判双击（仅左键）。
    StartDragOrDoubleTap,
    /// 开/关菜单。
    ToggleMenu,
    /// 视而不见（中键、侧键）。
    Ignore,
}

pub fn pet_press_disposition(button: u32) -> PetPressAction {
    match button_from_raw(button) {
        Some(petcore::render::Button::Left) => PetPressAction::StartDragOrDoubleTap,
        Some(petcore::render::Button::Right) => PetPressAction::ToggleMenu,
        _ => PetPressAction::Ignore,
    }
}

/// 右键 = 翻转可见性（关 → 开、开 → 关）；其余键不动菜单。
pub fn menu_toggle_for(button: u32, currently_open: bool) -> bool {
    match pet_press_disposition(button) {
        PetPressAction::ToggleMenu => !currently_open,
        _ => currently_open,
    }
}

/// 菜单 surface 上，哪些键算"点项"。**只有左键**：右键在宠物那块是开关，落进菜单里
/// 若也激活项，"想关掉菜单而点到 PULL 10"就会顺手抽一次；中键同理一律不理。
pub fn menu_press_activates(button: u32) -> bool {
    button == BTN_LEFT
}

/// 指针被取消（Leave / remove_capability）时是否要当场按 Release 收尾。
/// M4 的 P0：不收尾 ⇒ `drag` 永久为真 ⇒ input region 常驻整块实心矩形吞点击。
pub fn pointer_lost_should_end_drag(dragging: bool) -> bool {
    dragging
}

/// 看门狗到期：合成器 `frames` 帧没有回 frame 回调就要强制解锁并补投。
/// 纯谓词，把魔数 `3` 钉在这里而不是散在状态机里（完整活体故障注入仍是 M4 的账）。
pub fn watchdog_expired(pending_frames: u64, limit: u64) -> bool {
    pending_frames >= limit
}

/// 每档稀有度的开箱动画规格（tick @60Hz）。档位越高越夸张，SSR 额外整卡白闪。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimSpec {
    pub burst_ticks: u32,
    pub dwell_ticks: u32,
    /// 主色，0xRRGGBB。
    pub color: u32,
    pub white_flash_ticks: u32,
}

pub const SSR_FLASH_TICKS: u32 = 2;

/// `full` 档的原始规格 = **用户已经签收过的那套像素**（2026-10-25 真机判过："burst 和结果卡
/// 都看见了，SSR 是黄色"）。`anim_specs_are_monotonic_and_ssr_flashes` 把这四个数字逐个钉死，
/// 因为下面两档是**从它派生**的：动这里的基准值会连带改掉 `reduce`，而那条改动没人签收过。
fn anim_spec_full(r: Rarity) -> AnimSpec {
    match r {
        Rarity::N => AnimSpec {
            burst_ticks: 4,
            dwell_ticks: 90,
            color: 0x9AA0A6,
            white_flash_ticks: 0,
        },
        Rarity::R => AnimSpec {
            burst_ticks: 8,
            dwell_ticks: 100,
            color: 0x3B82F6,
            white_flash_ticks: 0,
        },
        Rarity::SR => AnimSpec {
            burst_ticks: 16,
            dwell_ticks: 130,
            color: 0xA855F7,
            white_flash_ticks: 0,
        },
        Rarity::SSR => AnimSpec {
            burst_ticks: 24,
            dwell_ticks: 180,
            color: 0xF5B301,
            white_flash_ticks: SSR_FLASH_TICKS,
        },
    }
}

/// 同一张规格表按**动画强度档**收窄（`UI_REDESIGN_V2` §4.7 那张表 = 判据②"闪烁可关"）。
///
/// 三档的取舍刻意不一样：
/// · `Reduce` = **节奏还在、闪烁没了**：burst 缩到 `max(1, n/4)`（1/2/4/6 tick），白闪 0，
///   dwell **不变**（dwell 是"结果卡停留多久"，不是动效；砍它会让玩家来不及读完卡）。
/// · `Off` = **扩散期整个跳过**（`burst_ticks = 0`，且 [`after_pull`] 直接给 `Reveal`）：
///   提交数只减不增 ⇒ 这一档不可能把省电基线做坏。
/// 两档都不动 `color` 与 `dwell_ticks`：**关掉闪烁之后"这是 SSR"只剩色带**，颜色是信息不是装饰
/// （要真机判的就是这个，见 §6-6②）。
pub fn anim_spec(r: Rarity, motion: Motion) -> AnimSpec {
    let full = anim_spec_full(r);
    match motion {
        Motion::Full => full,
        Motion::Reduce => AnimSpec {
            burst_ticks: (full.burst_ticks / 4).max(1),
            white_flash_ticks: 0,
            ..full
        },
        Motion::Off => AnimSpec {
            burst_ticks: 0,
            white_flash_ticks: 0,
            ..full
        },
    }
}

/// 动画相位。`Menu` 是常态（静止不提交）；`Burst` 只在扩散期逐 tick 提交；
/// `Reveal` 放完 dwell 自动回 `Menu`。`Burst` 必须自带 `lines`，否则扩散结束时无卡可展
/// （抽取结果只在点菜单那一次拿到，不能指望它之后还在别处活着）。
#[derive(Clone, Debug, PartialEq)]
pub enum MenuAnim {
    Menu,
    Burst {
        rarity: Rarity,
        elapsed: u32,
        lines: Vec<String>,
    },
    Reveal {
        elapsed: u32,
        lines: Vec<String>,
        best: Rarity,
    },
}

impl MenuAnim {
    /// 当前是否处于"开箱进行中"（Burst/Reveal 都算；菜单项这段时间不该被点）。
    pub fn is_busy(&self) -> bool {
        !matches!(self, Self::Menu)
    }
}

/// 抽完一次之后卡片**从哪一格开始**。这条判断放在纯模块里而不是 `app.rs` 里，是因为它是
/// `--motion off` 的全部语义：off 档**根本不进 `Burst`**，而不是"在 `Burst` 里画 0 帧"。
///
/// 少了这一步，`off` 档仍会投出一帧扩散（`card::paint` 照样走 `paint_burst`），而
/// [`burst_radius`] 在 `burst_ticks == 0` 上会退化成"第 0 格就是整卡满块"（那里的 clamp
/// 把 t 顶到 ticks）⇒ 玩家看到的不是"没有动画"，而是一帧盖住整张卡的稀有度色块，
/// 下一格才变结果卡。"只减不增"这条省电承诺也会当场破：那一帧是一次实打实的提交。
/// 留在 `app.rs` 里则这条**永远没有自动化覆盖**（headless 起不了 `App`）⇒ 只有真机能发现，
/// 而那时它已经是一个可能说谎的开关。
pub fn after_pull(best: Rarity, lines: Vec<String>, motion: Motion) -> MenuAnim {
    match motion {
        Motion::Off => MenuAnim::Reveal {
            elapsed: 0,
            lines,
            best,
        },
        Motion::Full | Motion::Reduce => MenuAnim::Burst {
            rarity: best,
            elapsed: 0,
            lines,
        },
    }
}

/// 推进一格（60 Hz tick）。**返回值与原值相等就代表卡片像素一模一样** ⇒ 调用方据此
/// 跳过 commit（省电契约：静止的 surface 不许每 tick 投新 buffer）。
/// ⚠️ **反过来的不成立，而且这条不成立本身就是 2026-10-28 那条缺陷的形状**：`Reveal` 每格
/// 都要 `elapsed += 1`（不等），而像素一帧不变 ⇒ "**动画状态没变**"是比"**画面没变**"更严的
/// 条件，不能拿来当省电闸门的判据。真正的闸门是 [`content_sig`]，它混的是画面量。
///
/// `motion` 是**每进程恒定**的量（CLI/配置文件在启动时一次定死，运行中没有 UI 入口能改它，
/// 与两枚标 `demo`/`dry_run` 同族）⇒ 它不作为字段进 `content_sig`（但**要传进去**算出"此刻画的是哪一帧"，
/// 见那里的注释），也**必须**进 `advance`：各档的 burst/dwell 边界由它决定，少了这个参数
/// `off` 档就只是"不白闪"而扩散期照走。
pub fn advance(anim: &MenuAnim, motion: Motion) -> MenuAnim {
    match anim {
        MenuAnim::Menu => MenuAnim::Menu,
        MenuAnim::Burst {
            rarity,
            elapsed,
            lines,
        } => {
            let spec = anim_spec(*rarity, motion);
            if *elapsed + 1 >= spec.burst_ticks {
                MenuAnim::Reveal {
                    elapsed: 0,
                    lines: lines.clone(),
                    best: *rarity,
                }
            } else {
                MenuAnim::Burst {
                    rarity: *rarity,
                    elapsed: elapsed + 1,
                    lines: lines.clone(),
                }
            }
        }
        MenuAnim::Reveal {
            elapsed,
            lines,
            best,
        } => {
            let spec = anim_spec(*best, motion);
            if *elapsed + 1 >= spec.dwell_ticks {
                MenuAnim::Menu
            } else {
                MenuAnim::Reveal {
                    elapsed: elapsed + 1,
                    lines: lines.clone(),
                    best: *best,
                }
            }
        }
    }
}

/// Burst 期扩散方块的半边长（logical）。随 tick 单调放大到卡片半宽，永不越出卡片。
pub fn burst_radius(elapsed: u32, spec: AnimSpec) -> i32 {
    const R0: i32 = 10;
    let ticks = spec.burst_ticks.max(1) as i32;
    let max = CARD_W / 2;
    let t = (elapsed.min(spec.burst_ticks.saturating_sub(1)) as i32 + 1).min(ticks);
    R0 + (max - R0) * t / ticks
}

/// 白闪窗口：SSR 的结果卡头几 tick 整卡过白（`white_flash_ticks == 0` 的档位恒 false）。
/// `reduce`/`off` 两档的 flash 计数在 [`anim_spec`] 里就是 0 ⇒ 这里恒 false，不需要再判断相。
pub fn white_flash(anim: &MenuAnim, motion: Motion) -> bool {
    match anim {
        MenuAnim::Reveal { elapsed, best, .. } => {
            let f = anim_spec(*best, motion).white_flash_ticks;
            f > 0 && *elapsed < f
        }
        _ => false,
    }
}

/// 卡片内容签名：`(相位, 语言, 余额, 错误行)` 全同 ⇒ 像素一模一样 ⇒ draw 层跳过 commit。
/// 这是菜单的省电闸门 —— 没有它，`update_menu` 每 tick 置脏，静止的菜单也会 60 次/秒
/// 提交 180×150 的 buffer（M4 的三档口径里"无事可做"那一档就永远不会出现）。
///
/// ⚠️ **混进去的是"画面上此刻是什么"，不是"过了几个 tick"**（2026-10-28 改成这样的，
/// 之前这里混的是裸 `elapsed`）。那条写法在 `Reveal`（结果卡停留）里是**错的**：
/// [`crate::card::paint`] 在 `Reveal` 期只读 `lines`/`best`/白闪布尔量、**不读 `elapsed`**
/// （`card.rs` 里那句"`paint_reveal` 不读 `elapsed`"就是当时留下的证据），而 `dwell` 是
/// 90/100/130/180 tick ⇒ **签名每 tick 变、像素一帧不变**，整个停留期都在重投同一张卡。
/// 真机实测（用户 2026-10-28 那轮，100 s / 11 次抽取）= **`菜单: 1408 提交`**，而按
/// `burst + 白闪 + 卡 + 回菜单` 算的必要量只有 **≈160** ⇒ 约 **8.8×** 是白投的，
/// 同一轮 CPU 因此从静止档的 1.1% 涨到 2.98%。修法 = `Burst` 混 [`burst_radius`]（它
/// 是那一帧唯一真的在变的量）、`Reveal` 混 [`white_flash`] 的布尔量（闪与不闪是两套像素，
/// 夹在中间会把白闪丢掉 ⇒ 不能整个不混）。钉成 `the_dwell_never_bumps_the_signature`。
///
/// ⚠️ **`lang` 与 `page` 必须在动画量之前**：切语言 / 翻页应当在**同一 tick 计数**下也被认成
/// 内容变化（菜单态三行的字换了、行带里换成了另一组项，而动画量一直是 0）。把它排在后面，
/// `Menu` 相位的 0 会让"换了内容"这件事仍然混进签名 —— 顺序在这里不影响正确性，但影响
/// **读代码的人能不能一眼看出这两条不属于动画量**，所以固定这个位置，并由
/// `switching_lang_bumps_sig_once_then_is_stable` 与
/// `a_page_switch_bumps_the_signature_exactly_once_and_a_dwell_never_does` 钉住。
/// ⚠️ **`motion` 是推导动画量的输入，而不是被混进签名的字段**：它和两枚标（`demo` = 没给
/// `--db`、`dry_run` = 结果不写盘；㉜ 拆成两件事）同族 ——
/// 启动时一次定死，运行中没有任何 UI 入口能改它 ⇒ "同一份输入给同一个签名"不会因为少了
/// 它而失真。但本轮它**必须传进来**：白闪布尔量与扩散半径都由 `anim_spec(rarity, motion)`
/// 决定，不传就算不出"画面上此刻是什么"。对照 `lang`/`page`：两者**能**在运行中被点着换 ⇒
/// 必须进签名当字段。把这条区别写在这里，是因为两者长得像而语义相反，最容易顺手抄错。
/// ⚠️ **`page` 必须被下游读到**（`card::Ctx::page` ⇒ `paint_menu` 拿它算行像素与标题像素）。
/// 漏了它 = `69fd158` 那条缺陷的**镜像形状**：点了翻页、命中表换了、卡片还画旧页（省电闸门
/// 反过来把改动挡了）。反过来"页不进签名会不会多投"也不会：页**只可能在 `Menu` 相被改**
/// （[`press`] 在 busy 时返回 `None`），所以它给 burst/dwell 增加的提交数是零。
/// FNV-1a：不需要新依赖，且**只用来判等**，不当哈希表键、不进任何确定性契约。
pub fn content_sig(
    anim: &MenuAnim,
    balance: i64,
    error: &str,
    lang: Lang,
    page: MenuPage,
    motion: Motion,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |b: u8| {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    // `frame` = 这一相位里"画面唯一真的会变的量"，不是 tick 计数（见上面那条 ⚠️）。
    let (tag, frame) = match anim {
        MenuAnim::Menu => (0u8, 0u32),
        MenuAnim::Burst {
            rarity, elapsed, ..
        } => (
            1 + rarity.index() as u8,
            burst_radius(*elapsed, anim_spec(*rarity, motion)) as u32,
        ),
        MenuAnim::Reveal { best, .. } => (5 + best.index() as u8, white_flash(anim, motion) as u32),
    };
    mix(tag);
    // 语言紧跟相位 tag、在动画量之前（见上面那条 ⚠️）。用 `code()` 的字节而不是枚举序号
    // ⇒ 新增一档语言不需要改这里，也不可能出现"两个不同枚举值混成同一个签名"。
    for &b in lang.code().as_bytes() {
        mix(b);
    }
    // 页与语言同属"运行中用户可改"那一族 ⇒ 与它为邻。这里用序号而不是字符串：页名是**文案**，
    // 换语言时字也换了，而那件事已经由上面的 `lang` 混进签名，用序号不会与它撞车，也不会
    // 让"各页的页名恰好相同"这种未来的文案改动把两页混成一个签名。
    mix(page.index() as u8);
    for b in frame.to_le_bytes() {
        mix(b);
    }
    for b in balance.to_le_bytes() {
        mix(b);
    }
    for &b in error.as_bytes() {
        mix(b);
    }
    match anim {
        MenuAnim::Reveal { lines, .. } | MenuAnim::Burst { lines, .. } => {
            for l in lines {
                for b in l.as_bytes() {
                    mix(*b);
                }
                mix(b'\n');
            }
        }
        MenuAnim::Menu => {}
    }
    h
}

/// 十连取最高档决定 burst 规格：从 `counts`（下标 = `Rarity::index`）反找。
pub fn best_rarity(counts: &[u32; 4]) -> Option<Rarity> {
    Rarity::ALL
        .iter()
        .rev()
        .find(|r| counts[r.index()] > 0)
        .copied()
}

/// 结果卡排版预算。**单位是像素，不是字符数**：CJK 每字比拉丁宽得多，按字数截必然一边宽
/// 一边窄（§4.5）。`MAX_LINE_PX` 是**逻辑**预算（内容区宽），[`line_budget_px`] 按字号档
/// 换成物理预算，与 [`line_width`] 同量纲。
///
/// ⚠️ 这里有一个**上一版方案里写错的前提**（§4.5 说"CJK 每字正好 1 em 没有进位 ⇒ 截点逐位
/// 相等"）：[`crate::text`] 传给 `ab_glyph` 的 `px` 是**字体高度**（`PxScale` = ascent−descent），
/// 不是 em。实测这份子集 `ascent 1160 / descent −288 / upem 1000` ⇒ 一个汉字的 advance 是
/// `1000/1448 = 0.6906` 个 `px`，于是三档的逐字取整是 **11 / 17 / 22**（11.05·1.5 = 16.58 进位）。
/// 按"每档各自的取整宽"决定截点，1.5× 就会比 1×/2× 少截一个字（实测 [20, 19, 20]）—— 而这
/// 正是判据"预算与缩放无关"要防的形状。正解见 [`advance_bound_log`]：**截点在逻辑域里一次定
/// 死**，物理档只负责验证"画得下"。
///
/// 十连全列 = 13 行，卡片装不下，而逐点裁剪会把词切一半 ⇒ **行数和行宽必须在拼行时就定死**，
/// 不是留给渲染层兜底。
pub const MAX_LINE_PX: i32 = CARD_W - 2 * PAD;
/// 结果卡最多 **6** 行：`标题 + 档位计数 + TOP_ITEMS 明细 + MORE + 碎片` = 1+1+2+1+1。
/// （**演示标在标题行**，不占一行 —— 打两处就是把一个冗余行花在零信息上。）
///
/// ⚠️ 这个数不是"卡片还能塞几行"的最大值，而是"**不许压到 footer**"的上界。版式重做后
/// 第 0 行是**满宽档位色带**（[`band`]，占 `HEAD_H = 22`），其余 `MAX_REPORT_LINES − 1` 行
/// 从 [`REVEAL_TOP`] 起按 [`LINE_STEP`] 排、行高 [`REVEAL_ROW_H`] ⇒ 底边
/// `26 + 4×18 + 16 = 114 ≤ FOOTER_Y 124`（钉在 `report_budget_fits_the_card`）。
/// 上一版写 7 时 footer 还不存在，那条算术证明只对着 `CARD_H` 核 ⇒ 底部带一加进来就破了。
pub const MAX_REPORT_LINES: usize = 6;
/// 明细最多列几条（其余并进 `+N 更多`），永远先列最高档。
pub const TOP_ITEMS: usize = 2;

/// 单个字的推进宽度（**物理**像素），与 [`line_width`] 同一个口径（可加 ⇒ 两者一致）。
///
/// ⚠️ 这里**不能**直接写 `text::measure(...)`：字体拿不到时 `measure` 返回 0（"不画字"），
/// 而 0 宽会让 [`fit_to`] 以为整行都放得下 ⇒ 结果是"卡片上一个字都没有、门禁全绿"。
/// 显式分两支，降级路径按等宽点阵算自己的账。
fn advance_px(c: char, scale: f32) -> i32 {
    if text::face().is_some() {
        text::measure(&c.to_string(), text::physical_px(scale))
    } else {
        // 降级字模等宽：`STEP` 逻辑 × 逻辑字号，再乘缩放。这条分支在 CI 里永不执行
        // （字体资产有 sha256 门禁），留着只为了"资产坏了也只是字丑，不炸进程"。
        (crate::font::STEP as f32 * TEXT_PX as f32 * scale).round() as i32
    }
}

/// 字号档相对逻辑字号的比 ∈ {1, 1.5, 2}（`physical_px` 已经把任意 scale 夹进三档）。
///
/// ⚠️ 预算和排版**必须共用这一个比**，不能用传进来的 `scale` 原值：1.25× 的屏会夹到 16 px 档
/// （比 = 1.0），若预算按原值放大到 280，就会出现"按 1.25× 的钱排、按 1× 的字画"⇒ 一行放 25
/// 个字而卡片只有 240 逻辑宽 ⇒ 顶穿右边距，而像素门禁只看得见"这一格没东西"。
fn tier_ratio(scale: f32) -> f32 {
    text::physical_px(scale) as f32 / text::LOGICAL_PX as f32
}

/// 一串字有多宽（物理像素）。draw 层居中/右对齐也用它 ⇒ 排版与截断**不会差 1 px**。
pub fn line_width(s: &str, scale: f32) -> i32 {
    s.chars().map(|c| advance_px(c, scale)).sum()
}

/// 一行能占多少物理像素（`MAX_LINE_PX` 随字号档放大，见 [`tier_ratio`]）。
pub fn line_budget_px(scale: f32) -> i32 {
    budget_for(MAX_LINE_PX, scale)
}

/// **任意**逻辑宽度 → 该档的物理文字预算（[`line_budget_px`] 是它在 `MAX_LINE_PX` 上的特例）。
///
/// 为什么要开这个口子：新版式给菜单行让出了左端的强调条（[`label_rect`]），给结果卡让出了
/// 行底（[`reveal_rows`]），这些矩形都比内容区窄 ⇒ 截断预算得按矩形算。而**换算只准有这一份**：
/// `× scale`（真实缩放）与 `× tier_ratio`（字号档）在 1.25× 这类非整数档上是两个不同的数，
/// draw 层若自己乘 `scale`，同一句话会在 1.25× 少截一个字（[`advance_bound_log`] 那套
/// "截点与缩放无关"的论证随之失效）。
pub fn budget_for(logical_w: i32, scale: f32) -> i32 {
    (logical_w.max(0) as f32 * tier_ratio(scale)).floor() as i32
}

/// 单 char 的**逻辑宽度上界**：16 px 档的取整宽 + 1。截断只按它算 ⇒ 截点与缩放无关。
///
/// 为什么 `+1` 就够了（这条是整个"预算与缩放无关"的地基，所以要能口算）：
/// `round(u) ≥ u − 0.5` ⇒ `bound = round(u) + 1 ≥ u + 0.5`；又 `round(u·r) ≤ u·r + 0.5·r`
/// 且 `r ≥ 1` ⇒ `round(u·r) ≤ (u + 0.5)·r ≤ bound·r`。逐 char 求和：
/// **任意档的实际画宽 ≤ `比 × Σ bound`**，所以只要 `Σ bound ≤ 逻辑预算` 就一定画得下。
/// （空格在 [`crate::text::measure`] 里特判成 `px/3`，是整数除法不是比例，但
/// `floor(16r/3) ≤ 5.34r ≤ 6r = bound·r` 同样成立。）
///
/// 代价：每字最多 1 个逻辑 px 的余量 ⇒ 一行少装约一个字。换来的是"三档截在同一个字上"
/// 从**实测**升级成**可证**，而这正是判据①（1× 屏上的字被切一半）防的东西。
fn advance_bound_log(c: char) -> i32 {
    advance_px(c, 1.0) + 1
}

/// 整串的逻辑宽度上界（配合 [`advance_bound_log`]）。
fn line_bound_log(s: &str) -> i32 {
    s.chars().map(advance_bound_log).sum()
}

/// 逐 char 累加**像素**截断，超长补一个 `…`（U+2026，在子集清单里）。
///
/// 先给省略号留出宽度再装正文 ⇒ 结果串必然 `<= budget`，不会因为"最后一个字正好顶边、
/// 再加个省略号就超"而仍然出界。空串与正好等预算的都原样返回（不无端补点）。
///
/// ⚠️ **决定截在哪的是 [`line_bound_log`]（逻辑域、与 scale 无关），不是每档各自的取整宽**，
/// 理由见 [`MAX_LINE_PX`] 那段（`report_budget_is_scale_independent` 钉的就是这条）。`scale`
/// 只用来把调用方给的**物理**预算折回逻辑预算（下取整 ⇒ 只会更保守）。
pub fn fit(s: &str, scale: f32) -> String {
    fit_to(s, line_budget_px(scale), scale)
}

/// [`fit`] 但预算由调用方给 —— 底部那一行同时装错误行（左）与语言行（右），
/// 错误行的可用宽 = 内容区 − 语言行宽 − [`FOOTER_GAP`]，不是整行。
///
/// **放不下省略号就一个字节都不画**（返回空串）：画一个顶穿出界的 `…` 比不画更坏 ——
/// 像素门禁看不见"顶穿"，只会看见"这一格没东西"，而人会读到一条被切掉尾巴的错误。
/// 这条与"宁可不画也不炸进程"（硬约束 3）同族。
pub fn fit_to(s: &str, budget: i32, scale: f32) -> String {
    let budget = budget.max(0);
    let room = (budget as f32 / tier_ratio(scale)).floor() as i32;
    let ell_w = advance_bound_log('…');
    if line_bound_log(s) <= room {
        return s.to_string();
    }
    if ell_w > room {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = advance_bound_log(c);
        if used + w + ell_w > room {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    debug_assert!(
        line_width(&out, scale) <= budget,
        "fit 出来的串在这一档还超物理预算：{out:?} budget={budget} 实宽={}",
        line_width(&out, scale)
    );
    out
}

/// 结果卡文本（渲染无关，逐行走 draw 层）。
///
/// `items` = 每抽的 **(`显示名`, rarity, 是否重复)** —— 第一项现在是 catalog 里的**中文名**
/// 而不是 `item_id`：玩家抽到「蓝帽」，卡片上就该写「蓝帽」（`app.rs` 取 `catalog.find(id)`，
/// 查不到回退 id，**绝不留白**）。
///
/// `lang` 决定每一条的文案与词序（模板各语言各写，见 `l10n`）；`scale` 决定截断的像素口径。
/// ⚠️ 这两样都是在**抽取那一刻**烤进字符串的 ⇒ 之后切语言不会重刷已经挂着的卡，
/// 这不是 bug 而是"当前显示的卡永远与生成它时的语言一致"（§4.4 / §7-R10，
/// 由 `baked_lines_keep_the_language_they_were_pulled_in` 钉住）。
/// 演示标不在这里：它由 `card.rs` 的标题行徽标承担（`l10n::header_shards`）。
pub fn report_lines(
    counts: &[u32; 4],
    items: &[(String, Rarity, bool)],
    shards_gained: u64,
    lang: Lang,
    scale: f32,
) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(fit(
        &l10n::line_pulled(lang, items.len(), best_rarity(counts)),
        scale,
    ));
    // 档位计数行：只列非零档，从高到低。稳定排序 ⇒ 同档永远按抽取顺序出。
    // 这一格把 `u32` 加宽成 `u64`（`line_tiers` 的入型）：一次抽取的计数必然装得下，而那个
    // 函数同时服务复核屏上"整条账本"的计数 ⇒ 往宽的方向加宽，是这条唯一不撒谎的走法。
    let tiers = l10n::line_tiers(&counts.map(u64::from));
    if !tiers.is_empty() {
        lines.push(fit(&tiers, scale));
    }
    let mut ranked: Vec<&(String, Rarity, bool)> = items.iter().collect();
    ranked.sort_by_key(|(_, r, _)| std::cmp::Reverse(r.index()));
    for (name, r, dup) in ranked.iter().take(TOP_ITEMS) {
        lines.push(fit(&l10n::line_item(lang, *r, name, *dup), scale));
    }
    if items.len() > TOP_ITEMS {
        lines.push(fit(&l10n::line_more(lang, items.len() - TOP_ITEMS), scale));
    }
    lines.push(fit(&l10n::line_shards(lang, shards_gained), scale));
    debug_assert!(lines.len() <= MAX_REPORT_LINES, "结果卡超行 ⇒ 排版契约破了");
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use petcore::gacha::Catalog;

    /// 逐页核对命中表：**每页五张**（三行 + 语言行 + 标题条），而且每页占那三行的正是
    /// `rows()` 给的三项。这张表必须与 draw 共用 ⇒ 漏一项就是"画得出来却点不到"。
    #[test]
    fn layout_rects_are_disjoint_and_inside_the_card() {
        for page in MenuPage::ALL {
            let rects = rects(page);
            assert_eq!(
                rects.len(),
                5,
                "{page:?}：三行 + 语言行 + 标题条 = 五张命中矩形"
            );
            let mut want: Vec<MenuItem> = page.rows().to_vec();
            want.push(MenuItem::Lang);
            want.push(MenuItem::Page);
            assert_eq!(
                rects.iter().map(|r| r.item).collect::<Vec<_>>(),
                want,
                "{page:?}：命中表的项序就是 `rows()` + footer + header ⇒ footer 必须留在下标 3"
            );
            for r in &rects {
                assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= CARD_W && r.y + r.h <= CARD_H);
            }
            for w in rects.windows(2) {
                assert!(
                    !overlaps(w[0].as_rect(), w[1].as_rect()),
                    "{page:?}：相邻行矩形不许重叠"
                );
            }
        }
    }

    /// 分页不许改变行带：每页三行、第 `i` 行的 y 恰为 `PAD + HEAD_H + i * ROW_STEP`（这正是
    /// 旧的 `MenuItem::rect()` 那道算术），三行中心各自命中自己那一行，而**行缝还是打不中**
    /// （"缝隙不命中"那条证明换了页也必须成立），一切都在 `CARD_H` 内。
    ///
    /// ⚠️ "恒三行"从这一版起是**类型**保证的（[`MenuPage::rows`] 返回 `[MenuItem; 3]`），这里
    /// 量的是"这三行确实落在行带那三个位置、并且点得到" —— 那才是加页时真正会塌的东西。
    #[test]
    fn every_page_lays_three_rows_and_the_seam_stays_dead() {
        for page in MenuPage::ALL {
            let rows = layout(page);
            assert_eq!(rows.len(), 3, "{page:?}：行带必须还是三行");
            for (i, r) in rows.iter().enumerate() {
                assert_eq!(
                    r.y,
                    PAD + HEAD_H + (i as i32) * ROW_STEP,
                    "{page:?} 第 {i} 行的 y 漂了 ⇒ 行带算术被分页改动了"
                );
                assert_eq!(r.x, PAD, "{page:?}：左右留边与页无关");
                assert_eq!(r.w, CARD_W - 2 * PAD, "{page:?}：行宽与页无关");
            }
            let table = rects(page);
            for r in &rows {
                assert_eq!(
                    hit_test(&table, ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32)),
                    Some(r.item),
                    "{page:?}：行 {:?} 的中心点不到",
                    r.item
                );
            }
            // 行缝（第 0 行底边 + 1）在每一页都必须还是打不中的那道缝。
            let seam = rows[0].y + rows[0].h + 1;
            assert!(
                hit_test(&table, (CARD_W as f32 / 2.0, seam as f32)).is_none(),
                "{page:?}：行缝应答了 ⇒ ROW_STEP > ROW_H 那道证明在这页不成立"
            );
            // 最后一行的底边不许出卡片（加页最容易撞的地方）。
            let last = rows.last().unwrap();
            assert!(
                last.y + last.h <= CARD_H,
                "{page:?}：第三行底边 {} 出卡 {CARD_H}",
                last.y + last.h
            );
        }
    }

    /// 一个项绝不能同时挂在两页 ⇒ "退出"能从两个位置点到、或者某个动作在别页也能点，
    /// 都是这张表不该有的形状（它会让"误触退出至少两次点击"那条代价失效）。
    #[test]
    fn no_item_lives_on_two_pages() {
        let mut all: Vec<MenuItem> = Vec::new();
        for page in MenuPage::ALL {
            for it in page.rows() {
                assert!(!all.contains(&it), "{it:?} 同时挂在 {page:?} 和更早的页上");
                all.push(it);
                // footer/header 是每页共用的控件，不参与"行"的去重。
                assert_ne!(it, MenuItem::Lang, "语言行走 footer，不该占一行");
                assert_ne!(it, MenuItem::Page, "标题条是控件，不该占一行");
            }
        }
        // 写死 12 而不是 `ALL.len() × 3`：后者在 `rows()` 返回 `[MenuItem; 3]` 之后是恒等式，
        // 什么也不判。这个常量的作用是"**加一页就得来看过这张表**"—— 上面那条去重断言抓的是
        // "同一项挂两页"，而这条抓的是"页变了而没人承认项的总数变了"。
        assert_eq!(
            all.len(),
            18,
            "六页 × 三行 = 十八个互不相同的可点项（盲盒 3 + 动作 3 + 其它 3 + 帽子 3 + 收藏 3 + 设置 3）"
        );
    }

    /// 同一屏上不许有两个名字长得一样 —— **逐 locale 的字符串两两不等**，而不是"两个枚举值
    /// 不同"（后者永远成立而读的人仍然看见两个一模一样的词）。
    ///
    /// 为什么要钉这条：**页名与行标签共用一张屏的两条带**，重复的词让人无法从文字判断
    /// "点这行会做什么"，而翻页那个控件的目标就是一行文字。这条门禁直接逼出第 4 页改名的
    /// 决定（页名取 `帽子` 而不是 `换装`，因为第一行是 `换一件` ⇒ 同屏两个"换"字开头）。
    ///
    /// ⚠️ 判据是**精确相等**，不是"包含"：`帽子` 与 `换一件` 该过，而 `语言 中文`（footer 整行）
    /// 与 `语言`（键名单独看）也该过 —— 用子串规则会在第一秒就把合法文案判红，那种门禁会被
    /// 人当噪音拆掉，比没有更糟。
    #[test]
    fn no_two_menu_names_are_the_same_word_in_any_locale() {
        for lang in Lang::ALL {
            // 六页页名 + 十八个行标签 + footer 那一行 = 25 个"此刻在屏幕上读得出的词"。
            let mut names: Vec<(&'static str, String)> = Vec::new();
            for page in MenuPage::ALL {
                names.push(("page", lang.t(page.key()).to_string()));
            }
            for page in MenuPage::ALL {
                for it in page.rows() {
                    names.push(("row", it.label(lang)));
                }
            }
            names.push(("footer", l10n::lang_row(lang)));

            for (i, (kind_a, a)) in names.iter().enumerate() {
                for (kind_b, b) in names.iter().skip(i + 1) {
                    assert_ne!(
                        a, b,
                        "{lang:?}：{kind_a}「{a}」与 {kind_b}「{b}」同名 ⇒ 同一屏上两个词读起来是一件事"
                    );
                }
            }
        }
    }

    /// 翻页这个控件**只有标题条**：它的中心命中 `Page`，而它的矩形与任意页的任意一行、
    /// 以及 footer 都不相交（`overlaps` 现成的判定，不另立一套几何）。
    ///
    /// 标题条与第 0 行是"恰好相接"（`header` 底边 = `PAD + HEAD_H` = 第 0 行顶边）⇒
    /// 半开区间下边界互不认领，这条也一并钉住（正好在边界上的那次点击归第 0 行）。
    #[test]
    fn page_switch_is_the_header_and_hits_nothing_else() {
        let h = header();
        assert_eq!(h.item, MenuItem::Page);
        assert_eq!(
            hit_test(
                &rects(MenuPage::Gacha),
                ((h.x + h.w / 2) as f32, (h.y + h.h / 2) as f32)
            ),
            Some(MenuItem::Page),
            "标题条点不到 ⇒ 分页这个功能在屏幕上不存在"
        );
        for page in MenuPage::ALL {
            for r in layout(page) {
                assert!(
                    !overlaps(h.as_rect(), r.as_rect()),
                    "{page:?}：标题条与行 {:?} 相交 ⇒ 一次点击会同时属于两个项",
                    r.item
                );
            }
            assert!(
                !overlaps(h.as_rect(), footer().as_rect()),
                "标题条与语言行相交"
            );
        }
        // 相接而不相交：标题条底边就是第 0 行顶边。
        assert_eq!(h.y + h.h, PAD + HEAD_H);
        assert_eq!(h.y + h.h, row_rect(0, MenuItem::Pull1).y);
        assert_eq!(
            hit_test(
                &rects(MenuPage::Gacha),
                ((h.x + h.w / 2) as f32, (h.y + h.h) as f32)
            ),
            Some(MenuItem::Pull1),
            "边界上的点击归第 0 行（半开区间）"
        );
    }

    /// 页码 `n/N` 必须全 ASCII ⇒ 分页**不引入任何新码位**（字体子集那份清单是唯一事实源，
    /// 加字要重裁字体并重钉三处数，这条把成本挡在门外）。页名本身走四语言文案表，由
    /// `everything_the_ui_can_render_is_in_the_codes_list` 那条门禁管。
    #[test]
    fn header_page_indicator_is_ascii_only() {
        for page in MenuPage::ALL {
            for lang in Lang::ALL {
                let text = page.header_text(lang);
                let tail = text.rsplit(' ').next().expect("标题里必有页码那一段");
                assert!(
                    tail.chars().all(|c| c.is_ascii_digit() || c == '/')
                        && tail.contains('/')
                        && !tail.starts_with('/')
                        && !tail.ends_with('/'),
                    "{lang:?} {page:?}：页码段「{tail}」含非 ASCII 字符 ⇒ 要重裁字体"
                );
                assert_eq!(
                    tail,
                    format!("{}/{}", page.index() + 1, MenuPage::ALL.len()),
                    "页码必须来自 `index()` ⇒ 页名顺序与写着的数不许分家"
                );
            }
        }
    }

    /// 豁免记号的**文字**规则三件事：① 只有帽子页加；② 加的是尾随的 ASCII `" *"`，所以
    /// **零字体成本**（`font_assets.rs::codepoints_list_is_sorted_unique_and_covers_printable_ascii`
    /// 已经钉住 0x20..0x7F 全在清单里，`*` = U+002A 在里面 ⇒ 不用重裁、不用改那"一处四常数"）；
    /// ③ 页码 `n/N` 仍在倒数第二段 ⇒ 星号不许把"标题条是个翻页控件"那条唯一线索挤掉。
    ///
    /// 屏上"看得见"那一半不在这里，在 `card::tests::dress_page_star_marks_only_the_dress_page`
    /// —— 这条测试改的是字，那条改的是像素，两者任缺一样都留下"函数对了而画师没读"的空档。
    #[test]
    fn header_mark_is_a_trailing_ascii_star_on_the_dress_page_only() {
        for page in MenuPage::ALL {
            for lang in Lang::ALL {
                let plain = page.header_text(lang);
                let marked = page.header_text_marked(lang, true);
                if page == MenuPage::Dress {
                    assert_eq!(
                        marked,
                        format!("{plain} *"),
                        "{lang:?}：记号必须挂在页名 + 页码**之后**，插在中间会把页码读断"
                    );
                    let tail = &marked[plain.len()..];
                    assert_eq!(tail, " *", "记号只许是尾随的一个空格 + ASCII `*`");
                    assert!(
                        tail.is_ascii(),
                        "记号含非 ASCII（{tail:?}）⇒ 要走重裁字体那条链路，这条决定就是为了避开它"
                    );
                    // 页码 = 加了记号之后的**倒数第二段**（没加时是最后一段）。只有帽子页这支
                    // 有意义：其余五页 `marked == plain`，"倒数第二段"量到的是页名，不是页码。
                    assert_eq!(
                        marked.rsplit(' ').nth(1),
                        plain.rsplit(' ').next(),
                        "{lang:?}：记号挂尾而把页码挤出末段 ⇒ 翻页那两条线索同时作废"
                    );
                } else {
                    assert_eq!(
                        marked, plain,
                        "{lang:?} {page:?}：这一页的行为与豁免无关，挂标就是在撒谎"
                    );
                }
            }
        }
        // 关掉时六页一律逐字节等于原文（"标不亮 = 屏上没有"，与上面那条合成双向）
        for page in MenuPage::ALL {
            for lang in Lang::ALL {
                assert_eq!(page.header_text_marked(lang, false), page.header_text(lang));
            }
        }
    }

    /// 语言行的几何证明（§4.4）：它在三行**之下**、在卡片**之内**，而且与行带不相交 ——
    /// 这条取代了"footer 只在 layout 里"的那种假前提。
    ///
    /// ⚠️ **footer 的几何与页无关**（各页共用同一条带）⇒ 下面这段算术逐字不动，只有
    /// "恒三行"那一句搬进了页循环（它现在由 `[MenuItem; 3]` 保证）。
    #[test]
    fn footer_is_below_the_rows_and_inside_the_card() {
        for page in MenuPage::ALL {
            assert_eq!(
                page.rows().len(),
                3,
                "{page:?}：语言行走 footer 那条路，行带恒三行"
            );
        }
        let rows = layout(MenuPage::Gacha);
        let f = footer();
        let last = rows.last().unwrap();
        assert_eq!(
            last.y + last.h,
            PAD + HEAD_H + 2 * ROW_STEP + ROW_H,
            "最后一行的底边由四个行常量决定，改常量要看得见"
        );
        assert_eq!(
            f.y - (last.y + last.h),
            8,
            "语言行与行带之间留 8 px 气 ⇒ 两者不相交"
        );
        assert!(!overlaps(last.as_rect(), f.as_rect()), "语言行压进行带了");
        assert!(
            f.y + f.h <= CARD_H,
            "语言行底边出卡：{} > {CARD_H}",
            f.y + f.h
        );
        // 底部带只装得下一行（两行要 30–32 px）：这是算术不是审美。
        assert!(
            2 * text::line_height(text::LOGICAL_PX) + FOOTER_GAP > CARD_H - last.y - last.h,
            "底部带装得下两行了 ⇒ FOOTER_H = 16 那条理由（§4.4）就不再成立，得重论"
        );
    }

    #[test]
    fn hit_test_hits_centers_and_misses_gaps_and_margins() {
        // 用 [`rects`]（三行 + 语言行 + 标题条）而不是 [`layout`]：命中表**必须**与 draw 用的是
        // 同一份，否则语言行画得出来却点不到 —— 而这只有真机能发现。逐页跑：分页后每一页
        // 都有自己的一张表，"这一页点得到"是逐页的性质不是总表的性质。
        for page in MenuPage::ALL {
            let rects = rects(page);
            for r in &rects {
                assert_eq!(
                    hit_test(&rects, ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32)),
                    Some(r.item),
                    "{page:?}：{:?} 中心必须命中",
                    r.item
                );
                // 半开区间：右/下边界外 1px 不命中，左上角内 1px 命中。
                assert_eq!(
                    hit_test(&rects, ((r.x + r.w) as f32, (r.y + r.h / 2) as f32)),
                    None
                );
                assert_eq!(hit_test(&rects, (r.x as f32, r.y as f32)), Some(r.item));
            }
            assert_eq!(
                hit_test(&rects, (0.0, 0.0)),
                None,
                "{page:?}：边距上的点击穿透到背后"
            );
            assert_eq!(
                hit_test(&rects, (4.0, CARD_H as f32 - 4.0)),
                None,
                "{page:?}：卡片下方余量不命中"
            );
            let seam_y = rects[0].y + rects[0].h + 1;
            assert!(
                hit_test(&rects, (CARD_W as f32 / 2.0, seam_y as f32)).is_none(),
                "{page:?}：行缝隙不命中"
            );
        }
    }

    #[test]
    fn placement_prefers_right_then_left_then_above_then_below() {
        // ① 开阔处 ⇒ 右侧，且与宠物隔 GAP。
        let pet = RectI::new(100, 100, 128, 128);
        let out = RectI::new(0, 0, 1280, 720);
        assert_eq!(placement(pet, out), (234, 100), "首选右侧");

        // ② 贴右墙 ⇒ 退左侧（右侧 clamp 后压到宠物身上，必须被拒）。
        let pet_r = RectI::new(1152, 100, 128, 128);
        let m = placement(pet_r, out);
        assert_eq!(m.1, pet_r.y, "左侧候选应与宠物同高");
        assert!(m.0 + CARD_W <= pet_r.x, "左侧候选必须在宠物左边：{m:?}");

        // ③ 窄屏贴底 ⇒ 右/左被 clamp 后都压在身上、下方出屏 ⇒ 退上方。
        let out_n = RectI::new(0, 0, 300, 300);
        let pet_b = RectI::new(0, 172, 128, 128);
        let m = placement(pet_b, out_n);
        assert!(m.1 + CARD_H <= pet_b.y, "贴底时应在上方：{m:?}");

        // ④ 窄屏贴顶 ⇒ 上/左/右都躲不开 ⇒ 退下方。
        let out_tall = RectI::new(0, 0, 300, 720);
        let pet_t = RectI::new(0, 0, 128, 128);
        let m = placement(pet_t, out_tall);
        assert!(m.1 >= pet_t.y + pet_t.h, "贴顶时应在下方：{m:?}");
    }

    #[test]
    fn placement_never_leaves_the_output_and_never_overlaps_the_pet() {
        let out = RectI::new(0, 0, 1280, 720);
        for x in (0..=1280 - 128).step_by(37) {
            for y in (0..=720 - 128).step_by(29) {
                let pet = RectI::new(x, y, 128, 128);
                let (mx, my) = placement(pet, out);
                let menu = RectI::new(mx, my, CARD_W, CARD_H);
                assert!(
                    menu.x >= 0 && menu.y >= 0 && menu.x + menu.w <= 1280 && menu.y + menu.h <= 720,
                    "菜单出屏：pet {:?} → {:?}",
                    pet,
                    menu
                );
                assert!(!overlaps(menu, pet), "同层重叠：pet {:?} → {:?}", pet, menu);
            }
        }
    }

    #[test]
    fn placement_falls_back_to_clamped_when_output_is_tiny() {
        // 病态：output 比宠物+菜单还小 ⇒ 不许出屏（宁可相交），坐标仍须在屏内。
        let pet = RectI::new(40, 40, 100, 100);
        let out = RectI::new(0, 0, 260, 260);
        let (mx, my) = placement(pet, out);
        assert!(mx >= 0 && my >= 0 && mx + CARD_W <= 260 && my + CARD_H <= 260);
    }

    #[test]
    fn only_right_button_toggles_the_menu() {
        for (code, want) in [
            (BTN_LEFT, false),
            (BTN_RIGHT, true),
            (BTN_MIDDLE, false),
            (0x113, false),
        ] {
            assert_eq!(
                matches!(pet_press_disposition(code), PetPressAction::ToggleMenu),
                want,
                "按键 {code:#x} 的翻转判定错了"
            );
        }
        assert!(menu_toggle_for(BTN_RIGHT, false), "右键在关闭态 ⇒ 打开");
        assert!(
            !menu_toggle_for(BTN_RIGHT, true),
            "右键在打开态 ⇒ 翻转成关闭"
        );
        assert!(!menu_toggle_for(BTN_LEFT, false), "左键开拖拽，不碰菜单");
        assert!(
            menu_toggle_for(BTN_LEFT, true),
            "左键在菜单打开时也不关它（返回值仍是打开）"
        );
    }

    /// 键位是**外部 ABI**（`linux/input-event-codes.h`），不是可以自己排序的枚举。
    /// 这条把三个码钉死成 左/右/中 = 0x110/0x111/0x112：曾经 0x111 与 0x112 被对调，
    /// 真机的表现是"右键完全打不开菜单"，而当时两条测试**都是绿的**（抄了同一份误解）
    /// ⇒ 光有测试不够，测试必须钉事实源本身。
    #[test]
    fn button_codes_match_the_linux_input_abi() {
        assert_eq!(BTN_LEFT, 0x110);
        assert_eq!(BTN_RIGHT, 0x111, "0x111 是右键，不是中键");
        assert_eq!(BTN_MIDDLE, 0x112, "0x112 是中键，不是右键");
        assert_eq!(button_from_raw(0x111), Some(petcore::render::Button::Right));
        assert_eq!(
            button_from_raw(0x112),
            Some(petcore::render::Button::Middle)
        );
    }

    #[test]
    fn button_mapping_covers_the_contract_and_rejects_extensions() {
        assert_eq!(
            button_from_raw(BTN_LEFT),
            Some(petcore::render::Button::Left)
        );
        assert_eq!(
            button_from_raw(BTN_RIGHT),
            Some(petcore::render::Button::Right)
        );
        assert_eq!(
            button_from_raw(BTN_MIDDLE),
            Some(petcore::render::Button::Middle)
        );
        assert_eq!(button_from_raw(0x115), None, "侧键不该挤进契约");
        assert_eq!(button_from_raw(0), None);
    }

    #[test]
    fn only_left_press_activates_a_menu_item() {
        assert!(menu_press_activates(BTN_LEFT));
        assert!(
            !menu_press_activates(BTN_RIGHT),
            "右键落进菜单不许顺手抽一次"
        );
        assert!(!menu_press_activates(BTN_MIDDLE));
        assert!(!menu_press_activates(0x1FF));
    }

    #[test]
    fn drag_must_be_ended_when_the_pointer_is_lost() {
        assert!(pointer_lost_should_end_drag(true));
        assert!(!pointer_lost_should_end_drag(false));
    }

    #[test]
    fn watchdog_fires_at_the_limit_not_before() {
        assert!(!watchdog_expired(2, 3));
        assert!(watchdog_expired(3, 3));
        assert!(watchdog_expired(9, 3));
    }

    #[test]
    fn anim_specs_are_monotonic_and_ssr_flashes() {
        let specs = Rarity::ALL.map(|r| anim_spec(r, Motion::Full));
        for w in specs.windows(2) {
            assert!(w[1].burst_ticks > w[0].burst_ticks, "burst 必须随档位增长");
            assert!(w[1].dwell_ticks > w[0].dwell_ticks, "dwell 必须随档位增长");
        }
        assert_eq!(
            specs[Rarity::SSR.index()].white_flash_ticks,
            SSR_FLASH_TICKS
        );
        assert_eq!(specs[Rarity::SR.index()].white_flash_ticks, 0);
        for s in specs {
            assert!(s.burst_ticks >= 4, "burst 至少 4 tick，一帧白闪不算动画");
        }
    }

    /// §4.7 那张表钉成代码。两条不许动的东西比"能关"本身更容易被顺手改坏：
    /// **dwell 与颜色在两档里都原样保留** —— dwell 是"结果卡停留多久"不是动效（砍了玩家
    /// 来不及读完卡），而关掉白闪之后**色带是"这是 SSR"的唯一凭据**。
    /// 总 tick 数只减不增 ⇒ 省电基线（三档相加 == tick 总数）在新档位下不可能被做坏。
    #[test]
    fn motion_tiers_only_touch_burst_and_flash() {
        for r in Rarity::ALL {
            let full = anim_spec(r, Motion::Full);
            let reduce = anim_spec(r, Motion::Reduce);
            let off = anim_spec(r, Motion::Off);
            assert_eq!(reduce.burst_ticks, (full.burst_ticks / 4).max(1));
            assert!(
                reduce.burst_ticks >= 1,
                "reduce 至少要留一格，不然等于没有 burst"
            );
            assert_eq!(off.burst_ticks, 0, "off = 扩散期整个跳过");
            assert_eq!(
                reduce.white_flash_ticks, 0,
                "前庭敏感是硬需求：reduce 不许闪"
            );
            assert_eq!(off.white_flash_ticks, 0);
            for narrowed in [reduce, off] {
                assert_eq!(
                    narrowed.dwell_ticks, full.dwell_ticks,
                    "{r} 的 dwell 被动了"
                );
                assert_eq!(narrowed.color, full.color, "{r} 的档位色被动了");
            }
            assert!(
                reduce.burst_ticks + reduce.dwell_ticks <= full.burst_ticks + full.dwell_ticks,
                "{r} 的 reduce 提交数比 full 还多"
            );
            assert!(off.burst_ticks + off.dwell_ticks <= full.burst_ticks + full.dwell_ticks);
        }
    }

    /// `--motion off` 的**语义**证明：抽完那一次不从 `Burst` 出发，于是扩散那一帧一次都不画
    /// （`card::paint` 进不到 `paint_burst`），忙碌格数从 `burst + dwell` 降到恰好 `dwell`
    /// ⇒ "只减不增"这条承诺是量出来的，不是嘴上说的。
    ///
    /// 这条**必须**是纯函数断言：分派发生在 `App::do_pull`，而 headless 起不了 `App` ⇒
    /// 留在 `app.rs` 里就是"off 到底关掉了什么只有真机看得出来"，而那时它已经是一个
    /// 可能说谎的开关（M4 那条"计数器为 0 不等于代码对"同族）。
    #[test]
    fn off_never_enters_the_burst_phase() {
        for r in Rarity::ALL {
            let lines = vec![format!("BEST {r}")];
            let off = after_pull(r, lines.clone(), Motion::Off);
            match &off {
                MenuAnim::Reveal {
                    elapsed,
                    best,
                    lines: got,
                } => {
                    assert_eq!(*elapsed, 0, "off 档的结果卡该从第 0 格起");
                    assert_eq!(*best, r);
                    assert_eq!(got, &lines, "跳过扩散不能把行数一起跳过 ⇒ 会渲成空白卡");
                }
                other => panic!("off 档该直接进 Reveal，得到 {other:?}"),
            }
            let mut a = off;
            let mut ticks: u32 = 0;
            while a != MenuAnim::Menu {
                a = advance(&a, Motion::Off);
                assert!(
                    !matches!(a, MenuAnim::Burst { .. }),
                    "{r}：off 档走到了扩散期"
                );
                ticks += 1;
                assert!(
                    ticks <= 300,
                    "{r}：off 档回不到静止 ⇒ 菜单每 tick 投 buffer"
                );
            }
            assert_eq!(
                ticks,
                anim_spec(r, Motion::Off).dwell_ticks,
                "{r}：off 档忙碌格数该恰好等于 dwell（扩散一格都不剩）"
            );

            // 另两档仍从扩散期起步 —— 默认观感不许被这一轮改掉。
            for motion in [Motion::Full, Motion::Reduce] {
                let spec = anim_spec(r, motion);
                assert_eq!(
                    after_pull(r, lines.clone(), motion),
                    MenuAnim::Burst {
                        rarity: r,
                        elapsed: 0,
                        lines: lines.clone()
                    },
                    "{r}/{motion:?} 该从扩散期开始"
                );
                assert!(
                    ticks <= spec.burst_ticks.max(1) + spec.dwell_ticks,
                    "{r}/{motion:?} 的忙碌格数比 off 还少 ⇒ off 增加了提交"
                );
            }
        }
    }

    #[test]
    fn best_rarity_reads_counts_high_to_low() {
        assert_eq!(best_rarity(&[1, 0, 0, 0]), Some(Rarity::N));
        assert_eq!(best_rarity(&[9, 2, 1, 0]), Some(Rarity::SR));
        assert_eq!(best_rarity(&[9, 2, 1, 1]), Some(Rarity::SSR));
        assert_eq!(best_rarity(&[0, 0, 0, 0]), None);
    }

    /// 相位机的唯一走法：Burst 放完 ⇒ Reveal（行数原样带过去）⇒ dwell 到点 ⇒ Menu。
    /// 中间任何一格"回不到 Menu"都会让菜单永远每 tick 提交 buffer（省电契约破）。
    /// **逐档 × 逐 motion 都验**：`off` 的 `burst_ticks == 0`，交棒发生在第一次 advance；
    /// 这条若只在默认档成立，换档就是一个卡在扩散期、每 tick 都投 buffer 的菜单。
    #[test]
    fn advance_walks_burst_reveal_menu_and_returns_to_rest() {
        let lines = vec!["1 PULLED BEST SSR".to_string()];
        for motion in Motion::ALL {
            for r in Rarity::ALL {
                let spec = anim_spec(r, motion);
                let mut a = MenuAnim::Burst {
                    rarity: r,
                    elapsed: 0,
                    lines: lines.clone(),
                };
                // 回静止恰好用掉"扩散那一格 + dwell"—— 不多一格（早退 = 卡住的菜单），
                // 也不少一格（晚退 = 结果卡凭空少停一 tick）。
                // `max(1)`：`off` 档 `burst_ticks == 0`，但从 `Burst` 出发仍要花**一次** advance
                // 才交棒 ⇒ 零长度的扩散期不等于零格（真机上这一档根本不会进 `Burst`，
                // 见 `after_pull` 与 `off_never_enters_the_burst_phase`）。
                let handoff = spec.burst_ticks.max(1);
                let total = handoff + spec.dwell_ticks;
                let mut handed_off = false;
                for tick in 1..=total {
                    a = advance(&a, motion);
                    if handed_off || matches!(a, MenuAnim::Burst { .. }) {
                        continue;
                    }
                    handed_off = true;
                    assert_eq!(tick, handoff, "{r}/{motion:?} 交棒时机");
                    match &a {
                        MenuAnim::Reveal {
                            elapsed,
                            best,
                            lines: got,
                        } => {
                            assert_eq!(*best, r);
                            assert_eq!(*elapsed, 0, "{r}/{motion:?} 交棒时 elapsed 该从 0 起");
                            assert_eq!(got, &lines, "burst 必须在结束时把行数交棒给 reveal");
                        }
                        other => panic!("burst 放完该进 Reveal，得到 {other:?}"),
                    }
                }
                assert_eq!(
                    a,
                    MenuAnim::Menu,
                    "{r}/{motion:?} 在 {total} tick 后该回静止"
                );
                assert_eq!(advance(&a, motion), MenuAnim::Menu, "静止是吸收态");
            }
        }
    }

    /// 静止 ⇒ 签名不变 ⇒ draw 层不 commit。四个可见输入（相位/语言/余额/错误行）任一变了
    /// 都要变。
    #[test]
    fn content_sig_is_stable_when_static_and_moves_with_every_visible_input() {
        let rest = content_sig(
            &MenuAnim::Menu,
            100,
            "",
            Lang::Zh,
            MenuPage::Gacha,
            Motion::Full,
        );
        assert_eq!(
            rest,
            content_sig(
                &MenuAnim::Menu,
                100,
                "",
                Lang::Zh,
                MenuPage::Gacha,
                Motion::Full
            )
        );
        assert_eq!(
            rest,
            content_sig(
                &advance(&MenuAnim::Menu, Motion::Full),
                100,
                "",
                Lang::Zh,
                MenuPage::Gacha,
                Motion::Full
            )
        );
        assert_ne!(
            rest,
            content_sig(
                &MenuAnim::Menu,
                101,
                "",
                Lang::Zh,
                MenuPage::Gacha,
                Motion::Full
            ),
            "余额行会变"
        );
        assert_ne!(
            rest,
            content_sig(
                &MenuAnim::Menu,
                100,
                "DB LOCKED",
                Lang::Zh,
                MenuPage::Gacha,
                Motion::Full
            ),
            "错误行会变"
        );
        // 语言行是**可见**输入：三行的字（抽一次/Pull 1/1回引く/1회 뽑기）全换了 ⇒ 必须换签名。
        for l in Lang::ALL.iter().copied().filter(|l| *l != Lang::Zh) {
            assert_ne!(
                rest,
                content_sig(&MenuAnim::Menu, 100, "", l, MenuPage::Gacha, Motion::Full),
                "{l:?} 换了字却没换签名 ⇒ 静止判定会漏掉这一次像素变化"
            );
        }
        let burst = MenuAnim::Burst {
            rarity: Rarity::N,
            elapsed: 0,
            lines: vec!["X".into()],
        };
        assert_ne!(
            content_sig(&burst, 100, "", Lang::Zh, MenuPage::Gacha, Motion::Full),
            content_sig(
                &advance(&burst, Motion::Full),
                100,
                "",
                Lang::Zh,
                MenuPage::Gacha,
                Motion::Full
            ),
            "扩散期每 tick 都在动 ⇒ 签名必须动"
        );
    }

    /// 2026-10-28 真机量出来的那条缺陷钉成测试：**结果卡停留期（dwell）一帧都不许多投**。
    ///
    /// 判据④ 说"静止仍 0 增量提交"，而当时的签名混的是裸 `elapsed` ⇒ `Reveal` 的
    /// 90/100/130/180 tick 里签名每 tick 变、像素一帧不变（`card::paint` 在 `Reveal` 只读
    /// `lines`/`best`/白闪）。真机那轮 11 次抽取投了 **1408** 帧，必要量 ≈160。
    /// 这里走**真实 reducer**（`after_pull` + `advance`）数"签名变化次数"，也就是 draw 层
    /// 会投的 buffer 数 ⇒ 上界 = 扩散 tick 数 + 白闪 1 + 卡 1 + 回菜单 1。
    #[test]
    fn the_dwell_never_bumps_the_signature() {
        let lines = || vec!["余额 120".to_string()];
        for &motion in &Motion::ALL {
            for &r in Rarity::ALL.iter() {
                let spec = anim_spec(r, motion);
                let mut anim = after_pull(r, lines(), motion);
                let mut seen = content_sig(&anim, 100, "", Lang::Zh, MenuPage::Gacha, motion);
                let mut commits = 1;
                // 走到回静止为止，多给 400 tick 余量（dwell 最长 180）。
                for _ in 0..(spec.burst_ticks + spec.dwell_ticks + 400) {
                    anim = advance(&anim, motion);
                    let now = content_sig(&anim, 100, "", Lang::Zh, MenuPage::Gacha, motion);
                    if now != seen {
                        commits += 1;
                        seen = now;
                    }
                    if anim == MenuAnim::Menu {
                        break;
                    }
                }
                let limit = spec.burst_ticks + 3;
                assert!(
                    commits <= limit,
                    "{r:?}/{motion:?}：抽一次投了 {commits} 帧，必要量是 {}+闪+卡+回菜单 = {limit}",
                    spec.burst_ticks
                );
                // 停留期的**最后两帧**必须同签名（这一条就是原缺陷的直接反面对照）。
                let dwell = MenuAnim::Reveal {
                    best: r,
                    elapsed: spec.dwell_ticks - 2,
                    lines: lines(),
                };
                let late = MenuAnim::Reveal {
                    best: r,
                    elapsed: spec.dwell_ticks - 1,
                    lines: lines(),
                };
                assert_eq!(
                    content_sig(&dwell, 100, "", Lang::Zh, MenuPage::Gacha, motion),
                    content_sig(&late, 100, "", Lang::Zh, MenuPage::Gacha, motion),
                    "{r:?}/{motion:?}：停留期像素没变而签名变了 ⇒ 又会每 tick 重投"
                );
            }
        }
    }

    /// 门禁：**卡片挡着的那段时间，命中表里五格一个都不许可被点**（2026-10-28 真机报的第五条缺陷）。
    ///
    /// 走**真实 reducer**（`after_pull` + `advance`）遍历 `Motion::ALL × Rarity::ALL`，逐 tick 判。
    /// 每条断言都带一份 `hit_test` 的对照，因为这条缺陷的形状正是"**几何上点得到，而那一屏
    /// 没画那个东西**"：只断言 `press` 返回 None 的话，未来把 `press` 写成"永远 None"也能绿。
    ///
    /// ⚠️ 分页把命中表从四张加到五张（多了标题条）而这里**一道把关都不用新加** —— 把关在
    /// [`press`] 这个唯一入口里，不在分派侧。逐页跑的理由：每一页是另一张表，"这一页的五格
    /// 全被挡住"是逐页的性质；新加的第 5 格（标题）也一起判，否则"卡片挂着时能翻页"这个
    /// 形状会漏掉 —— 那等于在动画期把页翻走、回到菜单发现行带换了一屏。
    #[test]
    fn the_card_phase_opens_no_row_to_the_pointer() {
        for page in MenuPage::ALL {
            let rects = rects(page);
            // 几何前提：命中表的矩形**整个在卡片里** ⇒ 卡片重画这一屏时它们全被盖住。
            // 前提没了（比如将来卡片只画半屏）这条门禁就失去意义，所以要当场量着。
            for r in &rects {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.x + r.w <= CARD_W && r.y + r.h <= CARD_H,
                    "{page:?} {r:?} 越出卡片 ⇒ 它不是被卡片盖住，而是压根不在卡里"
                );
            }
            // 逐矩形取中心：前三个是这一页的行项，第四个是语言行，第五个是标题条。
            let centers = rects
                .iter()
                .map(|r| ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32))
                .collect::<Vec<_>>();
            assert_eq!(
                centers.len(),
                5,
                "{page:?}：命中表必须是三行 + 语言行 + 标题条"
            );

            let lines = || vec!["余额 120".to_string()];
            for &motion in &Motion::ALL {
                for &r in Rarity::ALL.iter() {
                    let spec = anim_spec(r, motion);
                    let mut anim = after_pull(r, lines(), motion);
                    let mut busy_ticks = 0;
                    let mut reveal_ticks = 0;
                    for _ in 0..(spec.burst_ticks + spec.dwell_ticks + 400) {
                        // 对照：**静态命中表在任何相位都答得出每一项** —— 只断言 `press` 返回
                        // None 的话，未来把 `press` 写成"永远 None"也能绿，而这一条把它钉死成
                        // "几何上点得到、相位上不该点"，正是原缺陷的形状。
                        for (item, at) in page.rows().iter().zip(&centers[..3]) {
                            assert_eq!(
                                hit_test(&rects, *at),
                                Some(*item),
                                "{page:?} {r:?}/{motion:?}：静态命中表答不出 {item:?} ⇒ 对照失效，测不出东西"
                            );
                        }
                        assert_eq!(
                            hit_test(&rects, centers[3]),
                            Some(MenuItem::Lang),
                            "{page:?} {r:?}/{motion:?}：静态命中表答不出语言行 ⇒ 对照失效"
                        );
                        assert_eq!(
                            hit_test(&rects, centers[4]),
                            Some(MenuItem::Page),
                            "{page:?} {r:?}/{motion:?}：静态命中表答不出标题条 ⇒ 对照失效"
                        );
                        if anim.is_busy() {
                            busy_ticks += 1;
                            if matches!(anim, MenuAnim::Reveal { .. }) {
                                reveal_ticks += 1;
                            }
                            for (n, at) in centers.iter().enumerate() {
                                assert_eq!(
                                    press(&rects, *at, &anim),
                                    None,
                                    "{page:?} {r:?}/{motion:?}：第 {n} 格在卡片还挡着时应答了 ⇒ 看着结果卡又抽掉一次"
                                );
                            }
                        }
                        anim = advance(&anim, motion);
                        if anim == MenuAnim::Menu {
                            break;
                        }
                    }
                    // 回到静止 ⇒ 同一批坐标必须又点得着（否则这条门禁就退化成"永不命中"）。
                    assert!(!anim.is_busy(), "{page:?} {r:?}/{motion:?}：没走回静止");
                    for (item, at) in page.rows().iter().zip(&centers[..3]) {
                        assert_eq!(
                            press(&rects, *at, &anim),
                            Some(*item),
                            "{page:?} {r:?}/{motion:?}：静止后 {item:?} 点不着了"
                        );
                    }
                    assert_eq!(
                        press(&rects, centers[3], &anim),
                        Some(MenuItem::Lang),
                        "{page:?} {r:?}/{motion:?}：静止后语言行点不着了"
                    );
                    assert_eq!(
                        press(&rects, centers[4], &anim),
                        Some(MenuItem::Page),
                        "{page:?} {r:?}/{motion:?}：静止后标题条点不着了 ⇒ 分页成了假功能"
                    );
                    // `--motion off` 根本不进 Burst，但它仍然有 Reveal ⇒ busy 不为 0。
                    assert!(
                        busy_ticks > 0,
                        "{page:?} {r:?}/{motion:?}：一趟都没量到 busy ⇒ 这条门禁在这一档是白跑的"
                    );
                    assert!(
                        reveal_ticks > 0,
                        "{page:?} {r:?}/{motion:?}：没有一 tick 停在结果卡上 ⇒ 用户报的那一幕根本没被走过"
                    );
                }
            }
        }
    }

    /// 白闪**必须**换签名（否则修法会走反：把 `Reveal` 的动画量整个不混 ⇒ 白闪那一帧被
    /// 当作"和结果卡相同"而永远不上屏）。这条是上面那条的护栏。
    #[test]
    fn the_ssr_flash_frame_is_a_distinct_signature() {
        let lines = || vec!["SSR!".to_string()];
        let flash = MenuAnim::Reveal {
            best: Rarity::SSR,
            elapsed: 0,
            lines: lines(),
        };
        let after = MenuAnim::Reveal {
            best: Rarity::SSR,
            elapsed: SSR_FLASH_TICKS,
            lines: lines(),
        };
        assert_ne!(
            content_sig(&flash, 100, "", Lang::Zh, MenuPage::Gacha, Motion::Full),
            content_sig(&after, 100, "", Lang::Zh, MenuPage::Gacha, Motion::Full),
            "白闪与结果卡是两套像素，签名必须分得开"
        );
        // 同一帧内部（elapsed 0 与 1 都还在闪）⇒ 仍然不许变。
        assert_eq!(
            content_sig(&flash, 100, "", Lang::Zh, MenuPage::Gacha, Motion::Full),
            content_sig(
                &MenuAnim::Reveal {
                    best: Rarity::SSR,
                    elapsed: SSR_FLASH_TICKS - 1,
                    lines: lines()
                },
                100,
                "",
                Lang::Zh,
                MenuPage::Gacha,
                Motion::Full
            ),
            "闪的两 tick 是同一张白卡 ⇒ 只该投一帧"
        );
        // reduce/off 不闪 ⇒ 第一帧就是结果卡，签名应与"闪完"那帧相同。
        for &m in &[Motion::Reduce, Motion::Off] {
            assert_eq!(
                content_sig(&flash, 100, "", Lang::Zh, MenuPage::Gacha, m),
                content_sig(&after, 100, "", Lang::Zh, MenuPage::Gacha, m),
                "{m:?} 档没有白闪，两帧应当同签名"
            );
        }
    }

    /// §4.4 的静止基线新论证：切语言 = **一次点击一次换内容 = 恰好 +1 提交**，与点 CLOSE 同族；
    /// 切完之后仍然静止 ⇒ 之后每 tick 签名不再变。这条钉住"静止 1 提交 / 真抽 1,107 提交"
    /// 这对实测数字在 `lang` 进签名之后仍然成立。
    #[test]
    fn switching_lang_bumps_sig_once_then_is_stable() {
        let mut prev = content_sig(
            &MenuAnim::Menu,
            100,
            "",
            Lang::Zh,
            MenuPage::Gacha,
            Motion::Full,
        );
        let mut bumps = 0;
        for l in [Lang::En, Lang::Ja, Lang::Ko, Lang::Zh] {
            let now = content_sig(&MenuAnim::Menu, 100, "", l, MenuPage::Gacha, Motion::Full);
            if now != prev {
                bumps += 1;
            }
            // 同一个语言再算十次都不许变（⇒ draw 层那十次一个 buffer 都不投）。
            for _ in 0..10 {
                assert_eq!(
                    now,
                    content_sig(&MenuAnim::Menu, 100, "", l, MenuPage::Gacha, Motion::Full)
                );
            }
            prev = now;
        }
        assert_eq!(bumps, 4, "转一圈 = 四次内容变化，不多不少");
    }

    /// 翻页要**恰好**换签名，而"开着菜单不动"一次都不许多换。
    ///
    /// 这条是 `69fd158` 那条方法论换到分页上的两面，缺一个都对应一种真会发生的错法：
    /// ① 页**必须**进签名 ⇒ 否则"点了翻页、命中表换了、卡片还画旧页"（与第五条缺陷同族的
    ///    **镜像**形状：一边是"没画的东西应答点击"，一边是"该画的东西不肯提交"）。
    /// ② 页**不许**让静止菜单每 tick 重投 ⇒ 门面上唯一有预算约束的那一档就是"静止 = 1 提交"。
    /// 配套两件（单靠签名这条不够）：`card::Ctx` 里那个 `page` 字段在编译期就要求画师读它，
    /// card.rs 的 `menu_phase_inks_the_header_and_every_row` 逐张比标题带像素。
    #[test]
    fn a_page_switch_bumps_the_signature_exactly_once_and_a_dwell_never_does() {
        // ① 逐页两两互不相等（同页两次必须相等 ⇒ 签名是纯函数）。
        for a in MenuPage::ALL {
            for b in MenuPage::ALL {
                let sa = content_sig(&MenuAnim::Menu, 100, "", Lang::Zh, a, Motion::Full);
                let sb = content_sig(&MenuAnim::Menu, 100, "", Lang::Zh, b, Motion::Full);
                if a == b {
                    assert_eq!(sa, sb, "{a:?}：同一页两次算出两个签名 ⇒ 签名不是纯函数");
                } else {
                    assert_ne!(sa, sb, "{a:?} → {b:?} 没换签名 ⇒ 点了翻页卡片还印旧页");
                }
            }
        }
        // 转一圈 = 每页一次变化，不多不少（与 lang 那条同形）。**路径由 `next()` 走**而不是写死
        // 页名列表（写死的话，加一页而忘改 `next()` 会在这里静默少跑一页），而**次数写死 6**
        // （`ALL.len()` 是恒等式，什么也不判）⇒ 加一页必须来看过这一条。
        let mut page = MenuPage::Gacha;
        let mut prev = content_sig(
            &MenuAnim::Menu,
            100,
            "",
            Lang::Zh,
            MenuPage::Gacha,
            Motion::Full,
        );
        let mut bumps = 0;
        for _ in 0..6 {
            page = page.next();
            let now = content_sig(&MenuAnim::Menu, 100, "", Lang::Zh, page, Motion::Full);
            if now != prev {
                bumps += 1;
            }
            prev = now;
        }
        assert_eq!(
            page,
            MenuPage::Gacha,
            "按六次标题条没回到第一页 ⇒ `next()` 的回卷与 `ALL` 脱节了"
        );
        assert_eq!(bumps, 6, "转一圈六页 = 六次内容变化，不多不少");

        // ② 停在 `Menu` 相放 300 tick：签名一个 bit 都不许动。
        for p in MenuPage::ALL {
            let mut anim = MenuAnim::Menu;
            let mut seen = content_sig(&anim, 1_200, "", Lang::Zh, p, Motion::Full);
            let mut commits = 0;
            for _ in 0..300 {
                anim = advance(&anim, Motion::Full);
                let now = content_sig(&anim, 1_200, "", Lang::Zh, p, Motion::Full);
                if now != seen {
                    commits += 1;
                    seen = now;
                }
            }
            assert_eq!(
                anim,
                MenuAnim::Menu,
                "{p:?}：`Menu` 相自己走掉了 ⇒ 静止档不在这里"
            );
            assert_eq!(
                commits, 0,
                "{p:?}：静止菜单放着 300 tick 换了 {commits} 次签名 ⇒ 每 tick 重投同一帧"
            );
        }
    }

    /// 翻页与换装页那一行钉死四件事，每件各自对应一种**加页时会塌而屏上不报错**的错法：
    /// ① [`MenuPage::ALL`] 的第 0 项必须是 `Gacha`。菜单**开在第 0 页**是 `App` 里写死的
    ///    `MenuPage::Gacha`（不是"取 `ALL[0]`"），而标题条的页码 `1/N` 又由 [`MenuPage::index`]
    ///    得出 ⇒ 枚举顺序一改，"开在哪一页"和"页码写着几"就分家，而它照样换页、照样有像素，
    ///    屏幕上没有任何一行会说出"第一页不是盲盒了"。
    /// ② **每一页的签名必须互不相同** ⇒ "翻到了而画面不动"在结构上不可能。这一条抓的是
    ///    `page` 没进 [`content_sig`]，而它一旦没进去，翻页就是一个能点而看不见的控件。
    /// ③ `NextOutfit` 只许挂在 `Dress` ⇒ 别页不许有第二个"换一件"的入口。它是**换装这一页
    ///    存在的理由**（配件由菜单选，不由命令行选），挂在两页上就是同一件事有两个入口。
    /// ④ `Quit` 不许在 `Gacha` 上 —— 那是右键落地的默认页，"一次点击就退出"是这条决定想避免的
    ///    那件事本身（`no_item_lives_on_two_pages` 抓的是重复挂载，抓不住"搬家搬到第一页"）。
    #[test]
    fn page_one_is_first_and_the_outfit_cycle_lives_on_one_page() {
        assert_eq!(
            MenuPage::ALL[0],
            MenuPage::Gacha,
            "`ALL[0]` 不再是 `Gacha` ⇒ 菜单开在第 0 页而标题条写着『1/N』的那一页不是第一页了"
        );
        for a in MenuPage::ALL {
            let sig_a = content_sig(&MenuAnim::Menu, 100, "", Lang::Zh, a, Motion::Full);
            for b in MenuPage::ALL {
                if a == b {
                    continue;
                }
                assert_ne!(
                    content_sig(&MenuAnim::Menu, 100, "", Lang::Zh, b, Motion::Full),
                    sig_a,
                    "{a:?} 与 {b:?} 签名相同 ⇒ 翻页没有画面变化（`page` 没进签名）"
                );
            }
        }
        let on: Vec<MenuPage> = MenuPage::ALL
            .into_iter()
            .filter(|p| p.rows().contains(&MenuItem::NextOutfit))
            .collect();
        assert_eq!(
            on,
            vec![MenuPage::Dress],
            "`NextOutfit` 的挂载页必须恰好是 {on:?} ⇒ 它现在挂在换装页"
        );
        assert!(
            !MenuPage::Gacha.rows().contains(&MenuItem::Quit),
            "`Quit` 挪到了右键落地的默认页 ⇒ 一次点击就能退出，那条'至少两次点击'的代价没了"
        );
    }

    #[test]
    fn burst_radius_grows_monotonically_and_stays_in_the_card() {
        // 只验 Full/Reduce：`off` 档 `after_pull` 直接给 `Reveal`，扩散那一帧**根本不画**，
        // 而这一档的 `burst_radius` 会退化成"第 0 格就满块"（见它的注释）—— 拿它出图既
        // 不是交付观感，也不是在测任何真会被画出来的东西。
        for motion in [Motion::Full, Motion::Reduce] {
            for r in Rarity::ALL {
                let spec = anim_spec(r, motion);
                let mut prev = -1;
                for t in 0..spec.burst_ticks {
                    let rad = burst_radius(t, spec);
                    assert!(rad > prev, "{r}/{motion:?} 的扩散在 tick {t} 没长大");
                    assert!(rad <= CARD_W / 2, "{r}/{motion:?} 的扩散越出卡片：{rad}");
                    prev = rad;
                }
                // 尾帧之后不许回头增长（elapsed 超上限时 clamp，draw 层不该画出格外方块）。
                assert_eq!(burst_radius(spec.burst_ticks * 3, spec), prev);
            }
        }
    }

    #[test]
    fn white_flash_only_at_the_head_of_an_ssr_reveal() {
        let ssr = MenuAnim::Reveal {
            elapsed: 0,
            lines: vec![],
            best: Rarity::SSR,
        };
        assert!(white_flash(&ssr, Motion::Full));
        assert!(white_flash(
            &MenuAnim::Reveal {
                elapsed: SSR_FLASH_TICKS - 1,
                lines: vec![],
                best: Rarity::SSR,
            },
            Motion::Full
        ));
        assert!(!white_flash(
            &MenuAnim::Reveal {
                elapsed: SSR_FLASH_TICKS,
                lines: vec![],
                best: Rarity::SSR,
            },
            Motion::Full
        ));
        assert!(
            !white_flash(
                &MenuAnim::Reveal {
                    elapsed: 0,
                    lines: vec![],
                    best: Rarity::SR
                },
                Motion::Full
            ),
            "只有 SSR 闪白"
        );
        assert!(!white_flash(&MenuAnim::Menu, Motion::Full));
        // 判据②：可访问性那一档要**真的**不闪，而且四档里哪一档都不闪（SSR 也照样不闪）。
        for motion in [Motion::Reduce, Motion::Off] {
            for r in Rarity::ALL {
                assert!(
                    !white_flash(
                        &MenuAnim::Reveal {
                            elapsed: 0,
                            lines: vec![],
                            best: r
                        },
                        motion
                    ),
                    "{motion:?} 档在 {r} 上还闪白"
                );
            }
        }
    }

    /// 排版可行性证明（§4.5 换成字体驱动的版本）。竖向那条算术不变；横向**不再按字数**：
    /// 旧的 `18 字符 × STEP 6 × TEXT_PX 2 = 216` 是 5×7 等宽点阵的算术，对 CJK（每字 ≈1 em）
    /// 与拉丁（窄得多）混排必然一边宽一边窄 ⇒ 预算改成 [`MAX_LINE_PX`]，用真字体量。
    /// 与 `text.rs::every_locale_fits_the_card` 的分工：那条量的是"最坏的一行装不装得下"，
    /// 这条量的是"排版契约本身（行数/行距/数字不裁）成不成立"。
    #[test]
    fn report_budget_fits_the_card() {
        assert!(
            2 * PAD + MAX_REPORT_LINES as i32 * LINE_STEP <= CARD_H,
            "结果卡装不下 {} 行",
            MAX_REPORT_LINES
        );
        // ⚠️ 上面那条对着 `CARD_H` 的证明**不够**：底部还有一条 footer（错误行 / 语言行），
        // 结果卡不许把行写到它上面。`MAX_REPORT_LINES` 从 7 降到 6 就是这条逼出来的。
        //
        // 版式重做后这条证明要**按真实几何**核（色带 + 明细行），不再是"从 PAD 起等距 6 行"
        // 的理想化算式 ⇒ 直接用 [`band`] / [`reveal_rows`] 的量。
        let band = band();
        let rows = reveal_rows();
        assert_eq!(
            rows.len(),
            MAX_REPORT_LINES - 1,
            "色带装第 0 行，其余行走这里"
        );
        assert!(
            band.y + band.h <= rows[0].y,
            "色带底边 {} 压进第一行 {}",
            band.y + band.h,
            rows[0].y
        );
        let last = rows.last().unwrap();
        assert!(
            last.y + last.h <= FOOTER_Y,
            "结果卡最后一行的底边 {} 压进 footer {FOOTER_Y} ⇒ 余额/语言行会被明细盖住",
            last.y + last.h
        );
        for w in rows.windows(2) {
            assert!(!overlaps(w[0], w[1]), "明细行相邻却相交 ⇒ 两行字叠在一起");
        }
        assert_eq!(
            REVEAL_ROW_H,
            text::line_height(text::LOGICAL_PX),
            "行高应当正好等于字体行高（不是行步进）⇒ 行底块里文字不多不少占满"
        );
        // 拼装处也验一次：`report_lines` 在**最坏输入**（十连）下真的没超过这个数。
        assert_eq!(
            1 + 1 + TOP_ITEMS + 1 + 1,
            MAX_REPORT_LINES,
            "标题+档位计数+明细+更多+碎片 就是行数预算的全部 ⇒ 对不上说明其中一处改了没同步"
        );
        // 行步进必须是**字体度量**给的，不是手抄常数：换字体/换字号时这条会红，
        // 而不是等卡片上的两行字叠在一起。
        let px = text::LOGICAL_PX;
        assert!(
            LINE_STEP >= text::line_height(px),
            "行步进 {LINE_STEP} 小于字体行高 {} ⇒ 相邻行相交（leading 是负的）",
            text::line_height(px)
        );
        assert_eq!(
            LINE_STEP - text::line_height(px),
            2,
            "留的 leading 就是这个数，改了常量要看得见"
        );
        // **数字永不裁**（读错钱比看不见更糟，§4.4 的降级优先级最后一条）。
        for &l in &Lang::ALL {
            for &scale in &[1.0f32, 1.5, 2.0] {
                let money = l10n::line_balance(l, 9_999_999);
                assert_eq!(
                    fit(&money, scale),
                    money,
                    "{l:?}/{scale}× 把余额裁了 ⇒ 预算破了，只能缩徽标/砍标签，不许动数字"
                );
                let shards = l10n::line_shards(l, 999_999);
                assert_eq!(fit(&shards, scale), shards, "{l:?}/{scale}× 把碎片裁了");
            }
        }
    }

    /// §4.5 的口径证明：**排版预算与显示器缩放无关**。同一句话在 1×/1.5×/2×（以及夹进同一档的
    /// 1.25×）上必须截在**同一个字**上 —— 否则门禁绿着、1× 屏上的字却被切了一半（上一版
    /// `CARD_W` 的注释写的就是这个坑）。
    ///
    /// ⚠️ **这条比批准的方案（§4.5"拉丁允许漂 2 字、只有 CJK 逐位相等"）更强，因为地基换了**：
    /// 上一版的前提"CJK 每字正好 1 em ⇒ 没有进位"实测是**假的**（`ab_glyph` 的 `PxScale` 是
    /// 字体高度不是 em，汉字 advance = 0.6906·px ⇒ 三档逐字取整 11/17/22，1.5× 那档必然多进
    /// 一位）。按每档自己的取整宽决定截点，实测就漂成 [20, 19, 20]。现在截点只由
    /// [`advance_bound_log`]（逻辑域上界）决定 ⇒ **任何文种都逐位相等**，物理那一档只需要证明
    /// "画得下"（下面第二条断言）。代价是每字最多 1 逻辑 px 余量，一行少装约一个字。
    #[test]
    fn report_budget_is_scale_independent() {
        // 1.25 也放进来：它夹不进任何一档（`physical_px` 会把它折回 16 px）⇒ 排版必须和 1×
        // 完全一致，这一条抓的是"预算按原始 scale 放大、字按档位画"那种顶穿右边距的写法。
        let scales = [1.0f32, 1.25, 1.5, 2.0];
        // 测料用**目录里真实存在的中文名**连起来，而不是随手打一串 CJK：缺字的 advance
        // 是 0 ⇒ `line_width` 会算出"放得下"，这条门禁就自己把自己骗过去了（而且手打的串
        // 长度刚好 = 预算时，`fit` 根本不会截，测的是个空条件）。
        let catalog = Catalog::default_v1().unwrap();
        let cjk: String = catalog.items.iter().map(|i| i.name_for("zh")).collect();
        assert!(
            cjk.chars().count() > 14,
            "测料太短（{} 字）⇒ 1× 档压根不会截，这条断言就退化成'没坏'",
            cjk.chars().count()
        );
        assert!(
            crate::text::missing(&cjk).is_none(),
            "目录里有名字不在字体子集里：{:?} ⇒ 该重跑子集，别改测试",
            crate::text::missing(&cjk)
        );
        let kept: Vec<usize> = scales
            .iter()
            .map(|&s| fit(&cjk, s).chars().count())
            .collect();
        assert!(
            kept.windows(2).all(|w| w[0] == w[1]),
            "CJK 在 {scales:?} 上截到不同字数：{kept:?} ⇒ 截点不再只由逻辑预算决定"
        );
        assert!(kept[0] > 1, "截到只剩省略号 = 预算算错：{kept:?}");
        for &s in &scales {
            let out = fit(&cjk, s);
            assert!(out.chars().count() < cjk.chars().count(), "{s}× 竟然没截");
            assert!(out.ends_with('…'), "{s}× 截断没留可见痕迹：{out:?}");
            assert!(
                line_width(&out, s) <= line_budget_px(s),
                "{s}× 截完还超物理预算：{} > {} ⇒ 逻辑上界挡不住这一档的字宽（会顶穿右边距）",
                line_width(&out, s),
                line_budget_px(s)
            );
        }
        // 拉丁：现在也逐位相等（同一个理由：截点不看每档的取整宽）。哪一档都不许"根本不截"
        // 或"截到空"，那两种都是预算算错而不是排版风格。
        let latin = "Balance 1,240 Shards 999,999 DEMO extra words here".to_string();
        let kept_l: Vec<usize> = scales
            .iter()
            .map(|&s| fit(&latin, s).chars().count())
            .collect();
        assert!(
            kept_l.windows(2).all(|w| w[0] == w[1]),
            "拉丁在 {scales:?} 上截点漂了：{kept_l:?}"
        );
        for (s, k) in scales.iter().zip(&kept_l) {
            let s = *s;
            assert!(
                *k > 1 && *k < latin.chars().count(),
                "{s}× 的截点不像话：{k}"
            );
            let out = fit(&latin, s);
            assert!(
                line_width(&out, s) <= line_budget_px(s),
                "{s}× 拉丁截完还超预算：{}",
                line_width(&out, s)
            );
        }
    }

    /// **强调条挤掉的宽度不能让任何一个菜单标签被截**（§4.5 新几何自己引入的风险）。
    ///
    /// 三条断言不是重复，是同一个风险的三个口径，缺一条就有一种对应的错法：
    /// ① [`line_bound_log`] ≤ [`label_rect`] 的逻辑宽 = **与缩放无关**的那条证明（1× 屏上
    ///    字被切一半正是"只按当前档量"漏掉的，判据①）；② `line_width` ≤ `budget_for` 的物理宽
    ///    = 这一档**真的画得下**（①是上界，不是实测宽）；③ `fit_to` 原样返回 = **屏幕上看不见
    ///    `…`**（前两条数学上够了，但第三条是玩家实际读到的那句话，口径换了也得钉住）。
    ///
    /// ⚠️ 只量中文会绿得毫无意义：`Pull 10` / `閉じる` / `10회 뽑기` 都比「十连」宽（§7-R13），
    /// 而 1.5× 那档汉字取整成 17 px（不是 1 em ⇒ 逐 char 的进位不可推算）。
    ///
    /// 分页把可点行从三条变成**九条**（走路/跑步/跳跃/爬墙/暂停/退出都在其中）⇒ 这里必须
    /// 逐页量。这一条同时是"新字都在子集里"的现场证据：`text::missing` 在 {lang} 那一档
    /// 报的就是"该重跑子集"，不是"该改测试"。
    #[test]
    fn menu_row_labels_fit_the_accent_indent() {
        for &lang in &Lang::ALL {
            for page in MenuPage::ALL {
                for row in layout(page) {
                    let label = row.item.label(lang);
                    let t = label_rect(row.as_rect());
                    assert!(
                        crate::text::missing(&label).is_none(),
                        "{lang:?} 的菜单项 {:?}「{label}」有字不在子集里：{:?} ⇒ 该重跑子集，别改测试",
                        row.item,
                        crate::text::missing(&label)
                    );
                    assert!(
                        line_bound_log(&label) <= t.w,
                        "{lang:?} 「{label}」逻辑上界 {} > 让出强调条后的 {} 逻辑 px ⇒ \
                     这行会带上 `…`（菜单项永远不该被截：项名就是可点性的全部说明）",
                        line_bound_log(&label),
                        t.w
                    );
                    for &scale in &[1.0f32, 1.25, 1.5, 2.0] {
                        let budget = budget_for(t.w, scale);
                        assert!(
                            line_width(&label, scale) <= budget,
                            "{lang:?} @{scale}×「{label}」实宽 {} > 预算 {budget} ⇒ 顶穿行底右边",
                            line_width(&label, scale),
                        );
                        assert_eq!(
                            fit_to(&label, budget, scale),
                            label,
                            "{lang:?} @{scale}× {page:?} 菜单项 {:?} 被截了 ⇒ 行底几何或字号漂了",
                            row.item
                        );
                    }
                }
            }
        }
    }

    /// 结果卡逐条文案：词序各随其文（绝不"英文词序 + 本地词表"拼接）、一行一条、
    /// **演示标不占结果卡的行**（它在标题行，`l10n::header_shards`）。
    /// ㉜ 同族：**「不保存」标也不占行** —— 它在 `paint_footer` 的左格，与错误行同格且让位给它
    /// （证人 = `card::tests::{unsaved_stamp_changes_the_result_card_pixels,
    /// error_line_outranks_the_unsaved_mark, no_mark_when_the_pull_is_persisted}`）。
    /// 下面那句 `contains("演示")` 因此继续成立，而它**不构成「不保存」的证人**（两枚标不是一件事）。
    /// ⚠️ 旧的 `lines.iter().all(is_ascii)` 删了：现在默认中文，那条断言会把交付本身当 bug。
    /// 取而代之的是"每个上都屏的字都在字体里"（`text::missing`），同 §4.2 门禁 ①②③ 那一族。
    #[test]
    fn report_lines_are_one_per_line_in_the_puller_language() {
        let items = vec![
            ("太空猫".to_string(), Rarity::N, false),
            ("皇冠".to_string(), Rarity::SR, true),
        ];
        let lines = report_lines(&[1, 0, 1, 0], &items, 8, Lang::Zh, 1.0);
        assert_eq!(lines[0], "2 抽 最高 SR");
        assert_eq!(lines[1], "SR1 N1", "档位计数行从高到低、只列非零档");
        assert_eq!(lines[2], "SR 皇冠 重复", "明细先列最高档");
        assert_eq!(lines[3], "N 太空猫 新");
        assert_eq!(lines[4], "碎片 +8");
        assert!(!lines.iter().any(|l| l.contains("演示")), "演示标不在这");
        for l in &lines {
            assert!(text::missing(l).is_none(), "上屏的字不在字体子集里：{l:?}");
        }
        // 同一份抽取在 en 下**词序不同**（不是把中文换词）：这条钉住"各语言各写模板"。
        let en = report_lines(&[1, 0, 1, 0], &items, 8, Lang::En, 1.0);
        assert_eq!(en[0], "2 pulled, best SR");
        assert_eq!(en[4], "+8 shards");
        assert_eq!(en[2], "SR 皇冠 DUP", "物品名保留目录中文（§7-R12）");
        // 全 0 计数（理论不可达，防御病态输入）不许 panic。
        let empty = report_lines(&[0, 0, 0, 0], &[], 0, Lang::Zh, 1.0);
        assert_eq!(empty[0], "0 抽");
    }

    /// §4.4 / §7-R10：卡片上的字在**抽取那一刻**烤成字符串 ⇒ 之后切语言不改已挂着的卡。
    /// 这条不是"懒得重翻译"的托词，是有测试的语义：当前显示的卡永远与生成它时的语言一致。
    #[test]
    fn baked_lines_keep_the_language_they_were_pulled_in() {
        let items = vec![("太空猫".to_string(), Rarity::N, false)];
        let zh = report_lines(&[1, 0, 0, 0], &items, 4, Lang::Zh, 1.0);
        let anim = MenuAnim::Reveal {
            elapsed: 0,
            lines: zh.clone(),
            best: Rarity::N,
        };
        // 走到"下一个 tick"再"切语言"：anim 里的行数与内容一个字都不动。
        let after = advance(&anim, Motion::Full);
        match &after {
            MenuAnim::Reveal { lines, .. } => assert_eq!(lines, &zh),
            other => panic!("reveal 第一格该还是 reveal，得到 {other:?}"),
        }
        // 换语言只影响**下一次**抽取（重新调 report_lines 才拿到英文）。
        let en = report_lines(&[1, 0, 0, 0], &items, 4, Lang::En, 1.0);
        assert_ne!(en, zh, "换了语言还是中文 ⇒ 词表没接上");
        assert!(en.iter().all(|l| !l.contains("抽")));
        // 语言行只在 `Menu` 相位可点（`is_busy` 挡住 burst/reveal）⇒ 上面这个"改不到"
        // 是界面语义而不是实现巧合。
        let busy = MenuAnim::Burst {
            rarity: Rarity::N,
            elapsed: 0,
            lines: zh.clone(),
        };
        assert!(busy.is_busy(), "burst 期必须挡住点击，否则卡到一半会换字");
        assert!(after.is_busy());
    }

    /// 排版契约：十连不许超行、任何行在任何缩放下不许超宽。这两条是 draw 层"不切词"的前提，
    /// 所以在纯逻辑层就钉死 —— 渲染层的逐点裁剪只会把词切一半，不会报错。
    #[test]
    fn ten_pull_report_fits_the_card_budget() {
        // 物品名取目录里**真实**的中文名（§7-R12 翻向后四档都存在，但 zh 是最宽的一档 ⇒
        // 预算测料照旧锚 `name_for("zh")`，en 名更短、宽度门禁自然满足）。
        // 用 "cat_item_0" 这种 ASCII 占位测不出 CJK 的宽度。
        let catalog = Catalog::default_v1().unwrap();
        let names: Vec<String> = catalog
            .items
            .iter()
            .map(|i| i.name_for("zh").to_string())
            .collect();
        assert!(names.len() >= 10, "目录不足 10 件 ⇒ 这条测的是空东西");
        let items: Vec<(String, Rarity, bool)> = (0..10)
            .map(|i| (names[i].clone(), Rarity::ALL[i % 4], i % 3 == 0))
            .collect();
        let counts = [4, 3, 2, 1];
        for &l in &Lang::ALL {
            for &scale in &[1.0f32, 1.5, 2.0] {
                let lines = report_lines(&counts, &items, 999_999, l, scale);
                assert!(
                    lines.len() <= MAX_REPORT_LINES,
                    "{l:?} 结果卡 {} 行 > 预算 {MAX_REPORT_LINES}",
                    lines.len()
                );
                let budget = line_budget_px(scale);
                for line in &lines {
                    let w = line_width(line, scale);
                    assert!(
                        w <= budget,
                        "{l:?} @ {scale}× 行超宽 {w} > {budget}：{line:?}"
                    );
                    assert!(
                        text::missing(line).is_none(),
                        "{l:?} 上有画不出来的字：{line:?}"
                    );
                }
                assert_eq!(lines[1], "SSR1 SR2 R3 N4", "档位计数行四语言同形");
                // 六行的形状固定：标题 / 档位 / 明细×2 / 其余并一行 / 碎片。
                assert_eq!(
                    lines.len(),
                    6,
                    "十连的行数就是六行，多一行少一行都是契约破了"
                );
                assert_eq!(lines[4], l10n::line_more(l, 8), "剩下的条目并进一行");
                assert_eq!(
                    *lines.last().unwrap(),
                    l10n::line_shards(l, 999_999),
                    "最后一行永远是碎片（演示标在标题行）"
                );
            }
        }
    }

    /// 按**像素**截断，且绝不切在字节中间。预算由 `CATALOG` 真实宽度量出来，不写死字数
    /// （写死的 "19 个字符"下次改常量就变成假失败：失败得没错但原因离谱）。
    #[test]
    fn fit_truncates_by_pixels_not_bytes() {
        // 字符串按预算生成而不是写死长度：取"必然超宽"的串。
        let long_digits: String = (0..200).map(|i| (b'0' + (i % 10) as u8) as char).collect();
        let exact = fit(&long_digits, 1.0);
        assert!(exact.ends_with('…'), "截断要留下可见痕迹");
        assert!(
            line_width(&exact, 1.0) <= line_budget_px(1.0),
            "截完还超预算"
        );
        // 不超预算的串原样返回，无端补点就是把字改错了。
        let short = "余额 1,240";
        assert_eq!(fit(short, 1.0), short);
        assert_eq!(fit("", 1.0), "");
        // CJK 每字 ≈1 em ⇒ 同样的预算装的字数远少于 ASCII。这条是"按字数截"为什么会
        // 一边宽一边窄的直接证据。
        let cjk = fit(&"蓝".repeat(60), 1.0);
        assert!(
            cjk.chars().count() < exact.chars().count(),
            "CJK 截出来的字数不比拉丁少 ⇒ 预算不是按像素算的：{} vs {}",
            cjk.chars().count(),
            exact.chars().count()
        );
        // 逐 char 累加 ⇒ 结果永远在 char 边界上（原来靠"不切半个 UTF-8"的写法换成了像素）。
        assert!(cjk.is_char_boundary(cjk.len()));
        // 预算连省略号都放不下 ⇒ **什么都不画**，而不是画一个顶穿右边距的 `…`。
        assert!(
            fit_to("抽取失败", advance_px('蓝', 1.0) - 1, 1.0).is_empty(),
            "放不下省略号还硬画 ⇒ 顶穿出界，而像素门禁看不见这件事"
        );
    }
}

//! 菜单卡片的**像素层**：吃一块 `wl_shm` 的 Argb8888 画布（小端 = B,G,R,A，需预乘），
//! 画出三种相位：菜单 / 稀有度扩散 / 结果卡。
//!
//! 这里**不出现任何 wayland 类型**（和 `menu.rs` 同族约束）：只吃 `(canvas, 尺寸, 缩放)`。
//! 好处不是"整洁"，而是**能在 headless 里出图** —— `OPET_CARD_DUMP=1 cargo test -p
//! overlay-common -- card::tests::dump_each_phase` 会把每个相位写成 `/tmp/` 下的 PPM。
//! 像素级的数字门禁看不见"少了一块"（M2 的"整张脸不存在"是被 14 项全绿放过去的），
//! 所以这一步的验收必须包含目视。
//!
//! 坐标口径：[`menu`] 的常量全是 **logical**，画布是 **物理**像素，所以本模块唯一的换算是
//! `×scale`。字号同样按 logical 定（[`crate::text::LOGICAL_PX`] = 16 逻辑像素 ⇒ 物理档由
//! [`crate::text::physical_px`] 给出，1× = 16、1.5× = 24、2× = 32），于是"这行字装不装得下"
//! 这类预算只需要证一次。⚠️ 换算**只发生在 [`px`] 与 [`draw_in`] 两处**：字宽/字高走
//! [`line_w`]/[`line_h`]，断言侧走 `Shot::w_log`/`h_log`，谁再自己乘一遍 scale 就会出现
//! "画的位置和命中的位置差 1 px"那一类只有真机看得见的 bug。

use petcore::gacha::Rarity;

use crate::font;
use crate::l10n::{self, Key, Lang};
use crate::menu::{
    self, CARD_H, CARD_W, CORNER, FOOTER_GAP, MenuAnim, MenuPage, PAD, RectI, TEXT_PX,
};
use crate::panel::{self, PanelKind, PanelRow};
use crate::settings::Motion;
use crate::text;

/// 卡片底板色（§4.5 的 `#1B1D22`；旧的 `#1B1E23` 差一档蓝，新版按方案取齐）。
const BG: u32 = 0x1B_1D_22;
/// 卡片描边（§4.5 的 `#2E323A`）。**非文字** ⇒ 不参与 4.5:1 那条门禁（它比底板亮就行）。
const EDGE: u32 = 0x2E_32_3A;
/// 行底（菜单项与结果卡明细共用，§4.5 的 `#22252B`）与行左端的强调条
const ROW: u32 = 0x22_25_2B;
const ACCENT: u32 = 0x4A_52_5C;
/// 正文与次要文字
const FG: u32 = 0xE6_E9_EE;
const FG_DIM: u32 = 0x9A_A0_A6;
/// **深墨**：压在亮块（档位色带、burst 牌）上的那一支。
///
/// ⚠️ 这里刻意**不**复用 `BG`，是本轮实测逼出来的：`BG` 是 `#1B1D22`，它对 SR 的
/// `#A855F7` 只有 **4.26:1**（差 0.24 就"看着还行但门禁红"），而近黑 `#0A0C0F` 对四档
/// 全部 ≥ 4.95 ⇒ 同一支墨既要能压住亮金、又要能压住紫。见 `ink_on` 与
/// `every_paintable_block_has_a_legible_ink`。
const INK: u32 = 0x0A_0C_0F;
/// DRYRUN 标：用 SSR 的金，一眼和真档区分开（内存库不写盘，这条必须显眼）
const WARN: u32 = 0xF5_B3_01;
/// 错误行（库打不开、存档写不进去都靠它出声，不 panic 也不退出）。
///
/// ⚠️ 从 `#E5484D` **提亮**到 `#FF7B80`：旧值在新底板上只有 **4.31:1**，而这一行是唯一
/// 要让人"当场知道出事了"的红字 ⇒ 4.5:1 门禁直接把它判红。错误正文本身仍是英文
/// （`petstore` 的 `Display`，本轮不译，§7-R9），全文同时进 stderr。
const ERR_FG: u32 = 0xFF_7B_80;
/// SSR 白闪：判据②要求的"亮度上限 0.85"⇒ `0xD8` = 216/255 = 0.847。
///
/// 原来这里是纯白 `#FFFFFF`：整卡过白对前庭敏感的人是最坏的一种闪烁（面积最大、亮度最高），
/// 而"闪一下"要传达的只是"这抽不一般"，不需要把亮度推到上限。
/// `flash_is_capped_at_85_percent_brightness` 钉的是这个数，不是注释。
const FLASH: u32 = 0xD8_D8_D8;

/// 0xRRGGBB ⇒ 画布上的 4 字节。`wl_shm::Format::Argb8888` 在小端机器上内存序是 B,G,R,A，
/// 且要求**预乘** alpha；这里所有颜色 a=255 ⇒ 预乘不变，所以 M4 那条"直通 alpha 塞进来
/// 会出黑描边"的坑在 UI 侧不存在（卡片没有半透明像素，透明只发生在卡片之外）。
pub const fn bgra(rgb: u32) -> [u8; 4] {
    let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
    [b as u8, g as u8, r as u8, 255]
}

/// logical → 物理（四舍五入，和 `app::to_phys_of` 同口径）。
fn px(v: i32, scale: f32) -> i32 {
    (v as f32 * scale).round() as i32
}

/// 物理矩形 `(x, y, w, h)` —— 本模块内部**唯一**的几何形态（逻辑矩形一律经 [`phys`] 进来）。
type Phys = (i32, i32, i32, i32);

/// logical 矩形 → **物理** `(x, y, w, h)`。
///
/// 两条规矩都为了"画的位置和命中的位置差 1 px"那一类只有真机看得见的 bug：
/// ① 右/下边取 `px(x + w)` 一次舍入，**不是** `px(x) + px(w)` 两次 ⇒ 与 [`draw_in`] 的右边、
/// `hit_test` 的命中矩形、`app.rs` 的 input region 落在同一条线；
/// ② 全模块只有这里和 [`draw_in`] 做这道换算，谁再自己乘一遍 scale 就会出现两处几何漂移。
fn phys(r: RectI, scale: f32) -> Phys {
    let (x0, x1) = (px(r.x, scale), px(r.x + r.w, scale));
    let (y0, y1) = (px(r.y, scale), px(r.y + r.h, scale));
    (x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

/// 一个 logical 矩形在这一档上给文字的**物理**预算。
///
/// ⚠️ 这里**不能**用 [`phys`] 的宽：`phys` 的宽是 `logical × scale` 再取整，而 [`menu::fit_to`]
/// 把物理预算折回逻辑域时除的是**字号档**（[`menu`] 的 `tier_ratio` ∈ {1, 1.5, 2}）。1.25× 的屏
/// 夹在 16 px 档（比 = 1.0）上，两个口径一旦混用，同一句话在 1.25× 就比 1×/1.5×/2× **少截一个
/// 字** ⇒ "截点与缩放无关"（提交 5 论证过、由 `report_budget_is_scale_independent` 钉住的那条）
/// 当场失效。所以文字预算一律走 [`menu::budget_for`]，和 `line_budget_px` 同一个函数。
fn budget_of(r: RectI, scale: f32) -> i32 {
    menu::budget_for(r.w, scale)
}

/// 物理字号 = logical 字号 × 缩放，至少 1（算成 0 会把整行文字抹掉 —— 那是"看不见"
/// 而不是"报错"，最难查的一种）。
///
/// ⚠️ 只有**降级路径**（`font.rs` 的 5×7 点阵）用它。真字体走 [`text::physical_px`] 的档位表
/// （16/24/32），字号是 `LOGICAL_PX = 16` 而不是"字模像素 ×2"，两者不同量纲，别混。
fn text_px(scale: f32) -> i32 {
    px(TEXT_PX, scale).max(1)
}

/// 字体资产在不在。整个模块只在这一处分叉 ⇒ "真字体 / 降级点阵"不会各画一半。
///
/// 留降级路径的理由不是整洁，是硬约束 3「宠物崩溃不能影响桌面」：资产出事只能不画字，
/// 不能炸进程。CI 那边 `text.rs::face_is_available` 与
/// `text.rs::every_listed_codepoint_has_a_glyph_in_the_asset` 强制它成功，
/// 否则会出现"CI 走兜底、真机走真字体"两套排版（§7-R5）。
fn font_ready() -> bool {
    text::face().is_some()
}

/// 一行的**物理**字号。
fn face_px(scale: f32) -> i32 {
    if font_ready() {
        text::physical_px(scale)
    } else {
        text_px(scale)
    }
}

/// 一行字有多宽（**物理**像素）。右对齐/居中用它 ⇒ 与 [`menu::line_width`] 完全同口径
/// （两处都是逐 char advance 相加），所以"截在哪里"和"画到哪里"不可能差 1 px。
fn line_w(s: &str, scale: f32) -> i32 {
    if font_ready() {
        text::measure(s, text::physical_px(scale))
    } else {
        font::text_width(s, text_px(scale))
    }
}

/// 一行字占多高（**物理**像素）：字体度量给的行高，或点阵的 7 × 字号。
fn line_h(scale: f32) -> i32 {
    if font_ready() {
        text::line_height(text::physical_px(scale))
    } else {
        font::GLYPH_H * text_px(scale)
    }
}

/// 画一行字。`x`/`top` 是**物理**像素的左上角（不是基线 —— 基线由字体度量在这里算）。
///
/// `top + ascent` 就是基线：这一行**上沿贴 top**，所以调用方只需要给矩形，不需要知道
/// 字体度量的存在。降级点阵本来就从 top 画起，两者观感一致。
fn draw_line(canvas: &mut [u8], stride: usize, x: i32, top: i32, scale: f32, rgb: u32, s: &str) {
    if font_ready() {
        let px = face_px(scale);
        text::draw(canvas, stride, x, top + text::ascent(px), px, rgb, s);
    } else {
        font::draw_str(canvas, stride, x, top, text_px(scale), rgb, s);
    }
}

/// 在 logical 矩形 `r` 里**垂直居中**画一行字，水平位置由 `align` 决定。
/// 抽出来是因为"行带 + 底部语言行"两类共五处都靠它，而每处自己算 `(h - line_h)/2`
/// 迟早会有一处忘了换口径。
enum Align {
    Left,
    /// 贴矩形的**右内边**，不是卡片右边：底部那一行左边还压着错误行。
    Right,
}

fn draw_in(
    canvas: &mut [u8],
    stride: usize,
    r: RectI,
    scale: f32,
    rgb: u32,
    s: &str,
    align: Align,
) {
    let (x, top) = pen_in(r, s, scale, align);
    draw_line(canvas, stride, x, top, scale, rgb, s);
}

/// [`draw_in`] 的**落笔点**（物理像素，字框左上）。单独成函数只为了一个理由：字和它底下的
/// 底板必须是**同一个算式**的两个调用 —— 各算一份就会出现"底板偏 1 px、字压出边"，
/// 而那只有出图过眼看得见（判据①）。
fn pen_in(r: RectI, s: &str, scale: f32, align: Align) -> (i32, i32) {
    let (x0, y0, h) = (px(r.x, scale), px(r.y, scale), px(r.h, scale));
    let top = y0 + ((h - line_h(scale)) / 2).max(0);
    // 右边界用 `px(x + w)`（一次舍入）而不是 `px(x) + px(w)`（两次）⇒ 与 `menu::footer()`
    // 的矩形、`hit_test` 的命中区同一条边线，差 1 px 就会出现"点得到却看着没贴齐"。
    let right = px(r.x + r.w, scale);
    let x = match align {
        Align::Left => x0,
        Align::Right => (right - line_w(s, scale)).max(x0),
    };
    (x, top)
}

/// 画一行字，**先在它底下垫一块 [`BG`] 底板**（只盖住字自己的框 + 一圈气）。
///
/// 为什么 footer 那两条需要而别处不需要：它们压着的底色**不是恒定的** —— `Burst` 的扩散块
/// 会长到盖住卡片下半部（出图实测：N 档 `elapsed=2` 时"余"字整字埋进浅灰块里，而
/// `FG_DIM` 压 N 灰只有 1.4:1 = 读不出）。`ink_on` 在这里**结构上救不了**：同一个字一半在块内
/// 一半在块外 ⇒ 任何单一墨色都必错一半，正解是让"字底下的颜色"重新变成已知量（M3-b 给
/// burst 牌垫一块 `spec.color` 底板是同一条先例，那次也是出图才发现）。
///
/// 菜单 / 结果卡两态下这块板是 `BG` 压 `BG` ⇒ 逐像素不可见，只有 burst 态真的看得见它。
fn draw_in_plated(
    canvas: &mut [u8],
    stride: usize,
    r: RectI,
    scale: f32,
    rgb: u32,
    s: &str,
    align: Align,
) {
    let (x, top) = pen_in(r, s, scale, align);
    let (w, h) = (line_w(s, scale), line_h(scale));
    let pad = (h / 6).max(1);
    fill(
        canvas,
        stride,
        x - pad,
        top - pad,
        w + 2 * pad,
        h + 2 * pad,
        bgra(BG),
    );
    draw_line(canvas, stride, x, top, scale, rgb, s);
}

/// sRGB 逐通道**线性化**后的相对亮度权重（×10³ 定标）。
///
/// 为什么用查表而不是现算 `powf`：WCAG 的 `((c+0.055)/1.055)^2.4` 只有 **256 个可能的输入**，
/// 所以"整数对比度"不需要近似 —— 把参考公式离线算好钉进表，运行时全整数、跨平台逐位一致
/// （`contrast_x1000` 的判据是"门禁阈值"，一个依赖 libm 版本的实现不该当判据）。
/// 表本身由 `the_linearization_table_matches_the_reference_formula` 对着 `f64` 原式逐个核。
const LINEAR_X1000: [u32; 256] = [
    0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, // c   0.. 15（c/12.92 线性段）
    5, 6, 6, 7, 7, 7, 8, 9, 9, 10, 10, 11, 12, 12, 13, 14, // c  16.. 31
    14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, // c  32.. 47
    30, 31, 32, 33, 34, 36, 37, 38, 40, 41, 42, 44, 45, 47, 48, 50, // c  48.. 63
    51, 53, 54, 56, 58, 60, 61, 63, 65, 67, 68, 70, 72, 74, 76, 78, // c  64.. 79
    80, 82, 84, 87, 89, 91, 93, 95, 98, 100, 102, 105, 107, 109, 112, 114, // c  80.. 95
    117, 120, 122, 125, 127, 130, 133, 136, 138, 141, 144, 147, 150, 153, 156,
    159, // c  96..111
    162, 165, 168, 171, 175, 178, 181, 184, 188, 191, 195, 198, 202, 205, 209,
    212, // c 112..127
    216, 220, 223, 227, 231, 235, 238, 242, 246, 250, 254, 258, 262, 266, 270,
    275, // c 128..143
    279, 283, 287, 292, 296, 301, 305, 309, 314, 319, 323, 328, 332, 337, 342,
    347, // c 144..159
    352, 356, 361, 366, 371, 376, 381, 386, 392, 397, 402, 407, 413, 418, 423,
    429, // c 160..175
    434, 440, 445, 451, 456, 462, 468, 474, 479, 485, 491, 497, 503, 509, 515,
    521, // c 176..191
    527, 533, 539, 546, 552, 558, 565, 571, 578, 584, 591, 597, 604, 610, 617,
    624, // c 192..207
    631, 638, 644, 651, 658, 665, 672, 680, 687, 694, 701, 708, 716, 723, 730,
    738, // c 208..223
    745, 753, 761, 768, 776, 784, 791, 799, 807, 815, 823, 831, 839, 847, 855,
    863, // c 224..239
    871, 880, 888, 896, 905, 913, 922, 930, 939, 947, 956, 965, 973, 982, 991,
    1000, // c 240..255
];

/// WCAG 相对亮度 × 10⁷（0..=10_000_000）。`L = 0.2126R + 0.7152G + 0.0722B`，通道先线性化。
///
/// 定标是 **10⁷** 而不是 10⁶，因为它是两级的乘积：权重 `2126/7152/722` 已经是 ×10⁴，
/// 而 [`LINEAR_X1000`] 又 ×10³。白 = `2126+7152+722 = 10000` 个 `LINEAR_X1000[255] = 1000`
/// ⇒ 10_000_000。**这条不是注释里的洁癖**：`contrast_x1e3` 的 `+0.05` 偏移必须跟着同一把尺子，
/// 写成 `50_000`（= 10⁶ 口径的 0.05）会把所有比值放大近一倍 ⇒ 4.5:1 的门禁会放过不合格的对
/// （黑白会报 201‰ 每单位 = 21:1，而错口径给出的是 210 = 21:1×10）。
fn luma_x1e7(rgb: u32) -> u64 {
    let (r, g, b) = (
        LINEAR_X1000[((rgb >> 16) & 0xFF) as usize] as u64,
        LINEAR_X1000[((rgb >> 8) & 0xFF) as usize] as u64,
        LINEAR_X1000[(rgb & 0xFF) as usize] as u64,
    );
    2126 * r + 7152 * g + 722 * b
}

/// 两个颜色的对比度 × 1000（整数，向下取整 ⇒ 只会低估，不会虚高过线）。
///
/// 口径 = WCAG 2.1：`(L_max + 0.05) / (L_min + 0.05)`，正文阈值 **4500**（4.5:1）。
/// `500_000` 就是那个 `+0.05` 在 ×10⁷ 定标下的样子（见 [`luma_x1e7`]）。定标取 ×1000 而不是
/// 浮点比较，是为了"逐档 × 逐 locale × 逐底色"那条遍历能写成 `>=` 整数式。
fn contrast_x1000(a: u32, b: u32) -> u32 {
    let (la, lb) = (luma_x1e7(a), luma_x1e7(b));
    let (hi, lo) = (la.max(lb), la.min(lb));
    (((hi + 500_000) * 1000) / (lo + 500_000)) as u32
}

/// 正文对比度下限（×1000）。§4.5 的"机器防线"就是这个数。
const CONTRAST_MIN: u32 = 4500;

/// 压在某块底色上的文字该用什么墨色。
///
/// **规则的形状没变**（上一轮那条"白字压金底读不出"的教训：墨色必须由**底色**算出来，
/// 不许是常量），变的是**判据**：从"Rec.601 加权亮度大于 140"换成"两支候选里取对比度更高的
/// 一支"，而候选从 `BG`/`FG` 换成 `INK`/`FG`。三处都是实测逼的，不是口味：
///
/// | 底色 | 旧规则给的墨 | 实际对比度 | 新规则给的墨 | 实际对比度 |
/// |---|---|---|---|---|
/// | R `#3B82F6` | FG（Rec.601 = 121 < 140） | **3.02** ✗ | INK | 5.32 ✓ |
/// | SR `#A855F7` | FG（128 < 140） | **3.25** ✗ | INK | 4.95 ✓ |
/// | SR `#A855F7` | 若改用 `BG` 当深墨 | — | 4.26 ✗ | INK ⇒ 4.95 ✓ |
/// | SSR `#F5B301` | BG（178 > 140） | 9.10 ✓ | INK | 10.57 ✓ |
///
/// ⇒ 旧的"亮度 > 140 出深墨"在 R/SR 上**判错了方向**：Rec.601 是对 **gamma 编码值**加权，
/// 而 WCAG 先线性化 ⇒ 一个"看着挺亮"的蓝紫在 WCAG 眼里更亮，该用深墨。这正是"数字全绿但
/// 画面读不出"那一族的第二个形状（第一个是"有墨但同色"）。判据遍历见
/// `every_paintable_block_has_a_legible_ink`。
fn ink_on(rgb: u32) -> u32 {
    let ink = if contrast_x1000(INK, rgb) >= contrast_x1000(FG, rgb) {
        INK
    } else {
        FG
    };
    // 与 `every_paintable_block_has_a_legible_ink` 同一把尺子，但立在**调用点**：那条测试遍历的是
    // 调色板，这一条抓的是"某个新底色只在这里被用上、调色板遍历没覆盖到"。release 构建里
    // `debug_assert` 编掉（硬约束 3：客户端不许因为排版常量而炸），所以它只是开发期的第二道门。
    debug_assert!(
        contrast_x1000(ink, rgb) >= CONTRAST_MIN,
        "底色 #{rgb:06X} 上最好的墨只有 {}‰ < {CONTRAST_MIN}‰ ⇒ 这行字画得出、读不出",
        contrast_x1000(ink, rgb)
    );
    ink
}

/// 填一个**物理**矩形（半开区间，越界逐像素裁剪，绝不 panic）。
fn fill(canvas: &mut [u8], stride: usize, x: i32, y: i32, w: i32, h: i32, color: [u8; 4]) {
    if w <= 0 || h <= 0 || stride == 0 {
        return;
    }
    let rows = canvas.len() / stride;
    for yy in y..(y + h) {
        if yy < 0 || yy >= rows as i32 {
            continue;
        }
        let base = (yy as usize) * stride;
        for xx in x..(x + w) {
            let i = base + (xx as usize) * 4;
            if let Some(slot) = canvas.get_mut(i..i + 4) {
                slot.copy_from_slice(&color);
            }
        }
    }
}

/// 半径 `r` 的圆角框里，第 `q` 列 / 第 `p` 行那个像素（都从最外排数起）在弧线**内**吗。
///
/// 判据是"像素中心 `(q+0.5, p+0.5)` 到圆心 `(r, r)` 的距离 ≤ r"，两边乘 4 写成纯整数
/// （`a² + b² ≤ (2r)²`，`a = 2(r-q)-1`）⇒ 没有浮点、没有近似，同一份代码在任何档上都出
/// 同一个剪影。`r = 1` 时**一个像素都不削**（那是几何，不是漏实现）：半径 1 的弧整块落在
/// 首像素中心之内，所以 `CORNER = 3` 在 1× 上其实只削掉一个角点 —— 这也是为什么出图要按
/// **1.5× 真机口径**看（判据①），1× 的圆角几乎看不出来。
const fn corner_inside(q: i32, p: i32, r: i32) -> bool {
    let a = 2 * (r - q) - 1;
    let b = 2 * (r - p) - 1;
    a * a + b * b <= 4 * r * r
}

/// 第 `j` 行（从最外排数起，要求 `j < r`）左右各要缩进多少像素。
fn corner_inset(j: i32, r: i32) -> i32 {
    (0..r).find(|&i| corner_inside(i, j, r)).unwrap_or_default()
}

/// 半径收进矩形里（圆角不能超过短边的一半，否则圆心跑到矩形外、剪影变成沙漏）。
const fn clamp_radius(r: i32, w: i32, h: i32) -> i32 {
    let cap = if w < h { w / 2 } else { h / 2 };
    if r > cap {
        cap
    } else if r < 0 {
        0
    } else {
        r
    }
}

/// 填一个**物理**圆角矩形。成本是 `O(h + 4r²)`（逐行一次 `fill` + 角框里逐像素），
/// 不是 `O(w·h)` 的逐像素判定 —— 一轮 `paint` 要画十几块，判据④的 CPU 门禁在这儿也生效。
///
/// 矩形按 [`Phys`] 一整块传：`(x, y, w, h)` 摊成四个参数时这个函数是 9 个入参，clippy 的
/// `too_many_arguments` 会响（门禁要求零 warning），而"四个数其实是一个矩形"正是这里的语义。
fn fill_round(canvas: &mut [u8], stride: usize, rect: Phys, radius: i32, color: [u8; 4]) {
    let (x, y, w, h) = rect;
    let r = clamp_radius(radius, w, h);
    for j in 0..h.max(0) {
        let inset = if j < r {
            corner_inset(j, r)
        } else if j >= h - r {
            corner_inset(h - 1 - j, r)
        } else {
            0
        };
        fill(
            canvas,
            stride,
            x + inset,
            y + j,
            (w - 2 * inset).max(0),
            1,
            color,
        );
    }
}

/// 像素 `(i, j)`（相对矩形左上角）落在半径 `r` 的圆角矩形**内**吗。
///
/// 两条边界情形都得管住：`r = 0`（没圆角 ⇒ 整块都在内）、以及"这一格不在任何角框里"
/// （`q ≥ r` 或 `p ≥ r` ⇒ 直线段上的像素，一律在内）。后者漏了就会把描边描成一段一段的
/// —— 因为 [`corner_inside`] 的 `r - q` 在 `q > r` 时变成负数，平方后反而"超出半径"。
fn in_round(i: i32, j: i32, w: i32, h: i32, r: i32) -> bool {
    let (q, p) = (i.min(w - 1 - i), j.min(h - 1 - j));
    q >= r || p >= r || corner_inside(q, p, r)
}

/// 描一个**物理**圆角矩形的框（只遍历靠边 `t` 的那一圈，不遍历内部）。
fn stroke_round(canvas: &mut [u8], stride: usize, rect: Phys, radius: i32, t: i32, color: [u8; 4]) {
    let (x, y, w, h) = rect;
    let r = clamp_radius(radius, w, h);
    let t = t.min(w / 2).min(h / 2).max(1);
    for j in 0..h {
        for i in 0..w {
            // 只有"离某条边 < t"的像素属于框；圆角外的像素交给 [`clip_to_plate`] 清掉。
            let near_edge = i < t || i >= w - t || j < t || j >= h - t;
            if near_edge && in_round(i, j, w, h, r) {
                fill(canvas, stride, x + i, y + j, 1, 1, color);
            }
        }
    }
}

/// 把底板圆角**之外**的像素清成全透明 —— 每个相位的最后一道。
///
/// 为什么最后统一清、而不是让每一块各自圆角：`Burst` 的扩散块与 SSR 的过白是**整卡方块**
/// 填充，它们会把圆角盖成直角 ⇒ "这一帧卡片是方的"只有出图过眼才看得出来，而像素计数只会
/// 报告"这四格画了东西"。剪影必须与相位无关（判据④：静止/动画的差别只能在内容上）。
fn clip_to_plate(canvas: &mut [u8], bw: i32, bh: i32, stride: usize, radius: i32) {
    let r = clamp_radius(radius, bw, bh);
    if r <= 1 {
        return; // 半径 1 削不掉任何东西（见 [`corner_inside`]），省一趟
    }
    let clear = [0u8; 4];
    for j in 0..r {
        let inset = corner_inset(j, r);
        for i in 0..inset {
            for (xx, yy) in [
                (i, j),
                (bw - 1 - i, j),
                (i, bh - 1 - j),
                (bw - 1 - i, bh - 1 - j),
            ] {
                fill(canvas, stride, xx, yy, 1, 1, clear);
            }
        }
    }
}

/// 一帧卡片上"与相位无关"的信息。打包成一处的理由不是好看：`paint` 和三个相位函数本来
/// 要把这四个值逐个往下透传，参数表已经踩到 clippy 的门禁，而抽取层只会往里加字段。
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub balance: i64,
    /// **「没给 `--db`」这一件事**（开发/演示态），仅此一件。
    ///
    /// ⚠️ ㉜ 之前这枚字段叫 `dry_run`，喂的是 `App::dry_run` = `db.is_none() || 免费档锁盘`
    /// 那个**合并值** ⇒ 免费档 + 真 `--db` 那一档屏上打出「演示」，宣称"你没带 `--db`"，
    /// 而事实是"带了、但不许写"。两件不同的事压成一个事实源 = 一句谎。自本批起：
    /// `demo` 只说 `--db` 缺失，"结果不会保存"另有一枚（[`Ctx::unsaved`]）。
    pub demo: bool,
    /// **「这一轮抽卡结果不会写进存档」**= 没给 `--db` **或** 免费档锁盘（= 旧的合并语义）。
    /// 画在 footer 左格，措辞来自 `Key::Unsaved`。
    ///
    /// 与 `demo` 同族 = **每进程恒定** ⇒ 不进 `menu::content_sig`；但**必须被下游读到**
    /// （`paint_footer`），否则又是一枚"写进字段而屏上没有"的假门禁。
    pub unsaved: bool,
    pub error: &'a str,
    pub scale: f32,
    /// 动画强度档。**每进程恒定**（同 `demo`）⇒ 它本身**不作为字段**进 `menu::content_sig`，
    /// 但**要传进去**：burst 半径与白闪都由它定，签名得靠它算出"此刻画的是哪一帧"。不传给
    /// 签名的话，画 burst 与白闪时也没人看它，`--motion reduce/off` 就成了"读出来打印一行"
    /// 的假功能。
    pub motion: Motion,
    /// 生效语言。**每进程内可变**（点语言行就换）⇒ 它**必须**进 `menu::content_sig`，
    /// 否则换了字的同一帧会被判成"内容没变"而停在旧 buffer 上（省电闸门反过来把改动挡了）。
    /// 结果卡上的字不受它影响：那些串在抽取那一刻就烤好了（§7-R10）。
    pub lang: Lang,
    /// 当前页。**运行中用户可改**（点标题条翻页）⇒ 与 `lang` 同族，**必须**进
    /// `menu::content_sig`，而且**必须被下游读到**：这里读两次 —— `menu::layout(ctx.page)`
    /// 决定画哪三行的像素，`header_text(ctx.page)` 决定标题那一格的像素。
    ///
    /// ⚠️ 这条字段的存在理由就是 `69fd158` 那句"凡内容变了才提交这类闸门，必须问这个字段
    /// 被下游读过了吗"。**页不进签名 = 点了翻页、命中表换了、卡片还画旧页** —— 那是那条
    /// 缺陷的镜像形状（一个是"签名变了而画面不读"，这个是"画面读了而签名不变"）。
    pub page: MenuPage,
    /// **开发态豁免**进行中（`--allow-unowned-accessories` 配真 `--db`）⇒ 帽子页标题带尾随
    /// 一个 ASCII `*` 并染成警示色。
    ///
    /// 与 `demo` 同族 = **每进程恒定**（两个启动参数的函数）⇒ 不进 `content_sig`；但和
    /// `demo` 一样**必须被下游读到**，否则这条记号就是"写进字段而屏上没有"的假门禁。
    /// 演示态不点亮它 —— 那一档右端已有「演示」标，同一件事不给两个记号。
    pub unowned_exempt: bool,
}

/// 画一帧卡片。`bw`/`bh` 是物理宽高，`stride` 是每行字节数（= bw×4）。
///
/// 画法（§4.5 的底板三层，顺序是有理由的）：
/// 1. 圆角外圈 `EDGE` → 2. 内缩 1 px 的 `BG` → 3. 相位内容 → 4. **重描一圈** `EDGE` →
/// 5. 四角按同一半径清成透明。
///
/// 第 4 步为什么要描**两遍**：结果卡的档位色带是**满宽**的（§4.5），先画的描边会被它盖掉，
/// 于是"卡片上沿没有线、左右下有线"这种不对称只有出图过眼才看得见。第 5 步同理由：burst
/// 的扩散块和 SSR 的过白都是整卡方块填充，不统一清一次就会让那几个相位变成方卡片。
///
/// `demo`/`unsaved` 与 `motion` 都**不作为字段进** `menu::content_sig`：三者都是每进程恒定的量（不给
/// `--db` 就是内存库；免费档锁只在启动时判一次；`--motion` 没有运行中的 UI 入口能改），所以签名相等时不可能出现
/// "一次是演示另一次是真档"或"一次闪另一次不闪" ⇒ 漏了它们不会让静止判定错过像素变化。
/// （`motion` 仍然要**当参数传进**签名 —— 它不区分"哪两次签名该不同"，但它决定
/// `burst_radius`/`white_flash` 算出来的那一帧是什么。这两件事差别见 `menu::content_sig` 的头。）
pub fn paint(canvas: &mut [u8], bw: i32, bh: i32, stride: usize, anim: &MenuAnim, ctx: Ctx) {
    let scale = ctx.scale;
    let corner = px(CORNER, scale);
    let t = px(1, scale).max(1);
    let flash = menu::white_flash(anim, ctx.motion);
    canvas.fill(0);
    fill_round(canvas, stride, (0, 0, bw, bh), corner, bgra(EDGE));
    fill_round(
        canvas,
        stride,
        (t, t, (bw - 2 * t).max(0), (bh - 2 * t).max(0)),
        (corner - t).max(0),
        bgra(BG),
    );

    match anim {
        MenuAnim::Menu => paint_menu(canvas, stride, ctx),
        MenuAnim::Burst {
            rarity, elapsed, ..
        } => {
            paint_burst(canvas, stride, *rarity, *elapsed, ctx);
            paint_footer(canvas, stride, anim, ctx);
        }
        MenuAnim::Reveal { lines, best, .. } => {
            if flash {
                // SSR 的"闪一下"必须是**看不到内容**的整卡过白（只画个白框等于没闪）。
                // 亮度已经按判据②夹到 0.85（见 [`FLASH`]），不再是纯白。
                fill_round(canvas, stride, (0, 0, bw, bh), corner, bgra(FLASH));
            } else {
                paint_reveal(canvas, stride, lines, *best, ctx);
                paint_footer(canvas, stride, anim, ctx);
            }
        }
    }
    stroke_round(
        canvas,
        stride,
        (0, 0, bw, bh),
        corner,
        t,
        bgra(if flash { FLASH } else { EDGE }),
    );
    clip_to_plate(canvas, bw, bh, stride, corner);
}

/// 菜单态：**标题行（左＝当前页的页名 + 页码，右＝碎片 + 演示标）**、当前页的三行按钮、
/// 底部语言行。
///
/// 标题行左端画的不再是常量：`ctx.page` 决定"盲盒 1/6 / 动作 2/6 / 其它 3/6 / 帽子 4/6"里的
/// 哪一个（[`MenuPage::header_text`]，页码分母取 [`MenuPage::ALL`] 的长度）。
/// **页码是这一版里"标题条是个控件"的唯一视觉线索** ——
/// 这块 surface 不吃键盘、也没有 hover（D14），不印页码就没有任何东西告诉用户"这里点下去
/// 会翻页"。这就是 §9.2 第 14 条那一族（"没有可点线索"）在分页上的形状。
///
/// 标题行右端的徽标（演示）来自 [`l10n::header_shards`]：渲染层一个字面量都不写，否则就
/// 绕过了"会渲染的 ⊆ 清单 ⊆ 真 cmap"那三条字体门禁（§4.2）。徽标放标题行而不是单独一行，
/// 是给英文那种宽标签留出预算（§7-R13）。
///
/// 三行的版式（§4.5）= 圆角行底 `ROW` + 左端 3 px 强调条 + 让出强调条之后的标签。行底/强调条/
/// 文字矩形全部从 [`menu`] 的几何函数取，**这里不重算**：`hit_test` 按整行命中，而 draw 按
/// `label_rect` 画字，两套各算一份就会出现"字的位置和点的位置差一格"。**分页之后这条更要紧**：
/// 行带几何唯一的来源是 `menu::layout(ctx.page)`，画哪三行与点哪三行必须是同一个函数的输出。
fn paint_menu(canvas: &mut [u8], stride: usize, ctx: Ctx) {
    let scale = ctx.scale;
    let head = menu::header().as_rect();
    // 标题在左、余额在右：两头都贴同一张矩形的边，中间的空隙随内容自然变。
    let right = l10n::header_shards(ctx.lang, ctx.balance, ctx.demo);
    draw_in(
        canvas,
        stride,
        head,
        scale,
        if ctx.demo { WARN } else { FG_DIM },
        &right,
        Align::Right,
    );
    // 左段也过 `fit_to`（同 `paint_footer` 的右段）：`every_locale_fits_the_card` 量的是
    // **当前**文案，而页名以后要跟着 §9.2 的设置页一起加 ⇒ 让出右段宽度截一次，结构上就
    // 不可能顶穿出界。页名被截是可读的（`盲盒 1/…`），标题压到碎片行上才是读不出。
    let budget =
        (menu::line_budget_px(scale) - line_w(&right, scale) - px(FOOTER_GAP, scale)).max(0);
    // 豁免记号只落在**帽子页**（那条规则立在 [`menu::MenuPage::header_text_marked`] 里，不在这里
    // 重述一遍）：它改的是那一页的候选表，六页都染成警示色就是在说"这轮整体不对"，而其它五页的
    // 行为与豁免无关。左段照样过 `fit_to`（星号在最尾，被截的前提是本来就已超预算）。
    // ⚠️ 染色的判据取"**星号真的在字上**"而不是"豁免开着"：后者要在两处各写一遍"只有帽子页"，
    // 而两处的写法一旦出现半点差别，屏上就是"染了警示色而没有星号"—— 看图的人会读成整轮不对。
    let titled = ctx.page.header_text_marked(ctx.lang, ctx.unowned_exempt);
    let dress_marked = titled != ctx.page.header_text(ctx.lang);
    let title = menu::fit_to(&titled, budget, scale);
    draw_in(
        canvas,
        stride,
        head,
        scale,
        if dress_marked { WARN } else { FG },
        &title,
        Align::Left,
    );
    for r in menu::layout(ctx.page) {
        let row = r.as_rect();
        row_plate(canvas, stride, row, scale);
        row_accent(canvas, stride, row, scale);
        let label = menu::label_rect(row);
        // 标签也过 `fit_to`：`every_locale_fits_the_card` 证明的是"四 locale × 三档都装得下"，
        // 那是**当前文案**的事实；而强调条是这一轮**新挤占**的 9 逻辑 px。画之前按预算截一次
        // 等于"文案以后改了也不会顶穿出界"——宁可补一个 `…`，也不要"字压到描边上"。
        let text = menu::fit_to(&r.item.label(ctx.lang), budget_of(label, scale), scale);
        draw_in(canvas, stride, label, scale, FG, &text, Align::Left);
    }
    paint_footer(canvas, stride, &MenuAnim::Menu, ctx);
}

/// 画一块**圆角行底**（§4.5 的 `#22252B`）。菜单行与结果卡明细共用。
fn row_plate(canvas: &mut [u8], stride: usize, row: RectI, scale: f32) {
    fill_round(
        canvas,
        stride,
        phys(row, scale),
        px(menu::ROW_CORNER, scale),
        bgra(ROW),
    );
}

/// 画菜单行左端的 3 px **强调条**（§4.5）。结果卡明细行**不画**：那里的信息密度已经由
/// 档位色带给出，多一排竖条只会让六行明细看起来像进度条。
///
/// 它画在行底**内侧** [`menu::ROW_CORNER`]：顶到边的方条会把圆角行底的左上/左下两个角填回
/// 直角，而"这一行的角是方的"只有出图过眼才看得出来，像素计数全绿。
fn row_accent(canvas: &mut [u8], stride: usize, row: RectI, scale: f32) {
    let (x, y, w, h) = phys(menu::accent_bar(row), scale);
    fill(canvas, stride, x, y, w, h, bgra(ACCENT));
}

/// 底部那一行（`FOOTER_Y..FOOTER_Y+FOOTER_H`）：左＝**错误行，没出错时空出来给「不保存」标**，
/// 右＝**随相位变**的东西。
///
/// 左格只有一个租户，所以优先级是定死的：**错误行赢**。㉜ 那条「结果不会写进存档」的标
/// （[`l10n::footer_mark`]）只在**没出错**时画 —— 同一格里"失败了"比"没保存"更要紧，
/// 而两行字挤在同一格会让两边都读不出（右段的挤法见下面预算那句）。
///
/// 静止档右边是语言行（可点 ⇒ 显示"下一次点下去会变成什么"），burst/reveal 档右边是余额行
/// —— 语言行在这两档**点不到**（[`MenuAnim::is_busy`] 挡住点击），把点不到的东西画上去
/// 就是假按钮（D14 那条"永不触发的假功能"同族）。
///
/// 两者同行带 ⇒ 错误行的预算不是整行，而是 `内容区 − 右段宽 − FOOTER_GAP`，用
/// [`menu::fit_to`] 逐 char 按**像素**截。**被截的永远是错误正文而不是金额**（读错钱比
/// 看不见更糟）；错误全文同时进 stderr（`app.rs` 的 `gacha: {msg}`），卡片只承担"出事了"这一眼。
fn paint_footer(canvas: &mut [u8], stride: usize, anim: &MenuAnim, ctx: Ctx) {
    let scale = ctx.scale;
    let right = match anim {
        MenuAnim::Menu => menu::MenuItem::Lang.label(ctx.lang),
        _ => l10n::line_balance(ctx.lang, ctx.balance),
    };
    let f = menu::footer();
    let gap = px(FOOTER_GAP, scale);
    let budget = (menu::line_budget_px(scale) - line_w(&right, scale) - gap).max(0);
    // **没出错就一个字都不画**。`line_error(lang, "")` 只剩前缀，于是每张正常卡的左下角挂着
    // 一行红字"抽取失败："—— 出图过眼抓到的（像素门禁只看见"footer 有墨"，玩家看见的是
    // "我这抽失败了"）。判据①那条"数字全绿但画面对不上"同族，钉成 `no_error_...` 测试。
    let err = if ctx.error.is_empty() {
        String::new()
    } else {
        menu::fit_to(&l10n::line_error(ctx.lang, ctx.error), budget, scale)
    };
    if !err.is_empty() {
        // 矩形仍然给整条 footer 带：`err` 已经按"右段让出来的"预算截过，这里只负责贴左。
        // （预算是**物理**像素、矩形是 **logical**，所以不能把 budget 塞进 `RectI`。）
        draw_in_plated(
            canvas,
            stride,
            f.as_rect(),
            scale,
            ERR_FG,
            &err,
            Align::Left,
        );
    } else {
        // 没出错 ⇒ 这一格归「不保存」标。措辞唯一出口 = [`l10n::footer_mark`]，渲染层
        // 一个字面量都不写（同标题行那枚徽标的理由：绕过了就是"会渲染的 ⊆ 清单"三条字体
        // 门禁管不到的字）。`unsaved == false` 时它返回空串 ⇒ 正常存档卡一个像素都不多。
        let mark = menu::fit_to(&l10n::footer_mark(ctx.lang, ctx.unsaved), budget, scale);
        if !mark.is_empty() {
            draw_in_plated(canvas, stride, f.as_rect(), scale, WARN, &mark, Align::Left);
        }
    }
    draw_in_plated(
        canvas,
        stride,
        f.as_rect(),
        scale,
        FG_DIM,
        &right,
        Align::Right,
    );
}

fn paint_burst(canvas: &mut [u8], stride: usize, rarity: Rarity, elapsed: u32, ctx: Ctx) {
    let scale = ctx.scale;
    let spec = menu::anim_spec(rarity, ctx.motion);
    let rad = menu::burst_radius(elapsed, spec);
    let (cx, cy) = (CARD_W / 2, CARD_H / 2);
    fill(
        canvas,
        stride,
        px(cx - rad, scale),
        px(cy - rad, scale),
        px(rad * 2, scale),
        px(rad * 2, scale),
        bgra(spec.color),
    );
    // 扩散期也得读得出"在等什么"：中央一块牌 + 本语言的"开箱中…"。
    let msg = ctx.lang.t(Key::Burst).to_string();
    let (w, h) = (line_w(&msg, scale), line_h(scale));
    // 牌 = 字 + 一圈 pad，**跟着字宽走**（不是卡片宽）：换语言换宽度，写死的牌子会让
    // 英文的"Opening…"压出牌外，而深墨压深底 = 读不出（上一轮白字金底同族）。
    let pad = (h / 4).max(2);
    let (tx, ty) = (px(cx, scale) - w / 2, px(cy, scale) - h / 2 - pad);
    fill(
        canvas,
        stride,
        tx - pad,
        ty - pad,
        w + pad * 2,
        h + pad * 2,
        bgra(spec.color),
    );
    draw_line(
        canvas,
        stride,
        tx,
        ty + pad,
        scale,
        ink_on(spec.color),
        &msg,
    );
}

/// 结果卡：顶端**满宽档位色带**（第 0 行）+ [`menu::reveal_rows()`] 的明细行。
///
/// 色带为什么满宽而明细行只到内容区：档位是这一屏唯一要一眼读出的东西，"一条有底色的带"比
/// "一行彩色字"读得快（N 与 R 的差别不该靠认字）。而**满宽必然盖住 1 px 描边和圆角** ⇒
/// 描边由 [`paint`] 后画、四角由 [`clip_to_plate`] 统一清，这里只管填色带本体。
///
/// 色带上的墨色走 [`ink_on`]（由带色算，不是常量）：上一轮"白字压金底读不出"那条教训从
/// burst 扩到 reveal，判据见 `every_paintable_block_has_a_legible_ink`。
fn paint_reveal(canvas: &mut [u8], stride: usize, lines: &[String], best: Rarity, ctx: Ctx) {
    let scale = ctx.scale;
    let spec = menu::anim_spec(best, ctx.motion);
    let band = menu::band();
    let (bx, by, bw, bh) = phys(band, scale);
    fill(canvas, stride, bx, by, bw, bh, bgra(spec.color));
    if let Some(title) = lines.first() {
        // 色带里的文字仍然留 `PAD` 的左右气：顶到边的 CJK 笔画会看起来像"被切了一刀"，
        // 而带子本身已经承担了"这是档位"，不需要文字再贴边。
        let text = RectI::new(band.x + PAD, band.y, (band.w - 2 * PAD).max(0), band.h);
        let ink = ink_on(spec.color);
        draw_in(
            canvas,
            stride,
            text,
            scale,
            ink,
            &menu::fit_to(title, budget_of(text, scale), scale),
            Align::Left,
        );
    }
    for (row, l) in menu::reveal_rows().into_iter().zip(lines.iter().skip(1)) {
        row_plate(canvas, stride, row, scale);
        let label = menu::row_text(row);
        draw_in(
            canvas,
            stride,
            label,
            scale,
            FG,
            &menu::fit_to(l, budget_of(label, scale), scale),
            Align::Left,
        );
    }
}

/// 面板（裁定④）一帧的全部输入。
///
/// 打包的理由与 [`Ctx`] 是同一条，而这里是那条理由的**第二次生效**：`paint_panel` 数一下
/// 就是 9 个参数（canvas/bw/bh/stride + kind/lang/rows/error/scale）⇒ 直接踩
/// `clippy::too_many_arguments`，而门禁是零 warning。
#[derive(Clone, Copy)]
pub struct PanelCtx<'a> {
    /// 这一面是哪一本：收藏册（带当前 tab）还是设置。它决定**标题带画什么字**
    /// （[`panel::header_text`]）与**点标题带那一格是什么意思**（[`panel::PanelKind::cycle`]：
    /// 收藏册换 tab，设置面换回默认五行）。[`panel::header_rect`] 对两面一律给
    /// `PanelItem::Header` ⇒ "是不是控件"不再由 `kind` 决定，这里读它只为选字。
    pub kind: PanelKind,
    /// 生效语言。与 [`Ctx::lang`] 同族：**运行中可变**（面板里那一行点下去就换）⇒
    /// `panel::content_sig` 必须混它，而这里必须**读到它**（每一行的字都从它来）。
    pub lang: Lang,
    /// 要画的行。**引用而不是 `Vec`**：这一面唯一的"内容"就是这个列表，而它同时是
    /// `panel::content_sig` 的输入、`panel::rects` 命中表的输入、和这里的输入 ⇒ 三份必须
    /// 来自同一个值，不存在"签名读一份、像素画另一份"那种漂移的形状。
    pub rows: &'a [PanelRow],
    /// 错误行（连不上库、复核失败都靠它出声）。与 [`Ctx::error`] 同一个来源。
    pub error: &'a str,
    pub scale: f32,
}

/// 画一帧面板。**没有相位** ⇒ 没有 burst、没有白闪、没有 `MenuAnim` 参数。
///
/// 版式与菜单同源，而刻意只借两处（这两处的矩形几何由 [`panel`] 与 [`menu`] 共享常量给出）：
/// - **标题带两段** = 左 [`panel::header_text`]（`FG`）、右 [`PanelCtx::error`]（`ERR_FG`，
///   **为空就一个字都不画**，与 [`paint_footer`] 同一条纪律：那张"每张正常卡左下角挂着红字
///   『抽取失败：』"的出图事故，就是给空串冠了前缀画出来的）。
///   ⚠️ 这里**不套** [`l10n::line_error`] 的前缀：面板上那行可能是"连不上库"而不是"抽卡
///   失败"，给它加上"抽取失败："是一句假话。
/// - **行 = 圆角行底 + 可选强调条 + 让位后的标签**，与 [`paint_menu`] 逐条同构。**唯一新增
///   的规则是"强调条只画在可点的行上"**（[`panel::PanelItem::actionable`]）⇒ 只读数据行有底
///   无条，`Close`/`Lang`/`Motion`/`Rates`/`Verify` 有条。这就是 §9.2 第 14 条那一族
///   （"没有可点的外观线索"）在面板上的答案，而它**一个字都不新** ⇒ 零字体成本。
///   条与让位（[`menu::label_rect`]）必须同进退：画了条不让位 = 字压条上，让了位没条 =
///   凭空缩进一格，两种都只有出图过眼看得见。
///
/// **标题带不画条**（两面的标题带**都是**控件，而这条不随身份变）：它借的是菜单那一页
/// 标题条的既有约定 —— 页码（收藏册 `已获得 1/3`）就是"这一带是控件"的唯一线索，而那条
/// 线索在菜单六页上已经用了两批。反面是：这一带同时是**错误行的家**（右段 `ERR_FG`），
/// 给它画一根左侧强调条会把"标题 / 红字"的分界读成"一个普通可点行"，两种身份挤在同一条
/// 带上只会都不清楚。
///
/// ⚠️ 一处**明写的欠账**，交判据① 过眼：`Settings` 的标题带点下去有作用（换回默认五行）
/// 而它没有页码，所以"它能点"这件事在这一面上没有视觉线索。它的动作不掷骰、不花钱、
/// 不改库 ⇒ 误点无害，但漏点（想回去却找不到格子）是真实存在的。要不要给它补线索是视觉
/// 决定，不是这里能自决的排版问题。
///
/// 底板三层 + 重描 + 清角与 [`paint`] 逐字同序，理由也一样（满宽内容与四角的不对称
/// 只有出图看得见）；差别只在**没有 flash** ⇒ 描边恒 `EDGE`。
pub fn paint_panel(canvas: &mut [u8], bw: i32, bh: i32, stride: usize, ctx: PanelCtx<'_>) {
    let scale = ctx.scale;
    let corner = px(CORNER, scale);
    let t = px(1, scale).max(1);
    canvas.fill(0);
    fill_round(canvas, stride, (0, 0, bw, bh), corner, bgra(EDGE));
    fill_round(
        canvas,
        stride,
        (t, t, (bw - 2 * t).max(0), (bh - 2 * t).max(0)),
        (corner - t).max(0),
        bgra(BG),
    );

    let head = panel::header_rect(ctx.kind).as_rect();
    // 左段先按整行预算截一次（它短，正常情况下是 no-op），右段再从"截完之后的左段宽度"里
    // 拿余量 —— 顺序反了就会让一条长错误把「已获得 1/3」整个挤掉，而那块面上"我在哪一本第
    // 几页"恰恰是最不能丢的字。
    let title = menu::fit_to(
        &panel::header_text(ctx.kind, ctx.lang),
        menu::line_budget_px(scale),
        scale,
    );
    let budget =
        (menu::line_budget_px(scale) - line_w(&title, scale) - px(FOOTER_GAP, scale)).max(0);
    let err = if ctx.error.is_empty() {
        String::new()
    } else {
        menu::fit_to(ctx.error, budget, scale)
    };
    if !err.is_empty() {
        draw_in(canvas, stride, head, scale, ERR_FG, &err, Align::Right);
    }
    draw_in(canvas, stride, head, scale, FG, &title, Align::Left);

    // 行与矩形**逐下标配对**：`panel::layout` 从同一份 `rows` 导出来，所以这里不需要在
    // `RowRect` 上再存一份文本（存了就出现"命中表那一份字"与"像素那一份字"两个事实源，
    // 而 `content_sig` 比的是后者）。
    for (r, row_data) in panel::layout(ctx.rows).iter().zip(ctx.rows) {
        let row = r.as_rect();
        row_plate(canvas, stride, row, scale);
        let label = if r.item.actionable() {
            row_accent(canvas, stride, row, scale);
            menu::label_rect(row)
        } else {
            menu::row_text(row)
        };
        draw_in(
            canvas,
            stride,
            label,
            scale,
            FG,
            &menu::fit_to(&row_data.text, budget_of(label, scale), scale),
            Align::Left,
        );
    }

    stroke_round(canvas, stride, (0, 0, bw, bh), corner, t, bgra(EDGE));
    clip_to_plate(canvas, bw, bh, stride, corner);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个相位的画布 + 它的物理尺寸（所有断言都从这里取口径，别各自再算一遍）。
    struct Shot {
        canvas: Vec<u8>,
        bw: i32,
        bh: i32,
        stride: usize,
        scale: f32,
    }

    impl Shot {
        /// **默认档（`full` + `zh`）**的一次出图 —— 已签收的那套像素口径走的就是中文。
        /// 现有断言全部从这里取，于是"这一轮没改掉默认观感"本身就是测试形状。
        /// ⚠️ 基线**钉死 `Lang::Zh`**（不用 `Lang::DEFAULT`）：生产默认已改 en，而像素对照
        /// 必须与生产默认解耦，否则 `burst_plaque_relays_out_for_every_locale` 的 zh 对照
        /// 会随默认漂成 en、把"换语言必须换像素"那条断言弄红。
        fn at(scale: f32, anim: &MenuAnim, balance: i64, dry: bool, err: &str) -> Self {
            Self::with_motion(scale, anim, balance, dry, err, Motion::Full)
        }

        fn with_motion(
            scale: f32,
            anim: &MenuAnim,
            balance: i64,
            dry: bool,
            err: &str,
            motion: Motion,
        ) -> Self {
            Self::paint_at(scale, anim, balance, dry, err, motion, Lang::Zh)
        }

        /// 逐 locale 出图（提交 6/7 的对比度断言与出图过眼要用；`en` 比 `zh` 宽得多，
        /// 只测中文等于没测 §7-R13 那条"破版"风险）。
        fn at_lang(
            scale: f32,
            anim: &MenuAnim,
            balance: i64,
            dry: bool,
            err: &str,
            motion: Motion,
            lang: Lang,
        ) -> Self {
            Self::paint_at(scale, anim, balance, dry, err, motion, lang)
        }

        fn paint_at(
            scale: f32,
            anim: &MenuAnim,
            balance: i64,
            dry: bool,
            err: &str,
            motion: Motion,
            lang: Lang,
        ) -> Self {
            // 默认页 = 盲盒页：分页之前的全部像素断言画的都是那一页（右键落点也是它），
            // 所以"这一轮没改掉已签收的观感"这条判据继续从这里取。要看别的页走 [`Shot::on_page`]。
            // `dry` = **没给 `--db`** 那一档 ⇒ 两枚标同时点亮（内存库确实也不保存），
            // 与生产一致。要单独测"锁盘但带 `--db`"（只有 `unsaved`）走 [`Shot::on_page`]。
            Self::on_page(
                anim,
                Ctx {
                    balance,
                    demo: dry,
                    unsaved: dry,
                    error: err,
                    scale,
                    motion,
                    lang,
                    page: MenuPage::Gacha,
                    unowned_exempt: false,
                },
            )
        }

        /// ㉜ 新增的唯一出图口：**两枚标各给各的**。`paint_at` 那一族把 `dry` 同时喂给两者
        /// （生产里「没给 `--db`」两件事都成立），而那正是本批要拆开的形状 —— 免费档锁盘 +
        /// 真 `--db` 那一档必须画得出"只有 `unsaved`、没有 `demo`"。
        fn marks(
            scale: f32,
            anim: &MenuAnim,
            balance: i64,
            demo: bool,
            unsaved: bool,
            lang: Lang,
        ) -> Self {
            Self::on_page(
                anim,
                Ctx {
                    balance,
                    demo,
                    unsaved,
                    error: "",
                    scale,
                    motion: Motion::Full,
                    lang,
                    page: MenuPage::Gacha,
                    unowned_exempt: false,
                },
            )
        }

        /// 同一张卡，只是换错误行内容（`marks` 的错误位是空的，优先级那条测要填它）。
        fn marks_err(
            scale: f32,
            anim: &MenuAnim,
            balance: i64,
            demo: bool,
            unsaved: bool,
            err: &str,
        ) -> Self {
            Self::on_page(
                anim,
                Ctx {
                    balance,
                    demo,
                    unsaved,
                    error: err,
                    scale,
                    motion: Motion::Full,
                    lang: Lang::Zh,
                    page: MenuPage::Gacha,
                    unowned_exempt: false,
                },
            )
        }

        /// 逐**页**出图：`ctx.page` 决定画哪三行与标题那一格印哪个页名，所以分页那几条断言
        /// 必须从这里取，而不是复用默认档的 helper（那等于"换了页而测试还在画同一页"）。
        ///
        /// 收 `Ctx` 而不是八个位置参数：`Ctx` 本来就是"这一帧要画的一切"，把它拆成参数表
        /// 会踩 clippy 的 `too_many_arguments`（同一个理由见 `Ctx` 那处注释）。
        fn on_page(anim: &MenuAnim, ctx: Ctx) -> Self {
            let scale = ctx.scale;
            let (bw, bh) = (px(CARD_W, scale).max(1), px(CARD_H, scale).max(1));
            let stride = (bw * 4) as usize;
            let mut canvas = vec![0u8; stride * bh as usize];
            paint(&mut canvas, bw, bh, stride, anim, ctx);
            Shot {
                canvas,
                bw,
                bh,
                stride,
                scale,
            }
        }

        /// logical 矩形里的像素（半开区间，越界自动丢掉）。
        fn pixels(&self, r: (i32, i32, i32, i32)) -> impl Iterator<Item = [u8; 4]> + '_ {
            let (x, y, w, h) = (
                px(r.0, self.scale),
                px(r.1, self.scale),
                px(r.2, self.scale),
                px(r.3, self.scale),
            );
            (y..y + h).flat_map(move |yy| {
                (x..x + w)
                    .filter(move |&xx| xx >= 0 && yy >= 0)
                    .map(move |xx| self.phys_at(xx, yy))
            })
        }

        fn count(&self, r: (i32, i32, i32, i32), rgb: u32) -> u32 {
            let want = bgra(rgb);
            self.pixels(r).filter(|p| *p == want).count() as u32
        }

        /// 这块区域里有多少格**不透明**像素"离 `ink` 比离 `bg` 近"（三通道 L1）。
        ///
        /// 为什么判"字有没有画出来"不能直接用 [`count`](Self::count)：抗锯齿下绝大多数
        /// 字内像素是 `out = bg·(1−a) + ink·a` 的**混合色**，逐通道正好等于 `ink` 的格子
        /// 只在笔画正中 —— 1× 那一档中文笔画只有一两个物理像素宽，实测计数是 **0**，
        /// 于是"字确实画了"的断言会红在一条测不上任何东西的口径上。方向仍然分得开：
        /// 混合色离墨近就是墨，离底近就是底 ⇒ 画错颜色、画在别处，这条照样红。
        fn blends_toward(&self, r: (i32, i32, i32, i32), bg: u32, ink: u32) -> u32 {
            let (bg, ink) = (bgra(bg), bgra(ink));
            let dist = |p: [u8; 4], c: [u8; 4]| -> i32 {
                (p[0] as i32 - c[0] as i32).abs()
                    + (p[1] as i32 - c[1] as i32).abs()
                    + (p[2] as i32 - c[2] as i32).abs()
            };
            self.pixels(r)
                .filter(|p| p[3] != 0 && dist(*p, ink) < dist(*p, bg))
                .count() as u32
        }

        /// 这块区域里有没有"画了东西"（既不是透明也不是卡片底色）。
        fn has_ink(&self, r: (i32, i32, i32, i32)) -> bool {
            let bg = bgra(BG);
            self.pixels(r).any(|p| p != bg && p != [0, 0, 0, 0])
        }

        /// 物理像素（越界一律当透明）。断言侧只有这一处直接取像素。
        fn phys_at(&self, xx: i32, yy: i32) -> [u8; 4] {
            let i = (yy as usize) * self.stride + (xx as usize) * 4;
            self.canvas
                .get(i..i + 4)
                .map(|p| [p[0], p[1], p[2], p[3]])
                .unwrap_or([0, 0, 0, 0])
        }

        /// 这个物理像素在**底板剪影**里吗。`clip_to_plate` 清的正是这一族的补集，所以判据
        /// 用同一个 [`in_round`] ⇒ "圆角画没画"不靠猜。
        fn in_plate(&self, xx: i32, yy: i32) -> bool {
            in_round(xx, yy, self.bw, self.bh, px(CORNER, self.scale))
        }

        /// **剪影**（不透明像素的集合）：相位之间必须逐坐标相同。
        fn opaque_mask(&self) -> Vec<(i32, i32)> {
            (0..self.bh)
                .flat_map(|yy| (0..self.bw).map(move |xx| (xx, yy)))
                .filter(|&(x, y)| self.phys_at(x, y)[3] != 0)
                .collect()
        }

        /// 圆角版取代旧的那条"整卡全不透明"：**剪影内全不透明、剪影外全透明**。
        ///
        /// 旧断言在圆角之后必然红（四角本来就是透明的），而把它改成"只查剪影内"就漏掉了
        /// "透明像素跑进剪影里"（= 卡片上有个洞）这一半。两边一起查才是原来的强度。
        fn silhouette_ok(&self) -> bool {
            (0..self.bh).all(|yy| {
                (0..self.bw).all(|xx| {
                    self.phys_at(xx, yy)[3] == if self.in_plate(xx, yy) { 255 } else { 0 }
                })
            })
        }

        /// 剪影**之内**每一格都是 `rgb`（剪影外仍是透明）。取代旧的"整卡一个色"。
        fn all_in_plate(&self, rgb: u32) -> bool {
            let want = bgra(rgb);
            (0..self.bh).all(|yy| {
                (0..self.bw).all(|xx| {
                    let got = self.phys_at(xx, yy);
                    if self.in_plate(xx, yy) {
                        got == want
                    } else {
                        got[3] == 0
                    }
                })
            })
        }

        /// 一句字在本 shot 缩放下的**逻辑**宽。`line_w` 返回物理像素，而 [`Shot::pixels`]
        /// 收逻辑矩形 ⇒ 换算只准在这一处发生（上一轮的排版口径就散在三处过）。
        /// `ceil` 是故意的：框只许比字大，不许小一格就把"字明明画了"断成红。
        fn w_log(&self, s: &str) -> i32 {
            (line_w(s, self.scale) as f32 / self.scale).ceil() as i32
        }

        /// 字体行高的**逻辑**值（同上换算规则）。
        fn h_log(&self) -> i32 {
            (line_h(self.scale) as f32 / self.scale).ceil() as i32
        }
    }

    #[test]
    fn card_is_opaque_inside_the_plate_at_every_scale_and_its_border_is_distinct() {
        for scale in [1.0, 1.5, 2.0] {
            let s = Shot::at(scale, &MenuAnim::Menu, 1200, true, "");
            assert!(!s.canvas.is_empty(), "scale {scale}：画布是空的");
            assert!(
                s.silhouette_ok(),
                "scale {scale}：剪影不干净（里面有洞，或四角外面还有墨）"
            );
            // 剪影**必须真的比整卡小**，否则"圆角"只是个没生效的参数：CORNER = 3 在 1.5×
            // 上是 4~5 px 的角，削掉的像素数在出图上是看得见的（判据①），在这里是可数的。
            let lost = (s.bw * s.bh) as usize - s.opaque_mask().len();
            assert!(
                lost > 0,
                "scale {scale}：圆角一个像素都没削 ⇒ `CORNER` 是假参数（半径 1 确实削不动，见 `corner_inside`）"
            );
            assert_ne!(EDGE, BG, "描边和底色相同 ⇒ 画没画边框在像素上读不出来");
            assert!(
                s.count((0, 0, CARD_W, 1), EDGE) > 0,
                "scale {scale}：顶边描线没画出来"
            );
        }
    }

    /// 判据④"静止/动画的差别只能在内容上"在**形状**这一维的表达：四角透明的那些格子必须
    /// 每个相位都一模一样。`Burst` 的扩散块和 SSR 的过白都是**整卡方块**填充，少了
    /// `clip_to_plate` 那一道就会让"这一帧卡片是方的"，而像素计数只会报告"这四格画了东西"。
    #[test]
    fn the_card_silhouette_is_the_same_in_every_phase() {
        for scale in [1.0, 1.5, 2.0] {
            let ssr = MenuAnim::Reveal {
                elapsed: 0,
                lines: vec!["SSR!".to_string(), "A".to_string()],
                best: Rarity::SSR,
            };
            let shots = [
                Shot::at(scale, &MenuAnim::Menu, 1200, false, ""),
                Shot::at(
                    scale,
                    &MenuAnim::Burst {
                        rarity: Rarity::N,
                        elapsed: 0,
                        lines: vec!["N".to_string()],
                    },
                    0,
                    true,
                    "",
                ),
                Shot::at(
                    scale,
                    &MenuAnim::Burst {
                        rarity: Rarity::SSR,
                        elapsed: 12,
                        lines: vec!["SSR!".to_string()],
                    },
                    0,
                    true,
                    "",
                ),
                Shot::at(scale, &ssr, 0, false, ""),
                Shot::at(
                    scale,
                    &MenuAnim::Reveal {
                        elapsed: menu::SSR_FLASH_TICKS,
                        lines: vec!["SSR!".to_string(), "A".to_string()],
                        best: Rarity::SSR,
                    },
                    0,
                    false,
                    "",
                ),
            ];
            for s in &shots {
                assert!(s.silhouette_ok(), "scale {scale}：这个相位的剪影不干净");
            }
            let want = shots[0].opaque_mask();
            for (i, s) in shots.iter().enumerate().skip(1) {
                assert_eq!(
                    s.opaque_mask(),
                    want,
                    "scale {scale}：相位 {i} 的剪影和菜单态不同 ⇒ 那个相位把圆角盖成了直角"
                );
            }
        }
    }

    /// §4.5 那条"新增机器防线"的第一半：**查表本身**。
    ///
    /// `LINEAR_X1000` 是把 WCAG 的 `((c+0.055)/1.055)^2.4` 离线算进常量表，好处是运行时全整数、
    /// 跨平台逐位一致；代价是**表抄错了没有任何测试会红**（对比度照样算得出数，只是判据偏移）。
    /// 所以这里用 `f64` 原式逐个通道对一遍，把表钉回它声称的那个公式。容差 1 个千分位单位，
    /// 唯一的触发点是 `c = 1`（原式 0.305 ⇒ 舍入是 0，表给 1）：非零通道不该塌成 0，而这个方向
    /// 只会把暗色**抬亮** ⇒ 对比度只会被低估。本调色板最低通道是 `INK` 的 `0x0A`，碰不到那一格。
    #[test]
    fn the_linearization_table_matches_the_reference_formula() {
        let reference = |c: u32| -> f64 {
            let x = c as f64 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        assert_eq!(LINEAR_X1000[0], 0, "黑必须是 0，否则整卡的对比度全部虚高");
        assert_eq!(
            LINEAR_X1000[255], 1000,
            "白必须是 1，否则 'L = 1' 那条参照点没了"
        );
        let mut prev = 0u32;
        for c in 0..=255u32 {
            let got = LINEAR_X1000[c as usize];
            let want = (reference(c) * 1000.0).round() as u32;
            assert!(
                got.abs_diff(want) <= 1,
                "通道 {c}：表给 {got}，参考公式给 {want} ⇒ 表不是这个公式（例如拿 gamma 2.2 近似过）"
            );
            assert!(got >= prev, "通道 {c}：线性化表必须单调不减");
            prev = got;
        }
        // 换一条**近似**公式（gamma 2.2，最常见的"看着差不多"写法）必须被这条抓住：
        // 它在中间调上偏到十几个千分位单位，不是 1。
        let gamma = |c: u32| ((c as f64 / 255.0).powf(2.2) * 1000.0).round() as u32;
        let worst = (0..=255u32)
            .map(|c| gamma(c).abs_diff(LINEAR_X1000[c as usize]))
            .max();
        assert!(
            worst.unwrap_or(0) > 1,
            "这条对照没咬住 gamma 2.2 ⇒ 容差放得太宽，表错了也不会红"
        );
    }

    /// §4.5 那条"新增机器防线"：任何**会被当成文字底色**的颜色，都必须有一支 ≥ 4.5:1 的墨，
    /// 而且 [`ink_on`] 真的选中它。逐档（四稀有度 × 三种 motion）× 逐板色遍历。
    ///
    /// 为什么判据是"最好的那支也过线"而不是"ink_on 选出来的那支过线"：前者意味着**无论版式
    /// 怎么用**都读得出，后者只保证今天这一版。上一轮的白字金底就是"版式写死一支墨"的后果。
    #[test]
    fn every_paintable_block_has_a_legible_ink() {
        // 版式里所有"字压在上面"的底色：底板、描边、行底、强调条、白闪、演示标，
        // 再加上四档在三种 motion 下的色（`anim_spec` 不动 color，这一族本来就是重复的）。
        let mut blocks = vec![BG, EDGE, ROW, ACCENT, FLASH, WARN];
        for r in Rarity::ALL {
            for m in Motion::ALL {
                blocks.push(menu::anim_spec(r, m).color);
            }
        }
        for b in blocks {
            let ink = ink_on(b);
            assert_ne!(ink, b, "底色 #{b:06X} 上选的墨和底色同色 ⇒ 必然看不见");
            let best = contrast_x1000(INK, b).max(contrast_x1000(FG, b));
            let got = contrast_x1000(ink, b);
            assert!(
                got >= CONTRAST_MIN,
                "底色 #{b:06X}：`ink_on` 给了 #{ink:06X} = {got}‰，连 4.5:1 都不到（两支候选里最好的也才 {best}‰）"
            );
            assert_eq!(got, best, "底色 #{b:06X}：`ink_on` 没取对比度更高的那支");
        }
        // **写死**的搭配（不是 `ink_on` 选的）逐条单独量：版式改了而这几对没跟着改，就是红。
        for (fg, bg, what) in [
            (FG, BG, "卡片上的正文"),
            (FG, ROW, "行底上的正文（菜单标签 / 明细）"),
            (FG_DIM, BG, "次要文字（余额 / 语言行）压在底板上"),
            (FG_DIM, ROW, "次要文字压在行底上"),
            (ERR_FG, BG, "错误行压在底板上"),
            (WARN, BG, "DRYRUN 演示标"),
        ] {
            assert!(
                contrast_x1000(fg, bg) >= CONTRAST_MIN,
                "{what}：#{fg:06X} on #{bg:06X} = {}‰ < {CONTRAST_MIN}‰",
                contrast_x1000(fg, bg)
            );
        }
        // **反面对照（这条门禁能不能红，只由这一段证明）**：上一轮那条真 bug —— 白字压 SSR
        // 金底 —— 用现在这把尺子必须量出"不合格"。如果它读成 ≥ 4500，那么上面所有遍历都是
        // 白跑的（阈值定错方向、或定标又漂了 10×，都会绿成一片，而卡片照样读不出）。
        let gold = menu::anim_spec(Rarity::SSR, Motion::Full).color;
        assert!(
            contrast_x1000(FG, gold) < CONTRAST_MIN,
            "白字压金底量出 {}‰ ⇒ 尺子本身错了（`luma_x1e7` 的定标或 4.5:1 的偏移）：\
             这条对照正是上一轮的交付缺陷，它必须不合格",
            contrast_x1000(FG, gold)
        );
        assert!(
            contrast_x1000(INK, gold) >= CONTRAST_MIN,
            "同一块金底上深墨不到 4.5:1 ⇒ 不是版式的锅，是金底本身不能当底色用"
        );
    }

    /// 判据②的**数字**形式：白闪那一帧不许把亮度推到上限。
    ///
    /// 两条一起查：通道值 ≤ 85%（方案 §4.5 那句"亮度上限 0.85"的字面口径）**且** WCAG 相对
    /// 亮度 ≤ 85%（真正和"前庭负担"相关的那个量，纯白在这里是 100%）。只查通道的话，
    /// `#FFFFFF` 换成 `#FAFAFA` 也算过，而那还是判据②点名的形状。
    #[test]
    fn flash_is_capped_at_85_percent_brightness() {
        let max_channel = |rgb: u32| ((rgb >> 16) & 0xFF).max((rgb >> 8) & 0xFF).max(rgb & 0xFF);
        let m = max_channel(FLASH);
        assert_ne!(FLASH, 0xFF_FF_FF, "纯白正是判据②点名的最坏形状");
        assert!(
            m * 100 <= 255 * 85,
            "白闪通道值 {m}/255 = {:.1}% > 85%",
            m as f64 * 100.0 / 255.0
        );
        // 也不能暗到"闪"读不出来：夹在 80%–85% 之间才既是信号又不刺眼。
        assert!(
            m * 100 >= 255 * 80,
            "白闪通道值只有 {m} ⇒ 和卡片描边/行底拉不开，'这抽不一般'没传达出来"
        );
        let luma = luma_x1e7(FLASH);
        assert!(
            luma <= 8_500_000,
            "白闪的相对亮度 {luma}/10_000_000 超过 85%"
        );
        // 也不能暗到看不见：85% 是上限，但"闪"要真的比卡片的任何一块底色亮。
        // 比的是**相对亮度**而不是打包整数：`0xD8D8D8 < 0xF5B301` 按整数成立、按亮度不成立，
        // 写 `FLASH > BG` 那种比较迟早判错方向。
        for rgb in [
            BG,
            EDGE,
            ROW,
            menu::anim_spec(Rarity::SSR, Motion::Full).color,
        ] {
            assert!(
                luma_x1e7(FLASH) > luma_x1e7(rgb),
                "白闪 #{FLASH:06X} 不比 #{rgb:06X} 亮 ⇒ 那一帧读起来是'暗了一下'"
            );
        }
    }

    /// 三态版式的**逐 locale × 逐档 × 逐缩放**遍历：色带上的字必须真的以 `ink_on(带色)`
    /// 落在纸上。上一轮的对比度缺陷（白字压金底、压浅灰底）就是"只测中文 / 只测一档"漏掉的，
    /// 而 §7-R13 那条"en 比 zh 宽"也只能在同一把尺子上一起量。
    #[test]
    fn band_text_is_legible_for_every_locale_tier_and_scale() {
        for &lang in &Lang::ALL {
            for &scale in &[1.0f32, 1.5, 2.0] {
                for r in Rarity::ALL {
                    let spec = menu::anim_spec(r, Motion::Full);
                    let ink = ink_on(spec.color);
                    assert!(
                        contrast_x1000(ink, spec.color) >= CONTRAST_MIN,
                        "{lang:?} @{scale}× {r}：色带墨色只有 {}‰",
                        contrast_x1000(ink, spec.color)
                    );
                    let lines = menu::report_lines(
                        &[0, 0, 0, 0],
                        &ten_items([(r, false); 10], lang),
                        42,
                        lang,
                        scale,
                    );
                    let s = Shot::at_lang(
                        scale,
                        &MenuAnim::Reveal {
                            elapsed: menu::SSR_FLASH_TICKS,
                            lines,
                            best: r,
                        },
                        1_200,
                        false,
                        "",
                        Motion::Full,
                        lang,
                    );
                    let band = menu::band();
                    assert!(
                        s.blends_toward((PAD, band.y, CARD_W - 2 * PAD, band.h), spec.color, ink)
                            > 20,
                        "{lang:?} @{scale}× {r}：色带上几乎没有朝墨色混合的像素 ⇒ 那行标题没画出来"
                    );
                    // 明细行的正文（`FG` on `ROW`）也得真的在纸上，截断成空串就是假版式。
                    let row = menu::reveal_rows()[0];
                    assert!(
                        s.blends_toward((row.x, row.y, row.w, row.h), ROW, FG) > 20,
                        "{lang:?} @{scale}× {r}：明细第一行没有正文像素"
                    );
                }
            }
        }
    }

    #[test]
    /// 逐页验收：**每一页的三行都必须真的有墨**（行底 + 强调条 + 字），而标题那一格必须印
    /// **那一页自己的页名**。
    ///
    /// 分页把"画哪三行"变成了一件有状态的事 ⇒ 只测盲盒页等于另外几页在像素面上从来没被画过。
    /// 那条"各页的标题带两两不同"是 `card::Ctx::page` **被画师读到**的唯一直接证据：签名里混了页
    /// 而画师不读它，出的就是"点了翻页、命中表换了、卡片还画旧页"（`69fd158` 的镜像形状），而
    /// "有墨"这种存在性断言对它完全无感 —— 六页都印"盲盒 1/6"照样全绿。
    fn menu_phase_inks_the_header_and_every_row() {
        for scale in [1.0, 1.5] {
            let shots: Vec<(MenuPage, Shot)> = MenuPage::ALL
                .iter()
                .map(|&page| {
                    let s = Shot::on_page(
                        &MenuAnim::Menu,
                        Ctx {
                            balance: 1200,
                            demo: false,
                            unsaved: false,
                            error: "",
                            scale,
                            motion: Motion::Full,
                            lang: Lang::Zh,
                            page,
                            unowned_exempt: false,
                        },
                    );
                    (page, s)
                })
                .collect();
            let head = menu::header();
            for (page, s) in &shots {
                assert!(
                    s.has_ink((head.x, head.y, head.w, 10)),
                    "{page:?} scale {scale}：标题带顶端那一截是空的 ⇒ 页名或碎片行没画出来"
                );
                // 三行：行底 + 强调条 + 字都要有（`layout(page)` = 只有那一页那三个可点行）
                for r in menu::layout(*page) {
                    let row = r.as_rect();
                    let band = (row.x, row.y, row.w, row.h);
                    assert!(
                        s.has_ink(band),
                        "{page:?} scale {scale}：项 {:?} 这一行是空的（字号或行距漂了）",
                        r.item
                    );
                    assert!(
                        s.count((row.x + 2, row.y + 2, row.w - 4, row.h - 4), ROW) > 0,
                        "{page:?} scale {scale}：项 {:?} 的行底没落在行矩形里 ⇒ 画的是一整块卡片",
                        r.item
                    );
                    // 强调条（§4.5 的新几何）：它**在行底里**、离左边 `ROW_CORNER`，画在圆角行底
                    // 之内而不是顶上 ⇒ 顶到边会把角填回直角（`row_accent` 那段）。
                    let bar = menu::accent_bar(row);
                    assert!(
                        s.count((bar.x, bar.y, bar.w, bar.h), ACCENT) > 0,
                        "{page:?} scale {scale}：项 {:?} 没有强调条 ⇒ 版式没真的换",
                        r.item
                    );
                    assert!(
                        bar.x > row.x
                            && bar.y > row.y
                            && bar.x + bar.w < row.x + row.w
                            && bar.y + bar.h < row.y + row.h,
                        "{page:?} scale {scale}：项 {:?} 的强调条顶到了行边 ⇒ 会把圆角行底左上/左下角填回直角",
                        r.item
                    );
                }
            }
            // 标题带逐页两两不同 ⇒ `ctx.page` 确实被读到了（理由见函数头）。
            for (i, (pa, sa)) in shots.iter().enumerate() {
                for (pb, sb) in shots.iter().skip(i + 1) {
                    let a: Vec<[u8; 4]> = sa.pixels((head.x, head.y, head.w, head.h)).collect();
                    let b: Vec<[u8; 4]> = sb.pixels((head.x, head.y, head.w, head.h)).collect();
                    assert_ne!(
                        a, b,
                        "scale {scale}：{pa:?} 与 {pb:?} 的标题带逐位相同 ⇒ 画师没读 `ctx.page`\
                         （翻页只换了命中表，卡片还印旧页名）"
                    );
                }
            }
            // 语言行：它**没有行底**（footer 直接画在卡片底色上），所以这里只查"画了字"。
            // 这条是"用户能自己设语言"在像素面的唯一证据 —— 矩形在却空白 = 假功能。
            // ⚠️ footer 的几何与页无关（各页共用同一条带）⇒ 这一段不进页循环，逐字不动。
            let f = menu::footer();
            let s0 = &shots[0].1;
            assert!(
                s0.has_ink((f.x, f.y, f.w, f.h)),
                "scale {scale}：footer 那条带是空的 ⇒ 语言行没画出来"
            );
            assert_eq!(
                s0.count((f.x, f.y, f.w, f.h), ROW),
                0,
                "scale {scale}：语言行不该有行底（它不是那三行之一）"
            );
        }
    }

    #[test]
    fn demo_stamp_changes_the_header_pixels() {
        // `content_sig` 不含 `demo`/`unsaved`（每进程恒定），所以单独钉住"演示标真的画得出来"：
        // 内存库和真档如果长得一样，用户会把演示当成落库。
        // ⚠️ 这里 `dry = true` 让**两枚标一起亮**（没给 `--db` ⇒ 确实也不保存，与生产同形）；
        //   "只有 `unsaved` 而没有演示标"那一档由 `demo_stamp_is_not_the_unsaved_stamp` 单独钉。
        let real = Shot::at(1.5, &MenuAnim::Menu, 1200, false, "");
        let demo = Shot::at(1.5, &MenuAnim::Menu, 1200, true, "");
        assert_ne!(real.canvas, demo.canvas, "DRYRUN 标必须看得见");
        assert!(demo.has_ink((PAD, PAD, CARD_W - 2 * PAD, 10)));
    }

    /// ㉜ 的**说谎绊线**：「演示」只说"没给 `--db`"，「不保存」只说"结果不会写进存档"。
    /// 免费档锁盘 + 真 `--db` 那一档 = `demo=false, unsaved=true` ⇒ **标题带必须逐像素不变**
    /// （屏上不许再出现「演示」），而 footer 左格必须变。
    ///
    /// 为什么两头都要查：只查 footer = 测"新标画出来了"，测不出旧标还说谎；只查标题带 = 另一
    /// 个方向。逐 locale 查 = en 那枚 `"DEMO"` 与 `"UNSAVED"` 宽度差得远，中文过了不代表英文没破版。
    #[test]
    fn demo_stamp_is_not_the_unsaved_stamp() {
        for &lang in &Lang::ALL {
            let plain = Shot::marks(1.5, &MenuAnim::Menu, 1200, false, false, lang);
            let locked = Shot::marks(1.5, &MenuAnim::Menu, 1200, false, true, lang);
            let demo = Shot::marks(1.5, &MenuAnim::Menu, 1200, true, true, lang);
            let head = menu::header().as_rect();
            let hr = (head.x, head.y, head.w, head.h);
            assert_eq!(
                plain.pixels(hr).collect::<Vec<_>>(),
                locked.pixels(hr).collect::<Vec<_>>(),
                "{lang:?}：只有锁盘（没给 `--db` = false）也改了标题带 ⇒ 「演示」标还在吃那个合并值"
            );
            let foot = menu::footer().as_rect();
            let fr = (foot.x, foot.y, foot.w, foot.h);
            assert_ne!(
                plain.pixels(fr).collect::<Vec<_>>(),
                locked.pixels(fr).collect::<Vec<_>>(),
                "{lang:?}：锁盘档的 footer 没变 ⇒ 「不保存」根本没画上"
            );
            // 两枚标各管一件事 ⇒ 演示档是**两处都变**，不是"换了个说法"
            assert_ne!(
                plain.pixels(hr).collect::<Vec<_>>(),
                demo.pixels(hr).collect::<Vec<_>>(),
                "{lang:?}：演示档的标题带没变 ⇒ 头标丢了"
            );
        }
    }

    /// **结果卡上也得有这句话**：`Reveal` 相位（抽取已经发生、正停在那张卡上）才是"这次不会
    /// 保存"最该被看见的一刻，而它走的是同一张 `paint_footer`。断言形状 = 差异**只在** footer 带里。
    #[test]
    fn unsaved_stamp_changes_the_result_card_pixels() {
        let anim = MenuAnim::Reveal {
            elapsed: 8,
            lines: vec!["SR".to_string(), "A".to_string()],
            best: Rarity::SR,
        };
        let saved = Shot::marks(1.5, &anim, 1200, false, false, Lang::Zh);
        let locked = Shot::marks(1.5, &anim, 1200, false, true, Lang::Zh);
        assert_ne!(
            saved.canvas, locked.canvas,
            "「不保存」标在结果卡上没画上 = 字段写了而屏上没有（假门禁）"
        );
        let f = menu::footer().as_rect();
        let band = (f.x, f.y, f.w, f.h);
        let inside = saved
            .pixels(band)
            .zip(locked.pixels(band))
            .filter(|(a, b)| a != b)
            .count();
        let whole = saved
            .pixels((0, 0, CARD_W, CARD_H))
            .zip(locked.pixels((0, 0, CARD_W, CARD_H)))
            .filter(|(a, b)| a != b)
            .count();
        assert!(inside > 0, "footer 带里一格都没变 ⇒ 那行字没画在带内");
        assert_eq!(
            inside, whole,
            "新标的像素漏出 footer 带（{whole} ≠ {inside}）⇒ 它挤到了档位色带或明细行"
        );
    }

    /// 左格只有一个租户 ⇒ **错误行赢**：出错那一刻"失败了"比"没保存"更要紧，而两行字叠在同一格
    /// 会让**两边都读不出**。判据 = 带错误与不带标的那两张图**逐字节相同**。
    #[test]
    fn error_line_outranks_the_unsaved_mark() {
        for &scale in &[1.0f32, 1.5, 2.0] {
            let with = Shot::marks_err(scale, &MenuAnim::Menu, 0, false, true, "DB LOCKED");
            let without = Shot::marks_err(scale, &MenuAnim::Menu, 0, false, false, "DB LOCKED");
            assert_eq!(
                with.canvas, without.canvas,
                "scale {scale}：错误行旁边又叠了一枚标 ⇒ 同一格里两行字互相压"
            );
            let f = menu::footer().as_rect();
            assert!(
                with.blends_toward((f.x, f.y, f.w / 2, f.h), BG, ERR_FG) > 20,
                "scale {scale}：让位让过了头 ⇒ 错误行本身没画出来"
            );
        }
    }

    /// **存得进去就不许有标**。这条是 `no_error_never_prints_the_failure_prefix` 的姊妹：
    /// 一个管"没错时不画红字"，一个管"会落库时不画黄标"。反了就是把付费用户的名片涂脏。
    #[test]
    fn no_mark_when_the_pull_is_persisted() {
        for &scale in &[1.0f32, 1.5, 2.0] {
            for &lang in &Lang::ALL {
                let s = Shot::marks(scale, &MenuAnim::Menu, 1200, false, false, lang);
                let f = menu::footer().as_rect();
                assert!(
                    !s.has_ink((f.x, f.y, f.w / 2, f.h)),
                    "{lang:?}/{scale}×：结果会写进存档，却在 footer 左格画了东西"
                );
            }
        }
    }

    /// P2 那个豁免标的**像素**读数：开着必须看得见，而它只许出现在帽子页，且只许动标题带。
    ///
    /// 为什么这条不能拿"文本层测了 `header_text_marked`"顶掉：`unowned_exempt` 与 `demo`
    /// 同族 = **不进 `content_sig`**（每进程恒定）⇒ 签名看不见它，"画面到底读没读到"是另一件事。
    /// 本项目为这件事付过两次账：一次是"签名变了而画师不读"（`69fd158`），一次是反过来的
    /// "字段写了而屏上没有"。这一条同时把第二种与"染色漏出标题带"钉住。
    #[test]
    fn dress_page_star_marks_only_the_dress_page() {
        const SCALE: f32 = 1.5;
        let shot = |page: MenuPage, exempt: bool| {
            Shot::on_page(
                &MenuAnim::Menu,
                Ctx {
                    balance: 1200,
                    demo: false,
                    unsaved: false,
                    error: "",
                    scale: SCALE,
                    motion: Motion::Full,
                    lang: Lang::Zh,
                    page,
                    unowned_exempt: exempt,
                },
            )
        };
        for page in MenuPage::ALL {
            let differs = shot(page, false).canvas != shot(page, true).canvas;
            assert_eq!(
                differs,
                page == MenuPage::Dress,
                "{page:?}：豁免标只许改帽子页 ⇒ 这页真改了而别页没改，两处任一方向都不对",
            );
        }
        // 差异的**位置**：星号与它的警示色都只许落在标题带里。整页相等只能证明"这里变了"，
        // 证明不了"没染到别的行"。
        let plain = shot(MenuPage::Dress, false);
        let marked = shot(MenuPage::Dress, true);
        let head = menu::header();
        let mut outside = 0usize;
        for y in 0..CARD_H {
            for x in 0..CARD_W {
                let (xx, yy) = (px(x, SCALE), px(y, SCALE));
                if plain.phys_at(xx, yy) != marked.phys_at(xx, yy)
                    && !(x >= head.x && x < head.x + head.w && y >= head.y && y < head.y + head.h)
                {
                    outside += 1;
                }
            }
        }
        assert_eq!(outside, 0, "豁免标的像素漏出标题带 ⇒ 警示色染到了行/页脚");
    }

    /// 目视核对抓到的缺陷：白字压在金块（SSR）与浅灰块（N）上，像素门禁只看到"这里画了
    /// 东西"于是全绿，人眼却读不出。⇒ 墨色按亮度选，并且逐档钉住"提示那一行真的有墨色像素"。
    #[test]
    fn burst_message_is_legible_on_every_rarity() {
        for r in Rarity::ALL {
            let spec = menu::anim_spec(r, Motion::Full);
            let ink = ink_on(spec.color);
            assert_ne!(ink, spec.color, "{r}：墨色和块同色 ⇒ 提示必然看不见");
            for t in [0u32, spec.burst_ticks / 2] {
                let anim = MenuAnim::Burst {
                    rarity: r,
                    elapsed: t,
                    lines: vec!["A".to_string()],
                };
                let s = Shot::at(1.5, &anim, 0, true, "");
                // 提示的包围盒 = **当前语言那句话**的真实字宽/行高，居中于卡心（`paint_burst`
                // 就是这么摆的）。旧的 `10 × STEP × TEXT_PX` 是 5×7 点阵的算术，换成真字体后
                // 那个框既框不住"开箱中…"也框不住"Opening…"。
                let msg = Lang::Zh.t(Key::Burst);
                let (w, h) = (s.w_log(msg), s.h_log());
                let want = bgra(ink);
                let n = s
                    .pixels((CARD_W / 2 - w / 2, CARD_H / 2 - h / 2 - 2, w, h + 4))
                    .filter(|p| *p == want)
                    .count();
                assert!(
                    n > 20,
                    "{r} 在 tick {t} 的提示区里只有 {n} 个墨色像素 ⇒ 这行字没画出来（{msg:?}）"
                );
            }
        }
    }

    /// 换语言必须真的换字：`en` 的 burst 牌用英文且**按英文字宽重排**（牌子宽度跟着
    /// `measure` 走，不是把中文的牌子换个内容）。这条抓的是"语言只影响菜单项、结果卡
    /// 还是中文"那一族半成品。
    #[test]
    fn burst_plaque_relays_out_for_every_locale() {
        let anim = MenuAnim::Burst {
            rarity: Rarity::SR,
            elapsed: 4,
            lines: vec!["A".to_string()],
        };
        let zh = Shot::at(1.5, &anim, 0, true, "");
        // `Zh` 自己排除：它就是对照组，"换语言必须换像素"对它没有意义
        for l in Lang::ALL.iter().copied().filter(|l| *l != Lang::Zh) {
            let s = Shot::at_lang(1.5, &anim, 0, true, "", Motion::Full, l);
            assert_ne!(s.canvas, zh.canvas, "{l:?}：换了语言卡片一个像素都没动");
            // 牌子里必须有墨，且墨色由底色算出（不是常量）
            let ink = bgra(ink_on(menu::anim_spec(Rarity::SR, Motion::Full).color));
            let (w, h) = (s.w_log(l.t(Key::Burst)), s.h_log());
            let n = s
                .pixels((CARD_W / 2 - w / 2, CARD_H / 2 - h / 2 - 2, w, h + 4))
                .filter(|p| *p == ink)
                .count();
            assert!(n > 20, "{l:?}：提示区里只有 {n} 个墨色像素");
        }
    }

    #[test]
    fn burst_block_grows_tick_by_tick() {
        let spec = menu::anim_spec(Rarity::SSR, Motion::Full);
        let mut prev = 0;
        for t in 0..spec.burst_ticks {
            let anim = MenuAnim::Burst {
                rarity: Rarity::SSR,
                elapsed: t,
                lines: vec!["A".to_string()],
            };
            let s = Shot::at(1.5, &anim, 0, true, "");
            let n = s.count((0, 0, CARD_W, CARD_H), spec.color);
            assert!(n > prev, "tick {t} 的扩散面积没变大：{n} ≤ {prev}");
            prev = n;
        }
        // 扩散面积单调到"几乎铺满卡片"，但末tick 仍留得出边框
        assert!(prev > 0);
    }

    /// burst 的扩散块**会长到盖住 footer 那条带**，而那一行的字必须仍然读得出。
    ///
    /// 出图过眼抓到的（判据①，机器门禁全绿）：N 档 `elapsed=2` 时浅灰块已经埋住"余"字整字，
    /// 而 `FG_DIM` 压 N 灰只有 **1.4:1** ⇒ 玩家看到的是"余额"变成"额"。`ink_on` 在这里
    /// **结构上救不了**：同一个字一半在块内一半在块外，任何单一墨色都必错一半 ⇒ 正解是把
    /// "字底下的颜色"重新变成已知量（[`draw_in_plated`]）。
    ///
    /// 两条断言缺一不可：① **几何前提**（真有某些 tick 盖住 footer）—— 少了它，这条会在
    /// "版式改了、burst 再也不盖到那里"之后绿着测空气（M4 那条"计数器为 0 不等于代码对"）；
    /// ② 逐 tick × 逐档，footer 右段的字都朝 `FG_DIM`/`BG` 这一对混合，而不是朝档位色。
    #[test]
    fn footer_text_keeps_a_known_background_during_the_burst() {
        let f = menu::footer().as_rect();
        let (cx, cy) = (CARD_W / 2, CARD_H / 2);
        let seg = (f.x + f.w / 2, f.y, f.w / 2, f.h);
        let mut covered = 0;
        for &r in &Rarity::ALL {
            let spec = menu::anim_spec(r, Motion::Full);
            for t in 0..spec.burst_ticks {
                let rad = menu::burst_radius(t, spec);
                let covers = cx + rad >= f.x + f.w * 3 / 4 && cy + rad >= f.y + f.h / 2;
                covered += covers as u32;
                let s = Shot::at(
                    1.5,
                    &MenuAnim::Burst {
                        rarity: r,
                        elapsed: t,
                        lines: vec!["A".to_string()],
                    },
                    1_234,
                    false,
                    "",
                );
                assert!(
                    s.blends_toward(seg, BG, FG_DIM) > 20,
                    "{r} tick {t}（盖住 footer = {covers}）：余额那支字没有朝 FG_DIM/BG 混合的像素 \
                     ⇒ 底板没画、或字被色块吃掉了"
                );
            }
        }
        assert!(
            covered > 0,
            "没有任何一个 burst tick 盖到 footer ⇒ 上面那条断言测的是空气（几何前提没了就去改这条）"
        );
    }

    /// 结果卡的三态版式（§4.5）：第 0 行是**满宽档位色带**，其余行走 [`menu::reveal_rows`]。
    /// 旧断言里那条"`y = PAD + i*LINE_STEP`"的等距循环已经不存在了 ⇒ 行的位置只能从
    /// `menu` 的几何函数取，测试和 draw 各算一套就等于没测（上一轮的排版口径散在三处过）。
    #[test]
    fn reveal_prints_every_report_line_and_stops_at_the_budget() {
        let lines: Vec<String> = (0..menu::MAX_REPORT_LINES)
            .map(|i| format!("LINE {i} 1234567"))
            .collect();
        let best = Rarity::SR;
        let spec = menu::anim_spec(best, Motion::Full);
        let s = Shot::at(
            1.0,
            &MenuAnim::Reveal {
                elapsed: menu::SSR_FLASH_TICKS,
                lines,
                best,
            },
            0,
            true,
            "",
        );
        // 色带：档色画满 + 标题用**带色算出来的墨**（不是常量，也不是 `spec.color` 本身）
        let band = menu::band();
        assert!(
            s.count((PAD, band.y + 2, CARD_W - 2 * PAD, 2), spec.color) > 0,
            "档位色带没画出色"
        );
        assert!(
            s.count((PAD, band.y, CARD_W - 2 * PAD, band.h), ink_on(spec.color)) > 0,
            "色带上的字不是 `ink_on(带色)` ⇒ 墨色又是常量了"
        );
        let rows = menu::reveal_rows();
        assert_eq!(rows.len(), menu::MAX_REPORT_LINES - 1, "带 + 明细 = 全部行");
        for (i, row) in rows.iter().enumerate() {
            // 查**正文色**的像素而不是 `has_ink`：行底本身就是"有东西"，用它等于什么都没测。
            assert!(
                s.count((row.x + 2, row.y, row.w - 4, row.h), FG) > 0,
                "结果卡明细第 {i} 行没有正文墨色像素 ⇒ 那行字没画出来（行数预算和卡片高度脱钩了）"
            );
            assert!(
                s.count((row.x + 2, row.y + 2, row.w - 4, row.h - 4), ROW) > 0,
                "明细第 {i} 行没有行底 ⇒ 版式没真的换"
            );
        }
        // 超预算的行不该被画（越界不 panic，也不许挤爆卡片）
        let too_many: Vec<String> = (0..menu::MAX_REPORT_LINES + 2)
            .map(|i| format!("L{i}         "))
            .collect();
        let s2 = Shot::at(
            1.0,
            &MenuAnim::Reveal {
                elapsed: menu::SSR_FLASH_TICKS,
                lines: too_many,
                best: Rarity::N,
            },
            0,
            true,
            "",
        );
        // 探测带 = **最后一行底边到 footer 上沿**那条空缝。拿 `MAX_REPORT_LINES` 行往下探会量到
        // footer 那一行合法的余额字，于是"截断了"和"没截断"给出同一个结果 —— 门禁自己骗自己。
        let last = rows.last().unwrap();
        let y_over = last.y + last.h;
        assert!(
            y_over < menu::FOOTER_Y,
            "预算底边 {y_over} 已经过了 footer 上沿 {} ⇒ 探测带没有干净的地面可量",
            menu::FOOTER_Y
        );
        assert!(
            !s2.has_ink((PAD, y_over, CARD_W - 2 * PAD, menu::FOOTER_Y - y_over)),
            "结果卡画穿了行数预算 ⇒ 越界的行没被丢掉"
        );
    }

    /// 白闪那一帧必须是**剪影内整块过色**（只画个框等于没闪），且只有头几 tick。
    ///
    /// ⚠️ 谓词换成了 [`Shot::all_in_plate`] 而不是旧的 `all_color`：圆角之后"画布每一格都
    /// 是这个色"永远不成立，于是**负向**那两条（"闪完了""非 SSR 不闪"）会因为四角透明而
    /// 白送通过 —— 门禁自己骗自己的形状。换成"剪影内全过色"之后，正负两条量的是同一件事。
    #[test]
    fn ssr_flash_fills_the_plate_then_gone() {
        let flash = Shot::at(
            1.0,
            &MenuAnim::Reveal {
                elapsed: 0,
                lines: vec!["SSR!".to_string()],
                best: Rarity::SSR,
            },
            0,
            false,
            "",
        );
        assert!(
            flash.all_in_plate(FLASH),
            "SSR 白闪必须整卡过白（只画白框等于没闪）"
        );
        let after = Shot::at(
            1.0,
            &MenuAnim::Reveal {
                elapsed: menu::SSR_FLASH_TICKS,
                lines: vec!["SSR!".to_string()],
                best: Rarity::SSR,
            },
            0,
            false,
            "",
        );
        assert!(
            !after.all_in_plate(FLASH),
            "白闪只有头几 tick ⇒ 闪完之后还整卡过色"
        );
        let r = Shot::at(
            1.0,
            &MenuAnim::Reveal {
                elapsed: 0,
                lines: vec!["R!".to_string()],
                best: Rarity::R,
            },
            0,
            false,
            "",
        );
        assert!(!r.all_in_plate(FLASH), "非 SSR 档不该白闪");
    }

    /// 判据②（"可访问性先于音效"）的**像素**证明，不是参数证明：
    /// `reduce`/`off` 下 SSR 结果卡的**第 0 tick** 必须与"full 档闪完之后那一帧"逐字节相同
    /// ⇒ 过白那一帧真的没了，而不是"标志位读了但还照着旧样子画"。
    /// `paint_reveal` 不读 `elapsed`，所以这两帧相等是唯一可能的等式（也正因此这条抓的是闪烁窗口）。
    #[test]
    fn motion_tiers_remove_the_white_flash_pixels() {
        let lines = vec!["SSR!".to_string()];
        let past = Shot::at(
            1.5,
            &MenuAnim::Reveal {
                elapsed: menu::SSR_FLASH_TICKS,
                lines: lines.clone(),
                best: Rarity::SSR,
            },
            0,
            false,
            "",
        );
        for motion in [Motion::Reduce, Motion::Off] {
            let head = Shot::with_motion(
                1.5,
                &MenuAnim::Reveal {
                    elapsed: 0,
                    lines: lines.clone(),
                    best: Rarity::SSR,
                },
                0,
                false,
                "",
                motion,
            );
            assert_eq!(
                head.canvas, past.canvas,
                "{motion:?} 档在 SSR 结果卡头一帧仍画出了别的东西（白闪没真的关掉）"
            );
        }
        // 反面对照：同一帧在 full 档必须**整卡过白**，否则上面那个等式可能只是"两边都没画"。
        let full = Shot::with_motion(
            1.5,
            &MenuAnim::Reveal {
                elapsed: 0,
                lines: lines.clone(),
                best: Rarity::SSR,
            },
            0,
            false,
            "",
            Motion::Full,
        );
        assert!(
            full.all_in_plate(FLASH),
            "full 档的白闪必须还在（默认观感不许被这轮改掉）"
        );
        assert_ne!(
            full.canvas, past.canvas,
            "full 与 reduce 必须真的画出不同的东西"
        );
    }

    #[test]
    fn error_line_is_drawn_and_truncated_not_dropped() {
        let clean = Shot::at(1.0, &MenuAnim::Menu, 0, true, "");
        let bad = Shot::at(1.0, &MenuAnim::Menu, 0, true, "DB LOCKED");
        assert_ne!(
            clean.canvas, bad.canvas,
            "错误行必须改变像素（它出错时这是唯一的声音）"
        );
        // 错误现在住在 footer 那条带里（左对齐），带高由字体行高定，不再是 5×7 点阵的算术。
        // 查**错误色**的像素而不是 `has_ink`：同一条带的右端本来就有语言行 ⇒ "有墨"永远成立，
        // 那一半断言等于没测（上一轮的空前缀 bug 正是躲在这种"总有东西"的谓词后面）。
        let f = menu::footer();
        assert!(
            bad.blends_toward((f.x, f.y, f.w / 2, f.h), BG, ERR_FG) > 20,
            "footer 左半没有朝错误色混合的像素 ⇒ 错误行没画出来"
        );
        let long = Shot::at(
            1.0,
            &MenuAnim::Menu,
            0,
            true,
            "A VERY LONG STORE ERROR THAT WILL NOT FIT THE CARD",
        );
        assert_ne!(long.canvas, bad.canvas, "超长错误要截断后仍然画出来");
        assert!(long.silhouette_ok());
    }

    /// **没有错误也没标 ⇒ footer 左半必须一个像素都不动**（连"抽取失败："这个空前缀都不许出现）。
    /// 这条是出图过眼抓到的：`line_error(lang, "")` 只剩前缀，每张正常卡左下角挂一行红字，
    /// 而上面那条 `error_line_is_drawn_and_truncated_not_dropped` 只断言"有错误时 footer 有墨"
    /// ⇒ 它抓不到"没错误时也有墨"。判据①的教科书案例。
    ///
    /// ⚠️ **㉜ 订正了判据形状**（不是放宽）：footer 左格自此还住着另一枚标 —— 「不保存」
    /// （`WARN` 色）。于是"带标的卡左半没墨"不再是可成立的断言。零墨那一档因此**挪到不带标的
    /// 卡上查**（① 比原断言同样强：真把空前缀画回来，那张卡左半立刻有墨）；带标那一档改查
    /// "标真的有墨"（② = 新标没被这条测试顺手放宽掉）。第一版在这里写的是"带标卡不许有错误色
    /// 像素"，实测红 —— `WARN` 的抗锯齿边缘比 `BG` 更靠近 `ERR_FG` ⇒ 那是条测颜色的假门禁，
    /// 不是判据。
    #[test]
    fn no_error_never_prints_the_failure_prefix() {
        for &scale in &[1.0f32, 1.5, 2.0] {
            for &lang in &Lang::ALL {
                let f = menu::footer();
                let left = (f.x, f.y, f.w / 2, f.h);
                // ① 干净卡（既不演示也不锁盘）：左半一个像素都不许有 ⇒ 空前缀当场红。
                let clean = Shot::marks(scale, &MenuAnim::Menu, 0, false, false, lang);
                assert!(
                    !clean.has_ink(left),
                    "{lang:?}/{scale}×：没有错误也没标，却在 footer 左半画了东西（空前缀）"
                );
                // ② 带「不保存」标的卡：那一格**必须**有墨（① 的镜像，防"标被顺手画没了"）。
                let marked = Shot::marks(scale, &MenuAnim::Menu, 0, false, true, lang);
                assert!(
                    marked.has_ink(left),
                    "{lang:?}/{scale}×：锁盘档的 footer 左半是空的 ⇒ 新标没画上"
                );
                // ③ 真出错：错误行画得出来（查错误色而不是"有墨"，理由见函数头）。
                let bad = Shot::at_lang(scale, &MenuAnim::Menu, 0, true, "x", Motion::Full, lang);
                assert!(
                    bad.blends_toward(left, BG, ERR_FG) > 20,
                    "{lang:?}/{scale}×：真出错了左半却没画 ⇒ 卡片不会报告失败"
                );
            }
        }
    }

    /// 错误 + 语言行同一条带的分工：错误截到"右段让出来的"预算内，**语言行一个字都不许被压**。
    /// 这条是 `paint_footer` 里那个 `budget` 减法的存在理由 —— 少了它，超长错误会把语言行
    /// 吃掉，而语言行是"用户自己设语言"唯一的入口（出事后反而没法换语言）。
    /// 判据 = 与"没有错误"那张图的右端**逐像素相同**，不是"边界那一列是不是底色"：
    /// 后者要拿舍入后的列号猜边界，前者没有可猜的东西。
    #[test]
    fn long_error_never_eats_the_language_row() {
        let bad = Shot::at(
            1.5,
            &MenuAnim::Menu,
            1200,
            true,
            "THIS STORE ERROR IS DELIBERATELY ABSURDLY LONG SO IT MUST BE CUT",
        );
        let clean = Shot::at(1.5, &MenuAnim::Menu, 1200, true, "");
        let f = menu::footer();
        // 右端那一块 = 语言行整句（标签 + 该语言自名），+1 px 是 `ceil` 的余量
        let row = menu::MenuItem::Lang.label(Lang::Zh);
        let band = (
            f.x + f.w - clean.w_log(&row) - 1,
            f.y,
            clean.w_log(&row) + 1,
            f.h,
        );
        assert!(bad.has_ink(band), "语言行没画出来");
        assert_eq!(
            bad.pixels(band).collect::<Vec<_>>(),
            clean.pixels(band).collect::<Vec<_>>(),
            "超长错误压进了语言行 ⇒ 预算没给右段让位"
        );
        // 错误确实还在（同一条带的左端）：整带换了像素，但右端那一块没换
        assert_ne!(
            bad.canvas, clean.canvas,
            "错误行一个字都没画 ⇒ 出事没人知道"
        );
    }

    #[test]
    fn pathological_scale_and_canvas_only_clip_never_panic() {
        // 合成器给 4×、或池给了个 1 像素的画布：只能裁剪，不能炸（硬约束 3）
        let big = Shot::at(4.0, &MenuAnim::Menu, 7, true, "E");
        assert!(big.silhouette_ok());
        let mut tiny = vec![0u8; 4];
        let ctx = Ctx {
            balance: 7,
            demo: true,
            unsaved: true,
            error: "E",
            scale: 1.0,
            motion: Motion::Full,
            lang: Lang::Zh,
            // 病理画布只验"裁而不炸"，与页无关 ⇒ 用默认页（分页前那些断言画的就是它）
            page: MenuPage::Gacha,
            unowned_exempt: false,
        };
        paint(&mut tiny, 1, 1, 4, &MenuAnim::Menu, ctx);
        let mut zero: Vec<u8> = vec![];
        paint(&mut zero, 0, 0, 4, &MenuAnim::Menu, ctx);
    }

    /// 目录里**真实**的前 10 件名字，按给定 locale 取（配上给定的档位与新旧序列）。
    ///
    /// 出图必须走 `app.rs` 那条真实路径（`catalog.find(..).name_for(lang)`），不能再喂英文
    /// slug —— 喂 slug 的图看着很干净，恰恰因为真正会顶到边的东西没上屏。§7-R12 翻向后
    /// 每一档 dump 画的都是该档真名，量的是真宽度。
    fn ten_items(rs: [(Rarity, bool); 10], lang: Lang) -> Vec<(String, Rarity, bool)> {
        let catalog = petcore::gacha::Catalog::default_v1().expect("内嵌目录读不出来");
        catalog
            .items
            .iter()
            .zip(rs)
            .map(|(i, (r, n))| (i.name_for(lang.code()).to_string(), r, n))
            .collect()
    }

    #[test]
    fn dump_uses_real_catalog_names_that_need_the_font() {
        // 这条不是出图，而是把"出图用的那份目录数据"钉在 CI 里，两个方向都要钉：
        // ① zh/ja/ko 的名字必须**非 ASCII** —— 目录哪天改回单语英文，出图看着仍然很干净，
        //    只是再也量不到 CJK 的宽度（§7-R12 的老病）；
        // ② en 那一列必须**逐字等于 `name_en`** —— 反方向的病是"四档都退打中文"，它过得了
        //    ①（ja/ko 也在打中文的话照样非 ASCII）却过不了这条（M6 假绿一族：单边判据）。
        let zh = ten_items([(Rarity::N, false); 10], Lang::Zh);
        assert_eq!(zh.len(), 10);
        assert!(
            zh.iter().all(|(n, _, _)| !n.is_ascii()),
            "中文名字列全变 ASCII 了 ⇒ 出图测不到 CJK 宽度：{zh:?}"
        );
        let en = ten_items([(Rarity::N, false); 10], Lang::En);
        let catalog = petcore::gacha::Catalog::default_v1().expect("内嵌目录读不出来");
        for (i, (n, _, _)) in catalog.items.iter().zip(&en) {
            assert_eq!(
                n,
                i.name_en.as_deref().unwrap(),
                "en 档出图名 ≠ name_en（{}）⇒ dump 没按 locale 取名字",
                i.id
            );
        }
    }

    /// 单抽那一份的档位序列（第十件 = SSR）；十连那一份最高 = SR。
    /// 两份都要，是因为"顶到边"的两件事不同：SSR 那份测色带与白闪，SR 那份测五行明细
    /// 加"+N 更多"在四种文字里的截断。名字一律走真实目录（[`ten_items`]），不喂英文 slug。
    const SSR_SEQ: [(Rarity, bool); 10] = [
        (Rarity::N, true),
        (Rarity::N, false),
        (Rarity::N, true),
        (Rarity::N, false),
        (Rarity::N, true),
        (Rarity::N, false),
        (Rarity::N, true),
        (Rarity::R, false),
        (Rarity::R, true),
        (Rarity::SSR, false),
    ];
    const SR_SEQ: [(Rarity, bool); 10] = [
        (Rarity::N, false),
        (Rarity::N, true),
        (Rarity::N, false),
        (Rarity::N, true),
        (Rarity::N, false),
        (Rarity::N, false),
        (Rarity::N, true),
        (Rarity::R, false),
        (Rarity::R, true),
        (Rarity::SR, false),
    ];

    /// 扩散期的 `elapsed`，非 `Burst` 返回 `None`。
    fn burst_elapsed(a: &MenuAnim) -> Option<u32> {
        match a {
            MenuAnim::Burst { elapsed, .. } => Some(*elapsed),
            _ => None,
        }
    }

    /// 走**真实相位机**取出这一档 `motion` 下会真的上屏的那几格：`pull`（点完的第一格）、
    /// `burstA`（扩散中格）、`burstB`（色块最大那格 ⇒ 最容易压到 footer）、
    /// `appear`（结果卡出现那格：`full`+SSR 就是白闪）、`card`（`appear` 之后三格，读得完的样子）。
    ///
    /// 不在测试里手挑 `elapsed`：手挑会在 `--motion off` 上骗人 —— 那一档**根本不进 `Burst`**
    /// （[`menu::after_pull`]），硬画一帧"burst 中间"就等于给一个不存在的动画出图。
    /// 内容相同的相邻格只留一张（`off` 的 `pull` 就是 `appear`）⇒ 少一些逐字节相同的图要过眼。
    fn walk_phases(
        best: Rarity,
        lines: Vec<String>,
        motion: Motion,
    ) -> Vec<(&'static str, MenuAnim)> {
        let ticks = menu::anim_spec(best, motion).burst_ticks;
        let mut out: Vec<(&'static str, MenuAnim)> = Vec::new();
        let mut push = |tag: &'static str, a: MenuAnim| {
            if !out.iter().any(|(_, prev)| *prev == a) {
                out.push((tag, a));
            }
        };
        let mut anim = menu::after_pull(best, lines, motion);
        push("pull", anim.clone());
        if burst_elapsed(&anim).is_some() {
            for (tag, target) in [("burstA", ticks / 2), ("burstB", ticks.saturating_sub(1))] {
                while burst_elapsed(&anim).is_some_and(|e| e < target) {
                    anim = menu::advance(&anim, motion);
                }
                push(tag, anim.clone());
            }
            // 末格再走一格 ⇒ 进 `Reveal{0}`
            anim = menu::advance(&anim, motion);
        }
        push("appear", anim.clone());
        for _ in 0..3 {
            anim = menu::advance(&anim, motion);
        }
        push("card", anim);
        out
    }

    /// `Menu` 相位的像素**与 `motion` 档无关** ⇒ 出图矩阵里菜单只出 `full` 那一组。
    ///
    /// 这条不是顺手加的：`--motion` 承诺的是"关闪烁与动画"，要是它顺手改掉了菜单版式，
    /// 用户一关动画就看见一个**没人签收过**的长相。省掉的那几组图由这条断言顶着。
    #[test]
    fn menu_pixels_ignore_the_motion_tier() {
        for &scale in &[1.0f32, 1.5] {
            for &lang in &Lang::ALL {
                let base =
                    Shot::at_lang(scale, &MenuAnim::Menu, 1200, true, "", Motion::Full, lang);
                for &m in &[Motion::Reduce, Motion::Off] {
                    let other = Shot::at_lang(scale, &MenuAnim::Menu, 1200, true, "", m, lang);
                    assert_eq!(
                        base.canvas, other.canvas,
                        "{lang:?}/{scale}×：菜单相位的像素被 motion 档改掉了"
                    );
                }
            }
        }
    }

    /// 出图矩阵的**采样正确性**：`full`+SSR 必须采到白闪那一格，`reduce`/`off` 必须采不到；
    /// `off` 不得出现 `burst*`。钉的是 [`walk_phases`] 本身 —— 否则"矩阵里少出一张图"和
    /// "这一档本来就没这张图"在文件名上根本分不开，而过眼的人只会以为我没出。
    #[test]
    fn the_phase_walk_samples_the_flash_frame_only_where_it_exists() {
        let lines = menu::report_lines(
            &[6, 3, 0, 1],
            &ten_items(SSR_SEQ, Lang::Zh),
            160,
            Lang::Zh,
            1.5,
        );
        for &motion in &Motion::ALL {
            let phases = walk_phases(Rarity::SSR, lines.clone(), motion);
            let flashed: Vec<&str> = phases
                .iter()
                .filter(|(_, a)| menu::white_flash(a, motion))
                .map(|(t, _)| *t)
                .collect();
            match motion {
                Motion::Full => assert_eq!(
                    flashed,
                    vec!["appear"],
                    "full+SSR 的白闪那一格没被采样到 ⇒ 出图矩阵里没有可过眼的闪烁帧"
                ),
                Motion::Reduce | Motion::Off => assert!(
                    flashed.is_empty(),
                    "{motion:?} 档本该没有白闪，却在 {flashed:?} 上量到了"
                ),
            }
            let bursts = phases
                .iter()
                .filter(|(t, _)| t.starts_with("burst"))
                .count();
            if matches!(motion, Motion::Off) {
                assert_eq!(bursts, 0, "off 档根本不进 Burst，却采出了扩散帧");
            } else {
                assert_eq!(bursts, 2, "{motion:?} 档的扩散期该采到中格与末格两帧");
            }
        }
    }

    /// 目视核对（M2 的教训：数字门禁看不见"少了一块"）—— **出图矩阵**（`UI_REDESIGN_V2` 提交 7）
    /// = 相位 × 4 locale × 3 motion × {1.0×, 1.5×}，逐张过眼。
    /// 分页把**菜单那一格扩成逐页一组**（六页 = 六组，换装/收藏/设置是第四~六组）：页只改菜单相的
    /// 像素 ⇒ 结果卡那些相位不加维度。各页 × 四 locale 是"走路/爬墙/退出/穿上这类新字在 ja/ko
    /// 下装不装得下"唯一能判的地方（`fit` 会截断，而"截断成什么样"必须过眼）。
    ///
    /// ```sh
    /// cd /home/jun/Projects/opet
    /// rm -f /tmp/opet_card_*.ppm /tmp/opet_card_*.png /tmp/sheet_*.png
    /// OPET_CARD_DUMP=1 cargo test -p overlay-common --lib -- card::tests::dump_each_phase --ignored --nocapture
    /// ls /tmp/opet_card_*.ppm | wc -l        # 必须是 256 = (菜单 6 页 + 帽子页豁免 1 张 = 7 × 4 locale + menuerr × 4 + 卡片 96) × 2 档
    /// cd /tmp && for f in opet_card_*.ppm; do magick "$f" -scale 300% "${f%.ppm}.png"; done
    /// # 拼总览：一张 = 一个 motion × scale，行=相位、列=locale
    /// # ⚠️ 相位名单必须跟 MenuPage::ALL 一起涨：漏一页不报错，只是那两张永远不出现在总览里
    /// for sc in s100 s150; do for mo in full reduce off; do
    ///   files=()
    ///   for p in menu menu_action menu_misc menu_dress menu_dress_exempt menu_collection menu_settings menuerr \
    ///            ssr_pull ssr_burstA ssr_burstB ssr_appear ssr_card \
    ///            ten_pull ten_burstA ten_burstB ten_appear ten_card; do
    ///     for lc in zh en ja ko; do
    ///       [ -f "opet_card_${p}_${lc}_${mo}_${sc}.png" ] && files+=("opet_card_${p}_${lc}_${mo}_${sc}.png")
    ///     done
    ///   done
    ///   [ ${#files[@]} -gt 0 ] && montage "${files[@]}" -tile 4x -geometry +6+6 \
    ///     -background black -fill white -label '%f' "sheet_${mo}_${sc}.png"
    /// done; done
    /// ```
    ///
    /// 三条设计决定，都是上一版出图欠的：
    /// ① **相位不是手挑的 tick，而是走真实相位机**（见 [`walk_phases`]）⇒ `--motion off` 那几张
    ///    是"根本没进 burst"的真相，不是我在测试里替它编的一帧。
    /// ② **文件名三段都带上**（`<相位>_<locale>_<motion>_<scale>`）：过眼要回答的是"ja 在 reduce
    ///    下还分不分得出档位"这种三维问题，名字里缺一维就得重新出图。
    /// ③ **写原生物理像素，不在 Rust 里放大**。上一版固定 3× 放大，于是 1.0× 那一档量的其实是
    ///    "把 1.0× 的像素放大三倍"，看着比真机 1.5× 屏还清楚 ⇒ 过眼的对象和被测的对象不是同一张图。
    ///    放大交给出图之后的 `magick -scale`：它只影响**看**，不影响**测**。
    #[test]
    #[ignore = "要 OPET_CARD_DUMP=1，且图必须人看"]
    fn dump_each_phase_for_eyeball() {
        if std::env::var("OPET_CARD_DUMP").is_err() {
            return;
        }
        /// 一张出图的全部输入：`Shot` 的参数 + 文件名里的相位标签。
        /// 收成一个结构而不是八个位置参数，是因为矩阵有上百个调用点，而 `err`/`dry`/`page`
        /// 这种尾部值在位置参数里最容易串位（串了也不会红，只会出一张看着很干净的错图）。
        struct Frame<'a> {
            phase: &'a str,
            lang: Lang,
            motion: Motion,
            scale: f32,
            anim: &'a MenuAnim,
            balance: i64,
            dry: bool,
            err: &'a str,
            /// 画哪一页。**只有菜单相位读它**（burst/reveal 画的是结果卡，`ctx.page`
            /// 不参与那些像素）⇒ 卡片相位一律填 `MenuPage::Gacha`，别在文件名里造假维度。
            page: MenuPage,
            /// 开发态豁免态（帽子页标题带那个 `*` 并染警示色）。**只有帽子页读它**，理由同
            /// `page`：其余五页 `unowned_exempt` 不改一个像素 ⇒ 别为一个不存在的维度多出一组图。
            mark: bool,
        }
        let mut written = 0usize;
        let mut dump = |f: &Frame| {
            let s = Shot::on_page(
                f.anim,
                Ctx {
                    balance: f.balance,
                    demo: f.dry,
                    unsaved: f.dry,
                    error: f.err,
                    scale: f.scale,
                    motion: f.motion,
                    lang: f.lang,
                    page: f.page,
                    unowned_exempt: f.mark,
                },
            );
            let mut bytes = format!("P6\n{} {}\n255\n", s.bw, s.bh).into_bytes();
            bytes.reserve((s.bw * s.bh * 3) as usize);
            for px in s.canvas.chunks_exact(4) {
                // BGRA → RGB（卡片全不透明，不需要预乘还原）
                bytes.extend_from_slice(&[px[2], px[1], px[0]]);
            }
            let sc = (f.scale * 100.0).round() as i32;
            let path = format!(
                "/tmp/opet_card_{}_{}_{}_s{sc}.ppm",
                f.phase,
                f.lang.code(),
                f.motion.code()
            );
            std::fs::write(&path, bytes).unwrap();
            written += 1;
        };
        for &scale in &[1.0f32, 1.5] {
            for &lang in &Lang::ALL {
                // 菜单两格：`motion` 改不了它的像素（`menu_pixels_ignore_the_motion_tier`），
                // 所以每个 (locale, scale) 只出一组，而不是三组一模一样的图。
                //
                // **分页把这一组变成六组**：每页的三行是不同的字，标题条印的也是不同的字，
                // 而"这行字在 ja/ko 下装不装得下"只有过眼才判得出来（`l10n` 的 `fit` 会截断，
                // 截不断是另一回事）。页名因此进 `phase` 而不是新开文件名字段 ⇒ 蒙太奇命令不变。
                for page in MenuPage::ALL {
                    let tag = match page {
                        MenuPage::Gacha => "menu",
                        MenuPage::Action => "menu_action",
                        MenuPage::Misc => "menu_misc",
                        MenuPage::Dress => "menu_dress",
                        MenuPage::Collection => "menu_collection",
                        MenuPage::Settings => "menu_settings",
                    };
                    dump(&Frame {
                        phase: tag,
                        lang,
                        motion: Motion::Full,
                        scale,
                        anim: &MenuAnim::Menu,
                        balance: 1200,
                        dry: true,
                        err: "",
                        page,
                        mark: false,
                    });
                    if page == MenuPage::Dress {
                        // **豁免态单独一张**：那个 `*` 与它的警示色是新加的，而"帽子页标题看着
                        // 像坏了"与"帽子页标题正常"只有过眼才分得出来（像素门禁只报"这里变了"）。
                        // 挂在同一个 `page` 循环里而不是另开一段矩阵 ⇒ 四 locale × 两 scale 自动跟上。
                        // ⚠️ `dry: false` 是**必须的**，不是随手：豁免态只在给了 `--db` 时才可能点亮
                        // （[`App::dress_exempt`] 里那个 `!dry_run`；㉜ 起 `App::dry_run` = `demo || 免费档锁`
                        // ⇒ 锁盘那一档同样不点亮，而它的 footer 有「不保存」标 = 两枚标各有自己的事实），
                        // 所以"带 `*` 又带「演示」标"
                        // 是屏上永远不会出现的组合 ⇒ 出那样一张图就是过眼对象和被测对象不是同一张图
                        // （本函数头③那条老账的另一种形状）。代价：这张与上面那张差两个维度，
                        // 它回答的是"星号看不看得见"，不是"改了什么"。
                        dump(&Frame {
                            phase: &format!("{tag}_exempt"),
                            lang,
                            motion: Motion::Full,
                            scale,
                            anim: &MenuAnim::Menu,
                            balance: 1200,
                            dry: false,
                            err: "",
                            page,
                            mark: true,
                        });
                    }
                }
                dump(&Frame {
                    phase: "menuerr",
                    lang,
                    motion: Motion::Full,
                    scale,
                    anim: &MenuAnim::Menu,
                    balance: 0,
                    dry: false,
                    err: "DB LOCKED BY ANOTHER OPEN",
                    page: MenuPage::Gacha,
                    mark: false,
                });
                for &motion in &Motion::ALL {
                    // 十连（best=SR）与单抽（best=SSR）各一份，名字走**真实目录**（`ten_items`）：
                    // 喂英文 slug 的图看着很干净，恰恰因为真正会顶到边的东西没上屏。
                    for (key, best, counts, gained, items) in [
                        ("ssr", Rarity::SSR, [6u32, 3, 0, 1], 160, SSR_SEQ),
                        ("ten", Rarity::SR, [7, 2, 1, 0], 42, SR_SEQ),
                    ] {
                        let lines = menu::report_lines(
                            &counts,
                            &ten_items(items, lang),
                            gained,
                            lang,
                            scale,
                        );
                        for (tag, anim) in walk_phases(best, lines, motion) {
                            dump(&Frame {
                                phase: &format!("{key}_{tag}"),
                                lang,
                                motion,
                                scale,
                                anim: &anim,
                                balance: 140,
                                dry: true,
                                err: "",
                                // 结果卡不读页 ⇒ 固定默认页，别在文件名里造一个假维度。
                                page: MenuPage::Gacha,
                                mark: false,
                            });
                        }
                    }
                }
            }
        }
        println!("出图 {written} 张：/tmp/opet_card_<相位>_<locale>_<motion>_s<scale>.ppm");
        println!("转 PNG 与拼总览的命令见本用例的文档注释");
    }
}

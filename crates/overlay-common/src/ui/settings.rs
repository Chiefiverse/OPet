//! 界面**生效值**：`Motion` / `Lang` 的档位语义、来源标签、**优先级链本体**、报错拼法。
//!
//! 2026-11-22 随绘制层上提到这里（M5 第二批拍板③），当时只上提**值类型与预检**，链留在各家。
//! 2026-11-24（M7，用户拍板「上提 overlay-common」）把**链本体**也提上来，覆盖当年那句
//! "解析链留在各家客户端"：那句成立的前提是"链要读 `petstore::config`，而 `Lang` 还在
//! wayland 里" —— 两个前提现在都没了（`l10n::Lang` 就在隔壁模块，链读的只是四个字符串）。
//! **但链的输入换成了本模块自己的 [`FileUi`]**，因为"共用层不链 `petstore`"是 `Cargo.toml`
//! 与 `no_platform_deps.rs` 守着的那条立身之本：为了少写一行字段搬运而把 SQLite 拖进绘制层，
//! 是把一条真规则换成一句便利。
//!
//! 于是各家的 `settings.rs` 只剩**装载面**那一层（读配置文件、取进程环境变量、把两者喂给
//! [`Settings::resolve`]），加上"写回文件后码位还要能从同一条链认回来"那格**接缝测**。
//! 两家的接缝测各自是必要的（配置根在 unix 是 `$XDG_DATA_HOME`、在 Windows 是
//! `%LOCALAPPDATA%`），而**链的分叉从此在结构上不可能**。
//!
//! ## 出错的两条路，形状不一样（§7-R14）
//!
//! · **命令行给错** ⇒ 返回 `Err`（`cli.rs` 据此退出）。这是历史 P2 的规矩："我显式说了 en，
//!   你给了我 zh"必须是错误，不能"降级 + 一行提示"糊过去。
//! · **文件/环境变量给错** ⇒ 出一条 `notices`（点名键名与看见的值），然后按链条往下走。
//!   这里不能退出：一条坏文件不该让宠物起不来，但**必须出声**，否则"配置支持多语言"就是
//!   一个只在 grep 里存在的功能。
//!
//! ⚠️ 本模块**不碰键盘导航**：菜单与面板两块面都不抢键盘焦点（Wayland 是
//! `keyboard_interactivity=None`、本平台是 `WS_EX_NOACTIVATE`，D14），所以生效语言只有
//! "改文件/加参数 + 重启"和"点面板上的语言/动画行"两条路。

use crate::l10n::Lang;

/// 配置文件那一层递给链的**两个字符串**。
///
/// 为什么不是一个 `&petstore::config::UiKeys`：见模块头那条立身之本。为什么不是两个裸参数：
/// `resolve` 一共吃五个 `Option<&str>`，`file_lang` 与 `file_motion` 挨着放 ⇒ 搬运时手一抖
/// 就是"文件里 lang 生效到 motion 上"，而那种串档在链的测例里恰好长得像通过。具名字段让
/// 串档变成编译不过。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct FileUi<'a> {
    pub lang: Option<&'a str>,
    pub motion: Option<&'a str>,
}

/// `[audio]` 那一层递给链的字符串（与 `FileUi` 同族理由：串字段是编译过的错，串参数是运行时错）。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct FileAudio<'a> {
    pub volume: Option<&'a str>,
    pub muted: Option<&'a str>,
}

/// 一次启动算出来的生效值集合，**连同它们各自的来源**。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub lang: Lang,
    pub lang_from: ValueSource,
    pub motion: Motion,
    pub motion_from: ValueSource,
    pub volume: u8,
    pub volume_from: ValueSource,
    /// 静音开关**覆盖前**的那个音量数（链条算出 `volume` 的那一步顺手留下）。
    /// 存在理由 = 屏上「取消静音」要有东西可还原：`volume` 在静音时恒 0，直接从它反推会把
    /// 文件里的 `volume = "30"` 还原成 0。`muted == false` 时它恒等于 `volume`。
    pub volume_base: u8,
    /// `[audio] muted` / `--volume off|0` 的静音布尔。屏上「静音/取消静音」行读的就是它。
    /// ⚠️ 它是 `volume` 的**上游**而不是并列事实：muted=true 时 `volume` 恒 0，两者不是各说各话
    /// （"muted=true 等价 volume=0"那条既有判据，见 resolve_volume）。
    pub muted: bool,
    /// 文件/环境变量里的值认不出来时的说明（**调用方必须打印**；见模块头的两条路）。
    pub notices: Vec<String>,
}

impl Settings {
    /// 链条本体。**纯函数**：配置文件与环境变量都由调用方取好传进来（各家的
    /// `from_process` 是唯一读进程环境的地方），这样四条分支都能在并行测试里逐条打到，
    /// 而不用改进程环境（edition 2024 里那是 `unsafe`）。
    pub fn resolve(
        cli_lang: Option<&str>,
        cli_motion: Option<&str>,
        cli_volume: Option<&str>,
        file: FileUi<'_>,
        file_audio: FileAudio<'_>,
        env_lang: Option<&str>,
    ) -> Result<Self, String> {
        let mut notices: Vec<String> = Vec::new();

        // 先算 motion（它自己有"CLI 给错 = 错误"这条），再算 lang —— 两层的坏值都只可能出
        // 现在文件/环境变量那两档，notice 顺序因此固定，测试能数得清。
        let (motion, motion_from) = resolve_motion(cli_motion, file.motion, &mut notices)?;

        // ── lang：CLI → 文件 → 环境变量 → 默认
        let mut lang = Lang::DEFAULT;
        let mut lang_from = ValueSource::Default;

        if let Some(v) = cli_lang {
            // 显式给错 = 错误，不是降级（见模块头）。
            match Lang::parse(v) {
                Some(l) => (lang, lang_from) = (l, ValueSource::Cli),
                None => return Err(unknown_lang(v)),
            }
        } else {
            // **逐级往下**：文件里是坏值 ⇒ 出声后继续试环境变量，最后才默认。停在坏值上直接
            // 用默认，会把"桌面语言本来是日文"这个仍然可用的信号扔掉。
            let chain = [
                (
                    file.lang,
                    ValueSource::ConfigFile,
                    "config.toml 的 [ui] lang",
                ),
                (env_lang, ValueSource::EnvVar, "环境变量 LC_ALL/LANG"),
            ];
            for (raw, from, name) in chain {
                let Some(v) = raw else { continue };
                match Lang::parse(v) {
                    Some(l) => {
                        lang = l;
                        lang_from = from;
                        break;
                    }
                    // `LC_ALL=C` 是真会出现的（VM、CI、别的发行版），静默落 en 就永远没人知道
                    None => notices.push(format!(
                        "{name} = {v:?} 认不出来（只支持 {}）⇒ 跳过这一级",
                        lang_codes()
                    )),
                }
            }
        }

        let (volume, volume_from, muted, volume_base) =
            resolve_volume(cli_volume, file_audio, &mut notices)?;

        Ok(Self {
            lang,
            lang_from,
            motion,
            motion_from,
            volume,
            volume_from,
            volume_base,
            muted,
            notices,
        })
    }

    /// 一行生效值摘要（启动时打印；验收 §6-4 读的就是这一行）。
    pub fn summary(&self) -> String {
        let mut line = format!(
            "ui: lang = {}（{}，自名 {}）｜ motion = {}（{}）｜ volume = {}%（{}）",
            self.lang.code(),
            self.lang_from.as_str(),
            self.lang.self_name(),
            self.motion.code(),
            self.motion_from.as_str(),
            self.volume,
            self.volume_from.as_str(),
        );
        // 静音是音量之上的独立开关，只在开着时点名（默认不吵，同 lang 自名那一档的克制）。
        if self.muted {
            line.push_str("｜ 静音 = on");
        }
        line
    }

    /// 把生效值与所有出声条目打到 stderr。顺序刻意是"**先摘要后抱怨**"：真机排查时第一行
    /// 就要看到生效值，而坏值说明是次要证据。
    pub fn announce(&self) {
        eprintln!("{}", self.summary());
        for n in &self.notices {
            eprintln!("ui: {n}");
        }
    }
}

/// `motion` 只有 CLI → 文件 → 默认三档（**没有环境变量这一级**：`LC_*` 里没有任何字段
/// 表达"动画强度"，硬编一个 `OPET_MOTION` 就是承诺一个没人约定的接口）。
fn resolve_motion(
    cli: Option<&str>,
    file: Option<&str>,
    notices: &mut Vec<String>,
) -> Result<(Motion, ValueSource), String> {
    if let Some(v) = cli {
        return match Motion::parse(v) {
            Some(m) => Ok((m, ValueSource::Cli)),
            None => Err(unknown_motion(v)),
        };
    }
    if let Some(v) = file {
        return match Motion::parse(v) {
            Some(m) => Ok((m, ValueSource::ConfigFile)),
            None => {
                notices.push(format!(
                    "config.toml 里 [ui] motion = {v:?} 认不出来（只支持 {}）⇒ 用默认 {}",
                    motion_codes(),
                    Motion::DEFAULT.code()
                ));
                Ok((Motion::DEFAULT, ValueSource::Default))
            }
        };
    }
    Ok((Motion::DEFAULT, ValueSource::Default))
}

pub const VOLUME_DEFAULT: u8 = 80;

/// `volume` = CLI → 文件 → 默认三档（同 `motion` 无环境变量级）。
/// 接受 `0..=100` 纯数字或 `off`（= 0）。
///
/// 返回 `(生效 volume, volume 的来源, muted, 覆盖前的音量数)`。**mute 是上游**：`muted = "true"`（文件）或
/// `--volume off|0`（CLI）都会把 `volume` 归零，于是"muted=true 等价 volume=0"这条既有判据
/// 天然成立（屏上静音行与出声判定共用这一个出口，不是两处各写各的）。
/// ⚠️ 文件里同时有 `volume = "30"` 与 `muted = "true"` 时**以静音为准**（volume=0）：
/// "音量不做，静音做"这一格里，用户能勾的就是那个开关，音量数只是被它覆盖。
/// 第四项是那个**被覆盖的数**本身——「取消静音」还原它，不还原 `volume`（那时它已是 0）。
fn resolve_volume(
    cli: Option<&str>,
    file_audio: FileAudio<'_>,
    notices: &mut Vec<String>,
) -> Result<(u8, ValueSource, bool, u8), String> {
    if let Some(v) = cli {
        return match parse_volume(v) {
            Some(n) => Ok((n, ValueSource::Cli, n == 0, n)),
            None => Err(unknown_volume(v)),
        };
    }
    // 先算音量数的档位（坏值仍走 notice 那条，与原行为一致），再让 muted 决定生效率。
    let (base, from) = match file_audio.volume {
        Some(raw) => match parse_volume(raw) {
            Some(n) => (n, ValueSource::ConfigFile),
            None => {
                notices.push(format!(
                    "config.toml 里 [audio] volume = {raw:?} 认不出来（只支持 0–100 或 off）⇒ 用默认 {VOLUME_DEFAULT}"
                ));
                (VOLUME_DEFAULT, ValueSource::Default)
            }
        },
        None => (VOLUME_DEFAULT, ValueSource::Default),
    };
    let muted = file_audio.muted == Some("true");
    if muted {
        Ok((0, ValueSource::ConfigFile, true, base))
    } else {
        Ok((base, from, false, base))
    }
}

fn parse_volume(raw: &str) -> Option<u8> {
    let v = raw.trim();
    if v.eq_ignore_ascii_case("off") {
        return Some(0);
    }
    v.parse::<u8>().ok().filter(|n| *n <= 100)
}

pub fn unknown_volume(v: &str) -> String {
    format!("--volume 的值 {v:?} 认不出来（只支持 0–100 整数或 off）")
}

/// 生效值是从哪一层来的。**必须随值一起打印**：否则用户无法区分"我配的生效了"和
/// "恰好默认值和我配的一样"（验收 §6-4 那条优先级链就是靠这一列判的）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueSource {
    Cli,
    ConfigFile,
    EnvVar,
    Default,
    /// 语言/动画行当场点出来的（`lang` 与 `motion` **两档都有**这一入口，都在面板上）。
    ///
    /// 留着这一档是为了让退出摘要不说谎：启动时读到的那一档在点过行之后就不是生效来源了，
    /// 把 `lang_from` 停在 `ConfigFile` 等于告诉排查的人"文件里原本写着 en"。
    ///
    /// ⚠️ **这一档现在也写回文件**（拍板④），但 `as_str` 里**不写"已持久化"**：写回可能失败
    /// （文件不是合法 TOML、目录不可写、reader 读不回那个形状），而这一列在退出摘要里是
    /// **无条件打印**的，一句"已持久化"在失败那次就是假话。落没落地由两处单独说：stderr 的
    /// `ui: lang = "…" 已写回 <路径>` 与面板/菜单那条错误行（客户端的 `App::persist_ui_key`）。
    MenuClick,
    /// §3.12 `lang.set` 经控制套接字改的那一次。与 [`Self::MenuClick`] 同一形状的理由：
    /// 退出摘要的来源列必须说实话，把 socket 改的记成"菜单/面板当场切换"就是把被控实例
    /// 的一轮读成有人摸过它 —— 而"这轮到底谁动的"正是并发对照轮要排除的事。
    Ipc,
}

impl ValueSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "命令行参数",
            Self::ConfigFile => "config.toml",
            Self::EnvVar => "环境变量",
            Self::Default => "默认值",
            Self::MenuClick => "菜单/面板当场切换",
            Self::Ipc => "控制套接字(opet ctl)",
        }
    }
}

/// 动画强度档（`--motion` / `[ui] motion`）。设计书 §3.9 那条"动画强度可关 / 闪烁可关"，
/// 判据②点名要求它先于音效落地。
///
/// 分档语义定死在这里（三档各改什么、不改什么），渲染侧 [`crate::menu::anim_spec`] 是它
/// 唯一的执行者 —— 免得两处各发明一套口径。像素效果由 `card::Ctx.motion` 落地，
/// 测试 `motion_tiers_only_touch_burst_and_flash` / `motion_tiers_remove_the_white_flash_pixels`
/// 分别钉"参数表"和"真的少画了那一帧"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// 现状：burst 4/8/16/24 tick，SSR 白闪 2 tick
    Full,
    /// burst 缩到 `max(1, n/4)`，**白闪为 0**；dwell 不变（静态、基本不费电）
    Reduce,
    /// **跳过 burst**：抽取直接进 Reveal（提交数只减不增）
    Off,
}

impl Motion {
    pub const ALL: [Self; 3] = [Self::Full, Self::Reduce, Self::Off];
    /// 没给参数、文件里没写、写错了 ⇒ 这一档。`Full` = 用户已经签收过的那个观感。
    pub const DEFAULT: Self = Self::Full;

    pub const fn code(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Reduce => "reduce",
            Self::Off => "off",
        }
    }

    /// 只认三档，其余 `None`。与 `Lang::parse` 同一条规矩：大小写与前后空白无所谓，
    /// **但不接受缩写**（`o` 是 `off` 还是 `opet` 的什么，猜一次就可能错一辈子）。
    pub fn parse(raw: &str) -> Option<Self> {
        let v = raw.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|m| m.code() == v)
    }

    /// 设置页那一行的循环顺序：full → reduce → off → full。与 [`Self::ALL`] 同序 ⇒
    /// "屏幕上试的顺序"与"`--motion` 给的顺序"不会分家。
    pub const fn next(self) -> Self {
        match self {
            Self::Full => Self::Reduce,
            Self::Reduce => Self::Off,
            Self::Off => Self::Full,
        }
    }
}

/// 报错/出声时把支持的语言列出来。**由 `Lang::ALL` 生成**，不在字符串里手抄一遍
/// （手抄的那一份会在加第五种语言时变成谎话）。
pub fn lang_codes() -> String {
    Lang::ALL
        .iter()
        .map(|l| l.code())
        .collect::<Vec<_>>()
        .join("/")
}

/// 同一条手法用在 motion 上。
pub fn motion_codes() -> String {
    Motion::ALL
        .iter()
        .map(|m| m.code())
        .collect::<Vec<_>>()
        .join("/")
}

/// 两句"认不出来"的报错**只在这里拼**：CLI 预检（[`validate_cli`]）与各家的链条本体
/// （`Settings::resolve`）用的是同两个函数，所以"参数阶段说的支持范围"和"运行阶段说的"
/// 不可能漂移 —— 手抄两遍的话，加第五种语言时必然有一份变成谎话。
pub fn unknown_lang(v: &str) -> String {
    format!("--lang 的值 {v:?} 认不出来（只支持 {}）", lang_codes())
}

pub fn unknown_motion(v: &str) -> String {
    format!("--motion 的值 {v:?} 认不出来（只支持 {}）", motion_codes())
}

/// `--lang` / `--motion` / `--volume` 的**预检**，给各家 `cli` 的参数解析用：参数写错要在解析阶段
/// 就退出，而不是等客户端连上显示服务、建好 surface 之后。
/// 合法与否只问 [`Lang::parse`] / [`Motion::parse`] / [`parse_volume`] 这一处，不在 CLI 再抄一张支持表。
pub fn validate_cli(
    lang: Option<&str>,
    motion: Option<&str>,
    volume: Option<&str>,
) -> Result<(), String> {
    if let Some(v) = lang {
        if Lang::parse(v).is_none() {
            return Err(unknown_lang(v));
        }
    }
    if let Some(v) = motion {
        if Motion::parse(v).is_none() {
            return Err(unknown_motion(v));
        }
    }
    if let Some(v) = volume {
        if parse_volume(v).is_none() {
            return Err(unknown_volume(v));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file<'a>(lang: Option<&'a str>, motion: Option<&'a str>) -> FileUi<'a> {
        FileUi { lang, motion }
    }

    fn no_audio() -> FileAudio<'static> {
        FileAudio {
            volume: None,
            muted: None,
        }
    }

    /// 优先级链逐层各测一次。**每一层都要同时给出"值"和"来源"**，只比值的话第 1 层和第 4 层
    /// 都落在 `zh` 上，测试会绿得什么都没验。
    #[test]
    fn cli_beats_file_beats_env_beats_default() {
        let f = file(Some("en"), None);

        let s = Settings::resolve(Some("ja"), None, None, f, no_audio(), Some("ko_KR")).unwrap();
        assert_eq!((s.lang, s.lang_from), (Lang::Ja, ValueSource::Cli));

        let s = Settings::resolve(None, None, None, f, no_audio(), Some("ko_KR")).unwrap();
        assert_eq!((s.lang, s.lang_from), (Lang::En, ValueSource::ConfigFile));

        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            no_audio(),
            Some("ja_JP.UTF-8"),
        )
        .unwrap();
        assert_eq!((s.lang, s.lang_from), (Lang::Ja, ValueSource::EnvVar));

        let s = Settings::resolve(None, None, None, file(None, None), no_audio(), None).unwrap();
        assert_eq!(
            (s.lang, s.lang_from),
            (Lang::DEFAULT, ValueSource::Default),
            "什么都没给才落默认"
        );
        assert!(s.notices.is_empty(), "{:?}", s.notices);
    }

    /// 文件里的坏值：**出声 + 按链条往下**，不是退出、也不是静默当默认。
    #[test]
    fn unrecognized_file_value_is_announced_then_falls_through() {
        let s = Settings::resolve(
            None,
            None,
            None,
            file(Some("fr"), None),
            no_audio(),
            Some("ko"),
        )
        .unwrap();
        assert_eq!(
            (s.lang, s.lang_from),
            (Lang::Ko, ValueSource::EnvVar),
            "文件坏了要落到下一级，而不是跳到默认"
        );
        assert_eq!(s.notices.len(), 1, "{:?}", s.notices);
        assert!(
            s.notices[0].contains("fr"),
            "要点名看见的值：{}",
            s.notices[0]
        );
        assert!(
            s.notices[0].contains("lang"),
            "要点名键名：{}",
            s.notices[0]
        );
    }

    /// `LC_ALL=C` / `POSIX` 在 VM、CI、别的发行版上都会遇到：落默认可以，**静默不行**。
    #[test]
    fn an_unrecognized_env_tag_is_announced_not_swallowed() {
        for tag in ["C", "POSIX", "fr_FR.UTF-8", "zh_TW"] {
            let s = Settings::resolve(None, None, None, file(None, None), no_audio(), Some(tag))
                .unwrap();
            // `zh_TW` 落简体是**明写的限制**（本轮只有简体），但认得出来所以不算坏值
            if tag == "zh_TW" {
                assert_eq!(s.lang, Lang::Zh, "{tag} 应当认得");
                assert!(s.notices.is_empty(), "{:?}", s.notices);
                continue;
            }
            assert_eq!(s.lang, Lang::DEFAULT, "{tag} 该落默认");
            assert_eq!(s.lang_from, ValueSource::Default);
            assert_eq!(s.notices.len(), 1, "{tag} 静默退回默认 = 假功能：{s:?}");
            assert!(
                s.notices[0].contains(tag),
                "要打印看见了什么：{}",
                s.notices[0]
            );
        }
    }

    /// 命令行给错必须是 `Err`（沿用历史 P2 的规矩：显式说错了就别猜）。
    #[test]
    fn bad_cli_values_are_errors_not_fallbacks() {
        let e = Settings::resolve(Some("fr"), None, None, file(None, None), no_audio(), None)
            .unwrap_err();
        assert!(
            e.contains("--lang") && e.contains("fr") && e.contains("zh/en/ja/ko"),
            "{e}"
        );

        let e = Settings::resolve(None, Some("nope"), None, file(None, None), no_audio(), None)
            .unwrap_err();
        assert!(
            e.contains("--motion") && e.contains("nope") && e.contains("full/reduce/off"),
            "{e}"
        );

        // 而文件里同样的坏值**不**是错误（不能让一条坏文件拦住宠物启动）
        let s = Settings::resolve(None, None, None, file(None, Some("nope")), no_audio(), None)
            .unwrap();
        assert_eq!(
            (s.motion, s.motion_from),
            (Motion::DEFAULT, ValueSource::Default)
        );
        assert_eq!(s.notices.len(), 1, "{:?}", s.notices);
    }

    #[test]
    fn motion_chain_has_no_env_level() {
        let s = Settings::resolve(
            None,
            Some("off"),
            None,
            file(Some("en"), Some("reduce")),
            no_audio(),
            Some("fr"),
        )
        .unwrap();
        assert_eq!((s.motion, s.motion_from), (Motion::Off, ValueSource::Cli));
        assert_eq!((s.lang, s.lang_from), (Lang::En, ValueSource::ConfigFile));
        // CLI 给全 ⇒ 文件里的 fr 根本不会被读，不该有 notice
        assert!(s.notices.is_empty(), "{:?}", s.notices);

        // 环境变量不参与 motion：`LANG` 是语言标签，不是动画档
        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            no_audio(),
            Some("ja_JP.UTF-8"),
        )
        .unwrap();
        assert_eq!(
            (s.motion, s.motion_from),
            (Motion::Full, ValueSource::Default)
        );

        for code in ["full", "reduce", "off", "FULL", " Off "] {
            assert!(Motion::parse(code).is_some(), "{code} 该认得");
        }
        for code in ["", " ", "o", "Off2", "high"] {
            assert_eq!(Motion::parse(code), None, "{code:?} 不该被猜成任何一档");
        }
    }

    /// 摘要行是**验收时人要读的**（§6-4），所以它的格式也要有测试钉住 —— 不然下一次改
    /// `summary` 会把"来源"这一列悄悄删掉，用户就分不清生效值是从哪层来的了。
    #[test]
    fn summary_names_both_values_and_their_sources() {
        let s = Settings::resolve(
            Some("en"),
            Some("reduce"),
            None,
            file(None, None),
            no_audio(),
            None,
        )
        .unwrap();
        let line = s.summary();
        for needle in ["lang = en", "命令行参数", "motion = reduce", "English"] {
            assert!(line.contains(needle), "摘要缺 {needle}：{line}");
        }
        // 配置文件来源要说得出是 config.toml（用户判优先级链就看这一列）
        let s = Settings::resolve(
            None,
            None,
            None,
            file(Some("ko"), Some("off")),
            no_audio(),
            None,
        )
        .unwrap();
        let line = s.summary();
        assert!(
            line.contains("config.toml") && line.contains("한국어"),
            "{line}"
        );
        // 点行那一档说的只是"这一路的来源"，**不替文件担保**（写回可能失败，见各家
        // `App::persist_ui_key`）
        let mut s =
            Settings::resolve(None, None, None, file(Some("ko"), None), no_audio(), None).unwrap();
        s.lang_from = ValueSource::MenuClick;
        assert!(
            !s.summary().contains("不持久") && s.summary().contains("当场切换"),
            "{}",
            s.summary()
        );
    }

    /// PAID-EDITION §3.5-d：音量走同一条优先级链。
    #[test]
    fn volume_resolves_through_the_same_ladder_as_motion() {
        // CLI 最高
        let s = Settings::resolve(
            None,
            None,
            Some("50"),
            file(None, None),
            FileAudio {
                volume: Some("80"),
                muted: None,
            },
            None,
        )
        .unwrap();
        assert_eq!((s.volume, s.volume_from), (50, ValueSource::Cli));

        // 文件层
        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            FileAudio {
                volume: Some("30"),
                muted: None,
            },
            None,
        )
        .unwrap();
        assert_eq!((s.volume, s.volume_from), (30, ValueSource::ConfigFile));

        // muted=true 等价 volume=0
        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            FileAudio {
                volume: None,
                muted: Some("true"),
            },
            None,
        )
        .unwrap();
        assert_eq!((s.volume, s.volume_from), (0, ValueSource::ConfigFile));

        // 缺省 = 80
        let s = Settings::resolve(None, None, None, file(None, None), no_audio(), None).unwrap();
        assert_eq!((s.volume, s.volume_from), (80, ValueSource::Default));
    }

    #[test]
    fn volume_out_of_range_is_a_hard_error_from_cli_and_a_notice_from_file() {
        let e = Settings::resolve(None, None, Some("200"), file(None, None), no_audio(), None)
            .unwrap_err();
        assert!(e.contains("--volume") && e.contains("200"), "{e}");

        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            FileAudio {
                volume: Some("abc"),
                muted: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(s.volume, VOLUME_DEFAULT);
        assert_eq!(s.volume_from, ValueSource::Default);
        assert!(
            s.notices.iter().any(|n| n.contains("abc")),
            "{:?}",
            s.notices
        );
    }

    /// 屏上「静音/取消静音」行读的是这个 `muted` 布尔，不是"volume 恰好 0"。
    /// 钉四条：文件 muted 键、CLI off/0、两者皆无 = false、以及"volume 数字 + muted=true 时静音赢"。
    #[test]
    fn the_muted_flag_is_its_own_ladder_and_wins_over_the_volume_number() {
        // 缺省未静音
        let s = Settings::resolve(None, None, None, file(None, None), no_audio(), None).unwrap();
        assert!(!s.muted);
        assert_eq!(s.volume, VOLUME_DEFAULT);

        // 文件 muted = "true" ⇒ 静音，且 volume 归 0
        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            FileAudio {
                volume: None,
                muted: Some("true"),
            },
            None,
        )
        .unwrap();
        assert!(
            s.muted,
            "muted=true 必须把这个布尔立起来，行标签才读得出\"取消静音\""
        );
        assert_eq!(s.volume, 0);

        // ★ 静音赢：文件同时有 volume="30" 与 muted="true" ⇒ 生效是 0（不是 30）
        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            FileAudio {
                volume: Some("30"),
                muted: Some("true"),
            },
            None,
        )
        .unwrap();
        assert!(s.muted);
        assert_eq!(
            s.volume, 0,
            "音量数存在时静音开关仍覆盖它 ⇒ 用户勾的就是那个开关"
        );
        assert_eq!(
            s.volume_base, 30,
            "「取消静音」还原的是被覆盖的那个数，不是已经归零的生效值"
        );

        // CLI off / 0 ⇒ 静音（命令行档，与文件档同一出口）
        let s =
            Settings::resolve(None, None, Some("off"), file(None, None), no_audio(), None).unwrap();
        assert!(s.muted);
        assert_eq!((s.volume, s.volume_from), (0, ValueSource::Cli));

        // muted = "false" ⇒ 未静音（显式解静音读回 false，不是"缺省"）
        let s = Settings::resolve(
            None,
            None,
            None,
            file(None, None),
            FileAudio {
                volume: Some("50"),
                muted: Some("false"),
            },
            None,
        )
        .unwrap();
        assert!(!s.muted);
        assert_eq!(s.volume, 50);
    }
}

# itch/ — itch.io 商店页素材（批2）

D2：海外渠道首发 itch.io → Steam → MoR。本目录归商店页文案、截图清单、
价格档位与 EULA 挂载方式；D17 已拍板付费形态 = **买断制完整版解锁**
（初始 5 本体/10 配件，上限 10/20/10 舞蹈+音乐；免费版能抽不落盘、写在说明上）。

批2 的用户依赖卡点（判据 = DESIGN.md §9 D17 行 + PAID-EDITION v1.3）：
- 分包点名表（哪 3 本体/6 配件免费、哪 5/10 首发收费、道具 9 件拆法）；
- EULA 文本；
- itch / MoR 账号本身。

此 README 是占位：目录先进仓库、内容随批2 落。

## Free-edition limits / 免费档边界

Store-page wording for the free edition. Written to be **copied verbatim into the
itch.io description box** — the sentences below are the ones the product actually
enforces, so nothing here needs a disclaimer.

**English (primary):**

> **The free edition remembers nothing unless you tell it to.** Gacha pulls work,
> but their results are **not written to disk** — the card shows `UNSAVED` in its
> footer. Nothing is lost, because nothing was saved: restart and you are back
> where you started.
>
> Keeping a collection is part of the full edition. There is no timer, no
> "attempt limit" and no nag screen on the free pulls — the line is what
> persists, not how often you may roll.
>
> The free edition ships 3 bodies and 6 accessories, with no dance or music.
> The paid edition is a one-time purchase that unlocks the rest; it is not a
> subscription, and no randomness in it is sold (see *Odds are public*).

**中文（同一批事实，不是逐句对译）：**

> **免费档默认什么都不记住。** 抽卡能抽，但结果**不写进存档** —— 结果卡左下角会
> 打上「不保存」标（英文版屏上是 `UNSAVED`）。没有"损失"，因为它从来没存过：
> 重开就回到原处。
>
> 把收藏留住属于完整版。免费抽取**没有计时器、没有次数上限、也不弹催购窗** ——
> 分界在"记不记得住"，不在"能抽几次"。
>
> 免费档含 3 只本体与 6 件配件，无舞蹈、无音乐。完整版是一次性买断，不是订阅；
> 概率内容不出售（见"概率公示"）。

屏上词与实现的对应关系（改文案要同步这一格）：

| 屏上记号 | 事实 | 判据出处 |
|---|---|---|
| `UNSAVED` /「不保存」/ 未保存 / 미저장 | 这一轮抽卡结果不写盘（没给 `--db` **或** 免费档锁盘） | `Key::Unsaved` → `l10n::footer_mark` → `card::paint_footer` 左格 |
| 「演示」/ DRYRUN | 没给 `--db`（内存库）——**不含**"免费档锁盘"那一档 | `Key::DryRun` → `l10n::header_shards` 头格 |

两枚标是**两件事**，这一点是 ㉜ 批修掉的：合并值一度让免费档 + 真存档的卡面写
「演示」，而事实是「带了 `--db`、但不许写」。

⚠️ **上线前必须落实地的两句**（上面那两段引文里唯一带产品事实的两行）：
「3 bodies and 6 accessories / 3 只本体与 6 件配件」= D17 公示的**数字**，而**哪几件**
仍未点名（`in_pool` 全员 `true` = 尺已就位、名单未落 = PAID-EDITION §5 缺口 9）。
名单落地那天这两句才成为事实，点名之前**不许把这段贴进商店页**。



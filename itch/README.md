# itch/ — itch.io 商店页素材（批2）

D2：海外渠道首发 itch.io → Steam → MoR。本目录归商店页文案、截图清单、
价格档位与 EULA 挂载方式；D17 已拍板付费形态 = **买断制完整版解锁**
（初始 5 本体/10 配件，上限 10/20/10 舞蹈+音乐；免费版能抽不落盘、写在说明上）。
⚠️ 那两个初始数是**含免费档的总数**（免费 3/6 + 收费 2/4），不是额外的数（㉝ 用户原话
「免费的3个，加上牛，马，就是5个，对应的收费版初始盘……不就全了吗？」）。

批2 的用户依赖卡点（判据 = DESIGN.md §9 D17 行 + PAID-EDITION v1.3）：
- ~~分包点名表（哪 3 本体/6 配件免费、哪 5/10 首发收费、道具 9 件拆法）~~ **已答（㉝，2026-12-05）**：
  名单见下面"Named roster"那格与 `packs/free_roster.txt`；剩余 15 件 = 抽卡落盘线，不再是点名欠项；
- EULA 文本；
- itch / MoR 账号本身。

此 README 是占位：目录先进仓库、内容随批2 落。

## Named roster / 已点名名单（㉝）

拍板原文（用户 2026-12-05）= 「**免费：兔子，熊，太空猫／配件每个对应 2 个**」／
「**全都留池（改动最小）**」／「**（起手配件）补到 6 件**」。

| 档 | 本体 | 配件 |
|---|---|---|
| 免费（起手即拥有） | rabbit · bear · spacecat（全 N 档） | skicap(head) · shield(back) · ballcap(head) · flag(hand) · dragonfly(head) · catflag(hand) |
| 收费初始盘（在免费之上） | + bull · horse | + cowboy_hat · lash · sun_hat · wing（**载体未拍板** = PAID-EDITION §5 第 13 行） |
| 其余 | 走抽卡落盘（付费档才落盘） | 同左 |

配件那六件不是挑出来的是**量出来的**：`fits` 字段下"每只免费本体恰好两件、同两件不撞槽"只有这一组解
（由 `tools/free_roster.txt` 的名单自洽闸 + `starter_items_are_all_in_the_pool_and_the_hats_do_not_collide`
两半各钉一处）。`STARTER_ITEMS`（写库存）与 `packs/free_roster.txt`（出包）是同一个决定的两份抄本，
由测例 `starter_items_and_the_free_roster_are_the_same_list` 钉成一张嘴。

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

⚠️ **那两句现在可以贴了**（㉝ 已点名，见上面"Named roster"格）：「3 bodies and 6 accessories /
3 只本体与 6 件配件」自此是产物事实 = `tools/free_pack.sh` 首跑 `free.petpack` 里确实装着这 9 件
（`packs/free_roster.txt` 与 `STARTER_ITEMS` 同名单，测例钉住）。

⚠️ **但新添一条"不许写"**：**不许**写「付费内容不出现在免费抽卡里 / paid items never appear in
the free gacha」—— ㉝ 拍板「全都留池」⇒ 免费档的抽卡演示**会**抽出付费件的卡面（那只是"没保存"的
一次性演示）。分界线在**落盘权**不在**抽样**，所以商店页只能写"结果不保存"，不能写"抽不到"。
判据与这条边界的原文 = PAID-EDITION §6 红线 3 的 ㉝ 第二读法。



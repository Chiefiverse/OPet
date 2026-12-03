# packs/ — 内容包出包落点（不入库）

官方 `.petpack`（含伪包 `opet_full` 的完整版解锁载体）在这里组装与签名。
仓库只留本说明与**名单**：包体与附署都被 `.gitignore` 挡掉（`/packs/*.petpack`、
`/packs/*.minisign`），发布走 itch.io / MoR 分发渠道（D8：专有美术不进 AGPL 仓库，
D17：付费边界）。`free_roster.txt` 是数据不是决定 ⇒ 它**入库**（免费 3/6 的点名表 = 用户卡点）。

## 包形制（㉚ 订正的一条真 bug）

**包根必须有 `manifest.toml`** —— `pack.rs:96` 读它，缺这个成员 = `opet pack verify`
直接报「包里没有条目 manifest.toml」。本说明 ㉙ 那版写的
`cd assets && zip -0 -r ../packs/<id>.petpack pets/<id>` 这个命令形状**产不出能验的包**
（2026-12-04 被 `tools/free_pack.sh` 的第一次真跑当场否证 ⇒ 改正，不是补充）。

清单 = 十二键（`licenses.rs::ContentPack::from_toml`，手写解析、**未知键整包拒绝**）：
必填 `format/id/title/kind/store/pack_path/items`，选填 `price_cents/currency_code/signature/
release_notes/is_dlc`。三条硬约束：混合包必须 `kind = "bundle"`（`pack.rs:149` 把
`pets`/`accessories` 声明与包内实物对表）；`store = "free"` 不许带价格（`licenses.rs:246`）；
**`items` 必须与包内实物一字不差**（`pack.rs:130` 那段"两个事实源必须互相印证"，多一件少一件都拒）。

⚠️ **`signature` 那一行不写**：附署签的是**整只 zip 的字节**，而 manifest 在 zip 里面
⇒ 写回执 = 改包 = 破签，数学上不可能同源。回执字段的宾语是"渠道页上另存的那枚哈希"，
本产线没有那个渠道 ⇒ 留空，`install` 侧走 `unsigned` 显示位（㉙ 的裁决，本批兑现成产物事实）。

## 产线

免费档一条链已落成脚本（**名单走数据**，脚本里没有一个 slug 写死）：

```sh
bash tools/free_pack.sh                      # roster = packs/free_roster.txt，产 + 签 + verify 自证
bash tools/free_pack.sh --roster <FILE> --pack <NAME>.petpack --no-sign
```

出别的包，命令形状 =

```sh
# staging 摊成 manifest.toml + pets/<id>/ + accessories/<id>/（items 与实物逐枚对表）
( cd "$STAGE" && zip -0 -qr "$REPO/packs/<id>.petpack" manifest.toml pets accessories )
opet pack sign packs/<id>.petpack            # 产 <id>.petpack.minisign（detached 附署）
opet pack verify packs/<id>.petpack          # GATE 行含 sig= 判定，并回读清单对表实物
```

签名对象是整个 zip 的字节，载体是 detached 附署文件 `<file>.petpack.minisign`
（manifest 在 zip 内 ⇒ 签名不可能写进 manifest —— 判据 = DESIGN.md §6.1.26 ㉙，S6 兑现 = ㉚）。

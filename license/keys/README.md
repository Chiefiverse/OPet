# license/keys/ — 发布密钥台账与 SOP

这个目录是**签包这件事的事实源**：公钥进仓库（验签链的唯一信任根），私钥永不进仓库。
判据出处 = DESIGN §6.1.26 ㉙（签名链落地）与 ㉚（加密档吃下 + 本 SOP）。

## 文件

| 文件 | 说明 |
|---|---|
| `opet.pub.minisign` | 官方发布公钥。**入库**，且与 `crates/petstore/src/keys.rs` 的 `OFFICIAL_KEYS` 逐字节同步（那条同步测钉着：改了这边不改那边 = 红） |
| `opet.key.minisign` | 私钥，仅工作机本地。`.gitignore` 命中 `/license/keys/*.key.minisign`；`opet pack sign` 的 gitignore 闸是 **fail-closed**（仓库内未被 `check-ignore` 命中 ⇒ 拒绝执行），所以"忘了加忽略"不会变成"顺手签了" |

⚠️ 三条不许：私钥不打进 stdout、不进剪贴板历史、不进任何 zip/备份压缩包之外的明文位置。
签包这条命令**没有** `--password` 开关——口令进 argv = 进 shell history 与 `ps`，那是第二条泄露路。

## 轮换记录（append-only）

| # | keyid（hex） | 生成日期 | 状态 | 备注 |
|---|---|---|---|---|
| 1 | `DACCE0A42268311C` | 2026-12-02 | active | 首把；本机用 minisign crate 0.10.0 生成，**当前是未加密档**（mode 600 + gitignore = 唯一的闸）。公钥已同步进 `keys.rs` `OFFICIAL_KEYS`。**换加密档 = 见下面"把第 1 把换成加密档"那一节，尚未执行** |

## 生成一把新钥（两条路线，各有一句实话）

**路线 A（首选，但本机未验）**：官方 `minisign`（C 工具，格式权威）

```sh
minisign -G -p opet-2.pub.minisign -s opet-2.key.minisign   # 会问两次口令
```

本机拿不到这个工具：`command -v minisign` 空，且 `/var/lib/pacman/sync/{core,extra,multilib,omarchy}.db`
里**没有** minisign 包（2026-12-04 实测，`bsdtar -tf` 逐库查过）⇒ 只能走 AUR 或从源构建。
**所以"官方 `-G` 产出的加密档形制"这一格至今没有真人在本机验过**（在册缺口，见最后一节）。

**路线 B（本机实测过的形制）**：crate 产 + 独立实现复核

```sh
cargo test -p petstore --test pack_sig -- --ignored --nocapture dump_encrypted   # 要 OPET_ENC_FIXTURE_DIR
python3 ~/.local/share/opet/scratch/minisign_enc_key_crosscheck_30.py
```

读数（2026-12-04 真跑，全绿）= 键体 158 B、`kdf=Sc` / `chk=B2`、scrypt `N=32768, r=8, p=1`、
blake2b 校验和吻合、`sk` 自带公钥 == 由 seed 现算（RFC 8032 §5.1.5）== `.pub` 档那枚，
两条负例（错口令 / 翻一字节）都不吻合。
这条链证明的是"**我们的加密档字节形制能被一套只用 stdlib 的第三方实现独立解开**"——
它就是 ㉙ 那条教训（crate 的解析器不是官方格式权威）在加密档这一侧的绊线。

⚠️ 路线 B 的夹具走的是测试代码，**拿它当发布钥之前先把口令改掉**（夹具里那句
`opet-㉚-fixture` 是明文写在仓库里的）。

## 把第 1 把换成加密档（当前待办）

`opet pack sign` 自 ㉚ 起两条路都吃，但**同一把键的两种包装拿不到**：crate 的
`SecretKey::encrypt` 是 `pub(crate)`（`secret_key.rs:130`）⇒ 没法就地给现有明文钥加壳。
所以换加密档 = **换一把新键**（keyid 会变）⇒ 走下面"轮换"那一节，不是走"改口令"那一节。
旧把 `DACCE0A42268311C` 在它签过的包还在渠道上期间**不许从 `OFFICIAL_KEYS` 移除**。

## 备份

1. 私钥文件（加密档）拷一份离机：口令管理器的附件、或加密盘；**不要**只留工作机那一份。
2. 口令本身只活两处：记忆里 + 口令管理器里。写进这个目录 = 写进 git 的邻居。
3. 恢复演练：`opet pack sign <随便一个包> --key <备份里的私钥>` ⇒ 终端问口令 ⇒ 签成 +
   `GATE pack_sign … result=PASS`。签不成 = 备份无效，趁还有明文那份赶紧重做。

## 轮换（追加，永不替换）

`OFFICIAL_KEYS` 是**追加数组**：旧公钥永不删——历史包必须继续验得过，删掉旧把
就是把自己发出去的包全判成 `unknown-key`。流程：

1. 生成新把（上面两条路线之一），私钥落 `license/keys/opet-<N>.key.minisign`，确认
   `git check-ignore` 命中它。
2. 公钥追加进 `crates/petstore/src/keys.rs` 的 `OFFICIAL_KEYS`（新把在前无所谓顺序，
   选钥按 keyid 查表），同时把公钥文件落进本目录。
3. 本表的"轮换记录"追加一行（新 keyid、日期、状态 `active`、为什么换）。
4. 旧把那一行状态改 `retired`（**行不删**），备注写清 retired 原因与"最后一个用它签的包"。
5. `cargo test -p petstore` ⇒ 那条公钥/文件逐字节同步测必须绿；红了说明第 2 步只改了一边。

## 泄露处置

私钥泄露 = 能签出**渠道认得**的坏包，所以这是最高优先级：

1. 立刻按"轮换"追加新把，旧把状态改 `compromised`（带日期）。
2. 已发布的包**不撤**（撤包 = 用户那边资产消失）；只在 `packs/` 的说明里点名哪批签过。
3. `opet pack verify` 对旧把仍会答 `ok`（表里有这枚钥 = 数学上认得）⇒ 这是"君子锁"那条
   纪律（硬约束 6：不做 DRM）的已知边界，真正的闸门在渠道，不在钥表。这条要说清楚，
   不要在台账里假装"撤销了旧把就等于旧签失效"。

## 换机搬运

明文档**不许跨机裸搬**（这就是第 1 把待办的那件事）。正解 = 在旧机上用新加密把签一次做演练，
再把私钥文件（加密档）+ 口令走口令管理器/加密通道，新机上按"备份"第 3 条做恢复验证。

## 在册缺口（本批登记，不当已解决）

- **官方 `minisign -G` 产出的加密档没有本机向量**：CLI 装不上（sync 库里没这个包，见路线 A）。
  今天的证人 = 独立 Python 实现读得通 crate 产的加密档（路线 B 那串数字）。
  这一格在装上官方 CLI 或第一次用官方工具签真包时闭合。
- **没有 `opet pack keygen`**：生成仍靠外部工具或一次性测试代码。做它 = 第 7 个子命令 +
  参数面 + USAGE + 测例一整族，本批范围外（plan S5 只列了 sign 侧吃下加密钥）。
- **crate 交互式问口令会往 stdout 打两行**（`Deriving a key from the password and decrypting
  the secret key... ` + `done`，`secret_key.rs:265-277`）⇒ 交互式签那一次，包报告里夹着
  别人的两句话。脚本化读 stdout 时注意；这也是"argv 不吃口令"那条决定附带的代价。

# license/keys/ — 密钥台账

| 文件 | 说明 |
|---|---|
| `opet.pub.minisign` | 官方发布公钥（㉙ Step 3 定稿后落盘；此前目录里没有这个文件 = 还没签过任何东西） |
| `opet.key.minisign` | 私钥，仅工作机本地，`.gitignore` 命中（`/license/keys/*.key.minisign`） |

## 轮换记录（append-only）

| # | keyid（hex） | 生成日期 | 状态 | 备注 |
|---|---|---|---|---|
| 1 | `DACCE0A42268311C` | 2026-12-02 | active | 首把；本地用 minisign crate 0.10.0 生成，**未加密档**（`opet pack sign` 只吃未加密私钥；换加密/换机 = 批2 拍板，在册代价）。公钥已同步进 `keys.rs` `OFFICIAL_KEYS`（逐字节同步测钉着） |

轮换规矩：旧公钥**不删**（历史包要能继续验签）；`crates/petstore/src/keys.rs`
的 `OFFICIAL_KEYS` 只追加不移除；泄私钥 = 追加新把 + 台账登记旧把撤销原因。

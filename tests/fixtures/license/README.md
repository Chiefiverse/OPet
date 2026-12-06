# ㊾ 权益清单测试夹具

判据 = DESIGN §6.1.26 ㊾。这一套证明的是**链条**通（parse → 验签 → apply），不是信任根对。

| 文件 | 形状 | 用途 |
| --- | --- | --- |
| `hash_vectors.json` | 3 组 email/salt → 内层/外层哈希 | **跨实现同一把尺**的向量：`tools/entitlement_manifest.py` 每次运行先吃它自检，Rust 侧 `entitlements` 测例吃同一份 |
| `manifest_grant.json(.minisign)` | `who=tester`，`ORDER-1`，`refunded=false`，`generated_at=1700000000` | link+sync 授予端到端（宿主与 Wine 同一对文件） |
| `manifest_refund.json(.minisign)` | 同上但 `refunded=true`，`generated_at=1700000001` | 退款撤销 + 「立刻撤」落锁判格 |
| `manifest_badsig.json(.minisign)` | grant 的单字节改动（附署照抄） | 验签闸判红：**parse 必须过得去、数学必须过不去** |
| `test.pub.minisign` | 本轮夹具钥公钥（两行形） | `license sync --trust-key` 的宾语 |

三条纪律：

1. **这把钥不是官方钥**——不在 `keys.rs` 的 `OFFICIAL_KEYS` 表里；不带 `--trust-key`
   吃这套夹具 = `UnknownKey` 判红，那是**正确行为**（`license_sync_without_trust_key_
   rejects_the_fixture_key` 钉着）。
2. 换夹具必须**成套换**（清单、附署、公钥三件同轮），半换 = 测例红在验签上。
3. 重铸命令（内容确定性、钥每轮全新）：
   `cargo test -p petstore --test entitlement_fixture_mint -- --ignored`

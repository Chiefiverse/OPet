# license/ — 签名公钥与授权侧文件（私钥永不入库）

- `keys/opet.pub.minisign` — 官方发布公钥（minisign 格式）。客户端**内置副本**在
  `crates/petstore/src/keys.rs` 的 `OFFICIAL_KEYS`（编译进二进制 ⇒ 验签不依赖本目录），
  本文件是给人核对与轮换台账对照的那一份；两者有逐字节同步测
  （`the_bundled_key_matches_license_keys_dir`）。
- `keys/opet.key.minisign` — 私钥。**只允许存在于工作机的这个路径且被 `.gitignore`
  命中**（`/license/keys/*.key.minisign`）；`opet pack sign` 在私钥未被 gitignore
  命中时拒绝执行（防 `git add -f` 强推）。丢失 = 旧包仍能验签（公钥留档），
  新包换钥重签并走轮换台账。
- 签名对象 = `.petpack` 整文件的字节，载体 = detached 附署 `<file>.petpack.minisign`
  （判据 = DESIGN.md §6.1.26 ㉙）。

LicenseService（MoR 在线校验）仍是 `NoopLicenseService`（D2：v1 不接支付）；
30 天离线宽限的语义与写入方 = 批2 拍板，`license_state` 表键位已备好。

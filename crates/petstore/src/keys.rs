//! 官方发布公钥登记（㉙，DESIGN §6.1.26 / PAID-EDITION §5-2 的落地）。
//!
//! 这是验签的**信任根**：`opet pack install` 只认这张表里的 keyid（[`crate::pack_sig`] 先按
//! keyid 选钥，表外的 keyid 点名拒绝为 `UnknownKey`，绝不"顺手也验一下"）。
//!
//! 三条口径：
//! 1. **append-only**。轮换 = 追加一行 + 在 `license/keys/README.md` 台账记 keyid/日期/撤旧原因；
//!    **删行需要迁移叙事**（老包会瞬间全红），v1 没有"撤"的语义 ⇒ 想删先来问设计书。
//! 2. 每一行都与 `license/keys/*.pub.minisign` **逐字节同源**（`the_bundled_keys_match_the_license_dir`
//!    对着仓库里那份文件验 `PublicKey::to_base64()`）。两处漂了就是"实现面把文档当耳旁风"的现行犯。
//! 3. `keyid` = minisign 公钥头 8 字节按**小端**读成 u64（= crate `load_u64_le` 与官方 CLI
//!    `%016X` 打印的同一个数），显示一律 `{:016X}`，不许再发明第二种写法。

/// 一枚受信公钥。`public_key_b64` = minisign 公钥文件第二行那串（42 B 的 base64：
/// `"Ed"` + keyid(8) + ed25519 公钥(32)）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub keyid: u64,
    pub public_key_b64: &'static str,
}

/// 首把 = 2026-12-02 在本机生成（`KeyPair::generate_unencrypted_keypair`，minisign 0.10.0），
/// 私钥 = gitignored 的 `license/keys/opet.key.minisign`（0600）。
/// ㉚ 起 `opet pack sign` 两条形制都吃（未加密 / scrypt+blake2b 加密档，口令只走终端）。
/// **这把仍是未加密档** = 待办，换加密档与换机搬运的 SOP = `license/keys/README.md`；
/// 判据 = DESIGN §6.1.26 ㉙（签名链）与 ㉚（加密档吃下）。
pub const OFFICIAL_KEYS: &[Key] = &[Key {
    keyid: 0xdacce0a4_2268311c,
    public_key_b64: "RWQcMWgipODM2iUBIxz3Z5G/c9D3V51UZ4+B1ufbiotFCmcEZ6HrDETi",
}];

#[cfg(test)]
mod tests {
    use super::*;

    /// 模块口径第 2 条的执行者：`license/keys/*.pub.minisign` 与这张表**双向对表**。
    /// 文件在表里没有 = 有人加了钥没接线；表里有文件没有 = 有人删了文件没删表（轮换叙事破了）。
    /// 两向都红才算"逐字节同源"，只数一边是假门禁。
    #[test]
    fn the_bundled_keys_match_the_license_keys_dir() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../license/keys");
        let mut files = 0usize;
        for e in std::fs::read_dir(dir).expect("license/keys 目录必须在仓库里") {
            let path = e.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".pub.minisign") {
                continue;
            }
            let pk = minisign::PublicKey::from_file(&path)
                .unwrap_or_else(|err| panic!("{name} 解析失败: {err}"));
            let mut raw = [0u8; 8];
            raw.copy_from_slice(pk.keynum());
            let keyid = u64::from_le_bytes(raw);
            let hit = OFFICIAL_KEYS
                .iter()
                .find(|k| k.keyid == keyid)
                .unwrap_or_else(|| panic!("{name}: keyid={keyid:016X} 不在 keys.rs 表里"));
            assert_eq!(
                hit.public_key_b64,
                pk.to_base64(),
                "{name} 与 keys.rs 的 base64 漂移"
            );
            files += 1;
        }
        assert!(files > 0, "license/keys 里一把公钥都没有 ⇒ 这个测例在空转");
        assert_eq!(
            files,
            OFFICIAL_KEYS.len(),
            "表里有行没有对应文件（删文件不等于撤钥）"
        );
    }
}

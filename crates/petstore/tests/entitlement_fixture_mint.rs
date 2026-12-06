//! ㊾ 权益清单**测试夹具的铸造机**（判据 = DESIGN §6.1.26 ㊾；跑法见文件尾）。
//!
//! 产出的四件一套进仓库（`tests/fixtures/license/`）：
//! - `manifest_grant.json(+.minisign)` —— tester 的一笔购买（generated_at 靠前）
//! - `manifest_refund.json(+.minisign)` —— 同单退款（generated_at 靠后 = 时序天然合法）
//! - `manifest_badsig.json` —— grant 的单字节改动（仍是合法 JSON ⇒ 验签闸必须自己红，
//!   不许靠 parse 撞运气）
//! - `test.pub.minisign` —— 本轮夹具钥的公钥；`license sync --trust-key` 吃它
//!
//! ⚠️ 这把钥**不是**官方钥、不进 `keys.rs` 表（私钥只活在临时目录，铸造完即灭）——
//! 仓库里这套夹具证明的是**链条**通，不是信任根对。重铸 = 公钥与清单必须**成套**换。

use std::path::Path;

use petstore::pack_sig;

const SALT: &str = "11112222333344445555666677778888";

fn write_manifest(dir: &Path, name: &str, generated_at: i64, refunded: bool) -> std::path::PathBuf {
    // 手写 JSON（不依赖 serde 键序）：字段集与 `entitlements::Manifest` 逐一对得上，
    // email_sha256 用嵌套尺现算（与 tools/entitlement_manifest.py 同式）。
    use sha2::{Digest, Sha256};
    let inner = {
        let e = "tester@example.com";
        let mut h = Sha256::new();
        h.update(e.as_bytes());
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let outer = {
        let mut h = Sha256::new();
        h.update(hex_bytes(SALT));
        h.update(hex_bytes(&inner));
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let body = format!(
        concat!(
            "{{\n \"schema\": 1,\n \"generated_at\": {generated_at},\n \"game_id\": \"000-test\",\n",
            " \"salt\": \"{salt}\",\n \"purchases\": [\n  {{\n   \"who\": \"tester\",\n",
            "   \"email_sha256\": \"{outer}\",\n   \"order_ref\": \"ORDER-1\",\n",
            "   \"refunded\": {refunded}\n  }}\n ]\n}}\n"
        ),
        generated_at = generated_at,
        salt = SALT,
        outer = outer,
        refunded = refunded,
    );
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
#[ignore = "铸造仓库夹具（写 tests/fixtures/license/），只在有意换夹具时跑"]
fn mint_the_entitlement_fixtures() {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let key_text = kp
        .sk
        .to_box(Some("opet ㊾ fixture key (never committed)"))
        .unwrap()
        .into_string();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/license");
    std::fs::create_dir_all(&fixtures).unwrap();

    // 公钥两行形（untrusted 注释 + base64 行 = pub_key_from_text 的宾语）。
    std::fs::write(
        fixtures.join("test.pub.minisign"),
        format!(
            "untrusted comment: opet ㊾ 权益清单测试夹具钥（不是官方钥、不在 keys.rs 表里）\n{}\n",
            kp.pk.to_base64()
        ),
    )
    .unwrap();

    let grant = write_manifest(&fixtures, "manifest_grant.json", 1_700_000_000, false);
    let refund = write_manifest(&fixtures, "manifest_refund.json", 1_700_000_001, true);
    for p in [&grant, &refund] {
        pack_sig::sign_file_on_tty(p, &key_text, None, false).unwrap();
    }
    // 坏签件：合法 JSON、单字节改动（refunded 翻真 ⇒ 语义也坏，双保险）。
    let bad = std::fs::read_to_string(&grant)
        .unwrap()
        .replace("\"refunded\": false", "\"refunded\": true");
    std::fs::write(fixtures.join("manifest_badsig.json"), &bad).unwrap();
    std::fs::copy(
        pack_sig::sidecar_path(&grant),
        pack_sig::sidecar_path(&fixtures.join("manifest_badsig.json")),
    )
    .unwrap();

    // 铸造即判卷：自家读侧必须接得住自己产的字节（写读形制脱节 = 假夹具）。
    let keys = vec![petstore::keys::Key {
        keyid: {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(kp.pk.keynum());
            u64::from_le_bytes(raw)
        },
        public_key_b64: Box::leak(kp.pk.to_base64().into_boxed_str()),
    }];
    for name in ["manifest_grant.json", "manifest_refund.json"] {
        let data = std::fs::read(fixtures.join(name)).unwrap();
        let side = std::fs::read_to_string(pack_sig::sidecar_path(&fixtures.join(name))).unwrap();
        let m =
            petstore::entitlements::parse(&data).unwrap_or_else(|e| panic!("{name} parse 红: {e}"));
        assert_eq!(m.purchases.len(), 1);
        assert!(
            matches!(
                pack_sig::verify_bytes(&data, &side, &keys),
                petstore::pack_sig::Verdict::Ok { .. }
            ),
            "{name} 铸出来就验不过 = 夹具坏"
        );
    }
    let bad_data = std::fs::read(fixtures.join("manifest_badsig.json")).unwrap();
    let bad_side = std::fs::read_to_string(pack_sig::sidecar_path(
        &fixtures.join("manifest_badsig.json"),
    ))
    .unwrap();
    assert!(
        matches!(
            pack_sig::verify_bytes(&bad_data, &bad_side, &keys),
            petstore::pack_sig::Verdict::Bad(_)
        ),
        "坏签件必须红在验签上（parse 过得去、数学过不了 = 闸站对了位置）"
    );
    println!("夹具已铸: {}", fixtures.display());
}

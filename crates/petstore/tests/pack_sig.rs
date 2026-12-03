//! ㉙ 附署验签的判据测（plan Step 3）。
//!
//! **反自指安排**（这条链如果只用 crate 自己签的东西自验，就永远测不到格式本身）：
//! - 合法向量 = **官方测试向量**，来自 jedisct1/rust-minisign v0.10.0 `tests.rs` 的
//!   `verify_det`（legacy `"Ed"` 档，约 :195）与 `verify_prehashed_det`（`"ED"` 档，约 :224）。
//!   来源留档：本机 vendored `.crate` sha256
//!   `3062dbbf4d8f57899e2252804f7512a4fd89c8211c58fa6c786d38794a0c809d`；提取 =
//!   `~/.local/share/opet/scratch/extract_minisign_vectors_29.py`（**程序化**转写进
//!   `crates/petstore/assets/minisign_official_vectors_29.json`——手抄曾在第一版把
//!   base64 里的续行抄坏，方向整个反了）；
//! - 数学复核 = 同目录 `minisign_crosscheck_29.py`：纯 Python 转录 RFC 8032 §6 +
//!   hashlib.blake2b，**不走 crate 代码**。Stage A 先拿 RFC 8032 §7.1 权威向量自证验签器
//!   （含翻 R / 翻 s / 非规范 s=q 三条负例），Stage B 才判这两份 minisign 向量：strict 与
//!   crate 同款 loose 两种语义 + global 行全绿，两向量的 R 都是大阶点（[q]R = identity）。
//! - 本文件的测例再用 crate 跑一遍同样判据 ⇒ "crate 会验官方向量"与"我们的挂法（选钥顺序、
//!   档位命名、翻字节分档）"两件事分别可证。
//!
//! 夹具签名的安装链测（临时钥匙 ⇒ `InstallOpts::sig_keys` 注入）在 `tests/pack_install.rs`，
//! 生产表 `OFFICIAL_KEYS` 与 `license/keys/` 的对表测在 `keys.rs` 的模块内测。

use serde::Deserialize;

use petstore::keys::Key;
use petstore::pack_sig::{self, Verdict};

/// 官方 keyid（`RWQf6LRC…` 的字节 2..10 小端）——提取脚本与复核脚本都量到过同一枚。
const OFFICIAL_KEYID: u64 = 0xe762_0f18_42b4_e81f;

#[derive(Deserialize)]
struct Vector {
    tag: String,
    pk_b64: String,
    sig_b64: String,
    trusted_comment: String,
    global_b64: String,
    data: String,
}

fn vectors() -> Vec<Vector> {
    const JSON: &str = include_str!("../assets/minisign_official_vectors_29.json");
    serde_json::from_str(JSON).expect("官方向量 JSON 要能解析（提取脚本的产物）")
}

/// 附署四行的拼法（minisign 官方格式；第一行 untrusted 内容不参与任何判定）。
fn box_text(v: &Vector) -> String {
    format!(
        "untrusted comment: rust-minisign v0.10.0 tests.rs / {}\n{}\ntrusted comment: {}\nglobal: {}",
        v.tag, v.sig_b64, v.trusted_comment, v.global_b64
    )
}

fn official_key(v: &Vector) -> Key {
    // `Key.public_key_b64` 是 &'static str（生产表全是 const 字符串）；测试侧只能 leak。
    Key {
        keyid: OFFICIAL_KEYID,
        public_key_b64: Box::leak(v.pk_b64.clone().into_boxed_str()),
    }
}

/// 两条官方向量各验一次：legacy 与 prehashed **必须按档位分开报**，不许混成"验过了"。
#[test]
fn the_official_minisign_vector_verifies() {
    let vs = vectors();
    assert_eq!(vs.len(), 2);
    for v in &vs {
        let verdict = pack_sig::verify_bytes(v.data.as_bytes(), &box_text(v), &[official_key(v)]);
        let want_prehashed = v.tag == "verify_prehashed_det";
        assert_eq!(
            verdict,
            Verdict::Ok {
                keyid: OFFICIAL_KEYID,
                prehashed: want_prehashed
            },
            "官方向量 {} 验不过或档位报错（prehashed 期望 {want_prehashed}）",
            v.tag
        );
    }
    // 两条的算法字节就是 `"Ed"`/`"ED"` 本身（大小写 = 档位的唯一事实源，不是 tag 猜的）。
    for v in &vs {
        let raw = base64_decode_line(&v.sig_b64);
        let got = std::str::from_utf8(&raw[..2]).unwrap();
        let want = if v.tag == "verify_prehashed_det" {
            "ED"
        } else {
            "Ed"
        };
        assert_eq!(got, want, "{} 的算法头与 tag 不符", v.tag);
    }
}

/// 改数据一字节 ⇒ Bad（不是 Malformed、更不是 Ok）。两条向量各跑一次。
#[test]
fn one_flipped_zip_byte_breaks_the_signature() {
    for v in &vectors() {
        let mut flipped = v.data.clone();
        flipped.replace_range(0..1, "u"); // 一字节：'t'(0x74) → 'u'(0x75)
        let verdict = pack_sig::verify_bytes(flipped.as_bytes(), &box_text(v), &[official_key(v)]);
        assert!(
            matches!(verdict, Verdict::Bad(_)),
            "{} 改数据一字节竟然没红",
            v.tag
        );
    }
}

/// 改签名一字节 ⇒ **点名 Bad**：不许落进 Malformed（结构没坏）也不许落进 UnknownKey（keyid 区不动）。
/// 翻转点选在签名行 base64 的第 40 字符（纯签名区，避开算法头与 keyid 的字节边界）。
#[test]
fn one_flipped_signature_byte_is_named_not_misjudged() {
    let v = &vectors()[1];
    let mut sig: Vec<char> = v.sig_b64.chars().collect();
    let i = 40;
    sig[i] = if sig[i] == 'A' { 'B' } else { 'A' };
    let sig: String = sig.into_iter().collect();
    let text = format!(
        "untrusted comment: x\n{sig}\ntrusted comment: {}\nglobal: {}",
        v.trusted_comment, v.global_b64
    );
    let verdict = pack_sig::verify_bytes(v.data.as_bytes(), &text, &[official_key(v)]);
    assert!(
        matches!(verdict, Verdict::Bad(_)),
        "改签名一字节判成了 {:?}",
        verdict.gate_name()
    );
}

/// 表外 keyid ⇒ UnknownKey **点名 keyid 本身**，绝不静默降级成 absent；顺序也钉死：
/// 拿一把表外钥的**合法签**来，判的仍是 UnknownKey（先选钥后验数学的反证 = 表外钥不配进数学）。
#[test]
fn an_unknown_keyid_is_refused_by_name() {
    let v = &vectors()[0];
    let verdict = pack_sig::verify_bytes(v.data.as_bytes(), &box_text(v), &[]);
    assert_eq!(
        verdict,
        Verdict::UnknownKey {
            keyid: OFFICIAL_KEYID
        }
    );
    // 表里有别的钥也一样点名，不是"拿最近的那把凑验"。
    let decoy = Key {
        keyid: 0x0123_4567_89ab_cdef,
        public_key_b64: Box::leak(v.pk_b64.clone().into_boxed_str()),
    };
    let verdict = pack_sig::verify_bytes(v.data.as_bytes(), &box_text(v), &[decoy]);
    assert_eq!(
        verdict,
        Verdict::UnknownKey {
            keyid: OFFICIAL_KEYID
        }
    );
}

/// 结构坏 = Malformed 一族（空文本 / 少行 / base64 坏 / 长度不对），与 Bad 分档。
#[test]
fn a_box_that_does_not_parse_is_malformed_not_bad() {
    let v = &vectors()[0];
    let cases = [
        "",
        "untrusted comment: only one line",
        "untrusted comment: x\n@@@not-base64@@@\ntrusted comment: y\nglobal: {}",
        // 签名行是合法 base64 但长度不对（6 B ≠ 74 B）⇒ 结构档，不进数学。
        "untrusted comment: x\nQUJDRA==\ntrusted comment: y\nglobal: {}",
    ];
    for c in &cases {
        let text = c.replace("{}", &v.global_b64);
        let verdict = pack_sig::verify_bytes(v.data.as_bytes(), &text, &[official_key(v)]);
        assert!(
            matches!(verdict, Verdict::Malformed(_)),
            "坏附署判成了 {:?}（文本 {text:?}）",
            verdict.gate_name()
        );
    }
}

/// GATE 行的措辞只有 [`Verdict::gate_name`] 一个事实源：六档各有名、名不重复、
/// 且与 plan 里钉给 `opet pack verify` 的那串逐字一致。
#[test]
fn verify_reports_the_signature_verdict_in_the_gate_line() {
    let all = [
        (
            Verdict::Ok {
                keyid: 1,
                prehashed: false,
            },
            "ok",
        ),
        (Verdict::Bad("x".into()), "bad"),
        (Verdict::Absent, "absent"),
        (Verdict::Malformed("x".into()), "malformed"),
        (Verdict::UnknownKey { keyid: 1 }, "unknown-key"),
        (
            Verdict::ReceiptMismatch {
                expected: "a".into(),
                got: "b".into(),
            },
            "receipt-mismatch",
        ),
    ];
    let mut names: Vec<&str> = Vec::new();
    for (v, want) in &all {
        assert_eq!(v.gate_name(), *want);
        names.push(v.gate_name());
    }
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 6, "六档判定挤出了同名 ⇒ GATE 行会撒谎");
}

/// 附署命名唯一拼法（CLI 与 install 都从这里拿，测的是"没有第二种拼法"这件事的锚点）。
#[test]
fn the_sidecar_name_is_the_pack_plus_minisign() {
    let p = std::path::Path::new("/tmp/x.petpack");
    assert_eq!(
        pack_sig::sidecar_path(p),
        std::path::PathBuf::from("/tmp/x.petpack.minisign")
    );
}

/// 回执对表只在验过之后做：`manifest.signature` 与附署第二行一致 ⇒ Ok 原样返回，
/// 不一致 ⇒ ReceiptMismatch **带两边原值**（坏签永远先报坏签，见 pack_sig.rs 内注释）。
#[test]
fn the_receipt_is_compared_only_after_the_math_passes() {
    let v = &vectors()[0];
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, v.data.as_bytes()).unwrap();
    let side = pack_sig::sidecar_path(&pack);
    std::fs::write(&side, box_text(v)).unwrap();
    let keys = [official_key(v)];

    let ok = pack_sig::verify_file(&pack, &side, &keys, Some(&v.sig_b64));
    assert!(matches!(ok, Verdict::Ok { .. }), "{ok:?}");
    let bad_receipt = pack_sig::verify_file(&pack, &side, &keys, Some("抄错的回执"));
    match bad_receipt {
        Verdict::ReceiptMismatch { expected, got } => {
            assert_eq!(expected, "抄错的回执");
            assert_eq!(got, v.sig_b64, "点名要带附署原值");
        }
        other => panic!("回执不符判成了 {:?}", other.gate_name()),
    }
    // 数据与签名不符时，回执问题**不许**抢在坏签前面报（先数学后回执的次序）。
    std::fs::write(&pack, b"tesu").unwrap();
    let flipped = pack_sig::verify_file(&pack, &side, &keys, Some("抄错的回执"));
    assert!(matches!(flipped, Verdict::Bad(_)), "{flipped:?}");
}

/// **两种 global 行形制都收**（normalize_box_text 的判卷格）：官方 minisign CLI 写
/// `global: <b64>`，而 minisign crate 0.10.0 的 `to_string` 写**裸 `<b64>`** 且
/// `from_string` 只认裸形（带前缀 ⇒ InvalidInput，被 map 成 Io kind——本机逐行 repro 实证）。
/// 附署文件可能来自任一路 ⇒ 剥前缀适配层两侧都必须过同一判定，且档位/结论不许因形制漂移。
#[test]
fn both_global_line_shapes_verify_identically() {
    for v in &vectors() {
        let prefixed = box_text(v);
        let bare = {
            let mut l: Vec<&str> = prefixed.lines().collect();
            l[3] = l[3].trim().strip_prefix("global:").unwrap().trim();
            l.join("\n")
        };
        assert_ne!(prefixed, bare);
        let a = pack_sig::verify_bytes(v.data.as_bytes(), &prefixed, &[official_key(v)]);
        let b = pack_sig::verify_bytes(v.data.as_bytes(), &bare, &[official_key(v)]);
        let want = Verdict::Ok {
            keyid: OFFICIAL_KEYID,
            prehashed: v.tag == "verify_prehashed_det",
        };
        assert_eq!(a, want, "带前缀形（官方 CLI 产物）没验过: {a:?}");
        assert_eq!(b, want, "裸形（crate 自产物）没验过: {b:?}");
    }
}

/// 最小 base64 解码（测试自己的判据要用算法头；不引新依赖）。
fn base64_decode_line(s: &str) -> Vec<u8> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut out = Vec::new();
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        let v = T.iter().position(|&x| x == c).expect("非法 base64 字符") as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// `sign_file` 端到端（Step 4 的冒烟判卷）：未加密钥 ⇒ 写盘形制必须是**官方形**
/// （第四行带 `global: ` 前缀 = `minisign -Vm` 能吃），且回读 + 公钥表 `verify_bytes` 再判一次绿。
/// 0.10.0 的 `sign()` 恒产 prehashed `"ED"`（lib.rs:96）⇒ `prehashed == true` 是**在册事实的盘上证人**。
#[test]
fn sign_file_writes_the_official_shape_and_self_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, b"petpack bytes").unwrap();
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let key_text = kp
        .sk
        .to_box(Some("opet ㉙ sign_file test"))
        .unwrap()
        .into_string();
    let (keyid, prehashed) = pack_sig::sign_file(&pack, &key_text, None).unwrap();
    let mut kn = [0u8; 8];
    kn.copy_from_slice(kp.pk.keynum());
    assert_eq!(
        keyid,
        u64::from_le_bytes(kn),
        "keyid 必须与公钥的 keynum 小端读数同源"
    );
    assert!(
        prehashed,
        "crate 自产恒 ED 档（在册事实变了 = 升级依赖要先看这条）"
    );
    let side = pack_sig::sidecar_path(&pack);
    let text = std::fs::read_to_string(&side).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "附署必须是四行: {lines:?}");
    assert!(
        lines[3].starts_with("global: "),
        "落盘必须官方形，行 = {:?}",
        lines[3]
    );
    let key = Key {
        keyid,
        public_key_b64: Box::leak(kp.pk.to_base64().into_boxed_str()),
    };
    assert_eq!(
        pack_sig::verify_bytes(b"petpack bytes", &text, &[key]),
        Verdict::Ok {
            keyid,
            prehashed: true
        },
        "写出去的形制自家读侧必须接得住（normalize 的端到端判卷）"
    );
}

/// ㉚ S5：加密私钥自此**能用**（拍板 = 「改吃加密档」）。判据形状为什么不是 plan 草稿里那句
/// 「与明文钥签出逐字节同的旁挂文件」，两条现场事实把它否证了：
/// - `SecretKey::encrypt` 在 0.10.0 是 `pub(crate)`（secret_key.rs:130）⇒ 拿不到"同一把键的
///   两种包装"，只能各生成一对；
/// - 第四行的签覆盖 `timestamp:` 那一句 ⇒ 同一枚键连签两次跨秒就变字节，逐字节同 = 会闪红的假判据。
///
/// 于是硬证换成**同一枚键的两条形制**：加密档签出来的附署，必须被**同一对的公钥**验通（数学同源），
/// 且落盘形制与未加密档那条测完全一致（四行 + `global: ` + ED 档）。
#[test]
fn an_encrypted_key_unlocks_and_signs_through_the_same_mouth() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, b"encrypted-route bytes").unwrap();
    let kp = minisign::KeyPair::generate_encrypted_keypair(Some("pw".to_string())).unwrap();
    let key_text = kp
        .sk
        .to_box(Some("opet ㉚ encrypted key"))
        .unwrap()
        .into_string();
    // 键体自己就得是加密档，否则这条测在测一件不存在的事（夹具自证，不是信生成函数之名）。
    assert!(kp.sk.is_encrypted(), "夹具不是加密档 ⇒ 这条测空转");
    let (keyid, prehashed) = pack_sig::sign_file(&pack, &key_text, Some("pw".to_string())).unwrap();
    let mut kn = [0u8; 8];
    kn.copy_from_slice(kp.pk.keynum());
    assert_eq!(
        keyid,
        u64::from_le_bytes(kn),
        "加密档那条路的 keyid 必须与同一对公钥同源"
    );
    assert!(prehashed, "两条路共用同一个 sign() ⇒ 档位也必须同（ED 档）");
    let side = pack_sig::sidecar_path(&pack);
    let text = std::fs::read_to_string(&side).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        4,
        "加密档签出来的形制必须同样是四行: {lines:?}"
    );
    assert!(
        lines[3].starts_with("global: "),
        "两条路落盘同一官方形，行 = {:?}",
        lines[3]
    );
    // 交叉验签 = 这条测的宾语：用**加密档**签的附署，拿同一对的公钥（未加密读法导出）必须验通。
    let key = Key {
        keyid,
        public_key_b64: Box::leak(kp.pk.to_base64().into_boxed_str()),
    };
    assert_eq!(
        pack_sig::verify_bytes(b"encrypted-route bytes", &text, &[key]),
        Verdict::Ok {
            keyid,
            prehashed: true
        },
        "加密档那条路签出的东西自家读侧不认 = 路线通了但数学没通"
    );
}

/// 口令不对 = **点名"两条读法都不通"并带上 crate 的口令错**，且不许留下附署文件。
/// 反向那一半也要成立：错误里不许出现「签名失败」那类含糊话——那会把人支去查一个没坏的包。
#[test]
fn a_wrong_password_is_named_not_smoked() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, b"d").unwrap();
    let kp = minisign::KeyPair::generate_encrypted_keypair(Some("right".to_string())).unwrap();
    let key_text = kp
        .sk
        .to_box(Some("opet ㉚ wrong pw"))
        .unwrap()
        .into_string();
    let e = pack_sig::sign_file(&pack, &key_text, Some("wrong".to_string())).unwrap_err();
    assert!(
        e.contains("两条读法都不通"),
        "必须报「两条读法都试过」，实际 = {e}"
    );
    assert!(
        e.to_lowercase().contains("password"),
        "crate 那句口令错要原样带上（用户据此知道是口令不是键坏），实际 = {e}"
    );
    assert!(
        !e.contains("签名失败"),
        "不许长成含糊的签名失败，实际 = {e}"
    );
    assert!(!sidecar_exists(&pack), "口令不对 ⇒ 一个字都不许落盘");
}

/// 空口令档（罕见但合法）：`password = None` 而键用空口令加密 ⇒ 必须**签成**，
/// 不许报"没有终端"。这条测把"没终端"那句错的适用面钉死，不是一句空口保证。
#[test]
fn an_empty_password_key_needs_no_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, b"empty-pw").unwrap();
    let kp = minisign::KeyPair::generate_encrypted_keypair(Some(String::new())).unwrap();
    let key_text = kp
        .sk
        .to_box(Some("opet ㉚ empty pw"))
        .unwrap()
        .into_string();
    assert!(kp.sk.is_encrypted(), "夹具不是加密档 ⇒ 这条测空转");
    // tty = false：这一档若被误判成"要口令而没终端"就红，且在真人终端上永远测不到。
    let (keyid, _) = pack_sig::sign_file_on_tty(&pack, &key_text, None, false).unwrap();
    let mut kn = [0u8; 8];
    kn.copy_from_slice(kp.pk.keynum());
    assert_eq!(keyid, u64::from_le_bytes(kn));
    assert!(sidecar_exists(&pack), "签成了就该有附署");
}

/// 键要口令而**没有可交互终端**（CI、脚本、被 pipe）= 点名"问不到口令"，且点名的是终端
/// 而不是"包坏了/键坏了"。⚠️ 终端那一格走 `sign_file_on_tty` 的注入参数：`cargo test` 的
/// stdin 就是真人那个终端，就地量会让 crate 挂在等人打字上（挂住不是红 = 没了判据）。
#[test]
fn a_keyed_secret_without_a_terminal_is_named_by_what_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, b"d").unwrap();
    let kp = minisign::KeyPair::generate_encrypted_keypair(Some("pw".to_string())).unwrap();
    let key_text = kp.sk.to_box(Some("opet ㉚ no tty")).unwrap().into_string();
    let e = pack_sig::sign_file_on_tty(&pack, &key_text, None, false).unwrap_err();
    assert!(e.contains("终端"), "必须点名缺的是终端，实际 = {e}");
    assert!(e.contains("口令"), "必须点名要的是口令，实际 = {e}");
    assert!(!sidecar_exists(&pack), "问不到口令 ⇒ 不许留附署");
    // 反向那一格：同一枚键 + **给了口令** ⇒ 不需要终端也签得成（"缺终端"那句不许到处乱贴）。
    pack_sig::sign_file_on_tty(&pack, &key_text, Some("pw".to_string()), false).unwrap();
}

/// 键体坏（不是加密档、也不是口令错）= 报"私钥坏了"并带上两条读法的原话。
/// 这一档存在的意义 = 上面那条"缺终端"的点名**不是**所有失败的门面话；不钉这条，
/// 一条含糊的路线判定就能把损坏的键说成"要你打口令"。
#[test]
fn a_broken_secret_key_is_named_as_broken_not_as_keyed() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("x.petpack");
    std::fs::write(&pack, b"d").unwrap();
    // 形似而神不似：两行、第二行是合法 base64，但解出来的键体长度/字段都不对。
    let junk = "untrusted comment: opet ㉚ broken key\n\
                AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n";
    let e = pack_sig::sign_file_on_tty(&pack, junk, None, false).unwrap_err();
    assert!(
        e.contains("坏") || e.contains("SecretKeyBox"),
        "键体坏必须落在「键坏/不合法」那一档，不许说成缺终端，实际 = {e}"
    );
    assert!(!e.contains("终端"), "坏键不许被说成「要口令」，实际 = {e}");
    assert!(!sidecar_exists(&pack));
}

fn sidecar_exists(pack: &std::path::Path) -> bool {
    pack_sig::sidecar_path(pack).exists()
}

/// **仪器不是判据**：这条 `#[ignore]` 测唯一的作用 = 把 crate 产的**加密私钥**连同公钥/口令/
/// 附署落到一个目录，交给纯 Python 的第三方实现（scratch `minisign_enc_key_crosscheck_30.py`，
/// 只用 stdlib 的 `hashlib.scrypt` + `blake2b` + RFC 8032 逐字转录，**不走 crate**）复核
/// "加密档的字节形制"。为什么需要它：㉙ 那条现场事实 = crate 的解析器不是官方格式权威，
/// 而本机**没有**官方 minisign CLI（`command -v minisign` 空）⇒ 真人产的第二实现向量拿不到，
/// 退一步吃"另一套独立实现读得通"。这条链断了的时候，正是"我们的加密档只有我们自己读得懂"。
/// ⚠️ 落点必须显式给（`OPET_ENC_FIXTURE_DIR`）：这条测写的是**私钥**，默认落点 = 仓库 = 绝不；
/// 不给就红，因为"跑过了但什么都没写"是这条测唯一可能的假绿。
#[test]
#[cfg(unix)]
#[ignore = "要 OPET_ENC_FIXTURE_DIR 指 gitignore 的 scratch：它往那儿写私钥"]
fn dump_encrypted_key_fixture_for_the_second_implementation() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::var("OPET_ENC_FIXTURE_DIR")
        .expect("OPET_ENC_FIXTURE_DIR 未设 ⇒ 这条测没有落点（不许默认写进仓库，那是私钥）");
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).unwrap();
    let pw = "opet-㉚-fixture";
    let kp = minisign::KeyPair::generate_encrypted_keypair(Some(pw.to_string())).unwrap();
    let key_text = kp
        .sk
        .to_box(Some("opet ㉚ crosscheck fixture"))
        .unwrap()
        .into_string();
    let pack = dir.join("x.petpack");
    std::fs::write(&pack, b"crosscheck payload").unwrap();
    let (keyid, prehashed) = pack_sig::sign_file(&pack, &key_text, Some(pw.to_string())).unwrap();
    let mut kn = [0u8; 8];
    kn.copy_from_slice(kp.pk.keynum());
    assert_eq!(keyid, u64::from_le_bytes(kn), "夹具自证：keyid 与公钥同源");
    let key_path = dir.join("fixture.key.minisign");
    std::fs::write(&key_path, &key_text).unwrap();
    // 私钥档 600（这台机器上"私钥不进仓库、不进别人可读处"是同一条纪律的盘上形）。
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(
        dir.join("fixture.pub.minisign"),
        kp.pk.to_box().unwrap().into_string(),
    )
    .unwrap();
    std::fs::write(dir.join("fixture.password"), pw).unwrap();
    println!(
        "dump dir={} keyid={keyid:016X} prehashed={prehashed} key_mode={:o}",
        dir.display(),
        std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
    );
}

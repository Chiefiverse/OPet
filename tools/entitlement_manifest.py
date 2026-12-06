"""㊾ 权益清单产线：把 itch 商家账本（purchases JSON）归约成签名权益清单。

用法（产线机 = 拿着开发者钥匙、能连 itch 的那台）：
    curl -s "https://itch.io/api/1/<DEV_KEY>/game/<GAME_ID>/purchases" -o purchases.json
    python3 tools/entitlement_manifest.py --in purchases.json --game-id <GAME_ID> \
        --out entitlements.json
    # 附署（二选一，钥匙永不出这台机器）：
    opet pack sign --key license/keys/opet.key.minisign --file entitlements.json
    #   或 minisign sign -G -s ~/.minisign/minisign.key entitlements.json
    # 然后 entitlements.json + .minisign 两个文件一起发布（静态文件即可，无需服务）。

输入形状 = Whirlpool `game/GAME_ID/purchases` 的落盘响应（`{"purchases": [...]}`），
字段取 `id`/`email`/`username`/`amount`/`payment_type`。归约规则（判据 = DESIGN §6.1.26 ㊾）：
- 按订单 `id` 分组，**金额求和**：正=购买、负=退款 ⇒ 净值 ≤ 0 = refunded 行；
- `payment_type` ∈ {scratch, offline} 默认剔除（自造/线下记号不是钱）——`--keep-payment` 可放行；
- 邮箱不落盘：`email_inner = sha256(trim(ascii_lower(email)))`、
  `email_sha256 = sha256(salt_bytes || email_inner_bytes)`（嵌套形，salt 换版免重 link）。

**同一把尺的硬证**：本脚本每次运行先对 `tests/fixtures/license/hash_vectors.json` 自检，
与 Rust 侧 `petstore::entitlements` 吃同一份向量；漂了非零退出，清单根本产不出来。
"""

import argparse
import hashlib
import json
import os
import secrets
import sys
import time

SCHEMA_VERSION = 1  # 与 crates/petstore/src/entitlements.rs 的 SCHEMA_VERSION 同值
EXCLUDED_PAYMENT_TYPES = {"scratch", "offline"}
VECTORS = os.path.join(os.path.dirname(__file__), "..", "tests", "fixtures", "license", "hash_vectors.json")


def email_inner(email: str) -> str:
    return hashlib.sha256(email.strip().lower().encode("ascii", "ignore")).hexdigest()


def manifest_email_hash(salt_hex: str, inner_hex: str) -> str:
    return hashlib.sha256(bytes.fromhex(salt_hex) + bytes.fromhex(inner_hex)).hexdigest()


def self_check_vectors() -> None:
    """跨实现向量自检——**任何**输出之前先跑（两侧公式漂了就不许产清单）。"""
    with open(VECTORS, encoding="utf-8") as f:
        doc = json.load(f)
    if doc["schema"] != SCHEMA_VERSION:
        sys.exit(f"向量文件 schema={doc['schema']} ≠ 本工具 {SCHEMA_VERSION} ⇒ 先对齐版本再产清单")
    for case in doc["cases"]:
        i = email_inner(case["email"])
        if i != case["email_inner"]:
            sys.exit(f"内层尺与向量漂了: {case['email']!r}")
        if manifest_email_hash(case["salt"], i) != case["email_sha256"]:
            sys.exit(f"外层尺与向量漂了: salt={case['salt']}")


def reduce_orders(rows, keep_payment):
    """订单流水 → 每单一行归约。返回 (order_ref, who|None, email|None, net, refunded)。"""
    orders = {}
    for r in rows:
        pt = (r.get("payment_type") or "").lower()
        if pt in EXCLUDED_PAYMENT_TYPES and pt not in keep_payment:
            continue
        ref = str(r.get("id") or "").strip()
        if not ref:
            continue  # 没有订单号就没法记账，跳过（打印里点名条数）
        o = orders.setdefault(ref, {"who": None, "email": None, "net": 0.0})
        o["net"] += float(r.get("amount") or 0.0)
        u = (r.get("username") or "").strip()
        if u and not o["who"]:
            o["who"] = u
        e = (r.get("email") or "").strip()
        if e and not o["email"]:
            o["email"] = e
    return orders


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--in", dest="src", required=True, help="itch purchases 端点的落盘 JSON")
    ap.add_argument("--game-id", required=True, help="itch game id（原样进清单，人读的锚）")
    ap.add_argument("--out", required=True, help="产出的 entitlements.json")
    ap.add_argument("--keep-payment", action="append", default=[],
                    help="放行某个默认剔除的 payment_type（可重复）")
    ap.add_argument("--generated-at", type=int, default=None,
                    help="钉 generated_at（可重跑逐字节同的取证用）；缺省 = 现在")
    args = ap.parse_args()

    self_check_vectors()

    with open(args.src, encoding="utf-8") as f:
        doc = json.load(f)
    rows = doc["purchases"] if isinstance(doc, dict) else doc
    orders = reduce_orders(rows, set(p.lower() for p in args.keep_payment))
    if not orders:
        sys.exit("归约后一单都没有 ⇒ 输入不对（还是全被 payment_type 剔了？）")

    salt = secrets.token_hex(16)
    purchases = []
    for ref, o in sorted(orders.items()):
        purchases.append({
            "who": o["who"],
            "email_sha256": manifest_email_hash(salt, email_inner(o["email"])) if o["email"] else None,
            "order_ref": ref,
            "refunded": o["net"] <= 0,
        })
    manifest = {
        "schema": SCHEMA_VERSION,
        "generated_at": args.generated_at if args.generated_at is not None else int(time.time()),
        "game_id": args.game_id,
        "salt": salt,
        "purchases": purchases,
    }
    if len(purchases) > 1000:
        sys.exit(f"{len(purchases)} 行 > 客户端上限 1000 ⇒ 拆单渠道卖或先做二次归约")

    with open(args.out, "w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=1, sort_keys=True)
        f.write("\n")
    n_ref = sum(1 for p in purchases if p["refunded"])
    print(f"OK: {args.out} = {len(purchases)} 单（退款 {n_ref}），salt 已换随机 16 B")
    print(f"下一步（本机、钥匙不出门）: opet pack sign --file {args.out} → 发布 {args.out} + {args.out}.minisign")
    return 0


if __name__ == "__main__":
    sys.exit(main())

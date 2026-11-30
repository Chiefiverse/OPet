"""M2 资产的唯一像素门禁。

内核侧完全不解码像素（petcore 依赖只有 serde/serde_json，`sheet` 字符串从不被打开），
所以图集体积、alpha、锚点落位这些只能在这里查。失败非零退出。

用法：
    python3 tools/validate.py --pet cat_shiro
    python3 tools/validate.py --accessory assets/accessories/xmas_hat   # 配件产物自洽（§6.1.26 ⑰）
"""

import argparse
import json
import os
import subprocess
import sys

import numpy as np
from PIL import Image

import sheets as sheet_layout

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)

FACING_COLUMNS = 8
ALPHA_THRESHOLD = 8  # 与 pack.py 同口径
SHEET_BYTES_LIMIT = 4 * 1024 * 1024  # 设计书 §3.5：单只宠物图集 ≤ 4 MB
RSS_BUDGET_MB = 120.0  # §6.1 性能门禁
FULL_GRID_ROWS = 40  # 全量清单的行数，用于外推
COVERAGE_MIN_PCT = 2.0  # 低于 ⇒ 判"拍空"（相机没对准，就是 TRACK_TO 那个坑）
COVERAGE_MAX_PCT = 98.0  # 高于 ⇒ 判"背景没抠干净"（film_transparent 失效）
IDLE_BOTTOM_JITTER_PX = 2  # @96 基准档的"待机时脚不该滑动"；格子提档后按 w/96 同比放大


class Report:
    def __init__(self):
        self.rows = []
        self.failed = False

    def add(self, name, measured, gate, ok, note=""):
        self.rows.append((name, measured, gate, "✅" if ok else "❌", note))
        if not ok:
            self.failed = True


def load_json(path):
    if not os.path.exists(path):
        sys.exit("缺少文件: %s" % path)
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def measure_rss_mb(sheet_paths):
    """真实驻留峰值：子进程把这些 sheet 全解码后读 VmHWM，而不是只做 w*h*4 算术。

    分段存放时**必须一次解码全部**，否则量到的是一段的钱。
    """
    code = (
        "import resource, sys\n"
        "from PIL import Image\n"
        "keep = [Image.open(p).convert('RGBA').tobytes() for p in sys.argv[1:]]\n"
        "print(resource.getrusage(resource.RUSAGE_SELF).ru_maxrss, len(keep))\n"
    )
    out = subprocess.run([sys.executable, "-c", code] + list(sheet_paths), capture_output=True, text=True)
    if out.returncode != 0:
        return None, out.stderr.strip()
    return int(out.stdout.split()[0]) / 1024.0, None


def true_runs(block):
    """一格的**真 runs** 表：逐列不透明 y 段 `[x, y0, y1]`，按 (x, y0) 升序。

    与 `pack.py column_runs` 同一把尺（`> ALPHA_THRESHOLD`、断段条件 `diff > 1`），
    所以它是 polygon 第④检"盘上证人"的另一半：JSON 说的段必须能从像素里原样数回来。
    """
    hit = block > ALPHA_THRESHOLD
    runs = []
    for x in range(hit.shape[1]):
        ys = np.nonzero(hit[:, x])[0]
        if ys.size == 0:
            continue
        breaks = np.nonzero(np.diff(ys) > 1)[0]
        starts = np.concatenate(([0], breaks + 1))
        ends = np.concatenate((breaks, [ys.size - 1]))
        for s, e in zip(starts, ends):
            runs.append([x, int(ys[s]), int(ys[e])])
    return runs


def check_polygon(rep, d, w, h, rows, cols, cell_block):
    """polygon.json 六检（批3，DESIGN §6.1.26 ㉑）：本体与配件**共用**这一份。

    ⚠️ 老"同空同满"检（比较 `len(spans)>0` 与覆盖率>0）在第④检里以逐列逐段的强形式
    存在，弱形式随 v1 一起退役。`alpha_threshold` 从"写了没人读的谎字段"变成第①检的
    硬对比项：它和 Rust 侧 `atlas::ALPHA_HIT_THRESHOLD` 不同值 = 两家可点区不是一个东西。
    """
    poly_path = os.path.join(d, "polygon.json")
    if not os.path.exists(poly_path):
        rep.add("polygon.json 存在", "缺失", "必须存在（schema v2）", False)
        return
    poly = load_json(poly_path)
    frames = poly.get("frames", [])
    expected = rows * cols

    # ① 版本三件套：schema / alpha_threshold / 键名 runs（v1 残留 = 指路 --repolygon）
    v_probs = []
    if poly.get("schema") != 2:
        v_probs.append("schema=%s" % poly.get("schema", "(缺)"))
    if "spans" in poly or any("spans" in e for e in frames):
        v_probs.append("还有 spans 键（v1 包络字段名）")
    elif frames and any("runs" not in e for e in frames):
        v_probs.append("有帧缺 runs 键")
    if poly.get("alpha_threshold") != ALPHA_THRESHOLD:
        v_probs.append("alpha_threshold=%s ≠ %d" % (poly.get("alpha_threshold", "(缺)"), ALPHA_THRESHOLD))
    rep.add(
        "polygon schema v2 / 阈值同源",
        "schema=%s threshold=%s" % (poly.get("schema", "(缺)"), poly.get("alpha_threshold", "(缺)")),
        "schema==2 且 alpha_threshold==%d 且键名 runs" % ALPHA_THRESHOLD,
        not v_probs,
        "; ".join(v_probs) + (" ⇒ 跑 python3 tools/pack.py --repolygon %s" % d if v_probs else ""),
    )

    # ② 格数（重复 (row,col) 先抓：dict 会把它静默吃掉，格数就永远"对"）
    keys = [(e.get("row"), e.get("col")) for e in frames]
    dups = sorted({k for k in keys if keys.count(k) > 1})
    rep.add(
        "polygon 格数",
        "%d / %d%s" % (len(set(keys)), expected, "（重复 %d）" % len(dups) if dups else ""),
        "== %d 且无重复" % expected,
        len(set(keys)) == expected and not dups,
        str(dups[:3]),
    )

    # ③ 界内 + 逐列有序不重叠不相邻（紧邻该在 pack 侧已合并 ⇒ 红 = 打包器又退化成并集）
    bad_bounds, bad_order = [], []
    for e in frames:
        runs = [list(map(int, r)) for r in e.get("runs", [])]
        if any(x < 0 or x >= w or y0 < 0 or y1 >= h or y0 > y1 for x, y0, y1 in runs):
            bad_bounds.append((e.get("row"), e.get("col")))
            continue
        if runs != sorted(runs):
            bad_order.append((e.get("row"), e.get("col"), "未按 (x,y0) 排序"))
            continue
        by_col = {}
        for x, y0, y1 in runs:
            by_col.setdefault(x, []).append((y0, y1))
        for x, segs in sorted(by_col.items()):
            for (a0, a1), (b0, _) in zip(segs, segs[1:]):
                if b0 <= a1 + 1:
                    bad_order.append((e.get("row"), e.get("col"), "x=%d 段 %s/%s 重叠或紧邻" % (x, (a0, a1), (b0, _))))
    rep.add("polygon 越界", "%d 格" % len(bad_bounds), "0 格", not bad_bounds, str(bad_bounds[:3]))
    rep.add("polygon runs 有序不重叠", "%d 处" % len(bad_order), "0 处", not bad_order, str(bad_order[:3]))

    # ④ 与像素逐列一致（盘上证人）：JSON 的段集合 == 从 sheet alpha 现数的段集合
    drift = []
    run_total = 0
    hit_px = 0
    env_px = 0
    for e in frames:
        r, c = e.get("row"), e.get("col")
        if r is None or c is None or r >= rows or c >= cols:
            drift.append("(%s,%s) 非法格号" % (r, c))
            continue
        json_runs = [list(map(int, x)) for x in e.get("runs", [])]
        real = true_runs(cell_block(r, c))
        run_total += len(real)
        for x, y0, y1 in real:
            hit_px += y1 - y0 + 1
        by_col = {}
        for x, y0, y1 in real:
            by_col.setdefault(x, []).append((y0, y1))
        env_px += sum(segs[-1][1] - segs[0][0] + 1 for segs in by_col.values())
        if json_runs != real:
            drift.append("(%d,%d) json %d 段 vs 像素 %d 段" % (r, c, len(json_runs), len(real)))
    rep.add(
        "polygon 逐列 runs 与像素一致",
        "%d 处不一致" % len(drift),
        "0 处",
        not drift,
        "老「同空同满」的强形式（弱形式随 v1 退役）" + ("；例: " + "; ".join(drift[:3]) if drift else ""),
    )

    # ⑤ 报数（信息行）：run 数新口径 + 包络失真率（证明确实存在被 v1 吃掉的透明缝）
    distort = 100.0 * (1.0 - float(hit_px) / env_px) if env_px else 0.0
    rep.add(
        "polygon 报数",
        "%d 格 / %d runs / 包络失真 %.1f%%" % (len(frames), run_total, distort),
        "信息行（恒绿）",
        True,
        "失真率 = 包络面积里透明像素的占比（v1 把它们全算成可命中）",
    )


def validate_accessory(d):
    """配件产物的**单文件自洽**检查（2026-11-29 解锁批新增，DESIGN §6.1.26 ⑰）。

    只查这份目录自己：与本体逐项对齐是 `AccessoryManifest::validate_against`（Rust、装备那一刻）
    的职责，Python 侧不复制第二个裁决器。在册 20 件就是这份模式的回归样本。
    """
    acc = load_json(os.path.join(d, "accessory.json"))
    rep = Report()

    fmt = acc.get("format", 0)
    rep.add(
        "format",
        fmt,
        "1..=2（配件永远单张）",
        1 <= fmt <= 2,
        "3 那档分段只属于本体（manifest.rs 的 ACCESSORY_MAX_FORMAT，B 批触发条件登记在它旁边）",
    )

    grid = acc.get("grid", {})
    w, h = grid.get("w", 0), grid.get("h", 0)
    cols, rows = grid.get("cols", 0), grid.get("rows", 0)
    rep.add("grid.cols == 8", cols, "必须 8", cols == FACING_COLUMNS, "与本体同一套列约定")

    states = acc.get("states", {})
    drift = []
    for name, track in sorted(states.items()):
        rr = track.get("rows", [])
        if not rr:
            drift.append("%s(rows 空)" % name)
        elif max(rr) >= rows:
            drift.append("%s(最大行 %d ≥ grid.rows %d)" % (name, max(rr), rows))
    rep.add(
        "状态行表不越界自己的 grid.rows",
        "%d 档 / %d 行" % (len(states), rows),
        "states 非空且每档行号 < rows",
        bool(states) and not drift,
        "; ".join(drift[:3]),
    )

    fits = acc.get("fits", [])
    dirty = [f for f in fits if not f or any(ch in f for ch in "/\\: \t")]
    rep.add(
        "fits 非空且每项是裸 slug",
        "/".join(fits) if fits else "(空)",
        "≥1 项、无路径字符",
        bool(fits) and not dirty,
        "空 = 未声明（装载时仍由 validate_against 把关），但**产物**该盖章"
        + ("；脏项: " + ", ".join(dirty[:2]) if dirty else ""),
    )

    sheet = acc.get("sheet", "")
    bare = bool(sheet) and not any(ch in sheet for ch in "/\\:")
    path = os.path.join(d, sheet)
    exists = bare and os.path.exists(path)
    if exists:
        with Image.open(path) as im:
            iw, ih = im.size
        rep.add(
            "sheet 存在且像素尺寸对得上清单",
            "%s %dx%d" % (sheet, iw, ih),
            "== %d×%d=%d, %d×%d=%d" % (cols, w, cols * w, rows, h, rows * h),
            iw == cols * w and ih == rows * h,
            "单张产物：清单数与文件必须逐项对得上（分段只属于本体）",
        )
        # polygon 六检（批3：配件从此有仪器，与本体共用同一份 check_polygon）
        if iw == cols * w and ih == rows * h:
            arr = np.asarray(Image.open(path).convert("RGBA"))

            def acc_cell_block(row, col, _arr=arr):
                return _arr[row * h : (row + 1) * h, col * w : (col + 1) * w, 3]

            check_polygon(rep, d, w, h, rows, cols, acc_cell_block)
    else:
        rep.add(
            "sheet 存在且像素尺寸对得上清单",
            sheet or "(缺 sheet 字段)",
            "裸文件名且文件在",
            False,
            "不是裸文件名" if not bare else "文件不存在",
        )

    print("## validate-accessory: %s\n" % acc.get("slug", "?"))
    print("| 项 | 实测 | 门禁 | 判定 | 备注 |")
    print("|---|---|---|---|---|")
    for name, measured, gate, mark, note in rep.rows:
        print("| %s | %s | %s | %s | %s |" % (name, measured, gate, mark, note))
    print()
    if rep.failed:
        print("VALIDATE 配件失败")
        return 1
    print("VALIDATE 配件全绿")
    return 0


def main():
    ap = argparse.ArgumentParser(description="OPet 资产校验")
    # 默认值必须是**空**：一个非空默认字符串回答不了"这个参数到底给没给"（下面那条盖章对照
    # 就是被 `default="cat_shiro"` 判成"用户点名要 cat_shiro"的）。目录那一档自己补默认。
    ap.add_argument("--pet", default="", help="宠物 slug，决定默认产物目录（不给则 cat_shiro）")
    ap.add_argument("--dir", default="")
    ap.add_argument("--accessory", default="",
                    help="配件产物目录（含 accessory.json）；给了它就只跑配件那五档")
    args = ap.parse_args()

    if args.accessory:
        sys.exit(validate_accessory(args.accessory))

    d = args.dir or os.path.join(REPO, "assets", "pets", args.pet or "cat_shiro")
    manifest = load_json(os.path.join(d, "pet.json"))
    frames_dir = os.path.join(d, "frames")

    grid = manifest["grid"]
    w, h, cols, rows = grid["w"], grid["h"], grid["cols"], grid["rows"]
    rep = Report()

    # 分段存放（format 3 + `sheets`）与单张走同一条路：段表为空时就是"一张，从 0 数到 rows"。
    bad_layout = sheet_layout.check(manifest)
    segs = sheet_layout.segments(manifest)
    paths = [os.path.join(d, f) for f, _, _ in segs]
    missing_sheets = [p for p in paths if not os.path.exists(p)]
    rep.add(
        "分段描述",
        " / ".join("%s=%d行" % (f, n) for f, _, n in segs),
        "平铺 grid.rows=%d 且文件都在" % rows,
        not bad_layout and not missing_sheets,
        "; ".join(bad_layout + ["缺少图集: " + p for p in missing_sheets]),
    )
    if bad_layout or missing_sheets:
        sys.exit(
            "图集分段读不出来，后面的像素项无从判起: %s"
            % "; ".join(bad_layout + ["缺少图集: " + p for p in missing_sheets])
        )

    rep.add("grid.cols == 8", cols, "必须 8", cols == FACING_COLUMNS, "内核 FACING_COLUMNS 硬校验")

    arrays = [np.asarray(Image.open(p).convert("RGBA")) for p in paths]

    def cell_block(row, col):
        """全局行号 → 那一格的 alpha。唯一取格口，与内核的 `locate` 同一条换算。"""
        hit = sheet_layout.locate(manifest, row)
        if hit is None:
            raise KeyError("全局行 %s 没有归属" % row)
        idx, _, local = hit
        arr = arrays[idx]
        return arr[local * h : (local + 1) * h, col * w : (col + 1) * w, 3]

    orphans = [
        (name, r)
        for name, track in manifest["states"].items()
        for r in track["rows"]
        if sheet_layout.locate(manifest, r) is None
    ]
    rep.add(
        "行号都有段可归",
        "%d 个越界" % len(orphans),
        "0 个",
        not orphans,
        str(orphans[:3]),
    )
    if orphans:
        sys.exit("有状态引用的行落在所有段之外: %s" % str(orphans[:6]))

    size_rows = []
    size_ok = True
    for (f, _, n), arr in zip(segs, arrays):
        want = (cols * w, n * h)
        got = (arr.shape[1], arr.shape[0])
        size_ok = size_ok and got == want
        size_rows.append("%s %dx%d(应 %dx%d)" % (f, got[0], got[1], want[0], want[1]))
    rep.add(
        "图集尺寸（逐文件）",
        " / ".join(size_rows),
        "每张 = cols*w × 该段行数*h",
        size_ok,
        "%d 张分段存放" % len(segs) if len(segs) > 1 else "单张",
    )

    # 逐格：源帧存在性 + 尺寸 + 覆盖率
    missing, bad_size, empty, opaque_full = [], [], [], []
    coverage = {}
    for name, track in manifest["states"].items():
        for fidx, row in enumerate(track["rows"]):
            for col in range(cols):
                src = os.path.join(frames_dir, name, "f%02d_%02d.png" % (col, fidx))
                if not os.path.exists(src):
                    missing.append(src)
                    continue
                img = Image.open(src)
                if img.size != (w, h):
                    bad_size.append("%s=%s" % (src, img.size))
                block = cell_block(row, col)
                pct = 100.0 * float((block > ALPHA_THRESHOLD).mean())
                coverage[(row, col)] = pct
                if pct < COVERAGE_MIN_PCT:
                    empty.append("row%d col%d %.1f%%" % (row, col, pct))
                elif pct > COVERAGE_MAX_PCT:
                    opaque_full.append("row%d col%d %.1f%%" % (row, col, pct))

    rep.add("源帧齐全", "%d 格" % len(coverage), "%d 格" % (rows * cols), not missing, "; ".join(missing[:3]))
    rep.add("源帧尺寸 == cell", "全部 %dx%d" % (w, h), "%dx%d" % (w, h), not bad_size, "; ".join(bad_size[:3]))
    rep.add("无拍空格", "最低 %.1f%%" % min(coverage.values()), ">= %.0f%%" % COVERAGE_MIN_PCT, not empty, "; ".join(empty[:3]))
    rep.add("背景已抠透", "最高 %.1f%%" % max(coverage.values()), "<= %.0f%%" % COVERAGE_MAX_PCT, not opaque_full, "; ".join(opaque_full[:3]))

    # 锚点
    feet = manifest.get("anchor", {}).get("feet")
    ok_anchor = bool(feet) and 0 <= feet[0] <= w and 0 <= feet[1] <= h
    rep.add("anchor.feet 在帧内", str(feet), "x∈[0,%d] y∈[0,%d]" % (w, h), ok_anchor, "越界则内核判'不在帧内'并拒绝清单")

    # 第 15 项：挂点的**出处**。这条存在的理由是一条已经发生过的事故 —— 内核里那条"挂点必须
    # 落在帧内"的校验（manifest.rs）守的是 cat_shiro.pet.json 里三个手写从没量过的数，而八份
    # 烘出的 pet.json 的 outfit_anchors 全是 null（pack.py 当时根本没有产出它的路径）。
    # ⇒ "我给 X 加了校验"必须一起问"X 有没有生产者"，而生产者产了就要能被追到。
    #
    # 三个方向都查：清单有而 outfit.json 没有 ⇒ 红（手抄的数再也混不进产物）；
    # outfit.json 在而清单没写出该字段 ⇒ 也红（产了没接）；逐 slot 落在帧内；
    # 再加一条**方向 sanity**：head.y < neck.y < feet.y —— 帧内检查对 y 和 h−y 同样放行，
    # "整组挂点上下翻面"这种错现在没人抓得住。
    anchors = manifest.get("outfit_anchors") or {}
    outfit_path = os.path.join(frames_dir, "outfit.json")
    outfit = load_json(outfit_path) if os.path.exists(outfit_path) else None
    if anchors and outfit is None:
        rep.add(
            "outfit_anchors 有出处",
            "清单写了 %s，而 %s 不存在" % (sorted(anchors), outfit_path),
            "两者同时存在或同时不存在",
            False,
            "没有 outfit.json 就等于这几个数是手抄的 ⇒ 重跑 bake.py --outfit-measure-only 再 pack.py",
        )
    elif outfit is not None and not anchors:
        rep.add(
            "outfit_anchors 有出处",
            "%s 存在，而清单里没写出该字段" % outfit_path,
            "两者同时存在或同时不存在",
            False,
            "生产者产了、打包器没接（pack.py 的 load_outfit_anchors）；或那份 outfit.json 是旧批次的",
        )
    elif outfit is None:
        rep.add(
            "outfit_anchors 有出处",
            "清单与该文件都没有",
            "两者同时存在或同时不存在",
            True,
            "这只宠物没量挂点（合法：字段是 serde(default)，省略即'无配件'）",
        )
    else:
        reported = {k: v for k, v in sorted((outfit.get("anchor") or {}).items()) if v is not None}
        bad_range = [
            "%s=%s" % (slot, pair)
            for slot, pair in sorted(anchors.items())
            if not (0 <= pair[0] <= w and 0 <= pair[1] <= h)
        ]
        same = all(k in anchors and [int(round(v[0])), int(round(v[1]))] == list(anchors[k]) for k, v in reported.items())
        where = outfit.get("anchor_from") or ["?", "?", "?"]
        rep.add(
            "outfit_anchors 与出处逐位相符",
            "%s vs %s" % (dict(sorted(anchors.items())), reported),
            "整数化后相等且都在帧内",
            same and not bad_range,
            "越界项 %s；出处 cell=%s，取自状态 %s 第 %s 帧第 %s 列"
            % (bad_range or "无", outfit.get("cell"), where[0], where[1], where[2]),
        )
        # y 在帧内是"越大越低"（屏幕坐标）⇒ 头顶必须比脖子高、脖子必须比脚高。
        ys = {slot: pair[1] for slot, pair in anchors.items()}
        if feet:
            ys["feet"] = feet[1]
        chain = [("head", "neck"), ("neck", "feet")]
        inverted = [
            "%s.y=%s 不在 %s.y=%s 上方" % (a, ys[a], b, ys[b])
            for a, b in chain
            if a in ys and b in ys and not (ys[a] < ys[b])
        ]
        rep.add(
            "挂点上下序 head<neck<feet",
            " ".join("%s.y=%s" % (k, ys[k]) for k in ("head", "neck", "feet") if k in ys),
            "严格递增",
            not inverted,
            "; ".join(inverted) or "'落在帧内'对 y 与 h−y 同样放行 ⇒ 翻面那种错只有这条抓得住",
        )

    # 待机底边抖动：anchor 不等于底行（四足在俯视下腿投影低于原点），所以查帧间抖动。
    #
    # ⚠️ 比较轴必须是"同一朝向、跨帧"，不是"同一帧、跨朝向"。后者量的是 15° 俯视把
    # 前后脚投影到不同屏幕行的**固定透视差**（脚越靠前投影越低），模型站得一动不动
    # 也会有 2–3 px；按它判等于把"换个骨架"自动判成"脚在滑"。
    # 换轴后用三个已知样本标定（同一套 96px/16samples 烘焙）：
    #   占位小白（腿是刚体图元）      跨帧 0 px / 跨朝向 1 px
    #   太空猫参数化骨骼 idle         跨帧 2 px（开 --plant-feet）/ 4 px（不开）
    #   太空猫套现成人类 HumanDrunkIdle 跨帧 8 px
    # ⇒ 新轴仍然会红（剪辑那条就是），只是不再把投影差误判成抖动。
    #
    # 阈值单位是"格子的百分之几"，裸 px 会随格子漂（1 px 在 @96 是 1/96、在 @192 是 1/192），
    # 所以下面按 w/96 同比走。@192 重标定（2026-10-29 idle 子集实测）：老虎 **0 px**、兔子 **0 px**
    # —— 两只在 @96 也都是 0 px ⇒ 这条门禁的判定序没被提档改变，只是刻度跟着格子走。
    if "idle" in manifest["states"]:
        grid = {}
        for row in manifest["states"]["idle"]["rows"]:
            for col in range(cols):
                block = cell_block(row, col) > ALPHA_THRESHOLD
                ys = np.nonzero(block.any(axis=1))[0]
                grid[(row, col)] = int(ys.max()) if ys.size else -1
        by_col = {}
        for (row, col), y in grid.items():
            by_col.setdefault(col, []).append(y)
        frame_spread = {col: max(v) - min(v) for col, v in by_col.items()}
        worst = max(frame_spread.values())
        jitter_gate = IDLE_BOTTOM_JITTER_PX * w / 96.0
        by_row = {}
        for (row, col), y in grid.items():
            by_row.setdefault(row, []).append(y)
        face_spread = {row: max(v) - min(v) for row, v in by_row.items()}
        rep.add(
            "idle 底边帧间抖动",
            "最大 %d px (逐朝向 %s)" % (worst, dict(sorted(frame_spread.items()))),
            "<= %.0f px" % jitter_gate,
            worst <= jitter_gate,
            "同朝向跨帧；同帧跨朝向极差 %s 是俯视投影差，不算抖动" % dict(sorted(face_spread.items())),
        )

    # polygon.json（批3 起六检走本体/配件共用的那一份，见 check_polygon）
    check_polygon(rep, d, w, h, rows, cols, cell_block)

    # 15. sounds.json 引用检查（有则验，无 = 静默通过）。
    sounds_path = os.path.join(d, "sounds.json")
    if os.path.exists(sounds_path):
        sounds = load_json(sounds_path)
        refs = list(sounds.get("transitions", {}).values())
        for entries in sounds.get("beats", {}).values():
            refs.extend(e["sound"] for e in entries)
        missing_sounds = [r for r in refs if not os.path.exists(os.path.join(d, r))]
        bad_ext = [r for r in refs if not r.endswith(".ogg")]
        oversize = [r for r in refs if os.path.exists(os.path.join(d, r)) and os.path.getsize(os.path.join(d, r)) > 2 * 1048576]
        total_sound = sum(os.path.getsize(os.path.join(d, r)) for r in refs if os.path.exists(os.path.join(d, r)))
        rep.add(
            "sounds.json 引用文件存在",
            "%d 条引用 / %d 缺" % (len(refs), len(missing_sounds)),
            "0 缺",
            not missing_sounds,
            "; ".join(missing_sounds[:3]),
        )
        rep.add(
            "sounds.json 扩展名 .ogg",
            "%d 条非 .ogg" % len(bad_ext),
            "0 条",
            not bad_ext,
            "; ".join(bad_ext[:3]),
        )
        rep.add(
            "单文件 < 2 MB / 目录 < 16 MB",
            "最大 %.1f MB / 合计 %.1f MB" % (
                max((os.path.getsize(os.path.join(d, r)) / 1048576 for r in refs if os.path.exists(os.path.join(d, r))), default=0),
                total_sound / 1048576,
            ),
            "单 <2 MB, 总 <16 MB",
            not oversize and total_sound <= 16 * 1048576,
            "; ".join(oversize[:3]),
        )

    # 体积与内存。4 MiB 那道闸的归属 = **逐文件**（分段存放时并集没有意义：装载方是一张一张
    # 读进来的，而 §3.5 那条预算说的就是"一个文件不许把内存吃穿"）。
    sizes = [(f, os.path.getsize(p)) for (f, _, _), p in zip(segs, paths)]
    worst = max(n for _, n in sizes)
    total_bytes = sum(n for _, n in sizes)
    rep.add(
        "图集体积（逐文件）",
        " / ".join("%s=%.1f KB" % (f, n / 1024) for f, n in sizes),
        "每张 <= %.1f MB" % (SHEET_BYTES_LIMIT / 1048576),
        worst <= SHEET_BYTES_LIMIT,
        "§3.5 门禁按文件判；%d 张合计 %.1f KB" % (len(sizes), total_bytes / 1024),
    )
    decoded_mb = cols * w * rows * h * 4 / 1048576
    full_mb = cols * w * FULL_GRID_ROWS * h * 4 / 1048576
    rss_mb, err = measure_rss_mb(paths)
    rep.add(
        "解码总字节（算术）",
        "%.3f MB" % decoded_mb,
        "—",
        True,
        "全部 %d 张常驻 = %dx%d × %d 行 × 4 B；本轮 %d 行 → 全量 %d 行外推 %.2f MiB"
        % (len(segs), cols * w, h, rows, rows, FULL_GRID_ROWS, full_mb),
    )
    if rss_mb is None:
        rep.add("解码驻留 RSS 实测", "测不了: %s" % err, "<= %.0f MB 的 %4.0f%%" % (RSS_BUDGET_MB, 100 * full_mb / RSS_BUDGET_MB), False)
    else:
        rep.add(
            "解码驻留 RSS 实测",
            "%.1f MB（含解释器）" % rss_mb,
            "全量应 <= %.1f MB (%.1f%%)" % (RSS_BUDGET_MB, 100 * full_mb / RSS_BUDGET_MB),
            full_mb <= RSS_BUDGET_MB,
            "Python 解释器本身占大头，宠物进程只看外推值",
        )

    # 标题打的是**这份产物的盖章**，不是 `--pet` 那个命令行参数：`--dir` 模式下 `--pet` 留在默认值
    # `cat_shiro`，于是给老虎/兔子/太空猫跑的每一轮报告顶上都写着 `validate: cat_shiro` —— 六份错章
    # 产物能藏这么久，这行也有份（它让"名字"这件事没有出处，看着就像工具自己的口音）。
    stamped = manifest.get("slug", "?")
    print("## validate: %s\n" % stamped)
    if args.pet and args.pet != stamped:
        print("> ⚠️ `--pet` 给的是 %s，而 %s 里的产物盖章是 %s ⇒ 这两个不是同一只。\n"
              % (args.pet, d, stamped))
    print("| 项 | 实测 | 门禁 | 判定 | 备注 |")
    print("|---|---|---|---|---|")
    for name, measured, gate, mark, note in rep.rows:
        print("| %s | %s | %s | %s | %s |" % (name, measured, gate, mark, note))
    print()
    if rep.failed:
        print("VALIDATE 失败")
        sys.exit(1)
    print("VALIDATE 全绿")


main()

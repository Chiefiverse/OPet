"""把 bake.py 烘出的 PNG 帧拼成图集，并生成 pet.json 与 polygon.json。

用法：
    python3 tools/pack.py --pet cat_shiro
    python3 tools/pack.py --accessory cap_blue --slot head --body <本体>/pet.json \
                          --frames <配件帧目录> --out <配件产物目录> \
                          --body-frames <本体帧目录>        # 可选：把"同一台相机"钉成硬拒绝
    python3 tools/pack.py --repolygon <产物目录>   # 只重出 polygon.json（schema v2 真 runs），像素不动

行布局的唯一事实源是 `crates/petcore/assets/cat_shiro.pet.json`（那份被
assets_scheduler.rs 的测试钉着）。本脚本按 fixture 的状态顺序，把**已烘出帧**的状态
依次分配到物理行 0..N；所以只烘 idle 时得到 grid.rows=4 的合法子集清单，补烘更多状态
后行号自动前移，不需要在两个语言里各维护一份表。

`--accessory` 那条路径**不用 fixture、也不自派行号**：它抄 `--body` 那份本体清单的
`grid` 与逐状态 `rows/fps/loop`，并把帧贴到本体的**物理行号**上。理由是 D16 路线 B 的
地基（`accessory.rs::validate_against`）要求配件的 `rows` 与本体**逐位相等**，而自派行号
会让一份不从 `idle` 起的配件产出一张过不了那条校验的清单。

⚠️ 但**字段逐位相等不等于相机相等**：`--body-frames` 补的正是那一格，它比两批各自
`frames/meta.json` 的 `feet_px`（本项目唯一不可伪造的相机指纹，同 `bake.py` 测量轮那条
红线②），逐位不等就在写任何产物之前拒绝。不给这个参数则退回"只打印两个数、不判红"。

**dance 追加轨（§6.1.26 ⑱）**：fixture 里永远没有 dance —— 它是产物层组合，不是行布局事实源。
`--dance-frames N` 与 `frames/dance/`（8×N 帧）两者同时在场才追加，行号恒排底盘之后（40..40+N−1），
底盘 0..39 逐位不动；dance 在场时自动分段（底盘恒一张 + 舞蹈每 ≤42 行一张，`--split-rows` 可显式
给逗号分隔的全局边界覆盖）。`--beats "dance=0,8" --beat-sound sfx_dance.ogg` 产**只含 beats**的
sounds.json（不产 transitions：除了跳舞别处不加声音）。
"""

import argparse
import json
import os
import sys

import numpy as np
from PIL import Image

import sheets as sheet_layout

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)
FIXTURE = os.path.join(REPO, "crates", "petcore", "assets", "cat_shiro.pet.json")

FACING_COLUMNS = 8  # manifest.rs 的 FACING_COLUMNS，硬校验
ALPHA_THRESHOLD = 8  # 与 polygon.json、validate.py 同一口径
MAX_SHEET_PX = 8192  # manifest.rs 的 MAX_SHEET_PX：**逐张**校验的上限（§6.1.27）
SHEET_BYTES_LIMIT = 4 * 1024 * 1024  # 与 validate.py / manifest.rs 同源：逐张编码体积顶


def premul(a):
    """预乘后的 RGB，装载方的视角。`atlas.rs` 装载时把直通 alpha 转成预乘 BGRA，
    而 libwebp 的编码路径自己就预乘一次 ⇒ **全透明格（a=0）的 RGB 会被归零**，
    这批字节差在 source-over 下零贡献、命中测试又只看 alpha ⇒ 不是像素漂移。
    所以"切开的两张拼回来 == 原张"这条自校验只能比**预乘后**，比原始 RGBA 会假红。
    """
    return a[..., :3].astype(np.int32) * a[..., 3:4]

# catalog.rs::Slot 的六个变体（serde(rename_all = "lowercase")）。写不存在的挂点在 Rust 侧是
# 解析失败，而这里先拒能给出"你写了什么、合法的是哪六个"这句话，而不是 serde 的字段错误。
# ⚠️ 这张表与 `schema.sql` 的 `accessories.slot` CHECK、`catalog.rs::Slot::ALL` 是三处同源，
# 加第七值必须三处一起动（v2 加 'feet' 那一次就是这三处 + 一条建表迁移）。
ACCESSORY_SLOTS = ("head", "face", "neck", "back", "hand", "feet")


def load_fixture():
    with open(FIXTURE, encoding="utf-8") as fh:
        return json.load(fh)


def load_meta(frames_dir):
    path = os.path.join(frames_dir, "meta.json")
    if not os.path.isdir(frames_dir):
        sys.exit("帧目录不存在，先跑 bake.py: %s" % frames_dir)
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def discover_states(frames_dir, fixture, dance_frames=0):
    """按 fixture 顺序返回 (状态名, 帧数)，只含帧目录里真存在的状态。

    dance 是**工具层追加轨**（§6.1.26 ⑱）：fixture 里永远没有它，行表由
    `frames/dance/` 目录与 `--dance-frames` **两者同时在场**才追加（追加在键序末尾，
    底盘 0..39 逐位不动）。目录在而参数缺（或反之）= 半只舞，点名退出——
    清单行表与像素数不许有一个事实源缺席。
    """
    found = []
    for name in fixture["states"]:
        d = os.path.join(frames_dir, name)
        if not os.path.isdir(d):
            continue
        frames = sorted(f for f in os.listdir(d) if f.endswith(".png"))
        if not frames:
            continue
        expected = len(fixture["states"][name]["rows"])
        if len(frames) % FACING_COLUMNS != 0:
            sys.exit("状态 %s 的帧数 %d 不是 8 的倍数（每帧一个朝向列）" % (name, len(frames)))
        per_frame = len(frames) // FACING_COLUMNS
        if per_frame != expected:
            sys.exit("状态 %s 烘了 %d 帧，fixture 声明 %d 帧" % (name, per_frame, expected))
        found.append((name, per_frame))
    dance_dir = os.path.join(frames_dir, "dance")
    dance_on_disk = (
        len([f for f in os.listdir(dance_dir) if f.endswith(".png")])
        if os.path.isdir(dance_dir)
        else 0
    )
    if dance_on_disk and not dance_frames:
        sys.exit(
            "frames/dance/ 有 %d 帧却没给 --dance-frames ⇒ 半只舞不能打（清单行表与像素数必须同源，⑱）"
            % dance_on_disk
        )
    if dance_frames and not dance_on_disk:
        sys.exit(
            "--dance-frames %d 给了，但 %s 下面没有烘出的帧 ⇒ 这个旗没有作用对象"
            % (dance_frames, dance_dir)
        )
    if dance_frames:
        if dance_on_disk % FACING_COLUMNS != 0:
            sys.exit(
                "dance 的帧数 %d 不是 %d 的倍数（每帧一个朝向列）" % (dance_on_disk, FACING_COLUMNS)
            )
        if dance_on_disk // FACING_COLUMNS != dance_frames:
            sys.exit(
                "dance 烘了 %d 帧（每朝向 %d），与 --dance-frames %d 不符 ⇒ 整档重烘齐或改参数"
                % (dance_on_disk, dance_on_disk // FACING_COLUMNS, dance_frames)
            )
        found.append(("dance", dance_frames))
    if not found:
        sys.exit("没找到任何已烘帧，先跑 bake.py")
    if "idle" not in [n for n, _ in found]:
        sys.exit("缺少 idle 状态，宠物无法待机（内核也会拒绝）")
    return found


def read_cell(frames_dir, state, col, frame):
    path = os.path.join(frames_dir, state, "f%02d_%02d.png" % (col, frame))
    if not os.path.exists(path):
        sys.exit("缺帧: %s" % path)
    img = Image.open(path)
    return img


def build_sheet(states, frames_dir, cell):
    rows = sum(n for _, n in states)
    sheet = Image.new("RGBA", (FACING_COLUMNS * cell, rows * cell), (0, 0, 0, 0))
    row_map = {}
    cursor = 0
    placed = 0
    for name, n in states:
        row_map[name] = list(range(cursor, cursor + n))
        for frame in range(n):
            for col in range(FACING_COLUMNS):
                img = read_cell(frames_dir, name, col, frame)
                if img.size != (cell, cell):
                    sys.exit("帧 %s 尺寸 %s != cell %d" % (name, img.size, cell))
                sheet.paste(img, (col * cell, (cursor + frame) * cell))
                placed += 1
        cursor += n
    return sheet, row_map, placed


def column_runs(alpha):
    """逐列把不透明像素切成**连续段**，每列可多条 `[x, y0, y1]`（闭区间，按 (x, y0) 升序）。

    v2 之前这里是每列一条 `min..max` 包络 ⇒ 列内透明缝被运行时当成可命中区
    （tiger 实测包络面积里 9.0% 是透明像素）。段与段之间至少隔 1 个空行（`diff > 1`
    才断），所以产物天然满足 validate 的"列内 y0 严格升且不重叠"。
    """
    mask = alpha > ALPHA_THRESHOLD
    runs = []
    for x in range(mask.shape[1]):
        ys = np.nonzero(mask[:, x])[0]
        if not ys.size:
            continue
        breaks = np.nonzero(np.diff(ys) > 1)[0]
        starts = np.concatenate(([0], breaks + 1))
        ends = np.concatenate((breaks, [ys.size - 1]))
        for s, e in zip(starts, ends):
            runs.append([int(x), int(ys[s]), int(ys[e])])
    return runs


def build_polygon(arr, cell_w, cell_h, rows):
    """polygon.json 的**唯一**生产者（本体/配件/--repolygon 三处共用一把尺）。

    `rows` = 全局逻辑行号的迭代（升序，与 sheet 的行号空间同一套，§6.1.27 裁决 1）；
    `arr` = 整张（或全部段叠回的）RGBA 数组。schema v2：`runs` 取代 `spans`（改名是有意的
    ——留着旧名就等于允许老读者静默读到包络），`alpha_threshold` 由 Rust 读侧真比对。
    """
    frames = []
    for row in rows:
        for col in range(FACING_COLUMNS):
            block = arr[
                row * cell_h : (row + 1) * cell_h, col * cell_w : (col + 1) * cell_w, 3
            ]
            frames.append({"row": int(row), "col": int(col), "runs": column_runs(block)})
    return {
        "schema": 2,
        "cell": {"w": int(cell_w), "h": int(cell_h)},
        "alpha_threshold": ALPHA_THRESHOLD,
        "frames": frames,
    }


def load_outfit_anchors(frames_dir, cell):
    """读 <frames>/outfit.json 的 col 0 读数，写成清单里的 outfit_anchors。

    schema 是 `HashMap<String,[f32;2]>` —— 每个 slot 只有一对数、没有朝向维 ⇒ 只能对一个格子。
    这里选 col 0（`Facing::East`），与 `anchor.feet` 同一个约定（那也是 columns[0] 的读数），
    完整的八列 × 逐行数组留在 outfit.json 里，那才是事实源。值为 null 的 slot 直接不放
    （没有几何来源的挂点写进去就是魔数）。
    """
    path = os.path.join(frames_dir, "outfit.json")
    if not os.path.isfile(path):
        return {}
    with open(path, encoding="utf-8") as fh:
        data = json.load(fh)
    if data.get("cell") != cell:
        sys.exit(
            "outfit.json 记录的是 cell=%s，而这次的帧是 cell=%d ⇒ 那批挂点是在另一档格子上量的，"
            "写进清单会当场被内核的『挂点必须落在帧内』拒掉或放行错值。重跑 --outfit-measure-only。"
            % (data.get("cell"), cell)
        )
    anchors = {}
    for slot, pair in sorted((data.get("anchor") or {}).items()):
        if pair is None:
            continue
        point = [int(round(pair[0])), int(round(pair[1]))]
        if not (0 <= point[0] <= cell and 0 <= point[1] <= cell):
            sys.exit("挂点 %s=%s 不在 %dx%d 帧内，内核会拒绝（出处 %s）" % (slot, point, cell, cell, path))
        anchors[slot] = point
    if anchors:
        origin = data.get("anchor_from") or ["?", 0, 0]
        print(
            "PACK 挂点出处：%s（%s 取自状态 %s 第 %d 帧第 %d 列；其余 slot 无几何来源，省略）"
            % (
                path,
                " ".join("%s=%s" % kv for kv in sorted(anchors.items())),
                origin[0],
                origin[1],
                origin[2],
            )
        )
    return anchors


def load_body_manifest(path):
    """读**本体**的 `pet.json` —— 配件清单里 `grid` 与逐状态 `rows/fps/loop` 的唯一事实源。

    这份文件是 `AccessoryManifest::validate_against` 的另一侧，所以它自己必须先是一份**本体**
    清单：配件清单刻意没有 `anchor`/`facing`/`input_polygon`（那两个事实源正是 §9.2 第 17 条
    那次挂点账的成因），拿"有没有 `anchor.feet`"就分得开这两类文件，而它们的其他字段几乎同形。
    """
    if not os.path.isfile(path):
        sys.exit(
            "本体清单不存在: %s ⇒ --body 要的是不带 --accessory 那次 pack.py 产出的 pet.json" % path
        )
    with open(path, encoding="utf-8") as fh:
        body = json.load(fh)

    def bad(msg):
        sys.exit("--body %s: %s" % (path, msg))

    if "slot" in body:
        bad("这份清单有 slot ⇒ 它是一份**配件**清单，而 --body 要的是本体那份 pet.json")
    if not body.get("slug"):
        bad(
            "缺少 slug（或它是空串）⇒ 本体清单的内核校验同样要求 slug 非空（manifest.rs），"
            "而配件的 fits 默认就是抄它；没有 slug 就只能瞎写一个名字，那正是 11-03 那条空转门禁的形状"
        )
    anchor = body.get("anchor") or {}
    if "feet" not in anchor:
        bad("缺少 anchor.feet ⇒ 这不是本体清单（本体必须有脚锚），或者它没经过内核校验")
    grid = body.get("grid") or {}
    for k in ("cols", "rows", "w", "h"):
        if not isinstance(grid.get(k), int):
            bad("grid.%s 缺失或不是整数: %r" % (k, grid.get(k)))
    if grid["cols"] != FACING_COLUMNS:
        bad(
            "grid.cols=%d 而内核的 FACING_COLUMNS=%d ⇒ 本体清单自己就不合法，抄它产出的配件清单只会一样不合法"
            % (grid["cols"], FACING_COLUMNS)
        )
    if grid["w"] != grid["h"]:
        bad("grid 非方格 %dx%d ⇒ 本脚本两边都按一个 cell 数算" % (grid["w"], grid["h"]))
    states = body.get("states") or {}
    if "idle" not in states:
        bad("states 里没有 idle ⇒ 这份本体清单过不了内核校验（accessory.rs 的比对也要求有 idle 可比）")
    for name, track in states.items():
        rows = track.get("rows") or []
        if not rows:
            bad("状态 %s 的 rows 为空" % name)
        if max(rows) >= grid["rows"]:
            bad(
                "状态 %s 引用行 %d 越界（本体自己的 grid.rows=%d）⇒ 抄过去会产出一份同样越界的配件清单"
                % (name, max(rows), grid["rows"])
            )
    return body


def check_same_camera(acc_meta, frames_dir, body_frames):
    """把"两张图集由**同一台相机**烘出"从一句打印变成产任何文件之前的硬拒绝（`--body-frames`）。

    为什么字段相等不够：`AccessoryManifest::validate_against` 比的全是**清单字段**（grid、逐状态
    rows 逐位、fps、loop、fits），而"同一 `(row, col)` 是屏幕上同一块矩形"这件事真正依赖的是
    **产出那两批像素的相机**。配件那批若用漂移的相机烘、而这里又照抄本体的行表，两份清单可以
    逐字段一致而图集逐格对不齐 ⇒ 现有门禁一条都不会红，屏上则是一顶歪帽子（漂移若跟着朝向列变，
    侧视两列几乎对而正脸/背面歪，那种错人眼只看一列会看漏）。

    比的是 `meta.json` 里的 `feet_px` 而不是各个旋钮：`ortho_scale`/`target_z`/`face_rot_z`/模型
    归一化任何一条漂了都会改这个投影 ⇒ 一个数盖住全部来源，这也是本项目唯一不可伪造的相机指纹
    （`bake.py` 的测量轮红线②用的就是它，同一条 `!=` 断言）。⚠️ 它是 **rest pose** 下的量 ⇒ 这条
    守的是相机，不守姿态表（姿态表由行表逐位相等 + "整档重烘齐"那两条守着）。
    """
    path = os.path.join(body_frames, "meta.json")
    if not os.path.isfile(path):
        sys.exit(
            "--body-frames %s 下面没有 meta.json ⇒ 没法比相机。那个目录要的是**产出本体那批像素的"
            "那一次** bake.py 的帧目录（脚锚投影记在它 meta.json 的 feet_px 里），不是 pet.json 所在那层。"
            % body_frames
        )
    with open(path, encoding="utf-8") as fh:
        recorded = json.load(fh)
    want = recorded.get("feet_px")
    got = acc_meta.get("feet_px")
    if want is None:
        sys.exit(
            "%s 没记 feet_px ⇒ 本体那一批比不出相机（那是这个字段存在之前烘的，或不是 "
            "bake.py 现在这条路径产的）。要么换成有 feet_px 的那批，要么去掉 --body-frames 退回只打印。"
            % path
        )
    if got is None:
        sys.exit(
            "%s 没记 feet_px ⇒ 配件这批不是 bake.py --outfit-only 产的（那个字段由它写 "
            "meta 时投影）。没有可比的出处就别产这份产物。" % os.path.join(frames_dir, "meta.json")
        )
    if list(got) != list(want):
        sys.exit(
            "相机忠实性断言失败：配件批次把脚锚投到 %s（%s），而本体批次投到 %s（%s）。\n"
            "  ⇒ 两批像素不是同一台相机产的（model / face_rot_z / ortho_scale / target_z / cell 里"
            "至少一条漂了），此时逐格叠加的偏移**不恒为 0**，屏上配件会画在错位处而清单字段依然全对。\n"
            "  本次拒绝不写任何产物：用与本体那批相同的旋钮重跑 bake.py --outfit-only，或换本体批次。"
            % (got, os.path.join(frames_dir, "meta.json"), want, path)
        )
    print(
        "PACK 相机忠实性通过：两批 feet_px 逐位相等 %s（配件 %s / 本体 %s）⇒ 同一台相机，"
        "逐格叠加的偏移才真的是 0"
        % (got, frames_dir, body_frames)
    )


def discover_accessory_states(frames_dir, body):
    """按**本体清单**的状态顺序返回 [(状态名, 帧数)]，只含帧目录里真存在的状态。

    与本体路径那两条的区别都得是有意的：① 不要求 `idle`（配件允许只覆盖一部分状态，
    `accessory.rs` 模块头第 2 条）；② 帧数必须**等于本体那一档的行数**，一半都不行 ——
    见那句报错。
    """
    found = []
    declared = set(body["states"])
    for name in sorted(
        d for d in os.listdir(frames_dir) if os.path.isdir(os.path.join(frames_dir, d))
    ):
        if name not in declared:
            print(
                "PACK 提示：%s/%s 不在本体清单的 states 里 ⇒ 这一档不进配件清单"
                "（硬写进去会被 validate_against 以『声明了本体没有的状态』拒掉）"
                % (frames_dir, name)
            )
    for name, track in body["states"].items():
        d = os.path.join(frames_dir, name)
        if not os.path.isdir(d):
            continue
        frames = sorted(f for f in os.listdir(d) if f.endswith(".png"))
        if not frames:
            sys.exit(
                "状态目录 %s 里一张 PNG 都没有 ⇒ 要么删掉这个空目录（= 这一档不覆盖），要么把帧烘齐；"
                "pack 不替人猜你想不想覆盖它" % d
            )
        want = len(track["rows"])
        if len(frames) % FACING_COLUMNS:
            sys.exit(
                "状态 %s 的帧数 %d 不是 %d 的倍数（每帧一个朝向列）" % (name, len(frames), FACING_COLUMNS)
            )
        got = len(frames) // FACING_COLUMNS
        if got != want:
            sys.exit(
                "状态 %s 烘了 %d 帧，而本体清单 %s 声明 %d 帧 ⇒ 整档重烘齐，或者把这个状态目录删掉。\n"
                "    为什么半档不行：抄过去的行表是本体那 %d 行，缺的帧在图集里就是全透明格 ⇒\n"
                "    那一帧配件凭空消失，而两份清单的 rows 仍然逐位相等 ⇒ 现有门禁一条都不会红。"
                % (name, got, track["rows"], want, want)
            )
        found.append((name, got))
    if not found:
        sys.exit(
            "帧目录 %s 里没有任何一档能对上本体清单的 states ⇒ 这一批帧烘的是别的宠物，"
            "或者 --state 给全跳过了" % frames_dir
        )
    return found


def build_accessory_sheet(states, frames_dir, cell, body):
    """把配件帧贴到**本体的物理行号**上 ⇒ 两边同一 `(row, col)` 就是屏幕上同一块矩形。

    这条路径**不复用** `build_sheet`：那个的 `row_map[name] = list(range(cursor, cursor + n))`
    是顺序自派行号，对"从 idle 起排"的本体子集是对的，对配件则是错的 —— 一顶只在 `walk` 烘过的
    帽子会被分到第 0 行，而本体清单写着第 4–11 行，于是那份清单过不了 `validate_against`
    （或者更糟：过得了，因为它抄的是自派的那份）。行号在这里不是排版细节，是那条校验的全部内容。
    """
    row_map = {name: list(body["states"][name]["rows"]) for name, _ in states}
    grid_rows = 1 + max(row for rows in row_map.values() for row in rows)
    sheet = Image.new("RGBA", (FACING_COLUMNS * cell, grid_rows * cell), (0, 0, 0, 0))
    placed = 0
    for name, n in states:
        for frame in range(n):
            row = row_map[name][frame]
            for col in range(FACING_COLUMNS):
                img = read_cell(frames_dir, name, col, frame)
                if img.size != (cell, cell):
                    sys.exit("帧 %s 尺寸 %s != cell %d" % (name, img.size, cell))
                sheet.paste(img, (col * cell, row * cell))
                placed += 1
    return sheet, row_map, grid_rows, placed


def pack_accessory(args):
    """`--accessory` 那一档：产 `accessory.json` + `sheet.webp` + `polygon.json` 三件同目录的产物。

    同目录不是风格问题：`app.rs::load_accessory` 把后两件硬写成清单的兄弟路径
    （`dir.join("sheet.webp")` / `dir.join("polygon.json")`），分开放就是"清单加载成功而装备失败"。
    """
    body = load_body_manifest(args.body)
    # `fits` 的默认 = **`--body` 那份清单上的 slug**，而 2026-11-04 起那个章是本体真的身份
    # （见 `main()` 里"本体身份 = --pet"那一段）。这条在 11-03 之前是**空转门禁**：八份本体产物
    # 全被盖成 fixture 的 `cat_shiro` ⇒ 一顶为老虎烘的帽子章上也写着 cat_shiro，于是它对今天
    # 四只模型之间的错配一个都拦不住（`accessory.rs::validate_against` 那句"这件配件不是为这只
    # 宠物烘的"永远不会响）。
    #
    # 这道判断放在**任何磁盘写入与逐格解码之前**：它只读两个字符串，而它拒的是"这份清单刚被
    # 要求抄它、刚被要求与它同相机，产出后却必然在装载那一刻被内核拒掉"。付完 320 格再被告知
    # 就是 `--cell` 那条"一行就能判出来的错先付装载代价"的同一种浪费。
    fits = [s.strip() for s in args.fits.split(",") if s.strip()] or [body["slug"]]
    if body["slug"] not in fits:
        sys.exit(
            "--fits %s 不含 --body 那一只 %r ⇒ 这份清单刚被要求抄它、刚被要求与它同相机，\n"
            "    而产出的配件在装载那一刻必然被 `validate_against` 拒掉。要么去掉 --fits 用默认，\n"
            "    要么把 %r 写进去（真的要多本体通用就逐个列全）。\n"
            "    注意这一拒同时也是「本体那份章可能是错的」的信号：先 grep 一下 %s 里的 slug。"
            % (fits, body["slug"], body["slug"], args.body)
        )
    out_dir = args.out or os.path.join(REPO, "assets", "accessories", args.accessory)
    frames_dir = args.frames or os.path.join(out_dir, "frames")
    os.makedirs(out_dir, exist_ok=True)

    meta = load_meta(frames_dir)
    cell = meta["cell"]["w"]
    if meta["cell"]["h"] != cell:
        sys.exit("meta.json 的 cell 非方格: %s" % meta["cell"])
    if cell != body["grid"]["w"]:
        sys.exit(
            "配件批次烘在 cell=%d 上，而本体 %s 的 grid.w=%d ⇒ 同一格不是同一块矩形，逐格叠加的偏移"
            "不再是 0（内核那条『格子不一致』的校验会拒绝装备）。用同一次 --cell 重烘配件，或换本体清单。"
            % (cell, args.body, body["grid"]["w"])
        )
    if not meta.get("outfit_only"):
        sys.exit(
            "%s 这批帧不是配件图集：meta.json 里 outfit_only=%r。\n"
            "    ⇒ 那是「帽子烘进本体像素」那一批（路线 A），它每一格里已经有身体，叠在本体上等于画两遍身体。\n"
            "    要产配件图集就重跑 bake.py 并把 --outfit-only 一起给（它 hide_render 藏载体，只渲配件）。"
            % (os.path.join(frames_dir, "meta.json"), meta.get("outfit_only"))
        )
    cols = sorted(meta.get("columns") or [])
    if cols != list(range(FACING_COLUMNS)):
        sys.exit(
            "这批配件帧只渲了朝向列 %s，而清单按 grid.cols=%d 产出 ⇒ 缺的列在图集里是全透明格，"
            "那几个朝向上配件会直接消失，没有任何门禁会报。重跑 bake.py，别给 --facing 限制（默认八列齐）。"
            % (cols, FACING_COLUMNS)
        )

    # 相机比对放在**读帧与写文件之前**：它拒的是"这批帧根本没有可比的本体批次"，那种事不该先付
    # 一遍 320 格解码与拼 sheet 的代价才被告知（同 `--cell` 那条"一行就能判出来的错先付装载代价"）。
    if args.body_frames:
        check_same_camera(meta, frames_dir, args.body_frames)

    states = discover_accessory_states(frames_dir, body)
    sheet, row_map, grid_rows, placed = build_accessory_sheet(states, frames_dir, cell, body)
    if grid_rows > body["grid"]["rows"]:
        sys.exit(
            "配件图集要 %d 行，而本体清单只有 %d 行 ⇒ 抄来的行号越过了本体自己的图集。"
            "这份本体清单没过内核校验（`Manifest::validate` 要求 max(rows) < grid.rows），先修它。"
            % (grid_rows, body["grid"]["rows"])
        )

    # 配件**自身**永远是单张：`ACCESSORY_MAX_FORMAT = 2`（accessory.rs）。⚠️ 这里绝不能抄
    # `body["format"]` —— 分段本体（format 3）会产出一份自检即被拒的配件清单（产出自杀）。
    # 单张顶 = MAX_SHEET_PX/grid.h；真撞到那天才开"配件分段装载"批（登记在 manifest.rs 常量旁）。
    if grid_rows * cell > MAX_SHEET_PX:
        sys.exit(
            "配件图集要 %d 行 × %d px = %d > MAX_SHEET_PX %d ⇒ 单张装不下。"
            "这正是**配件分段装载批（B）的登记触发条件**：先拍板，不要现场放宽。"
            % (grid_rows, cell, grid_rows * cell, MAX_SHEET_PX)
        )

    # 配件清单**刻意没有** anchor / facing / input_polygon / outfit_anchors 四样：定位与朝向全部
    # 借用本体的（两张图集同一台相机 ⇒ 同一个锚点），自己存一份就是第二个事实源。
    manifest = {"format": 2, "slug": args.accessory}
    if args.display_name:
        manifest["display_name"] = args.display_name
    manifest["slot"] = args.slot
    # `fits` 与"必须含本体 slug"那道拒绝都在函数开头（读两个字符串就能判，不该付解码代价）。
    manifest["fits"] = fits
    manifest["sheet"] = "sheet.webp"
    manifest["grid"] = {"cols": FACING_COLUMNS, "rows": grid_rows, "w": cell, "h": cell}
    manifest["states"] = {
        name: {
            "rows": row_map[name],
            "fps": body["states"][name]["fps"],
            "loop": bool(body["states"][name].get("loop", False)),
        }
        for name, _ in states
    }

    sheet_path = os.path.join(out_dir, "sheet.webp")
    sheet.save(sheet_path, format="WEBP", lossless=True, quality=90)

    arr = np.asarray(sheet)
    poly = build_polygon(
        arr,
        cell,
        cell,
        [row_map[name][frame] for name, n in states for frame in range(n)],
    )

    manifest_path = os.path.join(out_dir, "accessory.json")
    with open(manifest_path, "w", encoding="utf-8") as fh:
        json.dump(manifest, fh, ensure_ascii=False, indent=2)
        fh.write("\n")
    with open(os.path.join(out_dir, "polygon.json"), "w", encoding="utf-8") as fh:
        json.dump(poly, fh, ensure_ascii=False)

    webp_bytes = os.path.getsize(sheet_path)
    decoded = FACING_COLUMNS * cell * grid_rows * cell * 4
    print(
        "PACK 配件 %s(slot=%s fits=%s): %d 状态 %s / %d 格 → sheet %dx%d，行号抄自 %s"
        % (
            args.accessory,
            args.slot,
            ",".join(manifest["fits"]),
            len(states),
            ",".join(n for n, _ in states),
            placed,
            FACING_COLUMNS * cell,
            grid_rows * cell,
            args.body,
        )
    )
    print(
        "PACK 逐状态行表（必须与本体逐位相等 ⇒ validate_against 的那五条比对才有的可比）：%s"
        % " ".join("%s=%s" % (n, row_map[n]) for n, _ in states)
    )
    # 相机出处的两种口径要分得开：给了 --body-frames ⇒ 上面已经按**两批各自的 feet_px**（浮点）
    # 逐位比过并可能已经拒绝；没给 ⇒ 这里只能拿本体的 `anchor.feet`（那是 pack.py 把 feet_px
    # int(round()) 之后的值）并排打出来，那两个数**本来就不该相等**，所以它不是判据、只是线索。
    if args.body_frames:
        print("PACK 相机出处已由 --body-frames %s 逐位校验过 ⇒ 上面那行「忠实性通过」是结论" % args.body_frames)
    else:
        print(
            "PACK 相机出处**只打印、没判红**（没给 --body-frames）：配件批次 feet_px=%s（%s）/ 本体清单"
            " anchor.feet=%s（%s，已 round 过所以不可逐位比）。⇒ 两份清单字段全对而两批像素不是同一台"
            "相机烘的，现有门禁一条都不会红，屏上是一顶歪帽子。要把它钉成拒绝就加 "
            "--body-frames <本体批次 frames>"
            % (meta.get("feet_px"), os.path.join(frames_dir, "meta.json"),
               body["anchor"]["feet"], args.body)
        )
    print(
        "PACK sheet.webp = %d B (%.1f KB)，解码后 RGBA = %.3f MB"
        % (webp_bytes, webp_bytes / 1024, decoded / 1048576)
    )
    print("PACK → %s（accessory.json + sheet.webp + polygon.json，三件必须同目录）" % out_dir)


def repolygon(dir_path):
    """`--repolygon`：从**在册** sheet + 清单只重出 polygon.json（schema v2），别的文件一字不碰。

    存在的理由 = 配件帧源与配方参数已不在盘上（2026-11-30 侦察实证：20/20 件无 `frames/`，
    `--outfit-anchor` 从未落盘）⇒ `--accessory` 重打路线不可行，而 polygon 只由 sheet 的
    alpha 通道决定 ⇒ 从产物本身重算是唯一不依赖已丢事实源的路线。parity 前提已在册验证过：
    31/31 件按 `alpha > 8` 从盘上 sheet 现算的每列包络与在册 v1 polygon 逐格逐位相等。
    像素不变 ⇒ sheet/pet.json 的 sha 必须原样（S7 用 `sha256sum -c` 当硬证）。
    """
    manifest_path = None
    for name in ("pet.json", "accessory.json"):
        cand = os.path.join(dir_path, name)
        if os.path.exists(cand):
            manifest_path = cand
            break
    if manifest_path is None:
        sys.exit("--repolygon %s：目录里没有 pet.json 也没有 accessory.json ⇒ 不是产物目录" % dir_path)
    with open(manifest_path, encoding="utf-8") as fh:
        manifest = json.load(fh)

    problems = sheet_layout.check(manifest)
    if problems:
        sys.exit("--repolygon %s：清单分段描述不可用: %s" % (dir_path, "; ".join(problems)))
    grid = manifest["grid"]
    cell_w, cell_h = int(grid["w"]), int(grid["h"])
    cols = int(grid["cols"])
    total_rows = int(grid["rows"])
    if cols != FACING_COLUMNS:
        sys.exit("--repolygon %s：grid.cols=%d != %d" % (dir_path, cols, FACING_COLUMNS))

    # 逐段解码叠回全高（分段只是存放，行号空间全局连续，§6.1.27 裁决 1）
    segs = sheet_layout.segments(manifest)
    planes = []
    expect_base = 0
    for name, base, n in segs:
        if base != expect_base:
            sys.exit("--repolygon %s：段 %s 起始行 %d != 期望 %d ⇒ 分段没有平铺全局行号" % (dir_path, name, base, expect_base))
        path = os.path.join(dir_path, name)
        if not os.path.exists(path):
            sys.exit("--repolygon %s：清单点名的像素文件不存在: %s" % (dir_path, path))
        a = np.asarray(Image.open(path).convert("RGBA"))
        if a.shape != (n * cell_h, cols * cell_w, 4):
            sys.exit(
                "--repolygon %s：%s 解出 %s != 期望 (%d, %d, 4) ⇒ 像素与清单不同批"
                % (dir_path, name, a.shape, n * cell_h, cols * cell_w)
            )
        planes.append(a)
        expect_base += n
    arr = np.vstack(planes) if len(planes) > 1 else planes[0]

    old_path = os.path.join(dir_path, "polygon.json")
    old_cells = old_span_area = 0
    if os.path.exists(old_path):
        with open(old_path, encoding="utf-8") as fh:
            old = json.load(fh)
        old_cells = len(old.get("frames", []))
        for f in old.get("frames", []):
            for x, y0, y1 in f.get("runs", f.get("spans", [])):
                old_span_area += abs(int(y1) - int(y0)) + 1

    poly = build_polygon(arr, cell_w, cell_h, range(total_rows))
    assert len(poly["frames"]) == total_rows * FACING_COLUMNS

    envelope = real = 0
    for f in poly["frames"]:
        by_x = {}
        for x, y0, y1 in f["runs"]:
            by_x.setdefault(x, [y0, y1])
            by_x[x][0] = min(by_x[x][0], y0)
            by_x[x][1] = max(by_x[x][1], y1)
            real += y1 - y0 + 1
        for y0, y1 in by_x.values():
            envelope += y1 - y0 + 1
    fake_pct = 100.0 * (envelope - real) / envelope if envelope else 0.0

    with open(old_path, "w", encoding="utf-8") as fh:
        json.dump(poly, fh, ensure_ascii=False)

    n_runs = sum(len(f["runs"]) for f in poly["frames"])
    print(
        "PACK repolygon %s: 格数 %d→%d（必须相等）/ runs 段数 %d / 可命中 px %d（包络 px %d，旧包络记录 %d）/ 假可命中 %.1f%% / 像素源 %d 段"
        % (
            dir_path,
            old_cells,
            len(poly["frames"]),
            n_runs,
            real,
            envelope,
            old_span_area,
            fake_pct,
            len(segs),
        )
    )
    if old_cells and old_cells != len(poly["frames"]):
        print("⚠️ 格数与旧 polygon 不符 ⇒ 旧产物不是按当前清单行空间打的，先查清单再重放")


def main():
    ap = argparse.ArgumentParser(description="OPet 图集打包")
    ap.add_argument("--pet", default="", help="本体宠物 slug（不带 --accessory 那一档）")
    ap.add_argument(
        "--repolygon",
        default="",
        metavar="产物目录",
        help="只从在册 sheet+清单重出 polygon.json（schema v2 真 runs）；像素与清单逐字节不动。"
        "与 --pet/--accessory 互斥。",
    )
    ap.add_argument("--frames", default="", help="帧目录（默认 <产物目录>/frames）")
    ap.add_argument("--sounds-dir", default="", help="音效 .ogg 目录（默认 = 帧目录）；有 .ogg 则产 sounds.json")
    ap.add_argument("--out", default="", help="产物目录")
    ap.add_argument("--accessory", default="", help="配件 slug；给了它就走配件那一档")
    ap.add_argument("--slot", default="", help="配件挂点，六值之一: " + " / ".join(ACCESSORY_SLOTS))
    ap.add_argument("--body", default="", help="本体 pet.json；配件的行布局与格子全抄它")
    ap.add_argument(
        "--body-frames",
        default="",
        help="本体批次的 frames 目录；给了它就把两批的 feet_px 逐位比一遍，不同即拒绝（不写任何文件）",
    )
    ap.add_argument(
        "--display-name",
        default="",
        help="正式显示名（两档都能给）：本体档不给就用 fixture 的名字（只有 --pet 就是 fixture "
        "那一只时）或 slug 本身；配件档不给就省略这个字段",
    )
    ap.add_argument("--fits", default="", help="逗号分隔的适配本体 slug；默认 = --body 那一只")
    ap.add_argument(
        "--split-rows",
        default="",
        help="本体档专用：**默认关**。给了就把一张 sheet 按**逗号分隔的全局行边界**切段"
        "（每个边界 = 新张的起始行），产物改成 format=3 + sheets=[{file,rows}]"
        "（行号仍是全局连续，见 DESIGN §6.1.27 裁决 1）。不给 ⇒ 在册那十只本体的产物逐字节不变。"
        "dance 轨在场且没给 ⇒ 自动边界（底盘恒一张 + 舞蹈每 ≤42 行一张，⑱）。",
    )
    ap.add_argument(
        "--dance-frames",
        type=int,
        default=0,
        help="dance 追加轨每朝向帧数（frames/dance/ 必须恰有 8×N 帧）；目录与参数缺一即点名退出，"
        "行号恒排在底盘之后（40..40+N−1）。fixture 里没有 dance，这一轨只活在产物层。",
    )
    ap.add_argument(
        "--dance-fps",
        type=int,
        default=12,
        help="dance 状态的 fps（loop 恒 false：parse_one_shot 结构上拒循环舞，不给开关）",
    )
    ap.add_argument(
        "--beats",
        default="",
        help='舞蹈拍点 "dance=0,8,16"（叠层内 0-based 帧号）。给了 sounds.json 就**只含 beats、'
        "不产 transitions**（用户口径：除了跳舞别处不加声音）；帧号 ≥ 舞帧数即点名退出。",
    )
    ap.add_argument(
        "--beat-sound",
        default="",
        help="beats 引用的 .ogg 裸名（在 --sounds-dir 下找并拷进产物目录）；与 is_bare_name 同口径闸。",
    )
    args = ap.parse_args()

    if args.repolygon:
        if args.pet or args.accessory:
            sys.exit(
                "--repolygon 是独立档（只重出 polygon.json），与 --pet/--accessory 互斥：这次还给了 %s"
                % " ".join(x for x in (args.pet and "--pet", args.accessory and "--accessory") if x)
            )
        repolygon(args.repolygon)
        return

    if args.accessory:
        if args.pet:
            sys.exit(
                "--accessory %s 与 --pet %s 同时给了 ⇒ 不知道要打本体图集还是配件图集。"
                "配件那一档用 --body 指本体清单。" % (args.accessory, args.pet)
            )
        if not args.slot:
            sys.exit(
                "--accessory %s 缺 --slot ⇒ 合法六值：%s（与 accessories.slot 的 CHECK 同源）"
                % (args.accessory, " / ".join(ACCESSORY_SLOTS))
            )
        if args.slot not in ACCESSORY_SLOTS:
            sys.exit(
                "--slot %s 不是合法挂点；合法六值：%s" % (args.slot, " / ".join(ACCESSORY_SLOTS))
            )
        if not args.body:
            sys.exit(
                "--accessory %s 缺 --body ⇒ 配件清单的 grid 与逐状态 rows/fps/loop 必须**抄**本体那份，"
                "没有本体就只能自派行号，而自派出来的清单过不了 validate_against。" % args.accessory
            )
        if args.split_rows:
            sys.exit(
                "--split-rows 只在**本体**那一档有意义：配件侧只认到 format 2（"
                "`accessory.rs` 的 ACCESSORY_MAX_FORMAT），而它的行号是**抄**本体的逻辑行号"
                "（与本体拆不拆张无关，§6.1.26 ⑰）。拆本体不会拆配件，配件也没那个装载口。"
            )
        pack_accessory(args)
        return

    # ⚠️ `--display-name` **不在这一串里**：它两档都用（本体那一档给 `body_name` 用，见下面
    # 「身份与行布局分家」那段）。把它留在"只在 --accessory 有意义"的名单里 = 一条**永远拦住
    # 合法用法**的门禁，而本体档唯一能盖对中文名的路就被它自己堵死（假开关同族）。
    if args.slot or args.body or args.body_frames or args.fits:
        stray = " ".join(
            flag
            for flag, on in (("--slot", args.slot), ("--body", args.body), ("--body-frames", args.body_frames), ("--fits", args.fits))
            if on
        )
        sys.exit(
            "%s 只在 --accessory 那一档有意义，而这次没给 --accessory ⇒ 打了本体图集，"
            "那几个参数会被完全忽略。要么补 --accessory，要么把它们去掉。" % stray
        )

    # **身份必须显式**（拍板③的连带一半）：`--pet` 原先只用来拼默认路径，八份产物
    # （`rabit / spacecat / tiger` 两档）当初都是走文档里那条 `--frames X --out Y`（不带 `--pet`）
    # 烘的 ⇒ 默认值 `cat_shiro` 一路盖到每一只身上。只修 `slug` 那一个赋值不够：**路径被重定向后
    # 默认 slug 就不再指向任何东西**，它是一条没人认领的章。所以这里宁可直接拒绝，也不猜目录名
    # （`rabit_192` ≠ slug `rabit`；猜出来的是第二条假章，只是换了个写法）。
    pet = args.pet
    if not pet:
        if args.frames or args.out:
            redirected = " ".join(
                flag for flag, on in (("--frames", args.frames), ("--out", args.out)) if on
            )
            sys.exit(
                "给了 %s 而没给 --pet ⇒ 这次打的图集**叫什么**没有任何输入说得出。\n"
                "    以前它默默用默认值 cat_shiro，于是给老虎/兔子/太空猫烘的八份产物全被盖成\n"
                "    「小白」，而配件那一档的 fits 抄的还是同一个错章 ⇒ validate_against 空转。\n"
                "    补 --pet <本体 slug>（正式名另给 --display-name）。目录名不能当 slug：\n"
                "    assets/pets/tiger_192 那只的 slug 是 tiger，不是 tiger_192。" % redirected
            )
        pet = "cat_shiro"
    fixture = load_fixture()
    out_dir = args.out or os.path.join(REPO, "assets", "pets", pet)
    # 默认帧目录跟着**产物目录**走，不跟着 `--pet` 走（`--frames` 的 help 从第一天就是这么写的，
    # 配件那一档也是这个实现）。原先本体档按 `--pet` 拼路径 ⇒ `--pet tiger
    # --out assets/pets/tiger_192` 读的是 `assets/pets/tiger/frames`（@96 那批）而把产物写进 @192
    # 那个目录。最坏的地方在于它**自洽**：清单里的 grid 跟着帧走（提示行自己就说了"产物 grid.w/h
    # 按 96 写"）、polygon 由这张 sheet 算出、14 项像素门禁比的是"这批帧 vs 这张 sheet"⇒ 全绿，
    # 而屏上是一只体型小一半的老虎。露馅的只有那行提示，**提示不是判据**（同 `fits` 那条空转门禁
    # 一个族：错不在没打印，错在没有任何东西因为它而拒绝）。
    frames_dir = args.frames or os.path.join(out_dir, "frames")
    os.makedirs(out_dir, exist_ok=True)

    meta = load_meta(frames_dir)
    cell = meta["cell"]["w"]
    if meta["cell"]["h"] != cell:
        sys.exit("meta.json 的 cell 非方格: %s" % meta["cell"])

    # 目标目录里已有的 pet.json 是唯一说得出"这个目录本来是哪一档"的东西。档位不一致 ⇒ 在
    # **读完两个字符串之后、逐格解码与任何写入之前**拒绝（判据 = "它拒绝的那一刻已经付了多少代价"）。
    target_manifest = os.path.join(out_dir, "pet.json")
    if os.path.isfile(target_manifest):
        with open(target_manifest, encoding="utf-8") as fh:
            prior_cell = json.load(fh).get("grid", {}).get("w")
        if prior_cell is not None and prior_cell != cell:
            sys.exit(
                "%s 里已有的产物是 grid %d，而 %s 这批帧是 cell %d ⇒ 这一趟会把 @%d 的像素写进 @%d\n"
                "    的产物目录，而且**产出自洽、像素门禁一条都不会红**（错的只有屏上的体型）。\n"
                "    要么把 --frames 指到真正产出 @%d 那批的帧目录，要么换一个 --out；确实要改档就\n"
                "    先把 %s 移走 —— 移走这个动作本身就是那句「我知道我在覆盖什么」。"
                % (out_dir, prior_cell, frames_dir, cell, cell, prior_cell, prior_cell, target_manifest)
            )
    if cell != fixture["grid"]["w"]:
        print(
            "PACK 提示：烘焙格子 %d 与 fixture grid.w %d 不一致 ⇒ 产物 grid.w/h 按 %d 写；"
            "fixture 仍是行布局（states.*.rows）的唯一事实源"
            % (cell, fixture["grid"]["w"], cell)
        )

    states = discover_states(frames_dir, fixture, args.dance_frames)
    dance_count = dict(states).get("dance", 0)

    # 拍点参数在**逐格解码之前**判完：它拒的是"这份产物没有作用对象"，那种事不该先付一遍
    # 124 行 × 8 列的拼 sheet 代价才被告知（`--cell` / `fits` 同族）。
    beat_frames = []
    if args.beats:
        st, sep, rest = args.beats.partition("=")
        if not sep:
            sys.exit('--beats 的形状是 "dance=0,8,16"（= 后面逗号分隔帧号）: %r' % args.beats)
        st = st.strip()
        if st != "dance":
            sys.exit(
                "--beats 本批只认 dance（用户口径：除了跳舞别处不加声音；beats 键 = AssetKey::as_str，"
                "底盘状态的音归 transitions 那一档）: %r" % st
            )
        if not dance_count:
            sys.exit("--beats 给了而这批帧没有 dance 轨 ⇒ 这个旗没有作用对象（存在≠能用，--cell 同族）")
        try:
            beat_frames = sorted({int(x) for x in rest.split(",") if x.strip()})
        except ValueError:
            sys.exit("--beats 的帧号必须是整数: %r" % rest)
        if not beat_frames:
            sys.exit("--beats 解析后没有帧号: %r" % args.beats)
        if beat_frames[-1] >= dance_count:
            sys.exit(
                "拍点最大帧号 %d ≥ 舞帧数 %d（0-based 到 %d）"
                % (beat_frames[-1], dance_count, dance_count - 1)
            )
        if not args.beat_sound:
            sys.exit("--beats 必须配 --beat-sound：beats 条目要引用一个裸文件名")
        if "/" in args.beat_sound or args.beat_sound.startswith(".") or not args.beat_sound.endswith(
            ".ogg"
        ):
            sys.exit(
                "--beat-sound 必须是裸 .ogg 文件名（与 audio.rs 的 is_bare_name 同口径闸）: %r"
                % args.beat_sound
            )

    sheet, row_map, placed = build_sheet(states, frames_dir, cell)

    fx, fy = meta["feet_px"]
    anchor = [int(round(fx)), int(round(fy))]
    if not (0 <= anchor[0] <= cell and 0 <= anchor[1] <= cell):
        sys.exit("anchor.feet %s 不在 %dx%d 帧内，内核会拒绝" % (anchor, cell, cell))

    # ⚠️ **身份与行布局分家**（拍板③，11-03 实测抓到的那条空转门禁的根）：fixture 那份
    # `cat_shiro.pet.json` 是**行布局**（`states.*.rows` / fps / loop / facing）的唯一事实源，
    # 它**从来不是身份的事实源** —— 原先这里写 `"slug": fixture["slug"]`，于是
    # `rabit / spacecat / tiger` 两档共八份产物全被盖成 `cat_shiro`，`display_name` 也全叫「小白」。
    # 连带后果是配件那一档 `fits=[body["slug"]]` 抄的还是同一个错章 ⇒ `validate_against`
    # （`accessory.rs:157`）对今天这四只模型之间的错配**一个都拦不住**：一顶为老虎烘的帽子装到
    # 兔子身上全绿灯，只有像素（两批 `feet_px`）会露馅。所以本体身份 = `--pet` 那一只。
    #
    # 这两列**不进指纹**：`Sim::fingerprint()`（`sim.rs:240-265`）混的是 tick / state / pos / vel /
    # facing / rng.counter / 钉住旗标与路线余量（i+j 批）/ `last_sprite` 的 row·col·frame，一个字符串都不读 ⇒ 改章不动基线
    # `ed2a7a7df379e3c8`（2026-11-26 悬空钉+全屏升空巡线批起，**已当面签收**；上一代 `a852abc77565dfcb` 同日已签收；
    # 旧值 `ea97139205536cd8` = 路线+钉住时代之前；这条由本文件末尾那条对照验过，不是推论）。
    body_slug = pet
    if body_slug == fixture.get("slug"):
        # 只有"这一份就是 fixture 那一只"时，fixture 的正式中文名才属于它。
        body_name = args.display_name or fixture.get("display_name", body_slug)
    elif args.display_name:
        body_name = args.display_name
    else:
        # 不认得的名字**不编**：把「小白」发给一只老虎，比只写 slug 更坏（那是第二条假章）。
        body_name = body_slug
        print(
            "PACK 提示：--pet %s 与 fixture 的 %s 不是同一只 ⇒ 不继承 display_name「%s」，"
            "这一栏先写 slug；要正式中文名就加 --display-name。"
            % (body_slug, fixture.get("slug"), fixture.get("display_name"))
        )

    manifest = {
        "format": fixture["format"],
        "slug": body_slug,
        "display_name": body_name,
        "sheet": "sheet.webp",
        "grid": {
            "cols": FACING_COLUMNS,
            "rows": sum(n for _, n in states),
            "w": cell,
            "h": cell,
        },
        "states": {
            name: {
                "rows": row_map[name],
                "fps": args.dance_fps if name == "dance" else fixture["states"][name]["fps"],
                "loop": False
                if name == "dance"
                else bool(fixture["states"][name].get("loop", False)),
            }
            for name, _ in states
        },
        "facing": fixture["facing"],
        "anchor": {"feet": anchor},
        "input_polygon": "auto_from_alpha",
    }
    # outfit_anchors 的唯一生产者：tools/bake.py --outfit-measure-only 写出的 outfit.json。
    # 没有那份文件就省略这个字段（serde(default) 合法），别手抄数字 —— validate 第 15 项会查出处。
    anchors = load_outfit_anchors(frames_dir, cell)
    if anchors:
        manifest["outfit_anchors"] = anchors

    # ⚠️ 默认路径（`--split-rows` 不给、也没有 dance）在下面**一字不改**地走老路：单张 `sheet.webp` +
    # `format` 抄 fixture。这个开关只是"能把同一批像素分段写"，不是"改产物形状"⇒ 在册十只
    # 本体的产物字节不变（裁决 7）。切点只落在全局行边界（裁决 1：行号全局连续，段只是存放），
    # 而段高上限与 `manifest.rs` 的 MAX_SHEET_PX 同源 —— 超了会被内核逐张拒，这里先拦。
    total_rows = manifest["grid"]["rows"]
    arr = np.asarray(sheet)
    max_rows_per_sheet = MAX_SHEET_PX // cell
    split = []
    if args.split_rows:
        try:
            split = [int(x) for x in args.split_rows.split(",") if x.strip() != ""]
        except ValueError:
            sys.exit("--split-rows 必须是逗号分隔的整数全局行边界: %r" % args.split_rows)
        if not split:
            sys.exit("--split-rows 解析后没有边界: %r" % args.split_rows)
        if split != sorted(set(split)):
            sys.exit("--split-rows 边界必须严格递增且不重复: %s" % split)
        if split[-1] >= total_rows:
            sys.exit(
                "--split-rows 最后一个边界 %d ≥ 总行数 %d ⇒ 最后一段是空的" % (split[-1], total_rows)
            )
    if dance_count:
        body_rows = total_rows - dance_count
        if not split:
            split = [body_rows] + list(
                range(body_rows + max_rows_per_sheet, total_rows, max_rows_per_sheet)
            )
            print(
                "PACK 护栏：dance %d 帧在场 ⇒ 自动边界 %s（底盘 %d 行恒一张 + 舞蹈每 ≤%d 行一张）"
                % (
                    dance_count,
                    ",".join(str(b) for b in split),
                    body_rows,
                    max_rows_per_sheet,
                )
            )
        elif split[0] != body_rows:
            sys.exit(
                "--split-rows 首边界 %d ≠ 底盘行数 %d ⇒ 那会把底盘自己切开。底盘恒单张、"
                "底盘行表逐位不动是本批第一硬判据（§6.1.26 ⑱）" % (split[0], body_rows)
            )
        print(
            "PACK 底盘行表（dance 之前；必须与在册 %s/pet.json 逐位相同）：%s；dance = %d..%d"
            % (
                pet,
                " ".join(
                    "%s=%d..%d" % (n, row_map[n][0], row_map[n][-1])
                    for n, _ in states
                    if n != "dance"
                ),
                row_map["dance"][0],
                row_map["dance"][-1],
            )
        )
    if split:
        starts = [0] + split
        ends = split + [total_rows]
        segs = []
        for i, (s, e) in enumerate(zip(starts, ends)):
            n = e - s
            if n * cell > MAX_SHEET_PX:
                sys.exit(
                    "段 %d（全局行 %d..%d，%d 行）× cell %d = %d > MAX_SHEET_PX %d ⇒ 内核对**每一张**"
                    "都按这条线校验，这样切出来的段过不了 validate ⇒ 加密边界重切，像素不动。"
                    % (i, s, e - 1, n, cell, n * cell, MAX_SHEET_PX)
                )
            segs.append(("sheet_%d.webp" % i, s, n))
        manifest.pop("sheet", None)
        manifest["format"] = 3
        manifest["sheets"] = [{"file": f, "rows": n} for f, _, n in segs]
        bad = sheet_layout.check(manifest)
        if bad:
            sys.exit("拆段后的清单自己都不合法（写侧的平铺逻辑有 bug）: %s" % "; ".join(bad))
        for name, start, n in segs:
            band = arr[start * cell : (start + n) * cell]
            path = os.path.join(out_dir, name)
            Image.fromarray(band).save(path, format="WEBP", lossless=True, quality=90)
            # 逐张编码体积预检（与 validate.py / manifest.rs 的 4 MiB 同源）：舞蹈张有真实超顶
            # 风险（40 行本体曾占 98.5%，同宽 8 列的舞蹈张按行数放大），触顶在这里拦，
            # 不产"内核装载那一刻才拒"的自杀包。
            size = os.path.getsize(path)
            if size > SHEET_BYTES_LIMIT:
                sys.exit(
                    "段 %s（%d 行）编码后 %d B > SHEET_BYTES_LIMIT %d B ⇒ 内核逐张拒，不产自杀包："
                    "把该段边界调密（像素不动，只改切点）重打。"
                    % (name, n, size, SHEET_BYTES_LIMIT)
                )
            # 读回来对一遍：**写进去的就是装载方会读到的**。判据 = alpha 逐位 + 预乘颜色逐位
            # （libwebp 会把全透明格的 RGB 归零，那在屏上是零贡献；见 §6.1.27）。
            back = np.asarray(Image.open(path).convert("RGBA"))
            if (back[..., 3] != band[..., 3]).any() or not np.array_equal(premul(back), premul(band)):
                sys.exit(
                    "段 %s（全局行 %d..%d）读回来的像素与原张不符 ⇒ 切点或编码错了"
                    % (name, start, start + n - 1)
                )
    else:
        segs = [("sheet.webp", 0, total_rows)]
        sheet.save(os.path.join(out_dir, "sheet.webp"), format="WEBP", lossless=True, quality=90)

    poly = build_polygon(
        arr,
        cell,
        cell,
        [row_map[name][frame] for name, n in states for frame in range(n)],
    )

    with open(os.path.join(out_dir, "pet.json"), "w", encoding="utf-8") as fh:
        json.dump(manifest, fh, ensure_ascii=False, indent=2)
        fh.write("\n")
    with open(os.path.join(out_dir, "polygon.json"), "w", encoding="utf-8") as fh:
        json.dump(poly, fh, ensure_ascii=False)

    # sounds.json：`--beats` 在场 = **只产 beats、不产 transitions**（用户口径：除了跳舞别处不加
    # 声音；transitions 键 = State 名、beats 键 = AssetKey::as_str，与 audio.rs 的匹配口径同构）。
    # 不给 --beats 则走原 transitions 档（有 .ogg 才产，向后兼容）。
    sounds_dir = args.sounds_dir or frames_dir
    if beat_frames:
        import shutil

        src = os.path.join(sounds_dir, args.beat_sound)
        if not os.path.isfile(src):
            sys.exit(
                "--beat-sound %r 在 %s 下面找不到（把占位 .ogg 放进去或另指 --sounds-dir）"
                % (args.beat_sound, sounds_dir)
            )
        oggs = sorted(f for f in os.listdir(sounds_dir) if f.endswith(".ogg")) if os.path.isdir(sounds_dir) else []
        extra = [o for o in oggs if o != args.beat_sound]
        if extra:
            sys.exit(
                "%s 下面除 --beat-sound 外还有其它 .ogg %s ⇒ --beats 在场时本工具只产 beats、"
                "不产 transitions（别处不加声音的口径）：把它们挪走或单独给 --sounds-dir。"
                % (sounds_dir, extra)
            )
        shutil.copy2(src, os.path.join(out_dir, args.beat_sound))
        sounds = {"beats": {"dance": [{"frame": k, "sound": args.beat_sound} for k in beat_frames]}}
        with open(os.path.join(out_dir, "sounds.json"), "w", encoding="utf-8") as fh:
            json.dump(sounds, fh, ensure_ascii=False, indent=2)
            fh.write("\n")
        print(
            "PACK sounds.json: beats.dance = %d 拍点（%s）→ %s（无 transitions）"
            % (len(beat_frames), ",".join(str(k) for k in beat_frames), args.beat_sound)
        )
    elif sounds_dir and os.path.isdir(sounds_dir):
        oggs = sorted(f for f in os.listdir(sounds_dir) if f.endswith(".ogg"))
        if oggs:
            transitions = {}
            for ogg in oggs:
                stem = ogg[:-4]
                key = stem[0].upper() + stem[1:] if stem else stem
                transitions[key] = ogg
            sounds = {"transitions": transitions, "beats": {}}
            sounds_out = os.path.join(out_dir, "sounds.json")
            for o in oggs:
                src = os.path.join(sounds_dir, o)
                dst = os.path.join(out_dir, o)
                if src != dst:
                    import shutil
                    shutil.copy2(src, dst)
            with open(sounds_out, "w", encoding="utf-8") as fh:
                json.dump(sounds, fh, ensure_ascii=False, indent=2)
                fh.write("\n")
            print("PACK sounds.json: %d 条 → %s" % (len(oggs), out_dir))

    # 逐张报字节数：4 MiB 那道闸的归属是**文件**，不是并集（同 tools/validate.py 的口径）。
    sizes = [(f, os.path.getsize(os.path.join(out_dir, f))) for f, _, _ in segs]
    decoded = FACING_COLUMNS * cell * manifest["grid"]["rows"] * cell * 4
    print(
        "PACK %s: %d 状态 %s / %d 格 → sheet %dx%d"
        % (
            pet,
            len(states),
            ",".join(n for n, _ in states),
            placed,
            FACING_COLUMNS * cell,
            manifest["grid"]["rows"] * cell,
        )
    )
    for f, n in sizes:
        print("PACK %s = %d B (%.1f KB)" % (f, n, n / 1024))
    print(
        "PACK 存放 = %s；解码后 RGBA 合计 = %.3f MB"
        % (
            "单张 " + sizes[0][0] if len(sizes) == 1 else "分段 " + "+".join("%s:%d行" % (f, n) for f, _, n in segs),
            decoded / 1048576,
        )
    )
    print("PACK anchor.feet = %s" % anchor)
    # 两个目录要**并排**打出来：上面那次事故的全部可发现性就在于"读哪批帧"这行没有出处。
    print("PACK 帧目录 = %s（cell %d）" % (frames_dir, cell))
    print("PACK → %s" % out_dir)


main()

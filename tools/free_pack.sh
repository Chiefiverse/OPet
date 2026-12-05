#!/usr/bin/env bash
# 免费档裁剪产线（㉚ S6，判据 = DESIGN §6.1.26 ㉚）
#
# 一句话：吃一枚 roster（名单）⇒ 本体那一档把帧树**去掉舞蹈与音频**重打成 40 行 format-2
# 单张、配件那一档原样搬运（它本就没舞没声）⇒ validate ⇒ 一只 free.petpack（zip -0）⇒ 签附署。
# 全程只写 scratch 与 packs/；**仓库的 assets/ 一个字节都不动**（下面那道边界闸钉着）。
#
# 名单形制 = 每行 `<kind> <slug>`，kind ∈ pet / acc，`#` 起注释。名单走**数据**不走代码：
#   点名表 = packs/free_roster.txt（㉝ 已点名：rabbit/bear/spacecat + 每宠两件配件）
#            packs/full_starter_roster.txt（㉞ 已点名：full 初始盘 5 本体 + 10 配件，**只量不出包**）
#   本脚本里没有一枚 slug 写死 ⇒ 换名单只改那份文件，本脚本一字不动。
#
# `--gate-only`（㉞）：只跑名单解析 + 名单自洽闸（fits/件数/撞槽/盘上在场），**不裁帧、
#   不打 zip、不签、仓库 assets/ 与 packs/ 零写入**。存在理由 = 付费初始盘的载体是代码赠送
#   而不是包（§3.11.5 挡着），可 `fits` 那一半只有吃得到素材树的进程量得动 ⇒ 闸复用这一处，
#   产物那一段整条跳过。
#
# ⚠️ **名单自洽闸**归本脚本而不是 cargo 测例：`fits` 住在 `assets/accessories/*/accessory.json`，
#   而素材树走 D9 gitignore ⇒ 测例读不到它（能读的只有目录 JSON 里的 `slot`）。两半各守一处：
#   测例 `starter_items_are_all_in_the_pool_and_the_hats_do_not_collide` 钉"九件全在池 + head=3"，
#   本脚本下面那段钉"每件 fits 对上一只名单本体、每宠恰好两件、同两件不撞槽"（判据 §6.1.26 ㉝）。
#
# 为什么不给 pack.py 加 `--no-dance`（plan S6 明写不做）：
#   舞蹈本来就是**纯追加轨**，需要 `frames/dance/` 目录与 `--dance-frames` **两半同时在场**
#   （pack.py:102-128 半只舞硬退）。本脚本删的就是那一半目录 ⇒ `--no-dance` 永不做事
#   = 假开关（同 ㉙ 拒「--verify-signature 落在 show 上」那一族）。
#   validate.py 的逐格循环只走 `manifest["states"]`（validate.py:372-390）⇒ 无舞清单天然过。
#
# 形制账：本体 = 底盘 40 行、单张、format-2 = **㉓ 之前的在册形制** ⇒ 零新机制、零新像素、
#   零字体（本脚本不上屏）、零 8h 指纹税（不碰 petcore/overlay-common）。
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROSTER="$REPO/packs/free_roster.txt"
WORK="${OPET_FREE_WORK:-$HOME/.local/share/opet/scratch/free_pack}"
FREE_PACK="free.petpack"
PACK_ID="opet_free_starter"
PACK_TITLE="免费档内容（兔子 · 熊 · 太空猫 + 六件配件）"
PACK_NOTES="㉝ 点名名单：3 只 N 档本体 + 每宠两件配件（fits 逐件对上），裁剪掉舞蹈与音频"
SIGN=1
GATE_ONLY=0

while [ $# -gt 0 ]; do
  case "$1" in
    --roster)    ROSTER="$2"; shift 2 ;;
    --work)      WORK="$2"; shift 2 ;;
    --pack)      FREE_PACK="$2"; shift 2 ;;
    --no-sign)   SIGN=0; shift ;;
    --gate-only) GATE_ONLY=1; shift ;;
    -h|--help)   sed -n "1,31p" "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "FREE_PACK 参数不认: $1（可用：--roster FILE / --work DIR / --pack NAME / --no-sign / --gate-only）" >&2; exit 2 ;;
  esac
done
case "$ROSTER" in /*) ;; *) ROSTER="$PWD/$ROSTER" ;; esac
[ -f "$ROSTER" ] || { echo "FREE_PACK 退 2：roster 文件不存在 = $ROSTER" >&2; exit 2; }

PETS_SRC="$REPO/assets/pets"
ACC_SRC="$REPO/assets/accessories"
STAGE="$WORK/stage"          # 包内布局的事实源：pets/<id>/ 与 accessories/<id>/
OUT_ROOT="$WORK/free/pets"   # 裁剪后的本体产物落点
LOG="$WORK/free_pack.log"

# 边界闸（D9 + D17 素材纪律）：工作区与包落点必须在仓库 assets/ **之外**——
# 一条写错的 --work 就能把裁剪产物盖到在册素材上 = 把"裁剪"变成"删内容"。
case "$WORK" in
  "$REPO/assets"|"$REPO/assets"/*)
    echo "FREE_PACK 退 2：--work 落在 $REPO/assets 里 = 会盖在册素材" >&2; exit 2 ;;
esac
mkdir -p "$WORK" "$OUT_ROOT"
case "$(cd "$WORK" && pwd)/$FREE_PACK" in
  "$REPO/assets"/*) echo "FREE_PACK 退 2：包落点落在 assets/ 里" >&2; exit 2 ;;
esac
PACK_PATH="$REPO/packs/$FREE_PACK"

fail() { echo "FREE_PACK 退 1：$1" >&2; exit 1; }

# 名单 = 去注释去空行，且**行形制必须两列**。空名单必须退非 0 并点名：否则「成功产出 0 件
# 而退 0」是永久绿的假门禁（先例 = pack_cmd.rs 的 Empty = refuse，与 Unknown = refuse 成对）。
mapfile -t ROWS < <(sed -e 's/#.*$//' "$ROSTER" | awk 'NF==2{print $1" "$2}')
raw="$(sed -e 's/#.*$//' "$ROSTER" | awk 'NF{c++} END{print c+0}')"
if [ "${#ROWS[@]}" -eq 0 ]; then
  echo "FREE_PACK 退 2：roster 里一项都没有（$ROSTER 全是注释/空行）。" >&2
  echo "  空名单 ⇒ 出 0 件而退 0 = 假门禁 ⇒ 先填名单，那才是本脚本的输入。" >&2
  exit 2
fi
[ "$raw" -eq "${#ROWS[@]}" ] || fail "名单里有 $((raw - ${#ROWS[@]})) 行不是「<kind> <slug>」两列形制（$ROSTER）"

echo "FREE_PACK roster=${ROSTER#$REPO/} items=${#ROWS[@]}"
echo "FREE_PACK work=${WORK#$HOME/} pack=${PACK_PATH#$REPO/} log=${LOG#$HOME/}"

fail() { echo "FREE_PACK 退 1：$1" >&2; exit 1; }

# 名单自洽闸（拍板「配件每个对应 2 个」在产物上的读法）：每件名单配件的 `fits` 必须命中
# 一只名单本体、每只本体恰好两件、同两件槽位互不相同（撞槽 = 领了穿不上，而这在屏上
# 只表现为"那件是死的"）。为什么立在这里而不是 cargo 测例：`fits` 住在 gitignore 的
# assets/accessories/ 里（D9），测例读不到 ⇒ 这一半只能由吃得到素材树的产线量。
python3 -c '
import json, os, sys
acc_src, pet_src = sys.argv[1], sys.argv[2]
rows = [ln.split() for ln in sys.stdin.read().splitlines() if ln.strip()]
pets = [s for k, s in rows if k == "pet"]
accs = [s for k, s in rows if k == "acc"]
assert pets and accs, "名单里 pet 或 acc 一支是空的 ⇒ 包会缺一整类"
per = {p: [] for p in pets}
for a in accs:
    m = json.load(open(os.path.join(acc_src, a, "accessory.json")))
    fits = m.get("fits") or []
    hit = sorted(set(fits) & set(pets))
    assert hit, "%s 的 fits=%r 里没有任何名单本体 ⇒ 送出去的配件没人穿得上" % (a, fits)
    for p in hit:
        per[p].append((a, m["slot"]))
for p in sorted(per):
    got = per[p]
    assert len(got) == 2, "%s 命中 %d 件名单配件，拍板是「每个对应 2 个」: %r" % (p, len(got), got)
    slots = [s for _, s in got]
    assert len(set(slots)) == 2, "%s 那两件撞槽（同槽穿不上两件）: %r" % (p, got)
    assert os.path.isdir(os.path.join(pet_src, p, "frames")), p
    print("  pair %s: %s" % (p, " + ".join("%s(%s)" % (a, s) for a, s in got)))
' "$ACC_SRC" "$PETS_SRC" <<< "$(printf '%s\n' "${ROWS[@]}")" \
  || fail "名单不自洽（fits 没对上 / 每宠不是恰好两件 / 两件撞槽）⇒ 改名单前先读 §6.1.26 ㉝"

# --gate-only（㉞）：闸绿到此为止。补一遍"盘上在场"（fits 闸只覆盖名单配件的 fits 与槽位，
# 本体清单与配件 meta 在 pack 段才查）⇒ 名单抄本对不上盘上实物也照样红，不会因为
# "只量不打包"而漏掉那一半。packs/ 与 assets/ 自此一个字节都不写。
if [ "$GATE_ONLY" -eq 1 ]; then
  for row in "${ROWS[@]}"; do
    set -- $row
    case "$1" in
      pet)
        [ -d "$PETS_SRC/$2/frames" ] || fail "$2 没有帧树（gate-only 也要件真在盘上）"
        [ -f "$PETS_SRC/$2/pet.json" ] || fail "$2 没有在册清单 pet.json"
        ;;
      acc) [ -f "$ACC_SRC/$2/accessory.json" ] || fail "$2 不是在册配件（accessory.json 不在）" ;;
    esac
  done
  echo "FREE_PACK gate-only 完成 items=${#ROWS[@]}（未裁剪、未打 zip、未签 ⇒ packs/ 零写入；出包请去掉 --gate-only）"
  exit 0
fi

rm -rf "$STAGE"
mkdir -p "$STAGE/pets" "$STAGE/accessories"
: > "$LOG"
npet=0
nacc=0
for row in "${ROWS[@]}"; do
  set -- $row
  kind="$1"; id="$2"
  case "$kind" in
    pet)
      [ -d "$PETS_SRC/$id/frames" ] || fail "$id 没有帧树（$PETS_SRC/$id/frames 不在盘上）⇒ 先烘或改名单，不许静默跳过"
      [ -f "$PETS_SRC/$id/pet.json" ] || fail "$id 没有在册清单 pet.json ⇒ 显示名与行布局没有事实源"
      # 显示名的唯一事实源 = 在册那份 pet.json（现场事实 11①：不给 --display-name ⇒ 中文名打回 slug）
      name="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("display_name",""))' "$PETS_SRC/$id/pet.json")"
      [ -n "$name" ] || fail "$id 的在册清单里没有 display_name ⇒ 拒绝产出会打回 slug 的那一份"

      # 过滤树**就落在产物目录的 frames/ 那一格**：pack.py 的默认帧目录跟产物目录走
      # （2026-11-04 起安全，见 AGENTS 现场事实 6），而 validate.py:303 的 frames_dir 同样是
      # `<dir>/frames`（现场踩过：两者不同时它把 320 格全报缺失，再在 min(coverage) 上
      # ValueError 崩 = 仪器自己的 bug，不是产物病）。一棵树 = 两个工具读同一个事实源。
      out="$OUT_ROOT/$id"
      rm -rf "$out" "$STAGE/pets/$id"
      mkdir -p "$out/frames"
      # 排除 dance/ 整支与所有音频（拷的时候就不带上，不是拷完再删）
      tar -C "$PETS_SRC/$id/frames" \
          --exclude='./dance' --exclude='*.ogg' --exclude='*.oga' --exclude='*.mp3' \
          -cf - . | tar -C "$out/frames" -xf - || fail "$id 帧树过滤拷贝失败"
      [ -d "$out/frames/dance" ] && fail "$id 过滤树里还有 dance/ ⇒ 排除规则没生效，产物会带舞"

      python3 "$REPO/tools/pack.py" --pet "$id" --out "$out" \
          --display-name "$name" >>"$LOG" 2>&1 \
        || fail "$id pack.py 非 0（见 $LOG）"
      python3 "$REPO/tools/validate.py" --dir "$out" >>"$LOG" 2>&1 \
        || fail "$id validate.py 非 0（见 $LOG）"

      # 形制闸：免费档就该是**单张 format-2、40 行、无拍点**。这四条不是装饰——它红了说明裁剪链
      # 悄悄把分段或舞蹈带回来了，而 zip 与 validate 都看不出来。
      python3 -c '
import json, os, sys
m = json.load(open(sys.argv[1]))
assert m["format"] == 2, "format=%r ≠ 2（免费档不许带 sheets）" % m["format"]
assert "sheets" not in m, "带 sheets ⇒ 过滤树混进了舞蹈行"
st = m.get("states", {})
assert "dance" not in st, "states 里还有 dance"
rows = sum(len(v["rows"]) for v in st.values())
assert rows == 40, "逻辑行数 %d ≠ 40（底盘行表漂了）" % rows
beats = {}
if os.path.exists(sys.argv[2]):
    beats = json.load(open(sys.argv[2])).get("beats") or {}
assert not beats, "sounds.json 里还有 beats ⇒ 免费包带拍点"
print("  shape ok: format=2 rows=%d states=%d beats=%d" % (rows, len(st), len(beats)))
' "$out/pet.json" "$out/sounds.json" || fail "$id 产物形制不是「format-2 单张 40 行、无拍点」"

      cp -r "$out" "$STAGE/pets/$id"
      rm -rf "$STAGE/pets/$id/frames"        # 帧树不是产物，只装 sheet/清单/polygon/sounds
      if find "$STAGE/pets/$id" -name '*.ogg' -print -quit | grep -q .; then
        fail "$id 包内还有 *.ogg ⇒ 音频没裁干净"
      fi
      npet=$((npet + 1))
      echo "FREE_PACK pet=$id $(du -sh "$STAGE/pets/$id" | cut -f1)"
      ;;
    acc)
      # 配件没舞没声 ⇒ 免费与付费**同一份字节**，名单只决定"这件进不进包"
      [ -f "$ACC_SRC/$id/accessory.json" ] || fail "$id 不是在册配件（$ACC_SRC/$id/accessory.json 不在）"
      rm -rf "$STAGE/accessories/$id"
      cp -r "$ACC_SRC/$id" "$STAGE/accessories/$id"
      nacc=$((nacc + 1))
      echo "FREE_PACK acc=$id $(du -sh "$STAGE/accessories/$id" | cut -f1)"
      ;;
    *) fail "名单行形制不认：「$row」⇒ 每行只吃 pet <id> 或 acc <id>" ;;
  esac
done
[ $((npet + nacc)) -gt 0 ] || fail "名单解析完是空的（${#ROWS[@]} 行全被吃掉了）"

# 包内清单 = pack.rs 第 1 步读的 `manifest.toml`（§3.11.1 的十二键，手写解析、未知键整包拒）。
# 三条当场量出来的形制：
#   kind = "bundle" —— 混合包唯一合法声明（"pets"/"accessories" 会把另一类判成不一致，pack.rs:149）
#   store = "free"  —— 与 price_cents 互斥（licenses.rs:246：free 带价格 = 拒）
#   **不写 signature 那一行**：附署签的是**整只 zip 的字节**，而 manifest 在 zip 里面
#     ⇒ 写回执 = 改包 = 破签，数学上不可能同源。回执字段留给"渠道页上另存的那枚哈希"，
#     本产线没有那个渠道 ⇒ 空着，install 侧走 unsigned 显示位（㉙ 的裁决，这里兑现成产物事实）。
printf 'format = 1\nid = "%s"\ntitle = "%s"\nkind = "bundle"\nstore = "free"\npack_path = "%s"\nrelease_notes = "%s"\nis_dlc = false\n' \
  "$PACK_ID" "$PACK_TITLE" "${PACK_PATH#$REPO/}" "$PACK_NOTES" > "$STAGE/manifest.toml"
printf 'items = [' >> "$STAGE/manifest.toml"
for row in "${ROWS[@]}"; do
  set -- $row
  printf '"%s", ' "$2" >> "$STAGE/manifest.toml"
done
printf ']\n' >> "$STAGE/manifest.toml"

# 出包：zip -0 -r（store-only = petstore 读侧只吃这个，见 packs/README.md）；
# 包内根 = manifest.toml + pets/ + accessories/，正是 pack.rs:106 那句 kind 唯一事实源的布局。
rm -f "$PACK_PATH" "$PACK_PATH.minisign"
( cd "$STAGE" && zip -0 -qr "$PACK_PATH" manifest.toml pets accessories ) || fail "打 zip 失败"
echo "FREE_PACK pack=${PACK_PATH#$REPO/} $(stat -c%s "$PACK_PATH") B items=pet:$npet/acc:$nacc"

if [ "$SIGN" -eq 1 ]; then
  key="$REPO/license/keys/opet.key.minisign"
  [ -x "$REPO/target/release/opet" ] || fail "要签而 ./target/release/opet 不在（先 cargo build --release）"
  [ -f "$key" ] || fail "要签而私钥不在 $key ⇒ 用 --no-sign 明写这一轮不签，不许把跳过当签过"
  "$REPO/target/release/opet" pack sign "$PACK_PATH" --key "$key" >>"$LOG" 2>&1 \
    || fail "签附署失败（见 $LOG）"
  echo "FREE_PACK signed（附署 = ${PACK_PATH#$REPO/}.minisign）"
  # 回读证人 = 产品自己的门（不是脚本自说自话）：verify 会重开 zip、把 manifest 的 items
  # 与包内实物逐枚对表（pack.rs:130 那段"两个事实源必须互相印证"），并打附署判定 sig=。
  "$REPO/target/release/opet" pack verify "$PACK_PATH" 2>&1 | tee -a "$LOG" | tail -6
  [ "${PIPESTATUS[0]}" -eq 0 ] || fail "opet pack verify 非 0：包自己读不回来说明产线出的不是包（见 $LOG）"
else
  echo "FREE_PACK 未签（--no-sign 明写的，不是漏的）"
fi

echo "FREE_PACK 完成 pet=$npet acc=$nacc ⇒ ${PACK_PATH#$REPO/}（名单 = packs/free_roster.txt，㉝ 已点名）"

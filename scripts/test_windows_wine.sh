#!/usr/bin/env bash
# M8（设计书 §6.1.26）—— Windows 客户端的 Wine 验收脚本 = M7-g 那五轮手工命令的固化。
#
# 为什么值得落成脚本：M7-g 的读数是真的，但它不可重放——下一轮改动了 win32 面之后，
# "Wine 上也绿过"这句话必须能由一条命令重新证出来，而不是靠 daily 里的表格。
# 判据全部落在**退出码与日志 token** 上，不落在"跑完没炸"上。
#
# 用法：
#   bash scripts/test_windows_wine.sh                # 全轮（含一次测试 exe 编译）
#   SKIP_BUILD=1 bash scripts/test_windows_wine.sh   # 直接用已编好的测试 exe
#   LIVE_SECONDS=30 bash scripts/test_windows_wine.sh  # 加长两轮 live（默认 10/20）
#
# ⚠️ 三条边界（每条都对应回报表里"要真机"的那几格）：
#   * **Wine 读数不是 Win11 判据**（D5）。本脚本判得动的只有：类型与逻辑在真 Win32 API
#     上自洽（轮 3）、启动链与摘要 token 齐（轮 6/7）、拒绝路径给理由（轮 2/8/9）、
#     安装包的磁盘面与 HKCU 面（轮 10 = 全勾包静默装/装出来的树/静默卸载留数据，独立临时
#     prefix；轮 11 = ㊼ 免费包磁盘面：素材件数 / 零 *.ogg / 渠道标 / 卸载留数据，另一枚独立
#     prefix —— 渠道标首写者赢，两轮的 prefix 绝不共享）。
#     PrivateWorkingSet 恒 0 ⇒ ≤340 MiB 那条在这里**无量**；PER_MONITOR_AWARE_V2 标签
#     判的是 SetProcessDpiAwarenessContext 的返回值，Wine 的 TRUE ≠ Win11 的 TRUE。
#   * **交互四件（菜单/换装/抽卡/面板）不在此脚本内** —— HTTRANSPARENT 窗外不投递事件，
#     合成点击进不了分层窗口那条命中链，那四件是"要用户本人点"的目视格（真机或桌面 Wine）。
#   * 默认 `WINEDEBUG=-all` 会**吃掉 fixme 行**：这一轮看不见 `DPI context 0x22` 不等于
#     Wine 修好了。要判 Wine 的 DPI 行为就 WINEDEBUG=fixme-all 重跑轮 6 并自己读日志。

set -u
cd "$(dirname "$0")/.." || exit 2
ROOT="$PWD"

export WINEPREFIX="${WINEPREFIX:-$HOME/.opet-win32}"
export WINEDLLOVERRIDES="mscoree,mshtml="
export WINEDEBUG="${WINEDEBUG:--all}"
TARGET="x86_64-pc-windows-gnu"
RECT_SECONDS="${RECT_SECONDS:-20}"
LIVE_SECONDS="${LIVE_SECONDS:-10}"
SKIP_BUILD="${SKIP_BUILD:-0}"

LOG_DIR="$HOME/.local/share/opet/scratch"
mkdir -p "$LOG_DIR" || { echo "建不出 $LOG_DIR" >&2; exit 2; }
LOG="$LOG_DIR/wine_m8_$(date +%FT%H-%M-%S%:z).log"
FAILURES=0
PASS_COUNT=0
SKIPPED=()

note() { echo "== $*"; }
ok()   { PASS_COUNT=$((PASS_COUNT + 1)); echo "   ✅ $*" | tee -a "$LOG"; }
bad()  { FAILURES=$((FAILURES + 1)); echo "   ❌ $*" | tee -a "$LOG"; }
# 「这一格没跑」与「这一格绿了」是两个不同的事实，汇总必须打得出来（build_windows.sh 第 7 步
# 的 SKIP 同口径）。第 9/10/11 轮都依赖盘上样本（账本 / 两枚安装包），缺样本时点名而不是默默少判。
skipped() { SKIPPED+=("$*"); echo "   ⚠️ SKIP $*" | tee -a "$LOG"; }

# 一条 Wine 调用：$1 = 日志段名，其余 = argv。stdout+stderr 全进 $LOG，退出码单独拿。
run_wine() {
  local seg="$1"; shift
  echo "--- $seg ---" >>"$LOG"
  wine "$@" >>"$LOG" 2>&1
  local code=$?
  echo "[$seg exit=$code]" >>"$LOG"
  return $code
}

# token 判据：从日志里固定串匹配（这些行含反斜杠与引号，一律 -F，不碰正则）。
check() {
  local seg="$1" pat="$2" want="$3"   # want: yes|no
  if grep -qF -- "$pat" "$LOG"; then
    [ "$want" = "yes" ] && ok "$seg：命中「$pat」" || bad "$seg：本不该出现「$pat」"
  else
    [ "$want" = "yes" ] && bad "$seg：缺「$pat」" || ok "$seg：无「$pat」（按预期）"
  fi
}

command -v wine >/dev/null || { echo "PATH 里没有 wine" >&2; exit 2; }
[ -d "$WINEPREFIX" ] || { echo "WINEPREFIX=$WINEPREFIX 不存在 ⇒ 先 wineboot -u 初始化" >&2; exit 2; }

EXE="target/$TARGET/release/opet-overlay-win32.exe"
[ -f "$EXE" ] || { echo "$EXE 不存在 ⇒ 先跑 bash scripts/build_windows.sh（或 -p overlay-win32 --target $TARGET --release）" >&2; exit 2; }
[ -f "assets/pets/tiger/pet.json" ] || { echo "缺 assets/pets/tiger/pet.json" >&2; exit 2; }

# ── ㊽ PE 子系统常驻判据（真机第四问「双击不许弹命令行窗」）────────────────
# 这把尺量的是成品 PE 头，与 build_windows.sh 第 5 步同源：属性被删时所有 token 判据照绿
# （输出走继承句柄），只有这里红 ⇒ 判据必须长驻，不是打包时的一次性验货。
SUBSYS_OBJDUMP=""
for tool in x86_64-w64-mingw32-objdump llvm-objdump objdump; do
  command -v "$tool" >/dev/null && { SUBSYS_OBJDUMP="$tool"; break; }
done
note "PE 子系统（Windows GUI = 双击无黑框）"
if [ -n "$SUBSYS_OBJDUMP" ]; then
  SUBSYS_LINE=$("$SUBSYS_OBJDUMP" -p "$EXE" 2>/dev/null | grep -i '^Subsystem' | head -1)
  printf '%s\n' "$SUBSYS_LINE" | grep -q GUI &&
    ok "PE 子系统 = Windows GUI（实测：$SUBSYS_LINE）" ||
    bad "PE 子系统不是 GUI ⇒ 双击会弹命令行窗（真机第四问复发；实测：$SUBSYS_LINE）"
else
  skipped "PE 子系统（三个 objdump 都不在场 ⇒ 头读不了）"
fi

# 会写 target/ 的命令不许并发（§6.1.25 ⑨-6）：默认让 cargo 自己串行，但抢一个 flock 兜底。
BUILD_LOCK="$ROOT/target/.opet-build.lock"
TEST_EXES=()
if [ "$SKIP_BUILD" != "1" ]; then
  exec 9>"$BUILD_LOCK"
  flock -n 9 || { echo "另一个构建正持有 $BUILD_LOCK ⇒ 等它结束再跑（并发写 target/ 会踩坏两边的留盘日志）" >&2; exit 2; }
  note "编交叉测试 exe（overlay-win32 + petstore，--no-run；JSON 清单留档）"
  JSON_LOG="$LOG_DIR/wine_m8_testjson_$(date +%FT%H-%M-%S%:z).log"
  cargo test --no-run -p overlay-win32 -p petstore --target "$TARGET" --message-format=json \
    >"$JSON_LOG" 2>>"$LOG"
  [ $? = 0 ] || { tail -20 "$LOG" >&2; echo "交叉测试编译失败（stderr 日志 = $LOG）" >&2; exit 1; }
  # 族名单取自这次编译的产物清单：新加一个 tests/*.rs 不需要改这个脚本
  #（手抄名单 = 下一轮悄悄漏测的形状）。
  mapfile -t TEST_EXES < <(grep -o '"executable":"[^"]*\.exe"' "$JSON_LOG" | sed 's/.*:"//; s/"$//' | grep -v '/examples/' | sort -u)
fi
if [ "${#TEST_EXES[@]}" = 0 ]; then
  # SKIP_BUILD=1 或 JSON 读不出 ⇒ 退回 glob，但只收本脚本两个包的族
  #（debug/deps 里躺着别的包的历史 exe，全收 = 把不相干的包也算进本轮判据）。
  shopt -s nullglob
  TEST_EXES=(target/$TARGET/debug/deps/overlay_win32-*.exe
             target/$TARGET/debug/deps/opet_overlay_win32-*.exe
             target/$TARGET/debug/deps/petstore-*.exe
             target/$TARGET/debug/deps/audit_verify-*.exe
             target/$TARGET/debug/deps/equipped_roundtrip-*.exe
             target/$TARGET/debug/deps/ledger_roundtrip-*.exe
             target/$TARGET/debug/deps/pack_install-*.exe
             target/$TARGET/debug/deps/pack_inventory-*.exe
             target/$TARGET/debug/deps/paid_randomness-*.exe
             target/$TARGET/debug/deps/schema_redlines-*.exe)
  shopt -u nullglob
fi

# ── 1/11 --help：参数面文本 ────────────────────────────────────────────────
note "1/11 --help"
run_wine "help" "$EXE" --help || bad "--help 退出码非 0"
check "help" "USAGE: opet-overlay-win32" yes
check "help" "no --ipc" yes
check "help" "no --no-cursor" yes

# ── 2/11 三条 REFUSED 点名拒绝：拒绝必须有理由、有 USAGE、退 2 ─────────────
note "2/11 REFUSED 开关（--ipc / --ipc-path / --no-cursor）"
for flag in --ipc --ipc-path --no-cursor; do
  run_wine "refused:$flag" "$EXE" "$flag"
  code=$?
  [ "$code" = 2 ] && ok "$flag：exit 2" || bad "$flag：exit $code（拒绝没落地）"
  check "refused:$flag" "USAGE: opet-overlay-win32" yes
done
# --ipc-path 带值也必须被点名拒（不是"值吃了旗就放行"）
run_wine "refused:--ipc-path X" "$EXE" --ipc-path /tmp/x.sock
[ $? = 2 ] && ok "--ipc-path 带值同样 exit 2" || bad "--ipc-path 带值退出码非 2"

# ── 3/11 交叉测试 exe 在 Wine 里真跑（M7-g 轮①的固化）────────────────────
note "3/11 交叉 lib 测试 exe（overlay-win32；petstore 族一并）"
# 同名多份 = 历史 hash 残留，一律取最新那份，否则测的是旧代码。
for base in $(printf '%s\n' "${TEST_EXES[@]}" | sed 's|.*/||; s|-[^-]*\.exe$||' | sort -u); do
  newest=$(ls -t target/$TARGET/debug/deps/${base}-*.exe 2>/dev/null | head -1)
  [ -n "$newest" ] || continue
  run_wine "libtest:$base" "$newest"
  code=$?
  if [ "$code" = 0 ]; then
    ok "$base.exe：exit 0"
    check "libtest:$base" "test result: ok" yes
  else
    bad "$base.exe：exit $code（test result 行没打 ok ⇒ 见日志尾部）"
    tail -5 "$LOG" >&2
  fi
done

# ── 4/11 --probe：五节全有数、exit 0（M7-g 轮②）──────────────────────────
note "4/11 --probe（期望 PASS / exit 0）"
run_wine "probe" "$EXE" --probe
[ $? = 0 ] && ok "--probe：exit 0" || bad "--probe：exit 非 0 ⇒ 这台 Wine 的分层窗口符号或监视器枚举坏了"
check "probe" "UpdateLayeredWindow 解析得到" yes
check "probe" "⇒ PASS" yes
check "probe" "GetDpiForSystem = 96" yes
# 这条是 M7 那轮假阴性的反面教材：符号查找必须点名 "user32.dll"，
# 若哪天有人改回 GetModuleHandleW(null)，这里会红 —— 红的是病，不许放宽。
check "probe" "解析不到" no
# ㉗ 第五节 = 托盘。同一枚绊线的第二个样本：`read_shell_symbol` 必须点名 "shell32.dll"，
# 写回 `null` 会让那一格退化成 `None`（正文 = "这一格没有读数"）⇒ 这两条同时红。
check "probe" "== 托盘（shell32）" yes
check "probe" "Shell_NotifyIconW 解析得到" yes

# ── 5/11 --probe --monitor DISPLAY9：拒绝要有理由（M7-g 轮③）──────────────
note "5/11 --probe --monitor DISPLAY9（期望 FAIL / exit 1）"
run_wine "probe-miss" "$EXE" --probe --monitor DISPLAY9
[ $? = 1 ] && ok "--probe --monitor DISPLAY9：exit 1" || bad "点名不存在的监视器居然退 0"
check "probe-miss" "点名未命中" yes
check "probe-miss" "⇒ FAIL" yes
# 裸旗拒收值（与 Wayland 那家行为不同，同名不同物 = §6.1.26 登记的偏离）
run_wine "probe-inline" "$EXE" --probe=0
[ $? = 2 ] && ok "--probe=0：exit 2（本平台是裸旗）" || bad "--probe=0 退出码非 2"

# ── 6/11 --test-rect：第一批冻结行为逐字不变 ──────────────────────────────
note "6/11 --test-rect --seconds $RECT_SECONDS"
run_wine "test-rect" "$EXE" --test-rect --seconds "$RECT_SECONDS"
[ $? = 0 ] && ok "--test-rect：exit 0（自己到点退出）" || bad "--test-rect 退出码非 0"
check "test-rect" "矩形档=是" yes
check "test-rect" "windows overlay 摘要：" yes
check "test-rect" "scale 1.00×（PER_MONITOR_AWARE_V2）" yes
check "test-rect" "buffer 错误 0" yes

# ── 7/11 live：本体 + --db + OPET_PETS/OPET_ACCESSORIES + --allow-unowned-pets（M7-g 轮④）
note "7/11 live --seconds $LIVE_SECONDS（tiger + 新库 + 库根注入）"
mkdir -p "$ROOT/scratch"
DB_WIN=$(winepath -w "$ROOT/scratch/wine_m8.db" 2>/dev/null)
rm -f "$ROOT/scratch/wine_m8.db"
PETS_WIN=$(winepath -w "$ROOT/assets/pets" 2>/dev/null)
ACC_WIN=$(winepath -w "$ROOT/assets/accessories" 2>/dev/null)
[ -n "$DB_WIN" ] || { bad "winepath 转不出绝对路径"; }
OPET_PETS="$PETS_WIN" OPET_ACCESSORIES="$ACC_WIN" \
  run_wine "live" "$EXE" --manifest assets/pets/tiger/pet.json \
  --seconds "$LIVE_SECONDS" --db "$DB_WIN" --allow-unowned-pets --seed 24
[ $? = 0 ] && ok "live：exit 0（自己到点退出 = report() 跑过了）" || bad "live 退出码非 0 ⇒ 摘要没落盘，这一轮不算数"
check "live" "未拥有本体放行=是" yes
check "live" "← cli --db（schema 已建/验" yes
# ㉟ 首启自动送：scratch 新库无渠道文件 = fail-open ⇒ 满额 15 件（每轮 rm -f 重开 = 确定性读数）。
check "live" "win: starter 赠送 新增=15" yes
check "live" "gacha: 库已就绪" yes
check "live" "⇒ 10 只可换" yes
check "live" "⇒ 2 件可用" yes
check "live" "五档合计" yes
check "live" "⇒ OK（互斥且齐）" yes
check "live" "延后 0" yes
check "live" "buffer 错误 0" yes
check "live" "帧回调看门狗 0" yes
check "live" "windows overlay 摘要：" yes
# 配置链来源行：存在 = 「已读取」，首轮不存在 = 「不存在」—— 两种都必须明说，不许沉默。
if grep -qF "config.toml（已读取）" "$LOG"; then
  ok "live：配置链走到「已读取」档"
elif grep -qF "config.toml 不存在" "$LOG"; then
  ok "live：配置链如实打「不存在」（首轮形状）"
else
  bad "live：配置来源行两档都没打 ⇒ M7-e 那条链断了"
fi

# ── 7b/11 ㊾ 权益刷新链的装机面：link → grant → 重放 → refund → status ──────
# 文件形制（这个二进制零 HTTP ⇒ 清单从 --license-file 进），夹具 = 仓库
# tests/fixtures/license/（夹具钥不是官方钥 ⇒ 必须 --license-trust-key，缺它 UnknownKey 红 =
# 正确行为，这里拿它当正面信任根用，与宿主测同一对文件）。scratch 库每轮 rm -f = 确定性读数。
note "7b/11 license 三臂（scratch 库 + 真夹具 + 附署/坏签两形）"
LDB_WIN=$(winepath -w "$ROOT/scratch/wine_m8_lic.db" 2>/dev/null)
rm -f "$ROOT/scratch/wine_m8_lic.db"
FIX_WIN=$(winepath -w "$ROOT/tests/fixtures/license" 2>/dev/null)
[ -n "$LDB_WIN" ] && [ -n "$FIX_WIN" ] || bad "winepath 转不出 license 判据所需的路径"
run_wine "lic-link" "$EXE" --license-link --db "$LDB_WIN" \
  --itch Tester --email tester@example.com
[ $? = 0 ] && ok "license link：exit 0" || bad "license link 退出码非 0"
check "lic-link" "win license link:" yes
run_wine "lic-grant" "$EXE" --license-sync --db "$LDB_WIN" \
  --license-file "$FIX_WIN/manifest_grant.json" --license-trust-key "$FIX_WIN/test.pub.minisign"
[ $? = 0 ] && ok "license sync(grant)：exit 0" || bad "license sync(grant) 退出码非 0"
check "lic-grant" "win license sig=ok" yes
check "lic-grant" "win license sync granted=1 revoked=0 untouched=0 stale=0" yes
# 同一份重喂 = 重放闸退回（退 0、行里 stale=1 自会说话 = 与 CLI 家同一个极性）。
run_wine "lic-replay" "$EXE" --license-sync --db "$LDB_WIN" \
  --license-file "$FIX_WIN/manifest_grant.json" --license-trust-key "$FIX_WIN/test.pub.minisign"
[ $? = 0 ] && ok "license sync(重放)：exit 0（拒而不炸）" || bad "重放退回不该是失败退出码"
check "lic-replay" "stale=1" yes
# 退款清单（generated_at 更新）⇒ 撤销；随后旧 grant 翻不回（在宿主测里钉死，这里判装机面同链）。
run_wine "lic-refund" "$EXE" --license-sync --db "$LDB_WIN" \
  --license-file "$FIX_WIN/manifest_refund.json" --license-trust-key "$FIX_WIN/test.pub.minisign"
[ $? = 0 ] && ok "license sync(refund)：exit 0" || bad "license sync(refund) 退出码非 0"
check "lic-refund" "win license sync granted=0 revoked=1 untouched=0 stale=0" yes
# 只读档：退款后 opet_full 必须无、水位线必须停在退款那份（status 承诺一字不写）。
run_wine "lic-status" "$EXE" --license-status --db "$LDB_WIN"
[ $? = 0 ] && ok "license status：exit 0" || bad "license status 退出码非 0"
check "lic-status" "win license opet_full=无" yes
check "lic-status" "win license last_manifest=ts=1700000001" yes
# 反面件：parse 过得去、数学过不去 ⇒ 必须红在验签闸且退 2（= 参数/运行错档，不是权益档）。
run_wine "lic-badsig" "$EXE" --license-sync --db "$LDB_WIN" \
  --license-file "$FIX_WIN/manifest_badsig.json" --license-trust-key "$FIX_WIN/test.pub.minisign"
[ $? = 2 ] && ok "license sync(坏签)：exit 2" || bad "坏签没被拦在闸外（退出码 $?）"
check "lic-badsig" "验签没过" yes

# ── 7c/11 ㊿ 同意门 + 顺带排期：watch 登记（零发包）→ 开机迟到 → unwatch 关窗 ──
# 这一段判的是**行为**而不是字节：Windows 那一侧真有一次自动发包，Linux 测例看不见。
# 地址 = `https://opet.invalid/m.json`（RFC 2606 把 .invalid 留给"保证解析不到"）⇒
# "出发 + 没成 + 退 0 + 下一格退避" 是确定读数，不是对这台机器网络的赌注。
# 库 = 独立 scratch（每轮 rm -f），与 7b 那份权益库分开：7b 的 status 水位线判据
# 不该被这一段的行碰着。
#
# 为什么下面用 check_seg 而不是现成的 check：`check` 的 token 判据是**全日志**匹配，
# 同词两极性在这一段必然撞上 —— 「win license auto」既该在顺带格在场、又该在登记臂与
# 关窗格缺席。全日志 grep 对这种"这一格不许有"结构上判不了（判了也是假绿）。
# 切段 = 取 `--- 段名 ---` 与 `[段名 exit=N]` 之间那截（run_wine 的两枚边界自己写的）。
seg() {
  awk -v s="--- $1 ---" -v e="[$1 exit=" '
    started && index($0, e) { exit }
    started { print }
    index($0, s) { started = 1 }
  ' "$LOG"
}
check_seg() {
  local s="$1" pat="$2" want="$3"
  if seg "$s" | grep -qF -- "$pat"; then
    [ "$want" = "yes" ] && ok "$s：命中「$pat」" || bad "$s：本不该出现「$pat」"
  else
    [ "$want" = "yes" ] && bad "$s：缺「$pat」" || ok "$s：无「$pat」（按预期）"
  fi
}
WATCH_DB="$ROOT/scratch/wine_m8_watch.db"
WDB_WIN=$(winepath -w "$WATCH_DB" 2>/dev/null)
rm -f "$WATCH_DB"
[ -n "$WDB_WIN" ] || bad "winepath 转不出 watch 判据所需的库路径"
WURL="https://opet.invalid/m.json"
note "7c/11 license watch 两臂 + 顺带迟到 + 关窗静默（保留地址 = 必败）"
run_wine "lic-watch" "$EXE" --license-watch --db "$WDB_WIN" --url "$WURL"
[ $? = 0 ] && ok "license watch：exit 0" || bad "license watch 退出码非 0"
check_seg "lic-watch" "win license watch=on url=$WURL" yes
check_seg "lic-watch" "win license watch: 从此" yes
# 同意门与执行分开 = 这一格的本意：登记那一发**不许**顺手发包。
check_seg "lic-watch" "win license auto" no
# 三条闸：缺 --url / 裸旗带值 / --url 挂到别家臂上 —— 全部退 2 且点名。
run_wine "lic-watch-nourl" "$EXE" --license-watch --db "$WDB_WIN"
[ $? = 2 ] && ok "license watch 缺 --url：exit 2" || bad "缺地址的登记臂没被拒（退出码 $?）"
check_seg "lic-watch-nourl" "win license watch 要带 --url" yes
run_wine "lic-watch-inline" "$EXE" --license-watch=1 --db "$WDB_WIN"
[ $? = 2 ] && ok "license watch 带值：exit 2（本平台是裸旗）" || bad "--license-watch=1 退出码非 2"
check_seg "lic-watch-inline" "--license-watch 是裸旗" yes
run_wine "lic-url-owner" "$EXE" --license-status --db "$WDB_WIN" --url "$WURL"
[ $? = 2 ] && ok "--url 挂错臂：exit 2" || bad "--url 的归属闸没拦住（退出码 $?）"
check_seg "lic-url-owner" "--url 只属于 --license-watch" yes
# status 自此要能说"这扇窗开着"（用户问的第一件事 = 我刚才点的算不算数）。
run_wine "lic-watch-status" "$EXE" --license-status --db "$WDB_WIN"
[ $? = 0 ] && ok "license status（开窗后）：exit 0" || bad "开窗后 status 退出码非 0"
check_seg "lic-watch-status" "win license watch=on" yes
check_seg "lic-watch-status" "win license auto_attempt=无" yes
# 开机顺带那一发：到点 = 启动即发（水位线为空 ⇒ sync_due 答"该发了"）。
# 判据三条同框：出发（线程真起了）／没成（保留地址必败）／退 0（环没被网络拖住）。
run_wine "lic-auto" "$EXE" --manifest assets/pets/tiger/pet.json --seconds 6 \
  --db "$WDB_WIN" --allow-unowned-pets --seed 24
[ $? = 0 ] && ok "顺带那一发：exit 0（网络在环外，宠物不等它）" || bad "顺带轮 GUI 退出码非 0 ⇒ 线程或排期把环拖住了"
check_seg "lic-auto" "win license auto: 出发" yes
check_seg "lic-auto" "win license auto: 这一发没成" yes
# 失败**不推**水位线（否则一次断网把顺带压成 48 h）：下一格只活在 300 s 退避里，库上无痕。
run_wine "lic-auto-status" "$EXE" --license-status --db "$WDB_WIN"
check_seg "lic-auto-status" "win license auto_last=无" yes
# 账面证人（比日志硬一档）：出网之前写的那一行在 ⇒ 这一格真走到过发包，不是提前悄悄返回。
check_seg "lic-auto-status" "win license auto_attempt=ts=" yes
# 关窗臂 + 幂等（第二次删不到东西也要退 0 并说清"本来就没登记过"）。
run_wine "lic-unwatch" "$EXE" --license-unwatch --db "$WDB_WIN"
[ $? = 0 ] && ok "license unwatch：exit 0" || bad "license unwatch 退出码非 0"
check_seg "lic-unwatch" "win license watch=off" yes
run_wine "lic-unwatch-again" "$EXE" --license-unwatch --db "$WDB_WIN"
[ $? = 0 ] && ok "license unwatch（再跑）：exit 0" || bad "幂等那一路退非 0（退出码 $?）"
check_seg "lic-unwatch-again" "本来就没登记过" yes
# https 尺在**开闸处**报，不拖到发包时（此刻库已被上面两条 unwatch 清空 ⇒ 拒完之后 status
# 仍该读 off）。这两半钉的是同一件事：非 https 地址既退 2，也**一个键都不落** —— 落了就等于
# 下次开机去发 http，而「只走 https」那句承诺住在 `petstore::entitlements::watch_open` 里。
run_wine "lic-watch-http" "$EXE" --license-watch --db "$WDB_WIN" --url "http://insecure.invalid/m.json"
[ $? = 2 ] && ok "http 地址：exit 2（尺在开闸处，不等发包）" || bad "非 https 地址没被拒（退出码 $?）"
check_seg "lic-watch-http" "清单地址不合形制" yes
check_seg "lic-watch-http" "win license watch=on" no
run_wine "lic-http-status" "$EXE" --license-status --db "$WDB_WIN"
[ $? = 0 ] && ok "license status（被拒之后）：exit 0" || bad "被拒之后的 status 退出码非 0"
check_seg "lic-http-status" "win license watch=off" yes
# 关窗之后 = 默认形状：一整轮 GUI 里 `win license auto` 一个字都不许出现（缺 check 的
# 全日志匹配会被上面那格污染 ⇒ 这里必须切段）。
run_wine "lic-closed" "$EXE" --manifest assets/pets/tiger/pet.json --seconds 6 \
  --db "$WDB_WIN" --allow-unowned-pets --seed 24
[ $? = 0 ] && ok "关窗后一轮：exit 0" || bad "关窗后 GUI 退出码非 0"
check_seg "lic-closed" "win license auto" no
check_seg "lic-closed" "win license" no

# ── 8/11 --db 相对路径：落笔前拒绝（源级门禁之外的运行时面）───────────────
note "8/11 --db 相对路径（期望 exit 2 且点名绝对路径）"
run_wine "db-relative" "$EXE" --manifest assets/pets/tiger/pet.json --seconds 2 --db scratch/relative.db
code=$?
[ "$code" = 2 ] && ok "相对 --db：exit 2" || bad "相对 --db 没被拒（退出码 $code）"
check "db-relative" "存档路径必须是绝对路径" yes

# ── 9/11 跨平台账本回归：Linux 的 opet 读 Windows 二进制写下的库（M6 那格的固化）
# 样本 = m6 那轮 Wine 真跑写下的 m6.db（12 条抽取）。⚠️ 第 7 轮的新库**不能**当样本：
# banner 惰性到开菜单那一刻才装，无人点击的库上 audit verify 必然报「库里没有 banner」——
# 那是正确结果，不是病（11-25 实测）。head 哈希钉死 = 整条重放链不许悄悄漂移。
note "9/11 opet audit verify --db <Wine 写下的 m6.db>"
M6_DB="$WINEPREFIX/drive_c/users/jun/AppData/Local/opet/m6.db"
HOST_BIN="target/release/opet"
if [ ! -f "$M6_DB" ]; then
  skipped "9/11（$M6_DB 不在 ⇒ M6 那轮的账本样本被清过）"
elif [ ! -f "$HOST_BIN" ]; then
  skipped "9/11（没有 target/release/opet ⇒ cargo build --release 后重跑）"
else
  "$HOST_BIN" audit verify --db "$M6_DB" >>"$LOG" 2>&1
  code=$?
  [ "$code" = 0 ] && ok "audit verify：exit 0" || bad "Windows 写下的账本在 Linux 读不回来（退出码 $code，见日志尾部）"
  check "audit" "len=12" yes
  check "audit" "head=9913a0648dbd26985a1cbbf3b64660d3b51f865e08d05e2966f73c2f64ff819f" yes
fi

# ── 10/11 NSIS 安装包：静默装 → 磁盘与 HKCU 实测 → 静默卸载留数据（㉗）──────
# 为什么单开一个临时 prefix：这一轮要**真跑卸载器**，而卸载段的判据正是"用户数据没被删"。
# 拿共享 prefix（$WINEPREFIX）试 = 拿第 9 轮那份唯一的跨平台账本样本
# （…/Local/opet/m6.db）当赌注，赌输丢证人、赌赢什么也不多 ⇒ 破坏面关进自己的沙盒。
# 另：本机 Wine 拒在 /tmp 下建 prefix（`'/tmp' is not owned by you`，/tmp = drwxrwxrwt）
# ⇒ 落 scratch。构建脚本第 7 步探不到 makensis 时是 SKIP 并打红字，这里同理：没跑就点名。
note "10/11 NSIS 安装包（静默装 / 树与注册表实测 / 静默卸载）"
SETUP="$ROOT/dist/opet-win32-setup.exe"
IPFX="$LOG_DIR/wine_installer_prefix"
if [ ! -f "$SETUP" ]; then
  skipped "10/11（盘上没有 $SETUP ⇒ 安装包这一面本轮无量；先看构建脚本第 7 步是不是 SKIP）"
else
  iwine() { local seg="$1"; shift; echo "--- $seg ---" >>"$LOG"; WINEPREFIX="$IPFX" wine "$@" >>"$LOG" 2>&1; local c=$?; echo "[$seg exit=$c]" >>"$LOG"; return $c; }
  # reg 的读数一律收到变量里自己判，不靠整份日志 grep —— 同一 token 在别的轮次可能出现（假绿）。
  # ⚠️ 只收**值行**（REG_SZ / REG_DWORD …）：Wine 的 reg 把"找不到"那行错误打到 **stdout**，
  #   直接判输出空不空 = 缺席读成存在（第一次跑就是这么红了三条，机器完全正常）。
  ireg() { WINEPREFIX="$IPFX" wine reg query "$@" 2>/dev/null | tr -d '\r' | grep -E 'REG_(SZ|DWORD|EXPAND_SZ|MULTI_SZ)'; }
  RUNK='HKCU\Software\Microsoft\Windows\CurrentVersion\Run'
  UNK='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\OPet'
  INST_WIN='C:\opet-inst'
  INST="$IPFX/drive_c/opet-inst"
  WHO=$(id -un)
  APPLOCAL="$IPFX/drive_c/users/$WHO/AppData/Local/opet"
  SMENU="$IPFX/drive_c/users/$WHO/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/OPet"

  rm -rf "$IPFX"
  iwine "installer:wineboot" wineboot -u
  if [ $? != 0 ]; then
    bad "10/11 临时 prefix 建不起来（wineboot 非 0）⇒ 这一轮没有读数"
  else
    # NSIS 的 /D= 硬规则：**必须**是命令行最后一个参数，且路径不带引号（引号会进路径本身）。
    iwine "installer:install" "$SETUP" /S "/D=$INST_WIN"
    [ $? = 0 ] && ok "静默安装：exit 0" || bad "静默安装退出码非 0（见日志 installer:install 段）"
    for f in opet-overlay-win32.exe run.bat help.bat README-win32-test.txt uninstall.exe; do
      [ -f "$INST/$f" ] && ok "装进了 $f" || bad "没装进 $f（$INST 里找不到）"
    done
    # ⚠️ 素材段的"收全了没"只有这里量得动：makensis 3.13 连 /V5 都不打 `File:` 行
    #（实测全勾那遍日志 25 行、`grep -c File:` = 0）⇒ 构建脚本第 7 步早先那把"数日志行"
    # 的尺不存在，已换成"源目录非空 + 交付包严格大于判据样本"，而**装到磁盘上收了几件**
    # 由下面这两行拿（`File /r` 匹配不到东西是完全静默的，正是"少拷一个文件不报错"那条病）。
    SRC_PETS=$(ls -d "$ROOT/dist/opet-win32/assets/pets"/*/ 2>/dev/null | wc -l)
    SRC_ACCS=$(ls -d "$ROOT/dist/opet-win32/assets/accessories"/*/ 2>/dev/null | wc -l)
    INST_PETS=$(ls -d "$APPLOCAL"/pets/*/ 2>/dev/null | wc -l)
    INST_ACCS=$(ls -d "$APPLOCAL"/accessories/*/ 2>/dev/null | wc -l)
    printf '   实测：$INSTDIR 文件 %s 个 / 本体库 %s→%s 只 / 配件库 %s→%s 件 / 素材落点 = %%LOCALAPPDATA%%\\opet\n' \
      "$(find "$INST" -type f 2>/dev/null | wc -l)" "$SRC_PETS" "$INST_PETS" "$SRC_ACCS" "$INST_ACCS"
    [ "$INST_PETS" = "$SRC_PETS" ] && [ "$INST_PETS" -gt 0 ] &&
      ok "本体库整段落进程序自己会找的根（$INST_PETS/$SRC_PETS）" ||
      bad "本体库装了 $INST_PETS/$SRC_PETS 只 ⇒ 那段 File /r 静默少收了东西"
    [ "$INST_ACCS" = "$SRC_ACCS" ] && [ "$INST_ACCS" -gt 0 ] &&
      ok "配件库整段落地（$INST_ACCS/$SRC_ACCS）" ||
      bad "配件库装了 $INST_ACCS/$SRC_ACCS 件 ⇒ 那段 File /r 静默少收了东西"
    # 库根拐杖（M8 真机反馈 1/2）在**装机位置**的反查：这里必须一个 set 都没有。
    SETS_INST=$(grep -c 'OPET_PETS=' "$INST/run.bat" 2>/dev/null)
    [ "$SETS_INST" = 0 ] && ok "装机版 run.bat 零 OPET_PETS=（拐杖已撤，不是靠 .bat 顶两行）" ||
      bad "装机版 run.bat 带 $SETS_INST 行 OPET_PETS= ⇒ 装进库根的承诺没兑现"
    grep -qF -- '%LOCALAPPDATA%\opet\pets' "$INST/run.bat" &&
      ok "装机版 run.bat 的 --manifest 指 LOCALAPPDATA 素材根" ||
      bad "装机版 run.bat 的 --manifest 没指装机位置 ⇒ 指向虚空的相对路径"
    # 字节级那一格：装到盘上的 .bat 必须仍是 CRLF（构建脚本只保证写出去那一下，
    # NSIS 的 File 会不会改行尾是另一件事 ⇒ 在装机结果上再核一次，别推算）。
    grep -q $'\r' "$INST/run.bat" && ok "装机版 run.bat 落盘仍是 CRLF（cmd 读得动）" ||
      bad "装机版 run.bat 是 LF-only ⇒ cmd.exe 会在一行中间断句"
    # ㉚ 渠道标记（D17 批2 拍板 = 「安装期写标」）：装机的第一手事实 = 台账同目录那枚 edition，
    # 运行期由 `materialize_edition` 一次性落进账本 ⇒ 这枚文件必须**装出来就在、且读得出 free**。
    MARK="$APPLOCAL/edition"
    MARK_RAW=$(tr -d '\r\n' <"$MARK" 2>/dev/null)
    [ "$MARK_RAW" = "free" ] && ok "装机写了渠道标记 edition=free（内容实测=「$MARK_RAW」）" ||
      bad "装机没写出可用的渠道标记（实测内容=「$MARK_RAW」）⇒ 首启不会锁，抽卡照旧落盘 = 那条产品承诺没了"
    # 控制面板那一行（DisplayVersion = git describe，是安装包身份的屏上唯一出口）
    ireg "$UNK" /v DisplayName | grep -qF "OPet" && ok "HKCU Uninstall 条目：DisplayName 读回" ||
      bad "HKCU Uninstall 条目读不到 ⇒ 控制面板里不会出现 OPet"
    ireg "$UNK" /v DisplayVersion | grep -q . && ok "HKCU Uninstall 条目：DisplayVersion 有值" ||
      bad "DisplayVersion 空 ⇒ 装机版没有身份行（判据 = 安装包与 git 版本可对上）"
    # 快捷方式：.lnk 里的参数是 UTF-16LE，直接 grep ASCII 永远读不到 ⇒ 先抽掉 NUL 再判。
    # 这是"参数真烘进图标了吗"的盘上证据，不是脚本对自己文本的循环证明。
    LNK="$SMENU/OPet.lnk"
    if [ -f "$LNK" ]; then
      ok "开始菜单快捷方式在场"
      LNKS=$(tr -d '\000' <"$LNK")
      printf '%s' "$LNKS" | grep -qF -- '--manifest' && printf '%s' "$LNKS" | grep -qF -- '--seconds 0' &&
        ok "快捷方式参数带 --manifest 与 --seconds 0（点了不会 REFUSED、不会跑三秒就没）" ||
        bad "快捷方式参数缺 --manifest/--seconds 0 ⇒ 双击是条死路（$LNKS）"
      printf '%s' "$LNKS" | grep -qF -- '--allow-unowned' &&
        bad "快捷方式偷偷带了豁免旗" ||
        ok "快捷方式不带豁免旗（2026-12-02 拍板 4 照守）"
      printf '%s' "$LNKS" | grep -qF -- '--db' &&
        ok "快捷方式带 --db（㉟ 装机口径翻真存档：首启送名单 + config 落盘）" ||
        bad "快捷方式缺 --db ⇒ 装机版还是纯演示态，首启自动送结构上无从发生"
    else
      bad "开始菜单快捷方式不在（$LNK）⇒ 装完没有可点的入口"
    fi
    # 默认不勾自启 = 静默装完 Run 值必须缺席（组件页 /o 那一句的真盘上证据）。
    RUN_DEF=$(ireg "$RUNK" /v OPet)
    [ -z "$RUN_DEF" ] && ok "默认不写 HKCU Run（开机自启档 = 关）" ||
      bad "没勾自启却写了 Run ⇒ 组件页那句默认不勾是假的（$RUN_DEF）"
    # 「仅当不存在才写」这条分支必须**能被证伪**：先把它改成别的值再复装，
    # 若 .nsi 是无条件 FileOpen/覆盖，下面这行就会读回 free ⇒ 红。不种这一枚 = 假绿
    # （复装前后都是 free，两种实现同样绿，判据什么都没判）。
    printf 'full\r\n' > "$MARK"
    # /AUTOSTART 那一档：静默装也要能打开，且写进去的那一行就是快捷方式同一条命令行。
    iwine "installer:autostart" "$SETUP" /S /AUTOSTART "/D=$INST_WIN"
    [ $? = 0 ] && ok "带 /AUTOSTART 复装：exit 0" || bad "/AUTOSTART 复装退出码非 0"
    RUN_AS=$(ireg "$RUNK" /v OPet)
    if [ -n "$RUN_AS" ] && printf '%s' "$RUN_AS" | grep -qF -- '--seconds 0' &&
       printf '%s' "$RUN_AS" | grep -qF -- '--manifest'; then
      ok "/AUTOSTART 生效：Run 值带 --manifest 与 --seconds 0"
    else
      bad "/AUTOSTART 没兑现（Run 值 =「$RUN_AS」）⇒ .onInit 那把 ${GetOptions} 尺没接上段旗"
    fi
    printf '%s' "$RUN_AS" | grep -qF -- '--allow-unowned' &&
      bad "Run 值偷偷带了豁免旗" || ok "Run 值不带豁免旗"
    printf '%s' "$RUN_AS" | grep -qF -- '--db' &&
      ok "Run 值带 --db（㉟ 开机自启写的是真存档）" || bad "Run 值缺 --db ⇒ 开机拉起仍是演示态"
    MARK_AS=$(tr -d '\r\n' <"$MARK" 2>/dev/null)
    [ "$MARK_AS" = "full" ] && ok "复装不覆盖已有渠道标记（种下的 full 读回 = full）" ||
      bad "复装把渠道标记刷成了「$MARK_AS」⇒ 那句「仅当不存在才写」没落在分支上"
    # 静默卸载。NSIS 卸载器把自己拷到 temp 再跑 ⇒ 父进程可能先返回，删文件是异步的；
    # 这里**有界轮询**（最多 10 s）等它落定，不看退出码就判"删干净了"是假绿。
    iwine "installer:uninstall" "${INST_WIN}\\uninstall.exe" /S
    for _ in $(seq 20); do [ ! -f "$INST/opet-overlay-win32.exe" ] && break; sleep 0.5; done
    [ ! -f "$INST/opet-overlay-win32.exe" ] && ok "静默卸载：程序文件已删" ||
      bad "静默卸载后 exe 还在 ⇒ 卸载段没跑（或轮询窗口太短，看日志 installer:uninstall）"
    [ -z "$(ireg "$UNK")" ] && ok "HKCU Uninstall 条目已删（控制面板不再列 OPet）" ||
      bad "卸载后 Uninstall 条目还在 ⇒ 留了个死条目"
    [ -z "$(ireg "$RUNK" /v OPet)" ] && ok "Run 值已删（不会开机拉起一个不存在的路径）" ||
      bad "卸载后 Run 值还在 ⇒ 每次开机报错/静默失败"
    [ ! -f "$LNK" ] && ok "开始菜单快捷方式已删" || bad "卸载后快捷方式还在（点了是死的）"
    # 最要紧的一条留证：卸载**不许**顺手删用户的东西。IfSilent 跳过弹窗那一支唯一的盘上证人。
    [ -f "$APPLOCAL/pets/tiger/pet.json" ] && ok "静默卸载保留了素材与存档位（%LOCALAPPDATA%\\opet 整棵还在）" ||
      bad "静默卸载删掉了 %LOCALAPPDATA%\\opet ⇒ 那句「默认不删」没落在分支上"
    # 渠道标记同一条纪律：它是**那份账本**的事实，不跟程序文件走 ⇒ 卸载不许顺手擦。
    [ -f "$MARK" ] && ok "静默卸载保留渠道标记（$MARK 还在，复装/复用账本的事实不丢）" ||
      bad "静默卸载删掉了渠道标记 ⇒ 复装会当新装重写，「安装期事实」变成安装器每次的心情"
    echo "   临时 prefix 留在 $IPFX（439 MB 量级，下一轮开头自己 rm -rf 重建）" >&2
  fi
fi

# ── 11/11 免费安装包（㊼ 产线产物）：磁盘面专判 ────────────────────────────
# 判的是"免费包装的确实是免费内容集"这一格——第 10 轮吃同一份 installer.nsi 的逻辑（渠道标
# 分支、卸载留数据、快捷方式参数），本轮不重复；本轮独有的只有素材面：件数/零音频/包身份。
# prefix 必须与第 10 轮隔离：edition 是**首写者赢**，混用会互相污染（L338 那格种 full 的
# 反证判的就是"标记不被复装改写"，两轮共 prefix 会让它判到上一轮的残留）。
note "11/11 免费安装包（3 本体 + 6 配件 / 零 *.ogg / 渠道标 / 卸载留数据）"
FSETUP="$ROOT/dist/opet-win32-free-setup.exe"
FIPFX="$LOG_DIR/wine_installer_free_prefix"
if [ ! -f "$FSETUP" ]; then
  skipped "11/11（盘上没有 $FSETUP ⇒ 免费装机面本轮无量；先跑 EDITION=free bash scripts/build_windows.sh）"
else
  fwine() { local seg="$1"; shift; echo "--- $seg ---" >>"$LOG"; WINEPREFIX="$FIPFX" wine "$@" >>"$LOG" 2>&1; local c=$?; echo "[$seg exit=$c]" >>"$LOG"; return $c; }
  freg() { WINEPREFIX="$FIPFX" wine reg query "$@" 2>/dev/null | tr -d '\r' | grep -E 'REG_(SZ|DWORD|EXPAND_SZ|MULTI_SZ)'; }
  FUNK='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\OPet'
  FINST_WIN='C:\opet-finst'
  FINST="$FIPFX/drive_c/opet-finst"
  FWHO=$(id -un)
  FAPPLOCAL="$FIPFX/drive_c/users/$FWHO/AppData/Local/opet"

  rm -rf "$FIPFX"
  fwine "finstaller:wineboot" wineboot -u
  if [ $? != 0 ]; then
    bad "11/11 临时 prefix 建不起来（wineboot 非 0）⇒ 这一轮没有读数"
  else
    fwine "finstaller:install" "$FSETUP" /S "/D=$FINST_WIN"
    [ $? = 0 ] && ok "免费包静默安装：exit 0" || bad "免费包静默安装退出码非 0（见日志 finstaller:install 段）"
    for f in opet-overlay-win32.exe run.bat help.bat README-win32-test.txt uninstall.exe; do
      [ -f "$FINST/$f" ] && ok "免费包装进了 $f" || bad "免费包没装进 $f（$FINST 里找不到）"
    done
    # 件数判据 = 源目录与装出**相等**（源从 dist/opet-win32-free 动态拿，不写死 3/6——
    # 名单将来若按渠道拆表，这里红的是"没装全"，不是"计划变了"）。9+18 的文件数是打印。
    FSRC_PETS=$(ls -d "$ROOT/dist/opet-win32-free/assets/pets"/*/ 2>/dev/null | wc -l)
    FSRC_ACCS=$(ls -d "$ROOT/dist/opet-win32-free/assets/accessories"/*/ 2>/dev/null | wc -l)
    FINST_PETS=$(ls -d "$FAPPLOCAL"/pets/*/ 2>/dev/null | wc -l)
    FINST_ACCS=$(ls -d "$FAPPLOCAL"/accessories/*/ 2>/dev/null | wc -l)
    printf '   实测：$INSTDIR 文件 %s 个 / 本体库 %s→%s 只 / 配件库 %s→%s 件\n' \
      "$(find "$FINST" -type f 2>/dev/null | wc -l)" "$FSRC_PETS" "$FINST_PETS" "$FSRC_ACCS" "$FINST_ACCS"
    [ "$FINST_PETS" = "$FSRC_PETS" ] && [ "$FINST_PETS" -gt 0 ] &&
      ok "免费本体库整段落地（$FINST_PETS/$FSRC_PETS 只）" ||
      bad "免费本体库装了 $FINST_PETS/$FSRC_PETS 只 ⇒ File /r 静默少收（或 staging 与 dist 分叉）"
    [ "$FINST_ACCS" = "$FSRC_ACCS" ] && [ "$FINST_ACCS" -gt 0 ] &&
      ok "免费配件库整段落地（$FINST_ACCS/$FSRC_ACCS 件）" ||
      bad "免费配件库装了 $FINST_ACCS/$FSRC_ACCS 件 ⇒ File /r 静默少收"
    # D17 免费矩阵的定义判据：**零音频**。装机树 + 素材根一起扫，一枚 *.ogg 都不许有
    #（⑨-⑥① 那格"全量内容冒充免费包"要挡的正是这个；sounds.json 同判）。
    FOGG=$(find "$FINST" "$FAPPLOCAL" \( -name '*.ogg' -o -name '*.oga' -o -name '*.mp3' -o -name 'sounds.json' \) 2>/dev/null | wc -l)
    [ "$FOGG" = 0 ] && ok "免费包装机面零音频件（ogg/oga/mp3/sounds.json 全树 $FOGG 枚）" ||
      bad "免费包装机面出现 $FOGG 枚音频/拍点件 ⇒ 裁净链断了，这枚包不是 D17 免费档"
    # 渠道标记：免费包写完必须是 free（与第 10 轮同一条 NSIS 分支，这里吃的是免费包自己的事实）。
    FMARK_RAW=$(tr -d '\r\n' <"$FAPPLOCAL/edition" 2>/dev/null)
    [ "$FMARK_RAW" = "free" ] && ok "免费包装机写了渠道标记 edition=free（实测=「$FMARK_RAW」）" ||
      bad "免费包没写出 free 标记（实测=「$FMARK_RAW」）⇒ 装机不会锁抽卡落盘，商店页那句承诺没了"
    # DisplayVersion 带档（㊼ VER=free-…）= 控制面板能分清装的是哪一枚包。
    freg "$FUNK" /v DisplayVersion | grep -qF "free" &&
      ok "控制面板身份行带档（DisplayVersion 含 free）" ||
      bad "DisplayVersion 没带上 free 档标 ⇒ 两枚包在控制面板里无法区分"
    # 静默卸载：程序文件删净（有界轮询，同第 10 轮的纪律），素材与标记留盘。
    fwine "finstaller:uninstall" "${FINST_WIN}\\uninstall.exe" /S
    for _ in $(seq 20); do [ ! -f "$FINST/opet-overlay-win32.exe" ] && break; sleep 0.5; done
    [ ! -f "$FINST/opet-overlay-win32.exe" ] && ok "免费包静默卸载：程序文件已删" ||
      bad "免费包卸载后 exe 还在 ⇒ 卸载段没跑（或轮询窗口太短，看日志 finstaller:uninstall）"
    # 免费档没有 tiger（⑪-补 同位替换）：留证判 bear。
    [ -f "$FAPPLOCAL/pets/bear/pet.json" ] &&
      ok "免费包静默卸载保留素材（%LOCALAPPDATA%\\opet\\pets\\bear 还在）" ||
      bad "免费包卸载删掉了素材根 ⇒ 那句「默认不删」在免费档上没落在分支上"
    [ -f "$FAPPLOCAL/edition" ] && ok "免费包静默卸载保留渠道标记" ||
      bad "免费包卸载删掉了渠道标记 ⇒ 复装会当新装重写"
    echo "   免费包临时 prefix 留在 $FIPFX（下一轮开头自己 rm -rf 重建）" >&2
  fi
fi

# ── 汇总 ──────────────────────────────────────────────────────────────────
echo
echo "════ 汇总：$PASS_COUNT 项判据，$FAILURES 项失败 ════"
if [ "${#SKIPPED[@]}" != 0 ]; then
  echo "⚠️ 另有 ${#SKIPPED[@]} 格 SKIP（没跑 ≠ 绿了）："
  for s in "${SKIPPED[@]}"; do echo "   - $s"; done
fi
echo "日志 = $LOG"
if [ "$FAILURES" = 0 ]; then
  echo "✅ Wine 全轮通过。⚠️ 这不等于 Win11 通过（D5）：内存线在 Wine 无量、DPI 标签只到返回值、"
  echo "   目视四件（菜单/换装/抽卡/面板）与真机回报表仍在用户手上。"
  exit 0
else
  echo "❌ 有 $FAILURES 项判据红 ⇒ 先问「它红的是病还是一个正确的结果」，别先放宽。"
  exit 1
fi

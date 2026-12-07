#!/usr/bin/env bash
# M5 第一批（设计书 §3.7 / §6.1.25）—— 在 Linux 上交叉打包 Windows 测试产物。
#
# 一条命令做完七件事，产出可以整个拷到 Windows 11 机器上的目录：
#   1. 宿主门禁（fmt + 全量测试 + clippy）—— 打包脚本不该是第一个发现回归的地方；
#   2. 交叉 clippy + 交叉测试**编译**（--no-run）；
#   3. 交叉 release 构建 `opet-overlay-win32.exe`；
#   4. exe 的 DLL 导入表对白名单核一遍（判据在下面，多一个名字就让构建失败）；
#   5. 摊开 dist/opet-win32/（EDITION=free ⇒ dist/opet-win32-free/）= exe + 资产三件套 + README（含报告表）+ run.bat（CRLF，
#      **一份正文 + 一张替换表**：这里的 run.bat 是解压版，装机版另摊在 dist/.installer/）；
#   6. 打成单个 zip（带 CRC 自检 + sha256）—— 要跨机器拷的东西，目录树少一个文件不会报错；
#   7. NSIS 安装包（㉗）= 同一份正文编两个包：全勾交付包 + 引擎档判据样本（-DNO_ASSETS）。
#      内容数**不数 makensis 日志**（这份 3.13 连 /V5 都不打 `File:` 行）⇒ 编之前核素材源
#      目录非空、编之后核"交付包严格大于判据样本"，装机后的实测文件数归 Wine 第 10/11 轮。
#      探不到 makensis 就 **SKIP 并打红字**，"没跑"不当"绿了"。
#      ㊼ 起 EDITION=free 只出免费交付包（素材源 = free_pack 裁剪 staging，引擎档不编）。
#
# 用法：
#   bash scripts/build_windows.sh                 # 完整流程（默认本体 = assets/pets/tiger）
#   PET=spacecat bash scripts/build_windows.sh    # 换一份本体
#   EDITION=free bash scripts/build_windows.sh    # ㊼ 免费档产线：素材源换 tools/free_pack.sh
#     #   的裁剪 staging（3 本体 + 6 配件、无 sounds.json、零 *.ogg），产物落
#     #   dist/opet-win32-free/ + opet-win32-free_*.zip + opet-win32-free-setup.exe，
#     #   不编引擎档；免费 staging 缺失 = fail 点名先跑 free_pack.sh，本脚本不代产
#   bash scripts/build_windows.sh --quick         # 跳过宿主门禁（只交叉 + 打包）
#   bash scripts/build_windows.sh --clean         # 删掉产物目录与该 target 的构建目录后退出
#
# ⚠️ 三条硬边界：
#   * **本机的 Windows 面 = Wine 11.22**（`bash scripts/test_windows_wine.sh` 十一轮全判据化）。
#     交叉这几层证明"能编、能链、导入表干净"，Wine 那一套证明"逻辑在真 Win32 API 上自洽"；
#     但 **Wine 读数不是 Win11 判据**（D5）⇒ 屏上对不对、内存线、DPI 档位只有第 10 步用户
#     那台真机回答，README 里那张报告表就是为这一格写的。
#   * 产物目录**必须**是 git-ignored：里面装的是烘焙产物（sheet.webp 3.4 MB + polygon.json
#     476 KB）。`.gitignore` 现在靠 `/dist/` 挡住它 ⇒ 脚本每次核一遍，挡不住就失败退出，
#     不"只警告"（一次 `git add .` 就是把 3.4 MB 提交进公开仓库）。
#   * exe **链着 `petstore`**（M0 2026-11-22 证伪了"bundled SQLite 编不过"的担心；第一批那句
#     "不带 petstore 依赖"已作废）⇒ `--db` / 抽卡 / 库存 / 面板在 Windows 上有真入口。
#     代价已实测并登记在旁边那张 DLL 白名单（14 → 16 名，出处 = `libsqlite3.a` 的两个 UCRT 符号）。

set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
ROOT="$PWD"

TARGET="x86_64-pc-windows-gnu"
BIN="opet-overlay-win32"
LINKER="x86_64-w64-mingw32-gcc"
# ㊼ 渠道档：full = 现行为逐字不变（11 本体/20 配件全量素材，装机版由 NSIS 写免费渠道标 =
# 渠道分界在落盘权不在抽样）；free = 素材源换成 tools/free_pack.sh 的裁剪 staging（D17 矩阵
# 的免费内容形态 = 3 本体 + 6 配件、无 sounds.json、零 *.ogg）。OUT/PET 在 fail() 之后随档决议。
EDITION="${EDITION:-full}"
FREE_STAGE="$HOME/.local/share/opet/scratch/free_pack/stage"
QUICK=0
DO_CLEAN=0

# ── DLL 白名单：这是判据，不是注释 ───────────────────────────────────────
#
# 出处 = 2026-11-22 第 8 步完成后**实测重拿**的 release 产物（`objdump -p`），不是从初值推的。
# 第 5 步那份 11 个名字的初值（`.cargo/config.toml` 旁边留盘的 scratch/win32_dlls_step5_*.txt）
# 到这里已经旧了：`window.rs` / `monitor.rs` 真调起 GDI 与 user32 ⇒ 多 2 个，std 那条随机数线
# 多 1 个（bcryptprimitives）。这正是要重测的原因 —— 拿旧表当判据，第 4 步就白跑了。
#
# ⚠️ **2026-11-23 M5e 重跑到 16 个**（第二批第一次跑全流程时第 5 步真的红了，红的是**结果**而不是
# 病）：M4 把 `petstore` 链进来 ⇒ `rusqlite/bundled` 那份 C 合并文件（`libsqlite3.a`）的两个未定义
# 符号要人回答，实测出处 =
#   `x86_64-w64-mingw32-nm -u …/release/build/libsqlite3-sys-*/out/libsqlite3.a`
#     U _localtime64   ⇒ api-ms-win-crt-time-l1-1-0.dll
#     U qsort          ⇒ api-ms-win-crt-utility-l1-1-0.dll
#   （同一份 objdump 的成员名表里这两个符号各只出现一次，别处的 C 代码没有第三个消费者。）
# 两个都是 **UCRT 的 api set**，Win10 起随系统 ⇒ 与 `libwinpthread` 那一族性质相反（那两个是
# 交叉链的私货，这两个是 C 运行时的分模块）。**换依赖 / 换工具链必须重拿这张表**，见下面第 5 步。
#
# ⚠️ **2026-12-02 ㉗ 托盘重跑到 22 个**：`window.rs` 第一次静态调用 `Shell_NotifyIconW` ⇒ 多一个
# `shell32.dll`。实测出处（同一枚 objdump，`-x` 展开那一节）=
#   `DLL Name: shell32.dll` 底下**只有**一行：`<none> 0091  Shell_NotifyIconW`
# ⇒ 这一个名字带来的不是"一整个 DLL 的表面积"而是**一枚符号**，且 `shell32.dll` 是 Windows
# 客户端的四大件之一（`kernel32/user32/gdi32/shell32`，Win95 起随系统）⇒ 与 `libwinpthread`
# 那类交叉链私货不同性质。**除此之外零新名字**：菜单/游标/前台窗口那几枚全在已开的 `user32`
# 里（出处 = `windows-sys-0.61.2` 的 `UI/WindowsAndMessaging/mod.rs`，每个都是 `link!("user32.dll")`），
# 位图与图标在已开的 `gdi32`。`test_windows_wine.sh` 第 4 轮的 `--probe` 第五节把那枚符号的
# 可见性打成现场读数（⚠️ 点名 `"shell32.dll"`，不许 `GetModuleHandleW(null)` —— 陷阱 ④ 同族）。
#
# ⚠️ **2026-12-02 批 ㉘**（托盘图标换品牌 .ico）重拿：**名字数不变 = 22**。`LoadImageW` 落在
# 已开的 `user32.dll`（windows-sys 0.61.2 的 `link!("user32.dll")`），`GetModuleHandleW` 本来
# 就在表（`--probe` 读符号那节在用）⇒ 图标内嵌这条路零新 DLL 名字；降采样那族删不删都不摘
# 名字（`gdi32` 因显示器几何照留）。`build.rs` 调的 `windres` 是**构建期**资源编译器，产 .o
# 喂链接器 ⇒ 不进导入表。名字与 `.rsrc` 在场与否都归第 5 步实测，本注释只是出处。
#
# ⚠️ **2026-12-07 ㊿ 权益自动刷新重拿到 23 个**：`net.rs` 第一次静态调 WinHTTP ⇒ 多一个
# `winhttp.dll`。实测出处 = 成品 release exe 的导入表（`objdump -x` 展开那一节），九枚符号：
#   `DLL Name: winhttp.dll` 底下只有 WinHttpOpen / SetTimeouts / Connect / OpenRequest /
#   SendRequest / ReceiveResponse / QueryHeaders / ReadData / CloseHandle 各一行
# ⇒ 与 ㉗ 那条同性质：一个名字带来的是**这九枚函数**，不是"一整个网络栈的表面积"。
# `winhttp.dll` 自 Windows 2000 起随系统（IE 5 时代就在），且这里是**系统服务**那一侧的 TLS ⇒
# 用户机器的代理/企业根/更新都跟着系统走，我们不随包发信任根（代价 = 两家的根自此分野，DESIGN ㊿ 在册）。
# 性质相反的一侧：Linux 那扇门吃 ureq+rustls(ring)+webpki-roots，**只进 `opet-cli`**，
# 而 `opet-cli` 在 `x86_64-pc-windows-gnu` 上编不过（㊾ 门禁五只名单里没它）⇒ 装机面不可能复用那扇窗。
# ⚠️ 探针（`scratch/probe-winhttp/`，一枚只吃 std + WinHTTP 的裸程序）实测 15 名，比成品多出
# `ws2_32.dll` 与 `userenv.dll` 两枚 ⇒ **那两枚不在成品里**（成品 23 名，逐名 diff 过）。
# 教训 = 探针量的是"WinHTTP 会带来什么"，不是"我们的 exe 会多出什么"：它是另一个二进制，
# 自带另一套 std 面。**最终名单永远归第 5 步对成品跑**，探针只用来提前知道"会不会炸链接"。
#
# 为什么这张表必须存在：交叉链最容易带进来的私货是 `libwinpthread-1.dll` 与
# `libgcc_s_seh-1.dll`。用户机器上没有这两个名字，缺 DLL 的 PE 在 `main` 之前就被加载器拒掉，
# 症状是一句"找不到 xxx.dll"而没有任何一行我们的输出 —— 那一轮会 entirely 丢掉证据。
ALLOWED_DLLS=(
  "api-ms-win-core-synch-l1-2-0.dll"
  "api-ms-win-core-winrt-error-l1-1-0.dll" # rodio→cubeb: WinRT 错误报告（音频设备枚举）
  "api-ms-win-crt-environment-l1-1-0.dll"
  "api-ms-win-crt-heap-l1-1-0.dll"
  "api-ms-win-crt-locale-l1-1-0.dll"
  "api-ms-win-crt-math-l1-1-0.dll"
  "api-ms-win-crt-private-l1-1-0.dll"
  "api-ms-win-crt-runtime-l1-1-0.dll"
  "api-ms-win-crt-stdio-l1-1-0.dll"
  "api-ms-win-crt-string-l1-1-0.dll"
  "api-ms-win-crt-time-l1-1-0.dll"    # sqlite3.c 的 _localtime64（M4 接线带来，出处见上面）
  "api-ms-win-crt-utility-l1-1-0.dll" # sqlite3.c 的 qsort（同上）
  "bcryptprimitives.dll" # 种子的随机来源（Windows 8.1 起随系统）
  "combase.dll"            # rodio→cubeb: COM 基类（WASAPI 初始化依赖）
  "gdi32.dll"              # 显示器几何那一族（EnumDisplayMonitors / GetMonitorInfoW 侧）
  "kernel32.dll"
  "mmdevapi.dll"           # rodio→cubeb: 多媒体设备枚举器（IMMDeviceEnumerator）
  "ntdll.dll"
  "ole32.dll"              # rodio→cubeb: CoInitializeEx（WASAPI 前置）
  "oleaut32.dll"           # rodio→cubeb: OLE Automation（COM VARIANT 转换）
  "shell32.dll"            # ㉗ 托盘：唯一一枚符号 `Shell_NotifyIconW`（实测出处见上面）
  "user32.dll"             # 分层窗口本体：CreateWindowExW / UpdateLayeredWindow / 消息与捕获
  "winhttp.dll"            # ㊿ 装机面那扇网窗：`net.rs` 九枚 WinHttp*（出处 = 上面那段实测）
)

# 这三个名字**只许缺席**，单列一遍是为了让失败消息直接说出病名，
# 而不是让人去 14 行里找"哪一行多出来了"。
BANNED_DLLS=(
  "libwinpthread-1.dll"
  "libgcc_s_seh-1.dll"
  "libgcc_s_dw2-1.dll"
)

for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --clean) DO_CLEAN=1 ;;
    -h | --help)
      sed -n '1,39p' "$0"
      exit 0
      ;;
    *)
      echo "未知参数：$arg（可用：--quick --clean -h）" >&2
      exit 2
      ;;
  esac
done

step() { echo "== $*"; }
fail() {
  echo "❌ $*" >&2
  exit 1
}

# EDITION 决议必须 fail-closed：`*)` 落 full = 拼错 EDITION=fre 会静默出一枚冒充免费档的
# 全勾包（内容面全量），那正是 ⑨-⑥① 判死的东西 ⇒ 拒绝猜测，当场退。
# 免费档 PET 缺省 = bear（在 ㉝ 名单内）；误给 tiger 不在这改，留给 L325 那把「开机本体不在
# 产物里」闸当场红 = 好闸的实证（⑪(b)②）。
case "$EDITION" in
  full)
    OUT="dist/opet-win32"
    PET="${PET:-tiger}"
    ;;
  free)
    OUT="dist/opet-win32-free"
    PET="${PET:-bear}"
    echo "   渠道档 = free（产物目录 $OUT；开机本体 = $PET；素材源 = $FREE_STAGE）"
    ;;
  *)
    fail "EDITION=$EDITION 不在 full|free ⇒ 拒绝猜测（拼错静默走全勾 = 出错误渠道的包）"
    ;;
esac
# setup 包名一处决议（README 正文吃 __SETUP_NAME__ 占位符 = run.bat 那张替换表同族做法：
# 一份正文，档位差异走替换表，不抄两份）。
SETUP_NAME="$(basename "$OUT")-setup.exe"

if [ "$DO_CLEAN" = 1 ]; then
  step "清理 $OUT 与 target/$TARGET"
  rm -rf "$OUT" "target/$TARGET" || fail "清理失败（路径被谁占着？）"
  echo "✅ 已清理，未构建任何东西"
  exit 0
fi

# ── 0/7 前置条件 ─────────────────────────────────────────────────────────
step "0/7 前置条件"
command -v cargo >/dev/null || fail "PATH 里没有 cargo"
command -v "$LINKER" >/dev/null ||
  fail "找不到 $LINKER ⇒ mingw-w64 没装（.cargo/config.toml 里那条 linker 就是为这个报错点名的）。装法以当时的 pacman -F 为准。"

OBJDUMP=""
for cand in x86_64-w64-mingw32-objdump llvm-objdump objdump; do
  if command -v "$cand" >/dev/null 2>&1; then
    OBJDUMP="$cand"
    break
  fi
done
[ -n "$OBJDUMP" ] || fail "没有 objdump（试过 x86_64-w64-mingw32-objdump / llvm-objdump / objdump）⇒ 白名单那一层没法判"
echo "   objdump = $OBJDUMP"

# petstore 的 C 交叉编译（rusqlite/bundled）是第二批起的硬前置。这里**不真编**（第 2–4 步
# 就是它的真 compiler-invocation 证明），只把"诊断工具在场"提前到第 0 步：白名单红的时候第一
# 问句是"哪个符号是谁带进来的"，拿不到 nm 就只能整张表重猜（M5e 那次的出处行就是这条命令）。
command -v x86_64-w64-mingw32-nm >/dev/null ||
  fail "找不到 x86_64-w64-mingw32-nm ⇒ 第 5 步白名单若红将无法点名新符号的出处（binutils 没装齐）"

rustc --print target-list 2>/dev/null | grep -qx "$TARGET" ||
  fail "rustc 不认识 target $TARGET（工具链太旧？）"
if ! rustup target list --installed 2>/dev/null | grep -qx "$TARGET"; then
  step "target $TARGET 未安装 ⇒ 装（带 rsproxy 镜像；官方源实测 11–26 KB/s）"
  RUSTUP_DIST_SERVER=https://rsproxy.cn RUSTUP_UPDATE_ROOT=https://rsproxy.cn/rustup \
    rustup target add "$TARGET" || fail "rustup target add $TARGET 失败"
fi

if [ "$EDITION" = free ]; then
  # 免费档的开机事实源 = 裁剪 staging，不是 repo assets/（产线解耦：staging 缺 = fail 点名
  # 先跑 tools/free_pack.sh，本脚本不代产——代产会把 free_pack 的名单自洽闸绕进打包路径）。
  [ -d "$FREE_STAGE/pets" ] && [ -d "$FREE_STAGE/accessories" ] ||
    fail "免费 staging 缺失（$FREE_STAGE 下没有 pets/ 或 accessories/）⇒ 先跑 bash tools/free_pack.sh（本脚本不代产）"
  for f in pet.json polygon.json; do
    [ -f "$FREE_STAGE/pets/$PET/$f" ] || fail "免费 staging 里 $PET 缺 $f ⇒ EDITION=free 的 PET 必须在 ㉝ 名单（rabbit/bear/spacecat）"
  done
  ls "$FREE_STAGE"/pets/$PET/sheet*.webp >/dev/null 2>&1 ||
    fail "免费 staging 里 $PET 没有 sheet*.webp ⇒ run.bat 开机必读虚空"
else
  for f in pet.json polygon.json; do
    [ -f "assets/pets/$PET/$f" ] || fail "assets/pets/$PET/$f 不存在 ⇒ 用 PET=<id> 换一份本体"
  done
  # 开机本体的像素档：单张 sheet.webp 或分段 sheet_N.webp 任一即算齐（format-3 起两类并存）。
  ls assets/pets/$PET/sheet*.webp >/dev/null 2>&1 ||
    fail "assets/pets/$PET 没有任何 sheet*.webp ⇒ 用 PET=<id> 换一份本体"
fi

# 门禁日志一律留在这里（不在 /tmp、不删）：报出来的总数必须能被二次核对，见下面那一行注释。
LOG_DIR="$HOME/.local/share/opet/scratch"
mkdir -p "$LOG_DIR" || fail "建不出 $LOG_DIR"

# ── 1/7 宿主门禁 ────────────────────────────────────────────────────────
if [ "$QUICK" = 0 ]; then
  step "1/7 宿主门禁：fmt / test / clippy"
  cargo fmt --check || fail "fmt 不干净（先 cargo fmt）"

  # 测试日志**留盘**、不删：本轮报的是 `637 passed` 这种"逐行相加"的总数，而总数没有
  # 二次核对能力——只有留着 `Running <target>` 与 `test result:` 成对出现的原文，
  # 下一轮才能核实那些数是不是同一轮量出来的（AGENTS 现场事实第 5 条同一条纪律）。
  LOG="$LOG_DIR/host_test_$(date -Is).log"
  cargo test --workspace >"$LOG" 2>&1
  [ $? -eq 0 ] || {
    tail -40 "$LOG" >&2
    fail "宿主测试红了（上面是尾部；完整日志 = $LOG）"
  }
  grep '^test result:' "$LOG" | sed 's/^/   /'
  echo "   合计 passed=$(grep '^test result:' "$LOG" | awk '{s+=$4} END {print s}') / failed=$(grep '^test result:' "$LOG" | awk '{s+=$6} END {print s}') / ignored=$(grep '^test result:' "$LOG" | awk '{s+=$8} END {print s}')（逐行相加；原文 = $LOG）"
  CLOG="$LOG_DIR/host_clippy_$(date -Is).log"
  cargo clippy --all-targets >"$CLOG" 2>&1
  [ $? -eq 0 ] || {
    tail -20 "$CLOG" >&2
    fail "宿主 clippy 构建失败（完整日志 = $CLOG）"
  }
  if grep -q '^warning' "$CLOG"; then
    grep '^warning' "$CLOG" | head -5
    fail "宿主 clippy 有警告 ⇒ 零警告口径破了（完整日志 = $CLOG。⚠️ 判据是 '^warning' 的行数，**不是** cargo 末行那句 'Finished'：重新检查时警告不落屏，Finished 照样打）"
  fi
  echo "   ✅ 宿主 clippy 0 warning（原文 = $CLOG）"
else
  step "1/7 跳过宿主门禁（--quick）"
fi

# ── 2/7 交叉构建 ────────────────────────────────────────────────────────
step "2/7 交叉 clippy（$TARGET）"
# ⚠️ 退出码不算判据：clippy **带着警告也退 0**，而且 cargo 缓存命中时末行照打
# `Finished` ⇒ "看到 Finished 就当干净"是这条门禁最容易犯的假绿。判据 = `^warning` 行数。
XLOG="$LOG_DIR/cross_clippy_$(date -Is).log"
cargo clippy -p overlay-win32 --target "$TARGET" --all-targets >"$XLOG" 2>&1
[ $? -eq 0 ] || {
  tail -30 "$XLOG" >&2
  fail "交叉 clippy 构建失败（完整日志 = $XLOG）"
}
if grep -q '^warning' "$XLOG"; then
  grep '^warning' "$XLOG" | head -5
  fail "交叉 clippy 有警告 ⇒ 零警告口径破了（完整日志 = $XLOG）"
fi
echo "   ✅ 交叉 clippy 0 warning（原文 = $XLOG）"

step "3/7 交叉测试**编译**（--no-run）"
# 跑不了：本机没有 wine，也没有 Windows。所以这一层能证的只有"这些测例在 Windows
# 目标上建得起来"——这已经比"只在 Linux 上编过"多一格：测例里的 cfg 与链接错误都抓得住。
cargo test --no-run -p overlay-win32 -p overlay-common -p overlay-report -p petstore --target "$TARGET" ||
  fail "交叉测试构建失败"

step "4/7 交叉 release 构建"
cargo build --release -p overlay-win32 --target "$TARGET" || fail "交叉 release 构建失败"
EXE="target/$TARGET/release/$BIN.exe"
[ -f "$EXE" ] || fail "构建说成功了但 $EXE 不在（不要把「没有」读成「没问题」）"

# ── 5/7 DLL 导入表 ─────────────────────────────────────────────────────
step "5/7 DLL 导入表核对（判据 = 本脚本顶部那两张表）"
PE="$(mktemp)" || fail "mktemp 失败"
# 先落盘再看结果：写成 `objdump | sed || fail` 的话 `$?` 是 sed 的，那道门等于没立。
if ! "$OBJDUMP" -p "$EXE" >"$PE" 2>&1; then
  cat "$PE" >&2
  fail "$OBJDUMP -p $EXE 没跑成"
fi
DLLS="$(sed -n 's/^[[:space:]]*DLL Name: //p' "$PE" | tr '[:upper:]' '[:lower:]' | sort -u)"
rm -f "$PE"
[ -n "$DLLS" ] || fail "导入表读出来是空的 ⇒ 判据本身失效，先修仪器再谈构建"
printf '%s\n' "$DLLS" | sed 's/^/   /'

while read -r dll; do
  [ -n "$dll" ] || continue
  for banned in "${BANNED_DLLS[@]}"; do
    if [ "$dll" = "$banned" ]; then
      fail "导入了 $dll ⇒ 用户机器上没有这个名字，加载器会在 main 之前拒掉这个 exe。
     先核对 .cargo/config.toml 里那条「crt-static 消不掉任何依赖」的实测结论是否仍成立；
     真需要它就在该文件加 rustflags = [\"-C\", \"target-feature=+crt-static\"] 后重跑本脚本。"
    fi
  done
  hit=0
  for ok in "${ALLOWED_DLLS[@]}"; do
    [ "$dll" = "$ok" ] && hit=1
  done
  [ "$hit" = 1 ] ||
    fail "导入了白名单之外的 $dll ⇒ 先回答「它是谁带进来的」（cargo tree -i），再决定是修依赖还是把实测出处写进这张表旁边。不许直接加名字了事。"
done <<<"$DLLS"

# 反向那一半：窗口四件套少一个都算"这不是本轮那条路径的产物"，
# 否则一份根本不含窗口代码的 exe 也能通过白名单（白名单是子集判据，天然拦不住"少东西"）。
for required in kernel32.dll user32.dll gdi32.dll ntdll.dll; do
  printf '%s\n' "$DLLS" | grep -qxF "$required" ||
    fail "导入表里没有 $required ⇒ 这个 exe 不是窗口那条路径的产物"
done
# ㉗ 托盘单独立一条反向判据，理由与上面同族而更硬：`Shell_NotifyIconW` 全仓只有一个调用点，
# 哪天它被 LTO 掉（`App` 不再调 `sync_tray`）或那条接线被挪出 release 构建，屏上症状只是
# "托盘没了"—— 宿主一条测例都写不出（`App` 要真窗口），而导入表**当场**就红。
printf '%s\n' "$DLLS" | grep -qxF shell32.dll ||
  fail "导入表里没有 shell32.dll ⇒ 托盘那条路没被链进这个 exe（`Client::notify` 还有调用方吗？）"
# ㊿ 同族第三条：`net.rs` 那扇系统网窗。它一旦被摘（调用方没了、feature 被删、`license_tick`
# 不再发东西），屏上症状只是"这台机器再也不自动刷新权益"—— 手动档照绿、Wine 的 token 判据
# 只证明"关窗时安静"⇒ 拦得住的还是导入表。反向半边（不许有多余名字）由上面那个 while 循环管。
printf '%s\n' "$DLLS" | grep -qxF winhttp.dll ||
  fail "导入表里没有 winhttp.dll ⇒ 装机面那扇网窗没链进来（`net::fetch` 还有调用方？根 Cargo.toml 的 Win32_Networking_WinHttp 还在吗？）"
# ㉘ 起托盘图标 = exe 内嵌品牌 .ico（`LoadImageW(GetModuleHandleW(NULL), …)`）⇒ `.rsrc` 不在场
# 的症状与上面同族而更隐蔽："进程活着、托盘是通用方块、快捷方式也是方块"，宿主与 Wine 都判不出
# （Wine 的托盘无 explorer 通知区 = D5）。build.rs 是硬失败设计（探不到 windres 直接 panic），
# 但"构建说成功而资源没进 PE"这一格只有对成品 PE 验段表才拦得住，所以判据立在这里不是 build.rs 里。
if ! "$OBJDUMP" -h "$EXE" 2>/dev/null | grep -q '\.rsrc'; then
  fail "exe 段表里没有 .rsrc ⇒ build.rs 的资源没链进来（托盘/快捷方式/安装包会同时没品牌图标）"
fi
# ㊽ 真机第四问（用户 2026-12-06：「win 程序启动后不需要后面的命令行窗口」）：main.rs 那枚
# GUI 子系统属性若被删，症状 = 双击/自启每次都弹一个黑框 —— 宿主与 Wine 的 token 判据全都
# 照绿（输出走的是继承句柄，与子系统无关）⇒ 唯一拦得住的地方是成品 PE 头，同 .rsrc 闸族。
# 措辞实测：gnu 与 llvm 两版 objdump 都打 "(Windows GUI)"，所以尺取 GUI 一词，不锁行格式。
if ! "$OBJDUMP" -p "$EXE" 2>/dev/null | grep -i '^Subsystem' | grep -q GUI; then
  fail "PE 子系统不是 (Windows GUI) ⇒ 双击又会弹命令行窗口（真机第四问复发；实测行：$("$OBJDUMP" -p "$EXE" 2>/dev/null | grep -i '^Subsystem' | head -1)）"
fi
echo "   ✅ $(printf '%s\n' "$DLLS" | wc -l) 个名字全在白名单内，窗口四件套 + 托盘（shell32）齐全，.rsrc（品牌图标）在场，PE 子系统 = Windows GUI（双击无黑框）"

# ── 6/7 摊开产物目录 ───────────────────────────────────────────────────
step "6/7 摊开 $OUT"
rm -rf "$OUT"
mkdir -p "$OUT/assets/pets" "$OUT/assets/accessories" || fail "建不出 $OUT"
cp "$EXE" "$OUT/$BIN.exe" || fail "拷 exe 失败"
# 只拷运行时三件套；frames/ 是每档 ~11 MB 的烘焙中间产物，pack.py 之后没人读它。
# ⚠️ **M8 真机第一轮（2026-11-26）反馈 1/2 的根因在这一格**：zip 原来只带一只 tiger、
# 零配件，而收藏册与换装读的是**库根**（`$OPET_PETS` → `%LOCALAPPDATA%\opet\pets`）⇒
# 真机上两条 `打不开（os error 3）`，换装/换本体的行点了根本没有东西可点。
# 所以整库入库：十只本体 + 全部在册配件，run.bat 再用环境变量把库根指到包内。
if [ "$EDITION" = free ]; then
  # ㊼ 免费档素材源 = free_pack 裁剪 staging（布局差异在此落位：stage 的 pets/ → dist 的
  # assets/pets/）。只迭代 pets/ 与 accessories/ 两子目录 ⇒ staging 里的 manifest.toml、
  # free_pack.log、src/、free/ 等非交付物天然排除。
  for d in "$FREE_STAGE"/pets/*/; do
    id="$(basename "$d")"
    [ -f "$d/pet.json" ] && [ -f "$d/polygon.json" ] || continue
    sh=( "$d"/sheet*.webp )
    [ -e "${sh[0]}" ] || continue
    # 反向尺：免费档的定义就是没有音频面（D17 矩阵）⇒ staging 带 sounds.json = 没裁净，
    # 这枚包就不该叫免费包。宁可停线，不许渠道内容靠运气。
    [ -e "$d/sounds.json" ] && fail "免费 staging 里 $id 带 sounds.json ⇒ 没裁净（free_pack 的裁剪链断了）"
    mkdir -p "$OUT/assets/pets/$id" || fail "建不出 $OUT"
    cp "$d"/pet.json "$d"/polygon.json "${sh[@]}" "$OUT/assets/pets/$id/" ||
      fail "拷免费本体 $id 失败"
  done
  for d in "$FREE_STAGE"/accessories/*/; do
    id="$(basename "$d")"
    [ -f "$d/accessory.json" ] && [ -f "$d/sheet.webp" ] || continue
    mkdir -p "$OUT/assets/accessories/$id" || fail "建不出 $OUT"
    cp "$d"/{accessory.json,sheet.webp,polygon.json} "$OUT/assets/accessories/$id/" ||
      fail "拷免费配件 $id 失败"
  done
else
for d in assets/pets/*/; do
  id="$(basename "$d")"
  [ -f "$d/pet.json" ] && [ -f "$d/polygon.json" ] || continue
  # 两类都算数：format-2 单张（sheet.webp）与 format-3 分段（sheet_N.webp，2026-11-29 起
  # bear/horse 合并舞包 = 三张 + sounds.json + ogg）。判据用"有没有任何 sheet*.webp"，
  # 不许退回只认 sheet.webp —— 那会把分段本体**静默丢出库**（M8 反馈 1/2 同族的形状）。
  sh=( "$d"/sheet*.webp )
  [ -e "${sh[0]}" ] || continue
  mkdir -p "$OUT/assets/pets/$id" || fail "建不出 $OUT"
  cp "$d"/pet.json "$d"/polygon.json "${sh[@]}" "$OUT/assets/pets/$id/" ||
    fail "拷本体 $id 失败"
  # 声音面（⑤ 音频基建 + ⑱ 拍点）：清单若带 sounds.json，它和它点名的 ogg 必须同目录，
  # 少一个 = 真机上"点了没声"而 zip 自检看不见，所以在这里一次拷齐。
  [ -f "$d/sounds.json" ] && cp "$d"/sounds.json "$d"/*.ogg "$OUT/assets/pets/$id/" 2>/dev/null
done
for d in assets/accessories/*/; do
  id="$(basename "$d")"
  [ -f "$d/accessory.json" ] && [ -f "$d/sheet.webp" ] || continue
  mkdir -p "$OUT/assets/accessories/$id" || fail "建不出 $OUT"
  cp "$d"/{accessory.json,sheet.webp,polygon.json} "$OUT/assets/accessories/$id/" ||
    fail "拷配件 $id 失败"
done
fi
[ -f "$OUT/assets/pets/$PET/pet.json" ] ||
  fail "开机本体 $PET 不在产物里 ⇒ run.bat 的 --manifest 指向虚空"

# run.bat / help.bat 必须 CRLF：cmd.exe 读 LF-only 批处理会在一行中间断句，症状是
# "说不认识某条命令"，而文件在 Linux 上看着完全正确 ⇒ 判据只能落在字节上（下面核 CR）。
# ⚠️ 批处理正文**只写 ASCII**：cmd.exe 按当前 ANSI 代码页逐字节解析 .bat，而中文 Windows
# 默认是 936（GBK）⇒ 一份 UTF-8 的中文批处理里，某个双字节的后字节可能落在 `%`/引号上被当成
# 引导字节吃掉下一格。exe 自己的中文输出没这个问题（Rust 走 WriteConsoleW，不经代码页），
# 所以要区分的是"我们写的脚本"与"脚本打印的东西"。
#
# ── run.bat = **一份正文 + 一张替换表**（㉗ T4）──────────────────────────────
# 正文里两个占位符各自展开成两种装机形态：
#   `__SET_ROOTS__`  zip = 两行 set 把库根指到包内（解压位置不在程序自己会找的根上 =
#                          M8 真机反馈 1/2 那两条打包缺陷当时的临时解）；
#                    installed = **什么都不设**。安装器把素材放进 `%LOCALAPPDATA%\opet\{pets,accessories}`，
#                          而那正是 `petstore::paths::AssetRoot` 的 Windows 链第一档默认
#                          （`windows_asset_root_chain_is_a_strict_ladder` 钉着那个后缀）。
#                          留着 set = 把装机版又指回解压目录，等于给"库根是谁给的"造第二个可撒谎源。
#   `__MANIFEST__`   zip = `assets\pets\<id>\pet.json`（相对包内目录树）；
#                    installed = `%LOCALAPPDATA%\opet\pets\<id>\pet.json`。
#                    这一格不是装饰：装机版的 `$INSTDIR\assets` 根本不存在 ⇒ 沿用相对写法
#                    = 三条 run 全指向虚空，症状与 `fail "开机本体不在产物里"` 那条同族。
# 写两遍正文才是这里真正的代价（改一段忘一段 = 两种形态报的是不同的事），所以正文只有一份，
# 差别全在这张表里，而表的两条都由下面的反查钉住。
RUNBAT_TPL="$ROOT/dist/.run.bat.tpl"
runbat_roots() {
  case "$1" in
    zip)
      printf '%s\n' \
        'REM Point the two asset libraries at THIS folder. Without these two lines the' \
        'REM client looks in %LOCALAPPDATA%\opet\pets, that folder does not exist, and' \
        'REM every collection / dress-up row is a read-only "would do nothing" row' \
        'REM (real-machine round 1, 2026-11-26, reports 1 and 2 - packaging gap).' \
        'set "OPET_PETS=%~dp0assets\pets"' \
        'set "OPET_ACCESSORIES=%~dp0assets\accessories"' ;;
    installed)
      printf '%s\n' \
        'REM No library-root variables here, on purpose. The installer put the two' \
        'REM libraries into %LOCALAPPDATA%\opet\pets and %LOCALAPPDATA%\opet\accessories,' \
        'REM which is exactly where the client looks when OPET_PETS and' \
        'REM OPET_ACCESSORIES are unset. Setting them here would point the installed' \
        'REM copy back at whatever folder the zip happened to be unpacked into.' ;;
    *) fail "run.bat 的替换表不认识这一档：$1" ;;
  esac
}
runbat_manifest() {
  case "$1" in
    zip)       printf '%s\n' "assets\\pets\\$PET\\pet.json" ;;
    installed) printf '%s\n' "%LOCALAPPDATA%\\opet\\pets\\$PET\\pet.json" ;;
    *) fail "run.bat 的替换表不认识这一档：$1" ;;
  esac
}
# 逐行展开（不用 sed 插多行：正文里有 `\`、`%`、`&` 三种会让替换式转义出问题的字）。
# ⚠️ CRLF 也在这扇门里：两个档共用同一份正文 ⇒ 换行符必须共用同一个写法。早先只有
#   zip 那一份在展开后被 `sed -i 's/$/\r/'` 过，装机版摊在 dist/.installer/ 的那一份
#   没有 ⇒ 安装包里会带一条 LF-only 的 run.bat，正是上面那段注释警告的"文件在 Linux
#   上看着完全正确、cmd.exe 一行读到一半"。挪进函数 = 少一个"改一处忘一处"的形状。
expand_runbat() {
  local dst="$1" variant="$2" line
  : >"$dst"
  while IFS= read -r line; do
    case "$line" in
      __SET_ROOTS__) runbat_roots "$variant" >>"$dst" ;;
      *)
        printf '%s\n' "${line//__MANIFEST__/$(runbat_manifest "$variant")}" >>"$dst" ;;
    esac
  done <"$RUNBAT_TPL"
  sed -i 's/$/\r/' "$dst"
}
cat >"$RUNBAT_TPL" <<'BAT'
@echo off
REM Windows test slice, second+third batch: pet, menu, dress-up, gacha card,
REM collection panel. Four runs. Every run ends by itself - no pet is allowed to
REM linger on your desktop. Report form: README-win32-test.txt
REM
__SET_ROOTS__

echo ==== 1/4  test rect (reads no asset bytes, 20s) ====
opet-overlay-win32 --test-rect --seconds 20

echo.
echo ==== 2/4  the pet, demo store (nothing is written to disk, 300s) ====
echo Right-click the silhouette: menu. Try one pull, ten pulls, the collection panel.
echo Dress-up and body-swap HERE are expected refusals (demo store owns nothing,
echo and the exemption needs a real store) - the live version is run 3.
opet-overlay-win32 --manifest __MANIFEST__ --seconds 300 --seed 1

echo.
echo ==== 3/4  real archive for one session (writes opet-session.db here, 300s) ====
echo Same checks, but the DB line, the gacha rows and the panel rows must be live.
echo The two unowned flags are ON in THIS run only: dress-up and body-swap
echo must visibly work here (hat page, "put on" / "take off" / "pick another",
echo and the pet rows on the collection panel).
opet-overlay-win32 --manifest __MANIFEST__ --seconds 300 --seed 1 --db opet-session.db --allow-unowned-accessories --allow-unowned-pets

echo.
echo ==== 4/4  language and motion from the command line (60s) ====
REM No --seed here on purpose: since batch 31 the default seed comes from the
REM clock, so every bare launch plays a different show. Pass --seed N to replay.
opet-overlay-win32 --manifest __MANIFEST__ --seconds 60 --lang ja --motion off

echo.
echo One more read-only run worth doing by hand (no window, prints diagnostics):
echo     opet-overlay-win32 --probe ^> probe.log 2^>^&1
echo And one that answers "why is there no sound" without a window (report 43):
echo     opet-overlay-win32 --audio-ping --manifest __MANIFEST__
echo If a run printed no summary block, it was ended from outside - that run is
echo not evidence. Please also run  --probe  and attach probe.log.
pause
BAT
expand_runbat "$OUT/run.bat" zip
cat >"$OUT/help.bat" <<'BAT'
@echo off
opet-overlay-win32 --help
pause
BAT
# run.bat 的 CRLF 已由 expand_runbat 那一扇门负责 ⇒ 这里只补 help.bat（它是现写的正文）。
# 再 sed 一次 run.bat 会变成 CR CR = 行尾两个换行，所以那条反向判据在下面自检里核。
sed -i 's/$/\r/' "$OUT/help.bat"

README="$OUT/README-win32-test.txt"
{
  cat <<'TXT'
OPet for Windows —— M5/M6/M7 测试包（宠物 + 菜单 + 换装 + 抽卡卡面 + 收藏面板）
TXT
  # ⑪-补 教训转正：回报表按全量库写，起舞/切歌/--audio-ping 那几格在免费包上**结构上**
  # 判不了 ⇒ 免费档必须随档出一份措辞，不许让真机用户去判一格不存在的面。
  if [ "$EDITION" = free ]; then
    cat <<'TXT'

【免费版（㊼ 产线产物）】本包 = D17 免费档内容矩阵：3 本体（rabbit/bear/spacecat，
format-2 单张）+ 6 配件（skicap/shield/ballcap/flag/dragonfly/catflag），
**无 sounds.json、全包零 *.ogg** = 没有舞蹈与音乐面（回报表 40 的「跳舞」行与 43 那格
本档不适用，不是缺陷）。抽卡演示**会**抽出付费件卡面但不落盘（屏上「不保存」=
分界在落盘权不在抽样，㉝「全都留池」）。
⚠️ 渠道标首写者赢：装机只在 %LOCALAPPDATA%\opet\edition **不存在**时写 free ⇒
同一台机器同一用户先装过任何一版，渠道判定都不会被后装的包改写（要换档 = 删那枚文件）。

这个目录里
  opet-overlay-win32.exe   交叉编译出的 64 位程序。不装、不要管理员权限
  assets/pets/             免费三本体（每只一个目录：pet.json + polygon.json + sheet.webp 单张）
  assets/accessories/      免费六配件（每件一个目录：accessory.json + sheet.webp + polygon.json）
TXT
  else
    cat <<'TXT'

这个目录里
  opet-overlay-win32.exe   交叉编译出的 64 位程序。不装、不要管理员权限
  assets/pets/             **整册本体库**（每只一个目录：pet.json + sheet*.webp + polygon.json；
                           bear/horse 是 format-3 分段档 = 三张 sheet_N + sounds.json + ogg，
                           它们是 zip 面上唯一的"多 sheet 真机装载"判卷样本）
  assets/accessories/      **整册配件库**（每件一个目录：accessory.json + sheet.webp + polygon.json）
TXT
  fi
  cat <<'TXT'
  run.bat                  双击 = 四段：矩形档 20s → 本体演示态 300s → 带 --db 与豁免旗 300s → 语言/动效 60s，
                           各自到点自己退。开头两行 set 把 OPET_PETS / OPET_ACCESSORIES
                           指到本目录 ⇒ 收藏册与换装行是**活的**（第一轮 zip 不带库根，
                           那两族行全是只读，反馈 1/2 就是它）
  help.bat                 把 --help 打到控制台（参数面 + 被拒绝的开关与理由）

这一片**有**：最上层会动、能拖、点会反应的宠物；右键菜单；换装（含未拥有豁免旗）；
抽卡与结果卡面（含动效三档）；收藏面板与收藏册点名；换本体；--db/--lang/--motion/--probe 转真。
这一片**没有**（第三批剩下的两件）：opet ctl 控制套接字、命中滞回。
上面那些开关会被**点名拒绝并给理由**（--ipc / --ipc-path / --no-cursor），
不会出现"接受了但没有任何作用"。
⚠️ 托盘与 NSIS 安装包**已经在 ㉗ 落地**：这一份是**解压版**（run.bat 头两行 set 库根，
因为解压位置不在程序自己会找的根上）；`__SETUP_NAME__` 是**装机版**（素材装进
%LOCALAPPDATA%\opet\{pets,accessories}，run.bat 一个 set 都没有）。两份正文是同一份，
差别只在构建脚本那张替换表里。
㉟ 起**装机版**的快捷方式/开机自启统一带 `--db %LOCALAPPDATA%\opet\opet.db`：首次启动
自动补送渠道名单（免费渠道 9 件所有权、full 渠道 15 件，幂等），config 与抽卡按渠道落盘
——free 渠道被安装期写的 `edition=free` 标锁住的仍是**抽卡不落盘**（屏上「不保存」照旧）。
㊽ 起本 exe = **Windows GUI 子系统**（真机第四问「启动后不需要后面的命令行窗口」）：双击
exe/快捷方式/开机自启都**不再弹黑色控制台窗**，宠物直接上屏。判卷面不受影响 —— 从 cmd 或
run.bat/help.bat 里跑，stdout 照旧可见（走继承句柄；Wine 全轮 token 判据实证）。裸双击不带
参数 = 静默退 2（帮助请看 help.bat 或在命令行里 --help）。
㊿ 起这台机器**可以**自动刷新权益，但**默认不**：这一枚 exe 里有一扇系统网络窗（Windows 自带的
WinHTTP，证书与代理跟着系统走），它只在**你登记过清单地址**之后才会动 ——
    opet-overlay-win32 --license-watch --db %LOCALAPPDATA%\opet\opet.db --url https://…
    opet-overlay-win32 --license-status --db %LOCALAPPDATA%\opet\opet.db   （看它开没开）
    opet-overlay-win32 --license-unwatch --db %LOCALAPPDATA%\opet\opet.db  （关它）
开着 = 每次启动顺带拉一次，且只在距上次成功满 24 小时时才真发（拉失败就 5 分钟后重试，
本次运行连败 5 次收手到下次开机）。**没登记过 = 一轮下来日志里一行 `win license auto` 都没有**，
这一条既是承诺也是判据（Wine 轮与真机各判一次）。手动档 `--license-sync --license-file F`
自始至终不联网，登记与关窗那两条也不发包。
⚠️ 一条**在册限制**（真机第一轮反馈 3 定性，不是本轮回归）：**物品名不随 --lang 切换**。
菜单、卡片、摘要这些 UI 文案有四套语言，但宠物与配件的名字来自资产数据，
清单 schema 里每个物品只有一个中文 `display_name` ⇒ 切 en/ja/ko 后物品行照旧是
「牛仔帽」「旗」。要让物品名跟着语言走，得先给资产格式加多语言名字段（产品决定，已登记）。

怎么跑
  1) 双击 run.bat；或者
  2) 在本目录开命令行（Shift+右键 → 在此处打开终端），逐条：
       opet-overlay-win32 --test-rect --seconds 20
       opet-overlay-win32 --manifest assets\pets\__PET__\pet.json --seconds 300 --seed 1
       set "OPET_PETS=%CD%\assets\pets" & set "OPET_ACCESSORIES=%CD%\assets\accessories"
       opet-overlay-win32 --manifest assets\pets\__PET__\pet.json --seconds 300 --db opet-session.db --allow-unowned-accessories --allow-unowned-pets
       opet-overlay-win32 --probe > probe.log 2>&1
     想一直跑：--seconds 0。**托盘里有图标**（品牌图，与 exe/快捷方式同源；左键与右键都开菜单，
     项 = 跳舞 / 收藏册 / 语言 / 设置 / 退出；**双击故意不办事**，不是缺陷）。
     结束它 = 托盘菜单「退出」，或任务管理器，或
       taskkill /IM opet-overlay-win32.exe
     不带 --seconds = 3 秒自毁（手工敲错也不许有一只宠物赖在你桌面上）。
     不带 --db = 演示态：屏上右下角有 DRYRUN，盘上一个字节都不写（与 Wayland 同口径）。

控制台那一页是什么
  win:  开头 = 这一轮的几何：舞台显示器、scale 与 DPI 路线、窗口/buffer 像素、
        顶部与底部留白是"量出来的"还是"旗压的"、多屏跨 DPI 的那句提示
  摘要： 开头 = tick 数、五档省电归属与逐档归属、surface/buffer 尺寸、内核状态与
        指纹、内存与 CPU 时间
  ⚠️ 那一页要**整段贴回来**（从第一行 win: 到摘要最后一行）。最稳妥的是同时落一份文件，
     然后把**那个文件**发回来（屏上照旧显示）：
       opet-overlay-win32 --manifest assets\pets\__PET__\pet.json --seconds 300 > out.log 2>&1
     别把 `type out.log` 的屏上内容抄进报告：cmd 的 type 按当前 ANSI 代码页读字节，
     UTF-8 的中文会变方块（想看得懂先 `chcp 65001`）。exe 自己打上屏幕那一页不走代码页
     ⇒ 屏上是好的，会坏的只有 type 那一步。

要看的五件事
  A. 宠物在不在：脚应该站在地面上，不悬空、不埋进任务栏
  B. 边缘：方块/宠物四周有没有一圈黑边或白边（有 = 预乘 alpha 在本平台这条路不对）
  C. 点击穿透：宠物身上点得到、拖得动；它旁边空白处点下去应当落到后面的窗口
     （记事本光标还在闪 / 按钮按得动），宠物不许"黏"在指针上
  D. 缩放：设置 → 显示 → 缩放改成 125% 或 150%，宠物应当跟着变大小
  E. 拖动：拖着甩出宠物剪影再松手，宠物应当停在松手处

TXT
  cat <<'TXT'
──── 报告表（填这一页，别凭印象口述）──────────────────────────────────
★ = 这一格 Wine 判不了、只有真 Win11 的回答算数（D5 口径：Wine 的内存口径无量、
DPI 档位只到返回值、叠帧行为与真合成器不同。本机 Wine 十一轮绿的都不是这些格）。

 1. Windows 版本与构建号            ：        （winver 回车，抄那一行）
 2. 分辨率与缩放百分比              ：        （设置 → 显示 → 缩放与布局，两个都抄）
 3. 显示器块数                      ：
 4. 第 2/3 块屏的缩放               ：        （只有一块屏就写"无"）
 5. 任务栏位置                      ：        （上/下/左/右）
 6. 任务栏高度或宽度（像素）        ：        （截图里量，或抄摘要里"顶部留白/底部留白"）
 7. 有没有把宠物拖到过别的屏        ：
 8. 摘要里的 scale 与 DPI 路线      ：★       （抄 win: 那一行）
 9. 宠物是否可缩放（是/否 + 档位）  ：★       （缩放改成 125%/150% 各看一次）
10. 宠物是否可移动（是/否）         ：
11. 截图：宠物骑在记事本窗口上      ：        （要能看出穿透边界在哪）
12. 截图：宠物在屏幕边缘（左/右/下）：
13. 控制台整段输出                  ：        （从第一行 win: 到摘要最后一行；
                                                长的那一页直接附 out.log 文件）
14. 边缘有没有黑边                  ：★       （Wine 有已知的 ULW 叠帧"累加老虎"，
                                                那边的边缘读数不能外推）
15. 穿透：试过哪几种判定方法        ：        （记事本光标 / 画布画点 / 按钮能不能按）
16. 穿透：结论                      ：        （穿 / 不穿 / 部分不穿 = 哪一块）
17. CPU 占用                        ：        （任务管理器那一列，另抄摘要里的 CPU 时间）
18. 内存（PrivateWorkingSet）       ：★       （任务管理器"专用工作集"或
                                                Get-Process 的 PrivateMemory；
                                                摘要里那行在 Wine 恒 0 = 无量）
19. 这一轮怎么结束的                ：        （到点自退 / 手杀 / taskkill / 关控制台）
20. 崩过吗（摘要打完 = 没崩）        ：
21. 其它异常（闪烁、残影、卡顿）    ：
22. --probe 的 probe.log            ：        （整份附回来；退出码 0/1 也要说）
23. 右键菜单：出不出、贴没贴身      ：        （run.bat 第 2 段里点）
24. 菜单项：换装页点"穿上"外观立变？：        （判卷段 = run.bat 第 3 段；第 2 段是
                                                演示库，点了应当是**点名拒绝**而不是变装）
25. 帽子页的未拥有行                ：        （第 2 段不带豁免 = 灰的点名拒绝；第 3 段
                                                自带 --allow-unowned-accessories，能穿）
26. 抽卡：单抽/十连点得动吗          ：        （余额行随之变吗）
27. 结果卡面：相位看得见吗          ：        （ burst 展开 → 结果 → 点掉）
28. --motion reduce/off：卡面变了吗  ：★off    （off 该**根本不进** burst 相位；
                                                Wine 只有静态断言，没有点击证据）
29. 余额为 0 时抽卡                  ：        （点名拒绝的文案出不出）
30. 收藏面板：开面板菜单是不是先关   ：        （两块面永不同时在场）
31. 面板行：没抽到的本体点了有效吗   ：        （第 2 段 = 只读行点名拒绝；第 3 段自带
                                                --allow-unowned-pets，应换得动）
32. 换本体后帽子去哪了                ：        （新本体没有那件 ⇒ 应脱下并写库，
                                                重启后还是脱着的状态；判卷段 = 第 3 段）
33. 带 --db 跑完后的 opet-session.db ：        （把文件本身附回来；Linux 侧要复验审计链）
34. 宠物几何：脚贴地、活动范围铺满屏 ：★       （第一轮抓到"舞台被 scale 除了两次"的真 bug
                                                ⇒ 宠物只占屏幕一角、脚不落地。本版已修，
                                                这一格是修复复核项：屏幕四边与地面都走到）
35. --lang 切语言后的物品名           ：        （UI 文案与物品名都应随语言变（2026-11-26
                                                §7-R12 翻向：抽卡卡面/收藏册/还缺/最近四块
                                                面都走 name_for）；名仍中文 = 病）
── 以下七格是 ㉗ 托盘 + 安装包的屏上证人（㉘ 换线：图标 = exe 内嵌品牌 .ico，第 36–38 格口径已随
   拍板「直接用品牌 logo」订正；Wine 一格都判不到）──
36. 托盘里有没有图标、是不是品牌猫头      ：★      （通用方块 = exe 的 .rsrc 没链上或 LoadImageW
                                                失败；那一轮 exe 会先打一行 audio 同族的 stderr
                                                证人；进程活着、托盘没东西 = 最坏的那种静默）
37. 换本体后托盘鼠标提示跟不跟            ：★      （划过 = "opet <新本体id>"；**图标恒为品牌图，
                                                不随本体变** = ㉘ 拍板「直接用品牌 logo」，
                                                定格在旧本体的是 tooltip，那才是 sync_tray 漏闸）
38. 托盘图标在 125%/150% 下发虚吗         ：★      （边长取 SM_CXSMICON，.ico 带 16/24/32/48 四层；
                                                发虚 = 只剩一层被放大）
39. 托盘点击：左键/右键开菜单、开在指针旁 ：★     （**双击不办事是设计**，别当缺陷报）
TXT
  # 行 40/43 是回报表里仅有的两格吃"音频面在场"的判词 ⇒ 免费档随档改措辞；
  # **编号不重排**（44 行的序号是 daily/DESIGN 的交叉引用位，删行 = 断链）。
  if [ "$EDITION" = free ]; then
    cat <<'TXT'
40. 托盘菜单五行各自真办事吗              ：★      （跳舞/收藏册/语言/设置/退出；"设置"打开的
                                                应与屏上菜单同一个面板；菜单打开期间画面暂停是
                                                原生菜单的固有形状。免费档注：「跳舞」行结构上
                                                无声可判 = 本包无音频，点了不算缺陷）
TXT
  else
    cat <<'TXT'
40. 托盘菜单五行各自真办事吗              ：★      （跳舞/收藏册/语言/设置/退出；"设置"打开的
                                                应与屏上菜单同一个面板；菜单打开期间画面暂停是
                                                原生菜单的固有形状）
TXT
  fi
  cat <<'TXT'
41. 退出后不留鬼图标                    ：★      （托盘菜单「退出」与 taskkill 各试一次；
                                                鼠标划过那一格不该还弹 "opet <id>"）
42. 装完与卸载                          ：★      （双击 __SETUP_NAME__：组件页三档、
                                                装完 %LOCALAPPDATA%\opet\pets 有东西、开始菜单
                                                图标点得开且不用设任何环境变量；卸载后
                                                opet.db 与 config.toml 应**仍在**；
                                                双击宠物本体/快捷方式**不许弹黑色控制台窗**，
                                                勾了开机自启则重启后静默上屏也不弹 = ㊽ 屏上证人）
TXT
  if [ "$EDITION" = free ]; then
    cat <<'TXT'
── 43 在免费档 = 本档无音频面（㊼ 产线：包内零 *.ogg、无 sounds.json）──
43. 跳舞到底有没有声音                  ：        （本档无舞蹈与音乐可判，写"本档无音频"即可；
                                                没有可投的音效 = 不是缺陷。全勾档才有这一格，
                                                读法见 ㉚/㉛ 的仪器口径）
44. 这一版你最想让我先修的           ：
45. 权益自动刷新（㊿）                  ：★      （先跑 --license-watch --db %LOCALAPPDATA%\opet\opet.db
                                                --url <你的清单地址>，再开机或双击启动等十几秒，
                                                在命令行里跑的那次应看见一行 `win license auto: 出发`
                                                与一行结果（没成会把 WinHTTP 的错误码 gle= 带回来）；
                                                之后 --license-unwatch 关窗再启动一次，**这行必须消失**。
                                                没登记过就直接跑 = 一行都不该有，那也是判据）
TXT
  else
    cat <<'TXT'
── 43 是 ㉚ 加的一格、㉛ 改了它的读法：那四道闸（清单读不出 / 空表 / 开设备逐台败 / 文件或解码
   失败）今天每一道都会点名，而**投递之后**那一格第一次也有了读数（"取走 N 样本"）──
43. 跳舞到底有没有声音                  ：★      （先跑一行不带窗的诊断：
                                                    opet-overlay-win32 --audio-ping --manifest assets\pets\__PET__\pet.json
                                                它把一段真音效交给混音器、**等 4 秒**（这 4 秒里
                                                你应该听见东西），再回打「已投递 N 段／试了 M 段／
                                                取走 K 样本」。三种读数分三种病，请连数字一起抄：
                                                · 已投递 0 段 ⇒ 病名在同批那几行 audio: 点名里
                                                · 投了而取走 0 样本 ⇒ 混音器把源摘了（这是 ㉛ 抓到
                                                  的那个病，若还出现请连设备名一起抄回来）
                                                · 取走 > 0 而你没听见 ⇒ 样本确实到了系统，往后就是
                                                  设备/音量/输出路由那一格，只有耳朵判得到
                                                跳舞那一轮另外把摘要里那行 audio: 账
                                                （taps/decisions/played/pulled/volume0/unnamed/
                                                file_fail/submit_fail）整段抄回来 —— 要那行数字
                                                就得**让进程自己到点退出**（关控制台 = 读不到账））
44. 这一版你最想让我先修的           ：
45. 权益自动刷新（㊿）                  ：★      （先跑 --license-watch --db %LOCALAPPDATA%\opet\opet.db
                                                --url <你的清单地址>，再开机或双击启动等十几秒，
                                                在命令行里跑的那次应看见一行 `win license auto: 出发`
                                                与一行结果（没成会把 WinHTTP 的错误码 gle= 带回来）；
                                                之后 --license-unwatch 关窗再启动一次，**这行必须消失**。
                                                没登记过就直接跑 = 一行都不该有，那也是判据）
TXT
  fi
  cat <<'TXT'

填不出的格子写"没测"，不要留空 —— 留空我会当成"你测过、没问题"，
"没测"我才知道下一轮该补哪一格。
TXT
  printf '本次本体：%s\n' "$PET"
  printf 'exe 字节数：%s\n' "$(stat -c %s "$OUT/$BIN.exe")"
  printf '构建时间：%s\n' "$(date -Is)"
  printf '构建机器：%s / rustc %s\n' "$(uname -sr)" "$(rustc -V)"
  printf 'DLL 导入表（本机实测）：\n'
  printf '%s\n' "$DLLS" | sed 's/^/  /'
} >"$README" || fail "写 README 失败"
# 正文里那两处 __PET__ 与两处 __SETUP_NAME__ 是占位符（用带引号的 heredoc 写正文 ⇒ 反斜杠
# 与 % 都是字面量，而 $ 展开会咬人，所以路径不插值、事后统一替换；㊼ 起包名也走这张表）。
sed -i "s|__PET__|$PET|g" "$README" "$OUT/run.bat"
sed -i "s|__SETUP_NAME__|$SETUP_NAME|g" "$README"

# ── 自检：目录里该有的都有，且 git 不认识这里 ────────────────────────
step "产物目录自检"
for f in "$BIN.exe" "run.bat" "help.bat" "README-win32-test.txt" "assets/pets/$PET/pet.json" "assets/pets/$PET/polygon.json"; do
  [ -f "$OUT/$f" ] || fail "产物目录缺 $f"
done
# 开机本体的像素在产物目录里必须真的带着（单张或分段都算，见上面预检的同一条判据）。
ls "$OUT"/assets/pets/$PET/sheet*.webp >/dev/null 2>&1 ||
  fail "产物目录里 $PET 没有任何 sheet*.webp ⇒ run.bat 开机必读虚空"
# 合并舞包的两只是**分段档判卷样本**（format-3 三张 + 声音件），丢了它们 zip 面就退回只测单张。
# ㊼：这闸**随档生效、不是删闸**——免费档的 bear 是 format-2 单张且按 D17 定义没有声音面，
# 硬判必红而红的是正确结果（那两个证人本来就只存在于全勾档）；全勾档照旧一枚不让。
if [ "$EDITION" = full ]; then
  for b in bear horse; do
    for s in sheet_0 sheet_1 sheet_2; do
      [ -f "$OUT/assets/pets/$b/$s.webp" ] ||
        fail "产物目录里 $b 缺 $s.webp ⇒ format-3 分段装载在真机上没有测试面"
    done
    [ -f "$OUT/assets/pets/$b/sounds.json" ] ||
      fail "产物目录里 $b 缺 sounds.json ⇒ 拍点/声音面在真机上没有测试面"
  done
else
  echo "   ℹ 免费档：无分段/声音测试面（bear = format-2 单张，D17 免费矩阵无音频）⇒ 本闸随档跳过"
fi
# 库不空是本轮反馈 1/2 的**打包面判据**：zip 里只有一只 tiger 时，换装与换本体在真机上
# 根本没有测试面（`打不开` 那两行日志就是证据），所以这里断言的是"库存在且非空"。
N_PETS=$(ls -d "$OUT"/assets/pets/*/ 2>/dev/null | wc -l)
N_ACCS=$(ls -d "$OUT"/assets/accessories/*/ 2>/dev/null | wc -l)
[ "$N_PETS" -ge 2 ] || fail "dist 只有 $N_PETS 只本体 ⇒ 换本体没有测试面"
[ "$N_ACCS" -ge 1 ] || fail "dist 没有配件库 ⇒ 换装没有测试面"
echo "   ✅ 库账：本体 $N_PETS 只、配件 $N_ACCS 件（zip 版靠 run.bat 那两行 set 指到它们）"
grep -q $'\r' "$OUT/run.bat" || fail "run.bat 里没有 CR ⇒ 不是 CRLF，cmd.exe 会读坏"
grep -q $'\r' "$OUT/help.bat" || fail "help.bat 里没有 CR ⇒ 不是 CRLF，cmd.exe 会读坏"
# 反向那一格挡的是"两个地方都转了一次换行"（expand_runbat + 手工再 sed = CR CR ⇒ 每条命令
# 后面多一个空行，cmd 不报错但读起来怪；真机回报表里"第 2 段没跑"这类症状就是这么来的）。
if grep -q $'\r\r' "$OUT/run.bat" "$OUT/help.bat"; then
  fail "有 .bat 带连续两个 CR ⇒ 换行被转了两次，只许 expand_runbat / 这一处各转一次"
fi
# 库根那张替换表**两条都要判**（㉗ T4）：zip 版带拐杖 = 1 行 set（漏了就是 M8 反馈 1/2
# 那两条 `打不开（os error 3）` 回来）；装机版一行都不许有（留着 = 把装机版指回解压目录，
# 而程序自己那档默认是对的 ⇒ 环境变量成了第二个可撒谎源）。
ZIP_SETS=$(grep -c 'OPET_PETS=' "$OUT/run.bat")
[ "$ZIP_SETS" = 1 ] ||
  fail "zip 版 run.bat 的 OPET_PETS= 行数 = $ZIP_SETS（应为 1）⇒ 替换表的 zip 档坏了"
INST_CHK="$ROOT/dist/.run.bat.installed-check"
expand_runbat "$INST_CHK" installed
INST_SETS=$(grep -c 'OPET_PETS=' "$INST_CHK")
INST_TPL=$(grep -c '__SET_ROOTS__' "$INST_CHK")
rm -f "$INST_CHK"
[ "$INST_SETS" = 0 ] ||
  fail "装机版 run.bat 还带 $INST_SETS 行 OPET_PETS= ⇒ 库根拐杖没撤（㉗ 拍板 4：只修库根）"
[ "$INST_TPL" = 0 ] || fail "装机版 run.bat 里占位符没展开 ⇒ 替换表漏了一档"
echo "   ✅ 库根替换表：zip 版 1 行 set，装机版 0 行（占位符已展开）"

if git check-ignore -q "$OUT"; then
  echo "   ✅ $OUT 被 .gitignore 挡住（烘焙产物 + 二进制，不许提交）"
else
  fail "$OUT 不在 .gitignore 覆盖范围内 ⇒ 任何一次 git add . 都会把 3.4 MB 的 sheet 提交进公开的 AGPL 仓库。先修 .gitignore（现在靠的是 /dist/）。"
fi

# ── zip：给"拷到另一台机器"这一步留一份可校验的单文件 ────────────────
# 为什么值得打：真机那一轮在 Windows 上进行，中间要过 U 盘/网盘/邮件。目录树拷过去
# 少一个文件不会报错 —— 它会在 run.bat 那一步才炸，而那时人已经离开这台机器了。
# 单文件 + sha256 + zip 自带的 CRC 校验，让"传丢了"能在开机前而不是测试中途发现。
step "打 zip"
ZIP="$ROOT/dist/$(basename "$OUT")_$(date +%F).zip"
rm -f "$ZIP"                       # 同名旧包会让 zip 往里追加（--filesync 语义不清），先清掉
( cd "$ROOT/dist" && zip -q -X -9 -r "$(basename "$ZIP")" "$(basename "$OUT")" ) \
  || fail "zip 失败（缺 zip 包？Arch: pacman -S zip）"
zip -qT "$ZIP" || fail "zip CRC 自检没过 ⇒ 这份别拷过去，压缩或磁盘有问题"
ZIP_ENTRIES=$(unzip -Z1 "$ZIP" 2>/dev/null | grep -vc '/$')
EXE_IN_ZIP=$(unzip -Z1 "$ZIP" 2>/dev/null | grep -c "$BIN.exe$")
[ "$EXE_IN_ZIP" = "1" ] || fail "zip 里没有（或有多个）$BIN.exe ⇒ 打包路径不对"
# 计数从"目录里真有几个文件"来，不再写死 7（写死的那版随整库入库必然红，而它红的
# 是"计划变了"不是"包坏了"—— 提前换成动态，判据留给"zip 与目录不一致"这件事本身）。
DIR_FILES=$(find "$OUT" -type f | wc -l)
printf '   zip 内文件数 = %s（目录实测 %s：exe + 本体 %s 只（单张三件 / 分段五件起）+ 配件 %s 件×3 + 两 .bat + README）\n' \
  "$ZIP_ENTRIES" "$DIR_FILES" "$N_PETS" "$N_ACCS"
[ "$ZIP_ENTRIES" = "$DIR_FILES" ] || fail "zip 内容物数量与产物目录不一致，别拷这份"

# ── 7/7 NSIS 安装包（㉗）────────────────────────────────────────────────────
# 工具来源 = 用户 2026-12-02 拍板「Wine 跑官方 makensis（推荐）」⇒ 官方 zip 解在 scratch，
# **不动系统包**（pacman/AUR 是这个项目的 ask 挡位）。探不到就 SKIP 并打红字：
# "这一格没跑"永远不许被读成"这一格绿了"（`phase_b_checklist.sh` 同口径）。
step "7/7 NSIS 安装包"
NSI="$ROOT/packaging/windows/installer.nsi"
[ -f "$NSI" ] || fail "缺 $NSI ⇒ 第 7 步没有正文可编"
# ㉘：安装包/卸载程序的 shell 图标 = 同目录那份品牌 .ico（MUI_ICON/MUI_UNICON 用相对路径，
# makensis 按 .nsi 所在目录解析）。文件不在 = makensis 当场红，但红在一半不如红在开头；
# 而"存在但是 0 字节"makensis **不报**（编出一个没图标的包 = 静默），所以要核非空。
ICO="$ROOT/packaging/windows/opet.ico"
[ -s "$ICO" ] || fail "缺 $ICO（或为空）⇒ 安装包没有品牌图标，exe 的 .rsrc 判据也指同一份文件"
# 三条文本门禁（宿主判得住的，编之前先判）：
grep -qx 'RequestExecutionLevel user' "$NSI" ||
  fail "installer.nsi 不是 per-user ⇒ 素材根本来就是 per-user（%LOCALAPPDATA%），装到机器级 = 普通用户读不到素材，或者反过来要管理员权限"
# 只判**注册表写入语句**里的 HKLM；文件头的注释会提到"HKLM"这个词本身，判它就成了假红。
if grep -qE '^[[:space:]]*(WriteReg|DeleteReg|EnumReg)[A-Za-z]*[[:space:]]+HKLM' "$NSI"; then
  fail "installer.nsi 往 HKLM 写 ⇒ 本批装机只写 HKCU（不弹 UAC、不动机器级注册表）"
fi
LINK_OK=$(grep '^ *CreateShortCut' "$NSI" | grep -c 'EXE_NAME')
LINK_MAN=$(grep '^ *CreateShortCut' "$NSI" | grep 'EXE_NAME' | grep -c -- '--manifest')
LINK_SEC=$(grep '^ *CreateShortCut' "$NSI" | grep 'EXE_NAME' | grep -c -- '--seconds 0')
[ "$LINK_OK" = "$LINK_MAN" ] && [ "$LINK_OK" = "$LINK_SEC" ] ||
  fail "指向 exe 的快捷方式有 $LINK_OK 条，但带 --manifest 的只有 $LINK_MAN 条、带 --seconds 0 的只有 $LINK_SEC 条 ⇒ 双击要么 REFUSED，要么宠物跑三秒就没"

NSIS_CMD=()
NSIS_VIA_WINE=0
if command -v makensis >/dev/null 2>&1; then
  NSIS_CMD=("$(command -v makensis)")
elif command -v wine >/dev/null 2>&1; then
  for cand in "$HOME"/.local/share/opet/scratch/nsis/nsis-*/Bin/makensis.exe; do
    [ -f "$cand" ] && { NSIS_CMD=(wine "$cand"); NSIS_VIA_WINE=1; break; }
  done
fi
if [ "${#NSIS_CMD[@]}" = 0 ]; then
  echo "   ⚠️ SKIP（不是通过）：PATH 里没有 makensis，scratch 里也没有 ⇒ 本轮没有安装包产物"
  echo "      取法 = 官方 zip 解到 ~/.local/share/opet/scratch/nsis/，本步会用 wine 跑 Bin/makensis.exe"
else
  # 版本号与构建时间一起进 DisplayVersion（控制面板那一行是它唯一的屏上出口）。
  VER="$(git -C "$ROOT" describe --tags --always 2>/dev/null || echo dev)"
  # ㊼：免费档身份行带档（控制面板那行不许与全勾包混读；试装件 VER=free-trial-… 同族形）。
  if [ "$EDITION" = free ]; then VER="free-$VER"; fi
  NSIS_LOG="$LOG_DIR/nsis_$(date +%FT%H-%M-%S)_all.log"
  NSIS_LOG_ENGINE="$LOG_DIR/nsis_$(date +%FT%H-%M-%S)_engine.log"
  if [ "$NSIS_VIA_WINE" = 1 ]; then
    os_path() { winepath -w "$1" 2>/dev/null; }
  else
    os_path() { printf '%s\n' "$1"; }
  fi
  NSIS_VER=$("${NSIS_CMD[@]}" -VERSION 2>/dev/null | tail -1)
  echo "   makensis = ${NSIS_CMD[*]}（版本读数：$NSIS_VER）"
  # ⚠️ 内容数这把尺**换过形状**（2026-12-02 实测）：原计划数 makensis 日志里的 `^File:` 行，
  #   但这份 3.13 在 `/V5` + SOLID lzma 下一条 `File:` 都不打（全勾那遍日志 25 行、
  #   `grep -c "File:"` = 0）⇒ 那把尺不存在，拿它当门禁就是"永远绿的假门禁"。
  #   换成两段真尺：**编之前**源目录必须非空（空的 `File /r` 是静默的 = "少拷一个文件不报错、
  #   到 Windows 才炸"的同族病），**编之后**交付包必须严格大于引擎档判据样本（挡"素材段
  #   压根没进包"）。"装完到底有几个文件"归 Wine 第 10/11 轮实测 —— 那才是装机事实。
  PETS_SRC=$(find "$OUT/assets/pets" -type f 2>/dev/null | wc -l)
  ACCS_SRC=$(find "$OUT/assets/accessories" -type f 2>/dev/null | wc -l)
  [ "$PETS_SRC" -gt 0 ] || fail "dist 里 assets/pets 一个文件都没有 ⇒ 安装包那段 File /r 会静默收空目录"
  [ "$ACCS_SRC" -gt 0 ] || fail "dist 里 assets/accessories 一个文件都没有 ⇒ 安装包那段 File /r 会静默收空目录"
  printf '   待收素材（源目录实测）= 本体 %s 文件 / 配件 %s 文件\n' "$PETS_SRC" "$ACCS_SRC"
  # 装机版 run.bat 的那一份正文（替换表档位 = installed）必须先摊出来给 File 用。
  INSTALL_STAGE="$ROOT/dist/.installer"
  mkdir -p "$INSTALL_STAGE" || fail "建不出 $INSTALL_STAGE"
  expand_runbat "$INSTALL_STAGE/run.bat" installed
  # 装机版那份也要是 CRLF：它进的是安装包，将来在真 cmd.exe 里跑，比 zip 那份更没退路。
  grep -q $'\r' "$INSTALL_STAGE/run.bat" || fail "装机版 run.bat 不是 CRLF ⇒ 装到 Windows 上 cmd 读坏"
  SETS_INST=$(grep -c 'OPET_PETS=' "$INSTALL_STAGE/run.bat")
  [ "$SETS_INST" = 0 ] || fail "摊出来的装机版 run.bat 带 $SETS_INST 行 OPET_PETS= ⇒ 库根拐杖没撤"
  REL_INST=$(grep -c 'assets\\pets' "$INSTALL_STAGE/run.bat")
  [ "$REL_INST" = 0 ] || fail "摊出来的装机版 run.bat 还有 $REL_INST 处相对 assets\\pets ⇒ --manifest 指向虚空的解压目录树"
  # 包名从 $OUT 派生：full → opet-win32-setup.exe（逐字不变），free → opet-win32-free-setup.exe
  # （与 ⑪-补 试装件同名 = 渠道一眼可读）。引擎档判据样本**只在全勾档编**（拍板③：它量的是
  # "同一份正文不勾素材"，与渠道无关；免费档的交付面 = setup + zip 两件）。
  SETUP="$ROOT/dist/$SETUP_NAME"
  SETUP_PROBE=""
  if [ "$EDITION" = full ]; then SETUP_PROBE="$ROOT/dist/opet-win32-engine-probe.exe"; fi
  rm -f "$SETUP" ${SETUP_PROBE:+"$SETUP_PROBE"}
  MK_COMMON=(-DVER="$VER" -DPET_ID="$PET" -DSRC_DIST="$(os_path "$ROOT/$OUT")"
             -DRUNBAT="$(os_path "$INSTALL_STAGE/run.bat")")
  "${NSIS_CMD[@]}" "${MK_COMMON[@]}" -DOUTFILE="$(os_path "$SETUP")" "$(os_path "$NSI")" \
    >"$NSIS_LOG" 2>&1 || { tail -20 "$NSIS_LOG" >&2; fail "makensis 交付包（$EDITION）失败（日志 = $NSIS_LOG）"; }
  [ -f "$SETUP" ] || fail "makensis 退 0 却没产出 $SETUP"
  # 引擎档判据样本 = 同一份正文编的第二遍（只把两段素材的 File 挡在外面）。
  # 它是**仪器**不是交付物：素材在安装包里"不勾"是运行期选择，磁盘上没有"不勾素材的那个包"，
  # 所以那句 ≤ 8 MB 只能拿这一遍的字节量。两个数并排打印，不许互相冒充。
  # ㊼：这一遍只属于全勾档（免费档不编、不判、不打印 = 风险点里 set -u 那格，一处引用都不留）。
  if [ "$EDITION" = full ]; then
    "${NSIS_CMD[@]}" "${MK_COMMON[@]}" -DNO_ASSETS=1 -DOUTFILE="$(os_path "$SETUP_PROBE")" "$(os_path "$NSI")" \
      >"$NSIS_LOG_ENGINE" 2>&1 || { tail -20 "$NSIS_LOG_ENGINE" >&2; fail "makensis 引擎档判据样本失败（日志 = $NSIS_LOG_ENGINE）"; }
    [ -f "$SETUP_PROBE" ] || fail "makensis 退 0 却没产出 $SETUP_PROBE（引擎档判据样本）"
  fi
  PAYLOAD_FILES=$(find "$OUT" -type f | wc -l)
  printf '   产物目录实测 = %s 个文件（安装包收了这些 + staging 那份 run.bat 顶掉 $OUT 那份）\n' "$PAYLOAD_FILES"
  SIZE_ALL=$(du -b "$SETUP" | cut -f1)
  if [ "$EDITION" = full ]; then
    SIZE_ENG=$(du -b "$SETUP_PROBE" | cut -f1)
    # 反向尺：素材真进了包。全勾交付包必须**严格大于**引擎档样本，否则说明那两段 File
    # 要么被 NO_ASSETS 一起挡了（交付包没素材 = 装机看不到收藏册），要么根本没编进去。
    [ "$SIZE_ALL" -gt "$SIZE_ENG" ] ||
      fail "全勾包 $SIZE_ALL B 不比引擎档样本 $SIZE_ENG B 大 ⇒ 素材没进交付包（或两遍编的是同一份载荷）"
    printf '   引擎档（不勾素材，判据样本）= %s B（%s）  ⇒ 判据 ≤ 8 MiB\n' "$SIZE_ENG" "$(du -h "$SETUP_PROBE" | cut -f1)"
    printf '   全勾档（交付物）        = %s B（%s）  ⇒ 不与 8 MiB 比对（素材另有口径）\n' "$SIZE_ALL" "$(du -h "$SETUP" | cut -f1)"
    if [ "$SIZE_ENG" -gt $((8 * 1024 * 1024)) ]; then
      fail "引擎安装包 $SIZE_ENG B > 8 MiB ⇒ 走 §0.1 第 7 条'破线不默越'流程（判据 = §6.1.26 ㉗），不许默默放宽"
    fi
  else
    # ㊼ 免费档自己的反向尺（⑪-补 同形，当时 15.9 MB > 2.1 MB）：免费 setup 必须严格大于
    # 裸 exe，否则 = 素材段压根没进包。引擎档参照物不存在，这条尺不冒充它。
    SIZE_EXE=$(du -b "$OUT/$BIN.exe" | cut -f1)
    [ "$SIZE_ALL" -gt "$SIZE_EXE" ] ||
      fail "免费包 $SIZE_ALL B 不比裸 exe $SIZE_EXE B 大 ⇒ 素材没进交付包"
    printf '   免费档（交付物）        = %s B（%s）  ⇒ 反向尺：严格大于裸 exe %s B\n' "$SIZE_ALL" "$(du -h "$SETUP" | cut -f1)" "$SIZE_EXE"
  fi
  echo "   ✅ 安装包：$SETUP"
  echo "   sha256 ：$(sha256sum "$SETUP" | cut -d' ' -f1)"
  if [ "$EDITION" = full ]; then
    echo "   判据样本 sha256 ：$(sha256sum "$SETUP_PROBE" | cut -d' ' -f1)"
  fi
  echo "   日志   ：$NSIS_LOG"
fi

echo
du -sh "$OUT"
find "$OUT" -type f | sort | sed "s|^$OUT/|   |"
echo "✅ 打包完成：$ROOT/$OUT"
echo "   单文件包：$ZIP（$(du -h "$ZIP" | cut -f1)）"
echo "   sha256 ：$(sha256sum "$ZIP" | cut -d' ' -f1)"
echo "   ⇒ 到 Windows 上先 certutil -hashfile <包名> SHA256 对一眼，再解压、双击 run.bat。"
echo "   整个目录拷到 Windows 11 x64，双击 run.bat，把 README 末尾那张表填回来。"
echo "   交叉层只证明\"能编/能链/导入表干净\"；Wine 十一轮（scripts/test_windows_wine.sh）只证明逻辑与启动链；屏上对不对要真机。"

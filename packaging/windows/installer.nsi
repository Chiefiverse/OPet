; OPet for Windows —— NSIS 安装器（设计书 §6.1.26 ㉗ / §3.11 装机形态）
;
; 本文件**不写死任何绝对路径**：四个 -D 变量由 scripts/build_windows.sh 第 7 步注入
; （SRC_DIST / RUNBAT / OUTFILE / VER / PET_ID）。直接 makensis 会撞在 !ifndef 上退出，
; 因为那条体积与内容数判据只在构建流程里量得出来。
;
; ⚠️ 三条形状决定（每条都对应一个会被问到的"为什么"）：
;   1. **per-user，全程不碰 HKLM、不弹 UAC**（`RequestExecutionLevel user`）。唯一的硬理由 =
;      素材根本来就是 per-user：`petstore::paths::AssetRoot` 的 Windows 链第一档默认 =
;      `%LOCALAPPDATA%\opet\{pets,accessories}`（那张链由 `windows_asset_root_chain_is_a_strict_ladder`
;      钉着）。装到机器级目录 = 素材装到一个普通用户读不到的地方，或者反过来要管理员权限。
;   2. **装机版 run.bat 里一个 `set` 都没有**。素材进了程序自己会找的那个根 ⇒ 环境变量拐杖
;      就是第二个可撒谎源（它一旦和装机位置不一致，症状正是 M8 真机反馈 1/2 那两行
;      `打不开（os error 3）`）。正文只有一份，差别在构建脚本那张替换表里，两条都有反查。
;   3. **开机自启与桌面快捷方式默认不勾**。裸跑 = 每次开戏都不同（㊱ 起缺省 seed 吃时钟纳秒，
;      `--seed N` 才重放同一齣戏），装完就每天开机放一只在屏幕上不是"装好了"的意思。
;      两者都是 `/S` 下关闭的档，
;      想静默打开就显式加 `/AUTOSTART`（构建脚本第 7 步与 Wine 第 10 轮都靠这条拿到读数）。

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef SRC_DIST
  !error "SRC_DIST 未定义 ⇒ 请走 bash scripts/build_windows.sh（第 7 步），不要直接 makensis 本文件"
!endif
!ifndef RUNBAT
  !error "RUNBAT 未定义 ⇒ 装机版 run.bat 必须由构建脚本从同一份正文展开（替换表档位 = installed）"
!endif
!ifndef OUTFILE
  !error "OUTFILE 未定义 ⇒ 不许把安装包写进源码树"
!endif
!ifndef VER
  !error "VER 未定义（构建脚本注入 git describe / 日期）"
!endif
!ifndef PET_ID
  !define PET_ID "tiger"
!endif

!define APP_NAME "OPet"
!define EXE_NAME "opet-overlay-win32.exe"
!define REG_UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define REG_RUN "Software\Microsoft\Windows\CurrentVersion\Run"
; 快捷方式与 Run 键都指向装机位置的开机本体。
!define BOOT_MANIFEST "$LOCALAPPDATA\opet\pets\${PET_ID}\pet.json"
; ㉟ 装机口径翻真存档（用户拍板「连 NSIS 一起翻」）：拉起行统一带这个绝对 --db。
; 路径与 petstore::paths 的 Windows 缺省解析同位 ⇒ 手动跑与开机自启吃同一个库。
!define DB_PATH "$LOCALAPPDATA\opet\opet.db"

Name "${APP_NAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${REG_UNINSTALL}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show

; 品牌图标三处同源（㉘，2026-12-02）：exe 的 .rsrc（build.rs 编入 ⇒ 快捷方式/资源管理器）、
; 安装包与卸载程序的 shell 图标、以及 Add/Remove 程序列表（DisplayIcon 指 $INSTDIR 的 exe）。
; 相对路径按本 .nsi 所在目录解析 ⇒ opet.ico 必须与 installer.nsi 同目录（这条被
; build_windows.sh 第 7 步的"编前核素材非空"连带管着：文件不在 = makensis 当场红）。
!define MUI_ICON "opet.ico"
!define MUI_UNICON "opet.ico"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; ── 载荷三档（用户 2026-12-02 拍板「组件页三档（推荐）」）───────────────────
; 后两档只拷素材，不写注册表：它们在磁盘上的唯一事实 = 那两个目录里的文件。

Section "${APP_NAME} engine" SecEngine
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "${SRC_DIST}\${EXE_NAME}"
  File "${SRC_DIST}\README-win32-test.txt"
  File "${SRC_DIST}\help.bat"
  ; 装机版那份正文（`__SET_ROOTS__` 展开成注释行 ⇒ 没有 OPET_PETS=）；落名 = 源文件名 run.bat。
  File "${RUNBAT}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayVersion" "${VER}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayIcon" "$INSTDIR\${EXE_NAME}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REG_UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "NoRepair" 1
  ; DisplaySize 是"装了多少"的自报数，只算引擎（素材在 $LOCALAPPDATA\opet，不在 $INSTDIR）。
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "EstimatedSize" "$0"

  ; ── ㉚ 渠道标记 = 安装期事实（用户 2026-12-03 拍板「安装期写标」）───────────────
  ; 为什么在这儿：`opet`（opet-cli）为 windows-gnu 编不过 ⇒ 安装包里没有 `opet license mark-free`
  ; 可 call，"这个库来自哪个渠道"这句话只能落成台账同目录的一枚文件（理由与键名 =
  ; petstore::licenses::EDITION_FILE 那段文档）。运行期由 `materialize_edition` 一次性落进账本。
  ;
  ; 只在**没有**的时候写：复装、用户自己改过、第二个渠道先到了 —— 全都不许覆盖。
  ; 账本那一边同样是"首写者赢"，两头同极才不会复装一次翻一次。
  ;
  ; 解锁**不走这里**：装了完整版 = `opet pack install` 往 entitlements 落一行 opet_full，
  ; 判定是"标记 AND 无权益"，所以这枚文件写死 free 不会把付费用户锁住。
  ; 只写这一枚文件、不碰注册表（HKCU 纪律 + advapi32 ⇒ 整张 DLL 白名单重拿，代价照旧）。
  ${IfNot} ${FileExists} "$LOCALAPPDATA\opet\edition"
    CreateDirectory "$LOCALAPPDATA\opet"
    ClearErrors
    ; ⚠️ 打开模式是字面量 `w`，不是 `$w`：`$w` 是寄存器变量，makensis 会在
    ;   「Processing script file」阶段直接 Usage 退出（syntax 探针实测）。
    FileOpen $9 "$LOCALAPPDATA\opet\edition" w
    ${If} ${Errors}
      ; 写不进去不许静默：那一格的内容正是"这台机器该不该锁抽卡落盘"。
      DetailPrint "edition marker NOT written (locked file or missing dir) - pulls will persist."
    ${Else}
      FileWrite $9 "free$\r$\n"
      FileClose $9
      DetailPrint "edition marker -> $LOCALAPPDATA\opet\edition (free)"
    ${EndIf}
  ${Else}
    DetailPrint "edition marker already there - left untouched."
  ${EndIf}
SectionEnd

Section "Pet library (assets\pets)" SecPets
!ifndef NO_ASSETS
  SetOutPath "$LOCALAPPDATA\opet\pets"
  File /r "${SRC_DIST}\assets\pets\*"
  DetailPrint "Pets -> $LOCALAPPDATA\opet\pets"
!endif
SectionEnd

Section "Accessory library (assets\accessories)" SecAcc
!ifndef NO_ASSETS
  SetOutPath "$LOCALAPPDATA\opet\accessories"
  File /r "${SRC_DIST}\assets\accessories\*"
  DetailPrint "Accessories -> $LOCALAPPDATA\opet\accessories"
!endif
SectionEnd

; ── 两档默认关闭的开关（不进载荷三档；`/S` 下保持关闭）─────────────────────

Section /o "Start with Windows" SecRun
  ; 指向虚空的自启比不自启更糟 ⇒ 没装本体库就什么都不写（与快捷方式同一条判据）。
  ; ⚠️ 「这一档有没有被勾上」= 段旗标的 ${SF_SELECTED} 位，**不是** `SectionGetState`
  ;   （3.13 的 /CMDHELP 里没有这条指令，写了就是编译期 Invalid command）。
  SectionGetFlags ${SecPets} $R0
  IntOp $R0 $R0 & ${SF_SELECTED}
  ${If} $R0 == 0
    DetailPrint "Autostart skipped: the pet library is not installed."
  ${Else}
    WriteRegStr HKCU "${REG_RUN}" "${APP_NAME}" '"$INSTDIR\${EXE_NAME}" --manifest "${BOOT_MANIFEST}" --seconds 0 --db "${DB_PATH}"'
    DetailPrint "Autostart -> HKCU Run"
  ${EndIf}
SectionEnd

Section /o "Desktop shortcut" SecDesktop
SectionEnd

; ── 快捷方式（隐藏段：它要读上面几档的选择结果，所以必须最后跑）────────────
; ⚠️ 两个参数都是硬判据，不是风格：
;   * `--manifest` 必给（`cli.rs` 那条强制），且必须指到装机位置 —— 指到 $INSTDIR\assets
;     就是"解压版那份目录树"，装机版根本没往那儿写东西 ⇒ 一条点了只弹 REFUSED 的图标。
;   * `--seconds 0` = 一直跑。缺省是 3 秒（`--test-rect` 那族判卷档留的默认），
;     没这一句的快捷方式 = 双击看到宠物闪三下就没 ⇒ 那条"开机自启"更会静默失效。
;   * **带** `--db`（㉟ 用户拍板「连 NSIS 一起翻」）：装机首启即写真存档 —— 渠道名单
;     自动补送（`Store::auto_grant_starter`，免费渠道送 9 件所有权、full 送 15 件）与
;     config 都落盘；free 渠道仍被安装期写的 `$LOCALAPPDATA\opet\edition=free` 标（㉚）
;     锁住**抽卡**落盘，full 渠道（无标或持 active `opet_full`）全量落盘。
;     **不带** `--allow-unowned-*` 照旧：豁免旗仍只属于 run.bat 判卷段第 3 条
;     （用户 2026-12-02 拍板 4，此半不动）。
Section "-Shortcuts" SecLinks
  SectionGetFlags ${SecPets} $R0
  IntOp $R0 $R0 & ${SF_SELECTED}
  ${If} $R0 == 0
    DetailPrint "No shortcut: the pet library is not installed (a shortcut into nothing is not a feature)."
  ${Else}
    CreateDirectory "$SMPROGRAMS\${APP_NAME}"
    CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${EXE_NAME}" '--manifest "${BOOT_MANIFEST}" --seconds 0 --db "${DB_PATH}"' "$INSTDIR\${EXE_NAME}" 0
    CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe"
    SectionGetFlags ${SecDesktop} $R1
    IntOp $R1 $R1 & ${SF_SELECTED}
    ${If} $R1 != 0
      CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${EXE_NAME}" '--manifest "${BOOT_MANIFEST}" --seconds 0 --db "${DB_PATH}"' "$INSTDIR\${EXE_NAME}" 0
    ${EndIf}
  ${EndIf}
SectionEnd

; 组件页下方那段说明文字 = MUI 的 .onMouseOverSection 里一条 ${if}/${elseif}/${endif}
; 链：MUI_DESCRIPTION_TEXT 展开的是 **`${elseif}`**，单独插在文件里必然编不过
; （"Cannot use Else without a preceding If"）。三件套顺序固定 = BEGIN / 每档一条 / END。
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
!insertmacro MUI_DESCRIPTION_TEXT ${SecEngine} "The pet itself: ${EXE_NAME}, run.bat, help.bat, the report form and the uninstaller. Always installed."
!insertmacro MUI_DESCRIPTION_TEXT ${SecPets} "Ten rendered pets into %LOCALAPPDATA%\opet\pets - the folder the client already looks in."
!insertmacro MUI_DESCRIPTION_TEXT ${SecAcc} "Accessories (hats, flags) into %LOCALAPPDATA%\opet\accessories."
!insertmacro MUI_DESCRIPTION_TEXT ${SecRun} "Launch the pet at logon. OFF by default."
!insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Also put an icon on the desktop. OFF by default."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ── 卸载 ──────────────────────────────────────────────────────────────────
; 删的只有：$INSTDIR 里那五个文件、开始菜单/桌面快捷方式、Run 值、Uninstall 条目。
; **保留** %LOCALAPPDATA%\opet 下的 opet.db 与 config.toml（存档与配置是用户的东西，
; 卸载一个程序不该顺手删掉他的抽取记录）。素材库 = 问一次，默认不删（MB_DEFBUTTON2）。
Section "Uninstall"
  Delete "$INSTDIR\${EXE_NAME}"
  Delete "$INSTDIR\run.bat"
  Delete "$INSTDIR\help.bat"
  Delete "$INSTDIR\README-win32-test.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  Delete "$DESKTOP\${APP_NAME}.lnk"
  DeleteRegValue HKCU "${REG_RUN}" "${APP_NAME}"
  DeleteRegKey HKCU "${REG_UNINSTALL}"
  ; 静默档 = 保留。NSIS 的 MessageBox 在 silent 下不显示且返回默认答案，而"默认答案"
  ; 是不是我们那个 No 没人保证 ⇒ 静默卸载必须走 `IfSilent` 直接跳过这一段，不能指望
  ; MB_DEFBUTTON2 替我们做决定（一句"默认不删"落在弹窗上就不是判据，落在分支上才是）。
  IfSilent keep_assets 0
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 \
    "Also delete the asset libraries under %LOCALAPPDATA%\opet?$\n$\nNo = keep them (and the save file, which is never touched by the uninstaller)." \
    IDNO keep_assets
  RMDir /r "$LOCALAPPDATA\opet\pets"
  RMDir /r "$LOCALAPPDATA\opet\accessories"
  keep_assets:
SectionEnd

; 命令行开关：/AUTOSTART 让静默装也能打开"开机自启"那一档（组件页的默认值照旧是不勾）。
; ⚠️ 段旗的"选中"位 = ${SF_SELECTED}（Sections.nsh 定义，LogicLib 自带包含）。
;   NSIS 3.13 **没有** `SectionGetState` 这条指令（/CMDHELP 全表里查不到），写了是编译期
;   Invalid command ⇒ 读选择一律 SectionGetFlags + 按位与。
Function .onInit
  ${GetOptions} $CMDLINE "/AUTOSTART" $R0
  ${IfNot} ${Errors}
    SectionGetFlags ${SecRun} $R1
    IntOp $R1 $R1 | ${SF_SELECTED}
    SectionSetFlags ${SecRun} $R1
  ${EndIf}
FunctionEnd

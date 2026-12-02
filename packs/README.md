# packs/ — 内容包出包落点（不入库）

官方 `.petpack`（含伪包 `opet_full` 的完整版解锁载体）在这里组装与签名。
仓库只留本说明：包体与附署都被 `.gitignore` 挡掉（`/packs/*.petpack`、`/packs/*.minisign`），
发布走 itch.io / MoR 分发渠道（D8：专有美术不进 AGPL 仓库，D17：付费边界）。

出包现状（㉙ 在册事实）：`opet pack make` 不存在，产线命令形状 =

```sh
cd assets && zip -0 -r ../packs/<id>.petpack pets/<id> accessories/<acc>  # store-only，见 pack.rs 的 Zip 读侧
opet pack sign ../packs/<id>.petpack          # 产 <id>.petpack.minisign（detached 附署）
opet pack verify ../packs/<id>.petpack        # GATE 行含 sig= 判定
```

签名对象是**整个 zip 的字节**，载体是 detached 附署文件 `<file>.petpack.minisign`
（manifest 在 zip 内 ⇒ 签名不可能写进 manifest —— 判据 = DESIGN.md §6.1.26 ㉙）。

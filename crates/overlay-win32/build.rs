//! 把 `packaging/windows/opet.rc`（品牌图标，批 ㉘）编进 `opet-overlay-win32.exe` 的 `.rsrc`。
//!
//! 为什么在 build.rs 而不是发布前手工 windres 一次：那份 .o 必须**每次链接都跟着源码走** ——
//! 手工步骤的形状是"改了 .rc 忘了重编，装机版还是旧图标，而只有真 Win11 看得见"（D5 那一族，
//! 本批要修的正是这个"资源管理器里是通用方块"的旧账）。
//!
//! ⚠️ **探不到工具就硬失败，不许静默跳过**：跳过产出的 exe 能跑、能打包、Wine 十轮全绿，
//! 只是没有图标 —— "能编译"不是"通过"。本项目的 windows 管线只有本机 mingw 交叉这一条
//! （.cargo/config.toml 钉死 `x86_64-pc-windows-gnu`），所以 windows 目标上 windres 缺失
//! 就是构建环境坏了，当场停。非 windows 目标直接返回（宿主 `cargo check/test` 不受影响）。

use std::env;
use std::path::PathBuf;
use std::process::Command;

/// rc 与 ico 的相对位置在仓库里（本文件在 `crates/overlay-win32/`）。
const RC: &str = "../../packaging/windows/opet.rc";

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let rc = manifest.join(RC);
    println!("cargo:rerun-if-changed={}", rc.display());
    println!(
        "cargo:rerun-if-changed={}",
        rc.with_extension("ico").display()
    );
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    assert_eq!(
        env::var("CARGO_CFG_TARGET_ENV").as_deref(),
        Ok("gnu"),
        "本 crate 的 windows 资源走 mingw windres；出现别的 target_env 说明管线换线了，\
         先落实地再扩这里（不许静默跳过 ⇒ 跳过的 exe 是'通用方块'且没有任何地方会红）"
    );

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("opet_res.o");
    let mut last_err = String::new();
    let mut done = false;
    for tool in ["x86_64-w64-mingw32-windres", "windres"] {
        let status = Command::new(tool)
            .arg("--input")
            .arg(&rc)
            .arg("--output")
            .arg(&out)
            .arg("--output-format")
            .arg("coff")
            .status();
        match status {
            Ok(s) if s.success() => {
                done = true;
                break;
            }
            Ok(s) => last_err = format!("{tool} 退出码 {s}"),
            Err(e) => last_err = format!("{tool} 叫不起来: {e}"),
        }
    }
    assert!(
        done,
        "windows 目标编不出资源 ⇒ 停下（不是跳过）：图标缺失只有真机能看见。最后一次失败：{last_err}"
    );
    println!("cargo:rustc-link-arg-bins=-Wl,{}", out.display());
}

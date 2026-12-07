//! ㊿ Windows 装机面**唯一的一扇网窗** = 系统 WinHTTP（`winhttp.dll`）。
//!
//! ## 为什么是系统栈，不是复用 Linux 那扇用户态窗
//!
//! Linux 侧的联网口住在 `opet-cli::gacha_cmd::fetch_https`（ureq + rustls/ring + webpki-roots
//! = 全家第六次真加依赖），而**本 crate 交叉不到那条链**：`opet-cli` 在 `x86_64-pc-windows-gnu`
//! 上编不过（实测出处 = ㊾ 门禁「交叉逐 crate 五只」里 `opet-cli` 那一只本来就不在名单上），
//! 交付面上装机的也只有 GUI 那一枚 exe（NSIS 与 zip 各只带它）。⇒ 装机面要有权益刷新链的
//! 自动那一格，就得在这个 crate 里开一扇窗。选系统 WinHTTP 而不是再拖一份用户态 TLS 进来：
//! - 零新 crate（`windows-sys` 已在册，本批只是多开一枚 feature）⇒ `Cargo.lock` 一字不动；
//! - `the_http_stack_lives_only_in_opet_cli` 那道分层闸原样绿（它扫的是 Cargo.toml 的依赖名）；
//! - 证书与根证书由系统管 ⇒ 装机用户的代理/企业根/更新都跟着系统走，不必我们随包发一份信任根。
//!
//! 代价写在账上（DESIGN ㊿ 在册）：**两家的信任根自此分野** —— Linux 包认 webpki-roots，
//! Windows 装机面认系统那份。对一张走标准 CA 的清单地址这是同一把尺，对自签测试地址不是。
//!
//! ## 一扇窗的形状（与 `fetch_https` 同尺，不同形）
//!
//! https-only、单文件 1 MiB 上限、句柄三层（session/connect/request）各归一个 Drop。
//! 超时那四档是 WinHTTP 的 resolve/connect/send/receive，与 ureq 的 connect 5 s + 全局 15 s
//! **不是同一个形状**（后者管总时长，前者只管单次操作）⇒ 这里另有一枚墙钟预算兜总时长，
//! 否则一枚慢速滴水的端点能把读循环拖到无限（预算见 `BUDGET_MS`，超了当场断）。
//!
//! ## 探针在前，白名单在后
//!
//! 交叉链上多开一枚 feature 会带进哪几枚 DLL，本批不是算出来的而是量出来的
//! （`scratch/probe-winhttp/`，W1）：winhttp 这一枚的导入表增量 = `winhttp.dll` 一处
//! （windows-sys 的 WinHttp 模块里每一行 link 都指向它）。白名单出处 =
//! `scripts/build_windows.sh` 那张 `ALLOWED_DLLS` 表旁边的实测注释，判据在打包第 5 步。
//! 探针本身有个已知的形状缺陷（`return` 跳过函数尾的三次 close）⇒ **本文件不抄那一处**，
//! 句柄一律进 Drop（见 [`Handle`]）。

/// 单文件上限（与 `fetch_https` 同一个数：清单与附署各自受它管）。
pub const CAP: usize = 1_048_576;
/// 墙钟预算（毫秒）：WinHTTP 的四档超时只管单次操作，这一枚管整发。
pub const BUDGET_MS: u64 = 20_000;
/// 单次读的块大小。WinHTTP 给多少由它定，这里只是缓冲。
/// 两枚门框内参数（块大小、端口）只在那扇 `#[cfg(windows)]` 的门里被读到 ⇒ 随门同档，
/// 宿主编译不出它们（跨家同一把尺的是 [`CAP`] 与 [`BUDGET_MS`]，那两枚才是宿主测得住的数）。
#[cfg(windows)]
const CHUNK: u32 = 65_536;
#[cfg(windows)]
const HTTPS_PORT: u16 = 443;

/// 把 `https://host/path` 拆成 (host, path)。不合形制 = 点名错，**不是**退默认。
///
/// 尺的"是不是 https/主机名非空/不含空白"那半归 [`petstore::entitlements::url_scheme_ok`]
/// （两家同一把，Linux 的 `fetch_https` 也吃它）；这里只管拆，且**只吃 https**：
/// 明文 http 在这一扇窗同样不许过（清单是签名件，但"签名"不等于"可以走明文字符串传输"）。
pub fn split_https(url: &str) -> Result<(String, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("非 https 地址：{url:?}"))?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() {
        return Err(format!("{url:?} 有 https 前缀而没有主机名"));
    }
    Ok((host.to_string(), path.to_string()))
}

#[cfg(windows)]
fn utf16(s: &str) -> Vec<u16> {
    // WinHTTP 的宽字符接口一律要 NUL 收尾。
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 一枚 `HINTERNET` 的守卫。三层的类型相同、关法相同 ⇒ 一个 Drop 管三层，
/// 于是任何一条早退路径（`?`、`return Err`、甚至 panic 展开）都不会漏关。
/// 空句柄不进 close（close(null) 是失败调用而不是无害调用）。
#[cfg(windows)]
struct Handle(*mut core::ffi::c_void);

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            use windows_sys::Win32::Networking::WinHttp as wh;
            unsafe { wh::WinHttpCloseHandle(self.0) };
        }
    }
}

/// 取一整个 https 资源到内存。上限 [`CAP`] 是**读满之后**判的：对端不报长度，
/// 只能边读边累加（与 `fetch_https` 同形）。
///
/// 这是本 crate 唯一的外联出口：调用方只有 `app.rs` 的 license 那一格。
#[cfg(windows)]
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Networking::WinHttp as wh;

    if !petstore::entitlements::url_scheme_ok(url) {
        return Err(format!(
            "清单地址不合形制：{url:?}（只吃 https://，主机名要非空、不含空白）"
        ));
    }
    let (host, path) = split_https(url)?;
    let h_agent = utf16("opet");
    let h_host = utf16(&host);
    let h_path = utf16(&path);
    let h_get = utf16("GET");

    // 失败信息一律带上 gle（GetLastError）：WinHTTP 的错误码在真机排障时是唯一读数。
    let gle = || std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
    let session = unsafe {
        Handle(wh::WinHttpOpen(
            h_agent.as_ptr(),
            wh::WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            null_mut(),
            null_mut(),
            0,
        ))
    };
    if session.0.is_null() {
        return Err(format!("开不了 WinHTTP 会话（gle={})", gle()));
    }
    // resolve / connect / send / receive 四档：前三档 5 s，收 15 s（整发由 BUDGET_MS 兜）。
    if unsafe { wh::WinHttpSetTimeouts(session.0, 5_000, 5_000, 5_000, 15_000) } == 0 {
        return Err(format!("设超时失败（gle={})", gle()));
    }
    let connect = unsafe {
        Handle(wh::WinHttpConnect(
            session.0,
            h_host.as_ptr(),
            HTTPS_PORT,
            0,
        ))
    };
    if connect.0.is_null() {
        return Err(format!("连不上 {host}:{HTTPS_PORT}（gle={}）", gle()));
    }
    // 最后一枚旗 = WINHTTP_FLAG_SECURE ⇒ https。证书校验是系统默认，本批不关它、
    // 也不装任何回调（关掉 = 把签名链的信任根从"系统 + 清单附署"降级成"谁都能答的那个地址"）。
    let request = unsafe {
        Handle(wh::WinHttpOpenRequest(
            connect.0,
            h_get.as_ptr(),
            h_path.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            wh::WINHTTP_FLAG_SECURE,
        ))
    };
    if request.0.is_null() {
        return Err(format!("开不了请求（gle={}）", gle()));
    }
    if unsafe { wh::WinHttpSendRequest(request.0, null_mut(), 0, null_mut(), 0, 0, 0) } == 0 {
        return Err(format!("发不出请求（gle={}）", gle()));
    }
    if unsafe { wh::WinHttpReceiveResponse(request.0, null_mut()) } == 0 {
        return Err(format!("等不到响应头（gle={}）", gle()));
    }
    let mut status: u32 = 0;
    let mut len = size_of::<u32>() as u32;
    if unsafe {
        wh::WinHttpQueryHeaders(
            request.0,
            wh::WINHTTP_QUERY_STATUS_CODE | wh::WINHTTP_QUERY_FLAG_NUMBER,
            null_mut(),
            &mut status as *mut u32 as *mut core::ffi::c_void,
            &mut len,
            null_mut(),
        )
    } == 0
    {
        return Err(format!("读不到状态码（gle={}）", gle()));
    }
    // 与 `fetch_https` 同极性：非 2xx 不吃错误页当清单。
    if !(200..300).contains(&status) {
        return Err(format!(
            "{url} 回了 {status}（不是 2xx ⇒ 不吃错误页当清单）"
        ));
    }

    let started = std::time::Instant::now();
    let mut buf = vec![0u8; CHUNK as usize];
    let mut out: Vec<u8> = Vec::new();
    loop {
        if started.elapsed().as_millis() as u64 > BUDGET_MS {
            return Err(format!(
                "{url} 超过 {BUDGET_MS} ms 墙钟预算（已读 {} B）⇒ 断",
                out.len()
            ));
        }
        let mut read: u32 = 0;
        if unsafe {
            wh::WinHttpReadData(
                request.0,
                buf.as_mut_ptr() as *mut core::ffi::c_void,
                CHUNK,
                &mut read,
            )
        } == 0
        {
            return Err(format!("读响应体失败（gle={}）", gle()));
        }
        if read == 0 {
            break;
        }
        // 先判上限再收：越界那一段字节留在原地，不进 out（内存不被一枚远端响应顶穿）。
        if out.len() + read as usize > CAP {
            return Err(format!("{url} 超过 {CAP} B 上限 ⇒ 不像清单"));
        }
        out.extend_from_slice(&buf[..read as usize]);
    }
    Ok(out)
}

/// 一发权益刷新 = 取两件（清单本体 + 旁挂附署 `<url>.minisign`）。把"两件"放在门这一侧：
/// 调用方因此只伸手一次（出网口的调用者数目归形状针管），而"清单配附署"是产线形制，
/// 不该让 GUI 那一格自己抄一遍。与 Linux 侧 `license_sync` 取同两件事同尺。
pub fn fetch_pair(url: &str) -> Result<(Vec<u8>, String), String> {
    let data = fetch(url)?;
    let raw = fetch(&format!("{url}.minisign"))?;
    let sidecar =
        String::from_utf8(raw).map_err(|_| format!("{url}.minisign 不是 UTF-8，不像附署"))?;
    Ok((data, sidecar))
}

/// 宿主（非 Windows）桩：这扇窗只存在于 Windows 交付面。
/// 存在理由 = 本模块在宿主也编译（`split_https` 与两条尺因此能进宿主测例），
/// 而 `app.rs` 的 license 那一格在宿主的 `#[cfg(windows)]` 块里 —— 这条桩正常情况**没人调**。
/// 调到了就是说真话的时候：报错，不返回空字节糊弄出一条假绿。
#[cfg(not(windows))]
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    Err(format!(
        "这台机器上没有 WinHTTP 那扇窗（宿主桩，地址 {url:?}）"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 拆址那把尺的四格：合形、无路径、缺主机名、非 https。
    /// 极性钉的是"错的那一路必须点名"——静默退默认地址 = 往一个用户没指过的地方发包。
    #[test]
    fn the_splitter_names_every_bad_shape_instead_of_guessing() {
        assert_eq!(
            split_https("https://opet.example/m.json").unwrap(),
            ("opet.example".into(), "/m.json".into())
        );
        // 没写路径 = 根，不是"整串当主机名"。
        assert_eq!(
            split_https("https://opet.example").unwrap(),
            ("opet.example".into(), "/".into())
        );
        assert!(split_https("http://opet.example/m.json").is_err());
        assert!(split_https("https:///m.json").is_err());
        assert!(split_https("opet.example/m.json").is_err());
    }

    /// 两条数**必须**与 Linux 那扇窗同值（同一把尺的两个抄本，一张嘴在 petstore）。
    /// 改动任一侧而没改另一侧 = 两台机器上"什么算清单"不一样，玩家拿到的是两种命运。
    #[test]
    fn the_two_doors_share_one_ruler() {
        assert_eq!(CAP, 1_048_576);
        // 形制尺来自 petstore，两家吃同一份（本 crate 不另抄一条 starts_with("https://")）。
        assert!(petstore::entitlements::url_scheme_ok(
            "https://opet.example/m.json"
        ));
        assert!(!petstore::entitlements::url_scheme_ok(
            "http://opet.example/m.json"
        ));
        assert!(!petstore::entitlements::url_scheme_ok(""));
    }

    /// 桩会说真话：宿主上调它 = 报错，不是 Ok(空)。
    #[cfg(not(windows))]
    #[test]
    fn the_host_stub_refuses_instead_of_returning_empty() {
        assert!(fetch("https://opet.example/m.json").is_err());
    }
}

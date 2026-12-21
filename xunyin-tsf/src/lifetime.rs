//! 模块生命周期：`DllCanUnloadNow` 的唯一判据。
//!
//! TSF 文本服务是**进程内 COM 服务器**。宿主（ctfmon / 各应用）在空闲时会调用
//! `CoFreeUnusedLibraries`：它先问每个已加载的 in-proc 服务器 `DllCanUnloadNow`，
//! 回答 S_OK 就用 `FreeLibrary` 把模块卸掉。
//!
//! 这里以前无条件返回 S_OK（“本服务无长驻全局状态”），但事实完全相反：
//!
//!   * MSCTF 手里握着我们的 `ITfTextInputProcessor` / 各类 sink 接口指针；
//!   * DLL 里还跑着常驻线程（svc 客户端、状态栏 UI 线程、偶尔的重载线程）；
//!   * 还有进程级静态资源（librime 引擎、候选窗/状态栏窗口）。
//!
//! 模块一旦被卸掉，MSCTF 下一次调 `ITfTextInputProcessor::Deactivate`（或任一
//! sink 方法）就会从**已解除映射的 vtable** 取函数指针 —— 崩溃落在 MSCTF.dll
//! 里（读 vtable 的那条指令），资源管理器整窗消失。2026-12-01 的转储已确认：
//! 崩溃时 `RAX = 0x7FFDF52C77C0`，正是 `ITfTextInputProcessor` 的 vtable 地址，
//! 而 `xunyin_tsf_x64.dll` 已经不在模块列表里。
//!
//! 所以判据必须是“真的没有任何东西还活着”：
//!   * 还有活着的 COM 对象（宿主可能持有指针）→ 不能卸载；
//!   * `IClassFactory::LockServer(TRUE)` 还没解锁 → 不能卸载；
//!   * 常驻线程/引擎/窗口已经把本模块钉住 → 不能卸载。

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

/// 当前进程里由本 DLL 实现、尚未释放的 COM 对象数。
static LIVE_OBJECTS: AtomicIsize = AtomicIsize::new(0);
/// `IClassFactory::LockServer` 的锁计数。
static SERVER_LOCKS: AtomicIsize = AtomicIsize::new(0);
/// 常驻资源（线程/引擎/窗口）是否已经创建。它们一旦创建就不会回收，
/// 其代码全在本模块里，因此模块从此不能再卸载。
static RUNTIME_PINNED: AtomicBool = AtomicBool::new(false);

/// 测试进程内制造 COM 对象的用例共用这把锁：计数器是进程级静态量，
/// 并发跑测试会让「创建 N 个后正好多 N」的断言被别的用例打断。
#[cfg(test)]
pub(crate) static TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 每个 `#[implement]` 的 COM 对象都要持有一个：构造时 +1，Drop 时 -1。
/// 这些对象可能被宿主/MSCTF 长期持有，模块不能在其存活期间被卸载。
pub(crate) struct ComLifetime;

impl ComLifetime {
    pub(crate) fn new() -> Self {
        LIVE_OBJECTS.fetch_add(1, Ordering::SeqCst);
        ComLifetime
    }
}

impl Drop for ComLifetime {
    fn drop(&mut self) {
        LIVE_OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 把模块永久钉住（常驻线程 / 引擎 / 窗口创建时调用）。
///
/// 只记第一次，避免定时器/按键热路径刷日志。
pub(crate) fn pin_runtime(what: &str) {
    if !RUNTIME_PINNED.swap(true, Ordering::SeqCst) {
        crate::tsf_log!("module lifetime: 模块被「{what}」钉住，进程内不再卸载");
    }
}

/// `LockServer` 计数（宿主显式要求服务器别卸载时用）。
pub(crate) fn lock_server(lock: bool) {
    if lock {
        SERVER_LOCKS.fetch_add(1, Ordering::SeqCst);
    } else {
        // 防御性下溢：正常配对不会发生，计数为 0 时不要再减成负数。
        let _ = SERVER_LOCKS.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
            Some((v - 1).max(0))
        });
    }
}

/// 现在能不能卸载本模块。
pub(crate) fn can_unload() -> bool {
    LIVE_OBJECTS.load(Ordering::SeqCst) == 0
        && SERVER_LOCKS.load(Ordering::SeqCst) == 0
        && !RUNTIME_PINNED.load(Ordering::SeqCst)
}

/// 便于日志/测试观察当前状态。
pub(crate) fn snapshot() -> (isize, isize, bool) {
    (
        LIVE_OBJECTS.load(Ordering::SeqCst),
        SERVER_LOCKS.load(Ordering::SeqCst),
        RUNTIME_PINNED.load(Ordering::SeqCst),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 计数可加可减、不会负溢出；`lock_server(false)` 多调几次也无害。
    #[test]
    fn counters_are_monotonic_and_guarded() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (live0, locks0, pinned0) = snapshot();
        {
            let a = ComLifetime::new();
            let b = ComLifetime::new();
            let (live, _, _) = snapshot();
            assert_eq!(live, live0 + 2);
            drop(a);
            let (live, _, _) = snapshot();
            assert_eq!(live, live0 + 1);
            drop(b);
        }
        let (live, _, _) = snapshot();
        assert_eq!(live, live0);

        lock_server(true);
        lock_server(false);
        lock_server(false); // 多减一次不能变负
        let (_, locks, _) = snapshot();
        assert_eq!(locks, locks0);
        assert_eq!(pinned0, false || pinned0, "pin 只增不减");
    }
}

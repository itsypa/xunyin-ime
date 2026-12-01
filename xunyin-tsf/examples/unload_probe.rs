//! 诊断探针：验证「进程内 TSF 服务器被 COM 卸载」的修复。
//!
//! 修复前：`DllCanUnloadNow` 无条件 S_OK → COM/宿主 `CoFreeUnusedLibraries` 把
//! 模块卸掉，而 MSCTF 仍握着 TIP 接口、DLL 里还跑着常驻线程 → 下一次调用即崩溃。
//! 修复后应当看到：
//!   * 有 TIP/类工厂活着时 `DllCanUnloadNow` = S_FALSE(1)；
//!   * 激活过的进程（引擎/线程/窗口已起来）即使释放完所有 COM 对象，仍然 S_FALSE；
//!   * `CoFreeUnusedLibraries` 之后模块仍在，进程存活。
//!
//! 用法：cargo run --example unload_probe

use std::time::Duration;
use windows::Win32::System::Com::{
    CoCreateInstance, CoFreeUnusedLibraries, CoInitializeEx, CoUninitialize,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::TextServices::{ITfTextInputProcessor, ITfThreadMgr, CLSID_TF_ThreadMgr};
use windows_core::GUID;

const CLSID_XUNYIN_TSF: GUID = GUID::from_u128(0x7c4e9a38_2b61_4d5f_a8c3_9e7b5f1d2a64);
const DLL_NAME: &str = "xunyin_tsf_x64.dll";

fn module_loaded() -> bool {
    let name: Vec<u16> = DLL_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { GetModuleHandleW(windows_core::PCWSTR(name.as_ptr())).is_ok() }
}

fn can_unload_now() -> Option<i32> {
    let name: Vec<u16> = DLL_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = GetModuleHandleW(windows_core::PCWSTR(name.as_ptr())).ok()?;
        let f = GetProcAddress(h, windows_core::s!("DllCanUnloadNow"))?;
        let f: extern "system" fn() -> windows_core::HRESULT = std::mem::transmute(f);
        Some(f().0)
    }
}

fn state(tag: &str) {
    println!(
        "[probe] {tag}: module={} can_unload={:?} (0=S_OK 可卸载 / 1=S_FALSE 不可)",
        module_loaded(),
        can_unload_now()
    );
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    state("开始");

    let tim: ITfThreadMgr = match unsafe {
        CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)
    } {
        Ok(t) => t,
        Err(e) => {
            println!("[probe] 创建 ITfThreadMgr 失败：{e:?}");
            return;
        }
    };
    let tid = match unsafe { tim.Activate() } {
        Ok(t) => t,
        Err(e) => {
            println!("[probe] ITfThreadMgr::Activate 失败：{e:?}");
            return;
        }
    };
    println!("[probe] 线程管理器已激活 tid={tid}");
    state("线程管理器激活后");

    let tip: ITfTextInputProcessor = match unsafe {
        CoCreateInstance(&CLSID_XUNYIN_TSF, None, CLSCTX_INPROC_SERVER)
    } {
        Ok(t) => t,
        Err(e) => {
            println!("[probe] 创建迅音 TIP 失败：{e:?}");
            return;
        }
    };
    state("TIP 对象创建后（必须 S_FALSE）");
    match unsafe { tip.Activate(&tim, tid) } {
        Ok(()) => println!("[probe] TIP Activate OK（引擎/线程/窗口应已起来）"),
        Err(e) => println!("[probe] TIP Activate 失败（不影响本测试）：{e:?}"),
    }
    state("TIP Activate 之后");
    std::thread::sleep(Duration::from_millis(1500));

    println!("[probe] Deactivate + 释放 TIP/线程管理器");
    let _ = unsafe { tip.Deactivate() };
    drop(tip);
    let _ = unsafe { tim.Deactivate() };
    drop(tim);
    state("全部释放后");

    println!("[probe] 调 CoFreeUnusedLibraries()（宿主的空闲清理）");
    unsafe { CoFreeUnusedLibraries() };
    std::thread::sleep(Duration::from_millis(300));
    state("CoFreeUnusedLibraries 之后");

    // 模块若被错误卸载，这里会在状态栏定时器的下一次 tick 踩空。
    for i in 0..8 {
        std::thread::sleep(Duration::from_millis(500));
        println!("[probe] 存活 {i}（module={}）", module_loaded());
    }
    unsafe { CoUninitialize() };
    println!("[probe] 结束，进程存活");
}

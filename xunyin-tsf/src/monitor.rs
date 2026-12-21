//! 多显示器与混合 DPI 的公共几何工具。
//!
//! 状态栏、符号面板、候选窗需要按「所在显示器」取工作区与 DPI。
//! 之前几处各自写死 `MonitorFromPoint(POINT { x: 0, y: 0 })`，在副屏上默认定位、
//! 跨屏拖动和分辨率变化后来回被夹回主屏。这里统一成基于坐标/光标的实现，
//! 纯几何的夹取逻辑单独抽出，方便单元测试。

use std::mem::size_of;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromPoint, LOGPIXELSY,
    MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows_core::PCWSTR;

fn fallback_work_area() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    }
}

/// 光标所在点（拿不到时返回 None；调用方自行回退到主屏/给定点）。
pub fn cursor_pos() -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

/// 给定坐标所在显示器（最近显示器）的工作区。
pub fn work_area_for_point(x: i32, y: i32) -> RECT {
    unsafe {
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            fallback_work_area()
        }
    }
}

/// 给定坐标所在显示器的 DPI（多显示器不同缩放下各自适配）。
pub fn dpi_for_point(x: i32, y: i32) -> i32 {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(mon, &mut mi.monitorInfo).as_bool() {
            return 96;
        }
        let dc = CreateDCW(
            PCWSTR(mi.szDevice.as_ptr()),
            PCWSTR(mi.szDevice.as_ptr()),
            None,
            None,
        );
        if dc.0.is_null() {
            return 96;
        }
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY).max(96);
        let _ = DeleteDC(dc);
        dpi
    }
}

/// 给定坐标所在显示器的缩放比例（96 DPI = 1.0）。
pub fn dpi_scale_for_point(x: i32, y: i32) -> f32 {
    dpi_for_point(x, y) as f32 / 96.0
}

/// 把窗口左上角夹进指定工作区，保证整个窗口留在该显示器内。
/// 窗口比工作区还大时贴左上角，不让右侧/底部跑出屏幕。
pub fn clamp_to_work_area(x: i32, y: i32, w: i32, h: i32, wa: RECT) -> (i32, i32) {
    let max_x = (wa.right - w).max(wa.left);
    let max_y = (wa.bottom - h).max(wa.top);
    (x.clamp(wa.left, max_x), y.clamp(wa.top, max_y))
}

/// 把窗口左上角夹进「离它最近的显示器」工作区。
/// 用于显示器被拔掉/分辨率变化后，把会话内记住的旧坐标拉回可见区域。
pub fn clamp_to_nearest_monitor(x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
    let cx = x.saturating_add(w / 2);
    let cy = y.saturating_add(h / 2);
    let wa = work_area_for_point(cx, cy);
    clamp_to_work_area(x, y, w, h, wa)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_window_inside_negative_origin_work_area() {
        let wa = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        // 右/下越界
        assert_eq!(clamp_to_work_area(500, 2000, 200, 100, wa), (-200, 940));
        // 左/上越界
        assert_eq!(clamp_to_work_area(-5000, -20, 200, 100, wa), (-1920, 0));
        // 已可见时原样返回
        assert_eq!(clamp_to_work_area(-600, 300, 200, 100, wa), (-600, 300));
    }

    #[test]
    fn oversized_window_pins_to_work_area_origin() {
        let wa = RECT {
            left: 100,
            top: 50,
            right: 300,
            bottom: 150,
        };
        assert_eq!(clamp_to_work_area(250, 120, 400, 300, wa), (100, 50));
    }
}

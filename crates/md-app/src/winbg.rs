//! 给窗口类设置一个浅色背景刷。
//!
//! Windows 在"拖动窗口边缘、系统接管缩放"的那段时间里，会跳过应用的正常绘制循环；
//! 窗口新暴露出来的那片客户区，先由**窗口类的背景刷**擦一遍再交给应用。
//!
//! winit 建窗时没有给窗口类设 `hbrBackground`，于是那片区域在应用重新画之前是**未定义**的，
//! 在 DWM 合成下表现为一块纯黑——这就是"拖拽黑影"。
//!
//! 这里把类背景刷改成界面的浅灰（`COLORREF` 是 0x00BBGGRR），
//! 于是无论我们这一帧有没有画到那里，屏幕上看到的都是浅灰而不是黑。

#![cfg(windows)]

use std::ffi::c_void;

const GCLP_HBRBACKGROUND: i32 = -10;

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    fn SetClassLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
    fn InvalidateRect(hwnd: *mut c_void, rect: *const c_void, erase: i32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> *mut c_void;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 把指定标题窗口的类背景刷设成 `rgb`。返回是否成功。
///
/// 失败（窗口还没建好、找不到）不报错，只返回 `false`——这属于锦上添花的修饰。
pub fn set_light_background(title: &str, rgb: (u8, u8, u8)) -> bool {
    let (r, g, b) = rgb;
    // COLORREF: 0x00BBGGRR
    let color = ((b as u32) << 16) | ((g as u32) << 8) | r as u32;
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), wide(title).as_ptr());
        if hwnd.is_null() {
            return false;
        }
        let brush = CreateSolidBrush(color);
        if brush.is_null() {
            return false;
        }
        SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush as isize);
        // 让当前这块客户区立刻按新背景刷重擦一次
        InvalidateRect(hwnd, std::ptr::null(), 1);
        true
    }
}

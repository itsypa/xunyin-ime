//! 字形可用性：判断候选文本能不能用候选窗字体画出来。
//!
//! GDI 的坑：字体里没有某个字的字形时，`TextOutW` **不报错、也不画 .notdef
//! 方框**，而是什么都不画 —— 候选框里就出现一个空白选项，点下去却上屏一个
//! 看不见的字。真实案例：𠲍（U+20C8D，CJK 扩展 B），这台机器上没有任何字体
//! 有这个字形，用户看到的是一条空白候选。
//!
//! 这种候选对用户没有意义（看不见、也不知道是什么），所以组候选列表时直接
//! 过滤掉，不列出来。判断办法：把字单独画到一张小白位上数墨点。
//! 结果按 (字体, 字符) 缓存，每个字只会真正画一次。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// 候选窗字体为空时的兜底（与 `candidate_window::create_font` 一致）。
pub const DEFAULT_FAMILY: &str = "Microsoft YaHei UI";

/// `text` 里每个字符都能用 `family` 画出来吗？空白字符不算（它们本来就不出墨）。
pub fn readable(family: &str, text: &str) -> bool {
    let family = if family.trim().is_empty() {
        DEFAULT_FAMILY
    } else {
        family.trim()
    };
    text.chars()
        .all(|ch| ch.is_whitespace() || glyph_renders(family, ch))
}

fn glyph_renders(family: &str, ch: char) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<(String, char), bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (family.to_string(), ch);
    if let Ok(g) = cache.lock() {
        if let Some(&v) = g.get(&key) {
            return v;
        }
    }
    let ok = ink_of(family, ch) > 0;
    if let Ok(mut g) = cache.lock() {
        g.insert(key, ok);
    }
    ok
}

/// 把单个字符画到 32×32 白底位图上，返回非白像素个数（0 = 画不出来）。
fn ink_of(family: &str, ch: char) -> u32 {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::*;

    const SIZE_PX: i32 = 32;
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return 1; // 探测不了就当能画，别误伤正常候选
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, SIZE_PX, SIZE_PX);
        let old_bmp = SelectObject(mem, bmp as *mut c_void);
        let white = CreateSolidBrush(0x00FF_FFFF);
        let rc = RECT {
            left: 0,
            top: 0,
            right: SIZE_PX,
            bottom: SIZE_PX,
        };
        FillRect(mem, &rc, white);
        DeleteObject(white as *mut c_void);
        let mut face: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
        let font = CreateFontW(
            -24,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_mut_ptr(),
        );
        let old_font = SelectObject(mem, font as *mut c_void);
        SetTextColor(mem, 0);
        SetBkMode(mem, TRANSPARENT as i32);
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf);
        TextOutW(mem, 4, 4, units.as_ptr(), units.len() as i32);
        // GetDIBits 要求位图没被选进 DC；字体也要先选回去，DeleteObject 才删得掉
        SelectObject(mem, old_font);
        SelectObject(mem, old_bmp);
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = SIZE_PX;
        bi.bmiHeader.biHeight = -SIZE_PX; // 负数 = 自上而下
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = 0; // BI_RGB
        let mut pixels = vec![0u8; (SIZE_PX * SIZE_PX * 4) as usize];
        let got = GetDIBits(
            mem,
            bmp,
            0,
            SIZE_PX as u32,
            pixels.as_mut_ptr() as *mut c_void,
            &mut bi,
            DIB_RGB_COLORS,
        );
        let mut ink = 0u32;
        if got > 0 {
            for px in pixels.chunks_exact(4) {
                if px[0] < 200 || px[1] < 200 || px[2] < 200 {
                    ink += 1;
                }
            }
        } else {
            ink = 1; // 读不出像素就按“能画”处理
        }
        DeleteObject(font as *mut c_void);
        DeleteObject(bmp as *mut c_void);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        ink
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 这台机器上的字体没有 U+20C8D 的字形：必须判成「画不出来」。
    #[test]
    fn missing_glyph_is_unreadable() {
        if !readable("Microsoft YaHei UI", "你") {
            return; // 没有中文字体的环境跳过
        }
        assert!(!readable("Microsoft YaHei UI", "\u{20C8D}"));
    }

    /// 常用字、emoji 都要判成可显示（emoji 走系统字体回退，不能误杀）。
    #[test]
    fn common_text_is_readable() {
        if !readable("Microsoft YaHei UI", "你") {
            return;
        }
        assert!(readable("Microsoft YaHei UI", "你好，世界"));
        assert!(readable("Microsoft YaHei UI", "\u{1F600}"));
        assert!(readable("Microsoft YaHei UI", ""));
    }
}

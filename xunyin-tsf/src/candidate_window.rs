#![allow(unused_must_use)]

//! 自绘候选窗（搜狗风格）。
//!
//! TSF 的 `ITfUIElementMgr::BeginUIElement` 只告知 TIP「由谁显示 UI」，
//! Windows 不会为第三方 TIP 渲染默认候选窗（搜狗/QQ 均为自绘）。
//! 本模块提供原生 HWND 候选窗：锚定组合光标、GDI 双缓冲绘制、点击选词、
//! DPI 适配。窗口创建于 TSF 线程，由该线程的消息循环驱动。

use crate::edit_session::{EditAction, EditSession};
use crate::engine;
use crate::text_service::SharedState;
use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::TextServices::{
    ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext, ITfEditSession,
    ITfEditSession_Impl, TF_ES_READ, TF_ES_READWRITE, TF_ES_SYNC,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{implement, w, Ref, Result, PCWSTR};

const WND_CLASS: &str = "Xunyin.CandidateWindow";
// 以下四项是**默认值**，实际取 config.json 的 appearance.cand_*（改配置不用重编 DLL，
// 存盘后写一次重载请求即可生效）。数值都是逻辑像素，按显示器 DPI 缩放。
const PAD_X_DEFAULT: i32 = 10;
const PAD_Y_DEFAULT: i32 = 3;
const MIN_WIDTH_DEFAULT: i32 = 110;
const CELL_GAP_DEFAULT: i32 = 18;
/// 组合期间光标追踪定时器（毫秒）。
const CARET_TIMER_ID: usize = 1;
const CARET_TIMER_MS: u32 = 80;
/// 联想窗的自动收起定时器：上屏后没有组合串，光标跟随定时器会立刻隐藏它；
/// 给联想候选一个独立的三秒停留时间，既能选中，也不会一直挂在屏幕上。
const ASSOC_TIMER_ID: usize = 2;
const ASSOC_TIMER_MS: u32 = 3000;

/// 候选窗共享配置缓存（TSF 高频路径，最多 1 秒重读一次）。
static CFG: OnceLock<xunyin_rime::config::CachedConfig> = OnceLock::new();

fn cfg() -> xunyin_rime::config::XunyinConfig {
    CFG.get_or_init(xunyin_rime::config::CachedConfig::new).get()
}

/// "#RRGGBB" → Windows COLORREF（0x00BBGGRR）。
fn parse_color(hex: &str, default: u32) -> u32 {
    let s = hex.trim_start_matches('#');
    if s.len() == 6 {
        if let Ok(rgb) = u32::from_str_radix(s, 16) {
            return ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF);
        }
    }
    default
}

/// 每进程一个候选窗（单 TSF 输入线程驱动）。
static WIN: OnceLock<Mutex<Option<CandidateWindow>>> = OnceLock::new();

fn win() -> &'static Mutex<Option<CandidateWindow>> {
    WIN.get_or_init(|| Mutex::new(None))
}

/// 每进程注册一次窗口类。
fn ensure_window_class() -> bool {
    static ATOM: OnceLock<u16> = OnceLock::new();
    if ATOM.get().is_some() {
        return true;
    }
    unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let class_name: Vec<u16> = WND_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES(CS_HREDRAW.0 | CS_VREDRAW.0),
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: HINSTANCE(hmod.0),
            hIcon: HICON(std::ptr::null_mut()),
            hCursor: HCURSOR(std::ptr::null_mut()),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszMenuName: PCWSTR(std::ptr::null()),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIconSm: HICON(std::ptr::null_mut()),
        };
        let atom = RegisterClassExW(&wc);
        let _ = ATOM.set(atom);
        atom != 0
    }
}

/// 组合终止通知接收器（点击选字提交时由编辑会话使用）。
#[implement(ITfCompositionSink)]
struct CompSink {
    shared: Arc<Mutex<SharedState>>,
    _life: crate::lifetime::ComLifetime,
}

impl ITfCompositionSink_Impl for CompSink_Impl {
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        _pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        if let Ok(mut st) = self.shared.lock() {
            st.composition = None;
        }
        Ok(())
    }
}

/// 只读编辑会话：组合期间定时重算光标锚点（候选窗跟随鼠标/方向键移动）。
#[implement(ITfEditSession)]
struct CaretProbe {
    shared: Arc<Mutex<SharedState>>,
    context: ITfContext,
    _life: crate::lifetime::ComLifetime,
}

impl ITfEditSession_Impl for CaretProbe_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let mut st = match self.shared.lock() {
            Ok(s) => s,
            Err(_) => return Ok(()),
        };
        if let Some(comp) = st.composition.clone() {
            if let Ok(range) = unsafe { comp.GetRange() } {
                if let Some((o, r)) = crate::edit_session::caret_origin_of(
                    &self.context,
                    ec,
                    &range,
                    Some((st.caret, st.preedit_len)),
                ) {
                    st.caret_origin = Some(o);
                    st.comp_rect = Some(r);
                    st.origin_caret = st.caret;
                }
            }
        }
        Ok(())
    }
}

/// 尽力用一次同步只读编辑会话刷新光标锚点（Chromium 可能授予读锁）。
/// 返回刷新后的 (锚点, 是否新鲜)；拿不到锁时返回原值。
pub fn probe_anchor_now(
    shared: &Arc<Mutex<SharedState>>,
) -> (Option<(i32, i32)>, bool) {
    let (ctx, tid) = {
        let st = match shared.lock() {
            Ok(s) => s,
            Err(_) => return (None, false),
        };
        (st.last_context.clone(), st.tid)
    };
    let Some(ctx) = ctx else {
        return (None, false);
    };
    if tid == 0 {
        return (None, false);
    }
    let probe = windows_core::ComObject::new(CaretProbe {
        shared: shared.clone(),
        context: ctx.clone(),
        _life: crate::lifetime::ComLifetime::new(),
    });
    let sess: ITfEditSession = match probe.cast() {
        Ok(s) => s,
        Err(_) => return (None, false),
    };
    let _ = unsafe { ctx.RequestEditSession(tid, &sess, TF_ES_SYNC | TF_ES_READ) };
    match shared.lock() {
        Ok(st) => {
            let fresh = st.caret_origin.is_some() && st.origin_caret == st.pending_caret;
            (if fresh { st.caret_origin } else { None }, fresh)
        }
        Err(_) => (None, false),
    }
}

/// 更新组合串（部分选词后用：只留下还没选的那部分拼音）。
///
/// 与 [`schedule_commit`] 的区别：不结束组合、不隐藏候选窗 —— 用户还要继续
/// 选后面的词。
fn schedule_compose(shared: &Arc<Mutex<SharedState>>, preedit: String, caret: usize) {
    let (ctx, tid) = {
        let st = match shared.lock() {
            Ok(s) => s,
            Err(_) => return,
        };
        (st.last_context.clone(), st.tid)
    };
    let Some(ctx) = ctx else { return };
    if tid == 0 {
        return;
    }
    let sink: ITfCompositionSink = match windows_core::ComObject::new(CompSink {
        shared: shared.clone(),
        _life: crate::lifetime::ComLifetime::new(),
    })
    .cast()
    {
        Ok(s) => s,
        Err(_) => return,
    };
    let session = windows_core::ComObject::new(EditSession::new(
        shared.clone(),
        ctx.clone(),
        sink,
        EditAction::Update(preedit, caret),
    ));
    let sess: ITfEditSession = match session.cast() {
        Ok(s) => s,
        Err(_) => return,
    };
    let _ = unsafe { ctx.RequestEditSession(tid, &sess, TF_ES_SYNC | TF_ES_READWRITE) };
}

/// 提交/清除组合（点击选字后调用，运行于 TSF 线程）。
fn schedule_commit(shared: &Arc<Mutex<SharedState>>, commit: String) {
    let (ctx, tid) = {
        let st = match shared.lock() {
            Ok(s) => s,
            Err(_) => return,
        };
        (st.last_context.clone(), st.tid)
    };
    let Some(ctx) = ctx else { return };
    if tid == 0 {
        return;
    }
    let sink: ITfCompositionSink = match windows_core::ComObject::new(CompSink {
        shared: shared.clone(),
        _life: crate::lifetime::ComLifetime::new(),
    })
    .cast()
    {
        Ok(s) => s,
        Err(_) => return,
    };
    let action = if commit.is_empty() {
        EditAction::Clear
    } else {
        EditAction::Commit(commit)
    };
    let session = windows_core::ComObject::new(EditSession::new(
        shared.clone(),
        ctx.clone(),
        sink,
        action,
    ));
    let sess: ITfEditSession = match session.cast() {
        Ok(s) => s,
        Err(_) => return,
    };
    let _ = unsafe { ctx.RequestEditSession(tid, &sess, TF_ES_SYNC | TF_ES_READWRITE) };
    hide_candidates();
}

/// 显示/刷新候选窗（TSF 线程调用）。
pub fn show_candidates(
    shared: Arc<Mutex<SharedState>>,
    items: Vec<String>,
    comments: Vec<String>,
    selected: usize,
    page: usize,
    page_size: usize,
    origin: Option<(i32, i32)>,
    pinned: bool,
    reposition: bool,
) {
    let mut g = match win().lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if g.is_none() {
        let w = CandidateWindow::new(shared.clone());
        *g = Some(w);
    }
    let w = match g.as_mut() {
        Some(w) => w,
        None => return,
    };
    if !w.hwnd.0.is_null() {
        unsafe {
            set_window_data(w.hwnd, &*w as *const CandidateWindow as usize);
        }
    }
    *w.shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(shared);
    w.update(items, comments, selected, page, page_size, origin, pinned, reposition);
}

/// 隐藏候选窗。
pub fn hide_candidates() {
    if let Ok(g) = win().lock() {
        if let Some(w) = g.as_ref() {
            w.hide();
        }
    }
}

/// 自绘候选窗。
pub struct CandidateWindow {
    shared: Mutex<Option<Arc<Mutex<SharedState>>>>,
    hwnd: HWND,
    font: HFONT,
    row_h: i32,
    /// 内边距/最小宽度/项间距（每次 update 从配置刷新，所以改配置即时生效）
    pad_x: i32,
    pad_y: i32,
    min_w: i32,
    gap: i32,
    items: RefCell<Vec<String>>,
    comments: RefCell<Vec<String>>,
    selected: Cell<usize>,
    page: Cell<usize>,
    page_size: Cell<usize>,
    origin: Cell<(i32, i32)>,
    shown: Cell<bool>,
    /// 是否已定位过（首次定位允许 origin=(0,0)，后续忽略无效锚点防跳屏）。
    positioned: Cell<bool>,
    /// 当前在光标上方还是下方（滞回，避免候选数量变化时上下反复翻转）。
    above: Cell<bool>,
    font_pt: Cell<u32>,
    /// 当前字体所用的显示器 DPI（跟随候选窗所在屏，多屏不同缩放各自适配）。
    dpi: Cell<i32>,
    /// 当前字体族（换字体时也要重建 HFONT；以前只比字号/DPI，换字体不生效）。
    font_family: std::cell::RefCell<String>,
    /// 上屏后展示的“联想候选”：没有组合串，但不能被光标跟随定时器立刻隐藏。
    pinned: Cell<bool>,
    /// 每个候选在窗口内的命中矩形（横排/竖排都按实际绘制位置记录）。
    hit_rects: RefCell<Vec<(i32, i32, i32, i32)>>,
}

// 候选窗只由 TSF 线程创建与访问（静态互斥锁串行化），
// 因此可以安全地在进程内共享指针。
unsafe impl Send for CandidateWindow {}
unsafe impl Sync for CandidateWindow {}

impl CandidateWindow {
    fn new(shared: Arc<Mutex<SharedState>>) -> Self {
        // 候选窗是进程内常驻窗口（隐藏但不销毁），窗口过程在本 DLL 里：钉住模块。
        crate::lifetime::pin_runtime("候选窗");
        let hwnd = if ensure_window_class() {
            create_hwnd()
        } else {
            HWND(std::ptr::null_mut())
        };
        let font_pt = cfg().appearance.font_size.max(8);
        // 初始 DPI 取鼠标所在屏（候选窗随后跟随光标，update/on_timer 会按落点重算）
        let dpi = unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                dpi_for_point(pt.x, pt.y)
            } else {
                96
            }
        };
        let family = cfg().appearance.font_family;
        let (font, row_h) = create_font(font_pt, dpi, &family);
        Self {
            shared: Mutex::new(Some(shared)),
            hwnd,
            font,
            row_h,
            pad_x: PAD_X_DEFAULT * dpi / 96,
            pad_y: PAD_Y_DEFAULT * dpi / 96,
            min_w: MIN_WIDTH_DEFAULT * dpi / 96,
            gap: CELL_GAP_DEFAULT * dpi / 96,
            items: RefCell::new(Vec::new()),
            comments: RefCell::new(Vec::new()),
            selected: Cell::new(0),
            page: Cell::new(0),
            page_size: Cell::new(5),
            origin: Cell::new((0, 0)),
            shown: Cell::new(false),
            positioned: Cell::new(false),
            above: Cell::new(false),
            font_pt: Cell::new(font_pt),
            dpi: Cell::new(dpi),
            font_family: RefCell::new(family),
            pinned: Cell::new(false),
            hit_rects: RefCell::new(Vec::new()),
        }
    }

    /// 按候选窗落点所在显示器重建字体/行高（字号或显示器 DPI 变化时）。
    /// 内边距/间距也在这里刷新：它们只依赖 DPI，不必等字号变化。
    fn ensure_font_for(&mut self, origin: (i32, i32)) {
        let cfg_now = cfg();
        let a = &cfg_now.appearance;
        let dpi = dpi_for_point(origin.0, origin.1);
        let sc = |v: u32| (v.max(1) as i32 * dpi / 96).max(1);
        self.pad_x = sc(a.cand_pad_x);
        self.pad_y = sc(a.cand_pad_y);
        self.min_w = sc(a.cand_min_width);
        self.gap = sc(a.cand_gap);

        let font_pt = a.font_size.max(8);
        let family_changed = *self.font_family.borrow() != a.font_family;
        if font_pt == self.font_pt.get() && dpi == self.dpi.get() && !family_changed {
            return;
        }
        if !self.font.0.is_null() {
            unsafe {
                DeleteObject(HGDIOBJ(self.font.0));
            }
        }
        let (font, row_h) = create_font(font_pt, dpi, &a.font_family);
        self.font = font;
        self.row_h = row_h;
        *self.font_family.borrow_mut() = a.font_family.clone();
        self.font_pt.set(font_pt);
        self.dpi.set(dpi);
    }

    fn update(
        &mut self,
        items: Vec<String>,
        comments: Vec<String>,
        selected: usize,
        page: usize,
        page_size: usize,
        origin: Option<(i32, i32)>,
        pinned: bool,
        reposition: bool,
    ) {
        if self.hwnd.0.is_null() {
            return;
        }
        let was_shown = self.shown.get();
        *self.items.borrow_mut() = items;
        *self.comments.borrow_mut() = comments;
        self.selected.set(selected);
        self.page.set(page);
        if page_size > 0 {
            self.page_size.set(page_size);
        }
        if let Some(o) = origin {
            self.origin.set(o);
        }
        // 字号或所在显示器 DPI 变化时重建字体与行高
        self.ensure_font_for(self.origin.get());
        // 字体里没有字形的字符先换成「□」：GDI 遇到这种字是直接不画，候选框里
        // 就成了一个空选项，点下去却上屏一个看不见的字。宽度/绘制都按换过的
        // 文本算，点选下标不受影响（上屏文本仍由服务按 Rime 下标给）。
        {
            let family = self.font_family.borrow().clone();
            let current: Vec<String> = self.items.borrow().clone();
            let fixed: Vec<String> = current
                .iter()
                .map(|t| display_text(&family, t))
                .collect();
            if fixed != current {
                *self.items.borrow_mut() = fixed;
            }
        }
        self.pinned.set(pinned);
        // 组合期间内容更新不抢位置：编辑会话的锚点会滞后，真正的逐字母
        // 跟随交给 80ms 的光标跟随定时器。只有首次显示/上屏后的联想窗/
        // 非组合状态才立即定位。
        if pinned || reposition || !was_shown {
            self.position_and_show();
        } else {
            // 内容（候选数量/最长词）变了就立刻按新尺寸重排，位置仍留给定时器。
            self.resize_keep_position();
            unsafe {
                // 保证跟随定时器在跑（例如从联想窗回到新组合时）
                SetTimer(Some(self.hwnd), CARET_TIMER_ID, CARET_TIMER_MS, None);
            }
        }
        unsafe {
            if pinned {
                SetTimer(Some(self.hwnd), ASSOC_TIMER_ID, ASSOC_TIMER_MS, None);
            } else {
                KillTimer(Some(self.hwnd), ASSOC_TIMER_ID);
            }
            InvalidateRect(Some(self.hwnd), None, true);
        }
        if pinned {
            crate::tsf_log!(
                "candidate_window: pinned assoc window ({} 项, {} ms)",
                self.items.borrow().len(),
                ASSOC_TIMER_MS
            );
        }
    }

    fn hide(&self) {
        self.pinned.set(false);
        if self.hwnd.0.is_null() {
            return;
        }
        if self.shown.replace(false) {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        unsafe {
            KillTimer(Some(self.hwnd), CARET_TIMER_ID);
            KillTimer(Some(self.hwnd), ASSOC_TIMER_ID);
        }
    }

    /// 组合期间定时重算光标位置并跟随（鼠标点击/方向键/滚动）。
    fn on_timer(&mut self) {
        if !self.shown.get() {
            unsafe {
                KillTimer(Some(self.hwnd), CARET_TIMER_ID);
            }
            return;
        }
        // 联想窗没有组合串，光标跟随无意义；交给 ASSOC_TIMER 收起。
        if self.pinned.get() {
            unsafe {
                KillTimer(Some(self.hwnd), CARET_TIMER_ID);
            }
            return;
        }
        let shared = match self.shared.lock() {
            Ok(g) => match g.clone() {
                Some(s) => s,
                None => return,
            },
            Err(_) => return,
        };
        let (ctx, tid) = {
            let st = match shared.lock() {
                Ok(s) => s,
                Err(_) => return,
            };
            (st.last_context.clone(), st.tid)
        };
        let Some(ctx) = ctx else { return };
        if tid == 0 {
            return;
        }
        let probe = windows_core::ComObject::new(CaretProbe {
            shared: shared.clone(),
            context: ctx.clone(),
            _life: crate::lifetime::ComLifetime::new(),
        });
        let sess: ITfEditSession = match probe.cast() {
            Ok(s) => s,
            Err(_) => return,
        };
        let _ = unsafe { ctx.RequestEditSession(tid, &sess, TF_ES_SYNC | TF_ES_READ) };
        let (origin, composing, fresh) = {
            let st = match shared.lock() {
                Ok(s) => s,
                Err(_) => return,
            };
            (
                st.caret_origin,
                st.composition.is_some(),
                st.origin_caret == st.pending_caret,
            )
        };
        // 按键刚更新过后 600ms 内，位置以编辑会话写入的锚点为准；
        // 上面已经在 probe 之前挡掉了，这里只处理组合结束/联想窗。
        if !composing {
            // 联想窗：没有组合串是正常的，交给独立的三秒定时器收起，
            // 不能被 80ms 的光标跟随定时器立刻隐藏（那就是用户看到的“闪一下”）。
            if self.pinned.get() {
                unsafe {
                    KillTimer(Some(self.hwnd), CARET_TIMER_ID);
                }
                return;
            }
            // 组合已被应用结束（如鼠标点击提交/取消）：隐藏候选窗
            self.hide();
            return;
        }
        // 锚点必须与 Rime 当前光标一致才移动，避免用异步会话的旧锚点来回跳
        if fresh {
            if let Some(o) = origin {
            if o != self.origin.get() {
                self.origin.set(o);
                self.positioned.set(true);
                // 跟随到别的显示器时按该屏 DPI 重排
                self.ensure_font_for(o);
                self.position_and_show();
            }
            }
        }
    }

    /// 只按当前候选重算宽高，保持窗口左上角不动。组合期间位置由跟随定时器
    /// 推进，但内容宽度必须立刻更新，否则第一帧还是上一屏的宽度，80ms 后才变宽。
    fn resize_keep_position(&self) {
        let (w, h) = self.measure();
        if w <= 0 || h <= 0 {
            return;
        }
        let mut cur = RECT::default();
        unsafe {
            if GetWindowRect(self.hwnd, &mut cur).is_err() {
                return;
            }
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                cur.left,
                cur.top,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let radius = cfg().appearance.corner_radius.clamp(0, 24) as i32;
            if radius > 0 {
                let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius * 2, radius * 2);
                if !rgn.0.is_null() {
                    SetWindowRgn(self.hwnd, Some(rgn), true);
                }
            } else {
                SetWindowRgn(self.hwnd, None, true);
            }
            let alpha = (cfg().appearance.opacity.clamp(0, 100) as u32) * 255 / 100;
            SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha as u8, LWA_ALPHA);
        }
        crate::tsf_log!("candidate_resize: size=({w},{h}) keep=({},{})", cur.left, cur.top);
    }

    /// 计算窗口尺寸并定位显示（锚定组合光标下方，越界自动翻转/收拢）。
    fn position_and_show(&self) {
        let (w, h) = self.measure();
        let (ox, oy) = self.origin.get();
        // 锚点未知（0,0）且已定位过 → 保持原位，避免候选窗跳到屏幕左上角
        if ox == 0 && oy == 0 && self.positioned.get() {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE,
                );
            }
            self.shown.set(true);
            return;
        }
        let mut x = ox;
        let mut y = 0;
        unsafe {
            let mon = MonitorFromPoint(
                POINT { x: ox, y: oy },
                MONITOR_DEFAULTTONEAREST,
            );
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                rcMonitor: RECT::default(),
                rcWork: RECT::default(),
                dwFlags: 0,
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                // 固定位置模式：贴在工作区右下角（状态栏上方），不跟光标走
                if cfg().appearance.follow_mode == "fixed" {
                    let fx = mi.rcWork.right - w - 8;
                    let fy = mi.rcWork.bottom - h - 8;
                    let alpha = (cfg().appearance.opacity.clamp(0, 100) as u32) * 255 / 100;
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOPMOST),
                        fx,
                        fy,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    crate::tsf_log!("candidate_place: 固定位置 -> ({fx},{fy}) size=({w},{h})");
                    SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha as u8, LWA_ALPHA);
                    SetTimer(Some(self.hwnd), CARET_TIMER_ID, CARET_TIMER_MS, None);
                    self.positioned.set(true);
                    self.shown.set(true);
                    return;
                }
                if x + w > mi.rcWork.right {
                    x = mi.rcWork.right - w;
                }
                if x < mi.rcWork.left {
                    x = mi.rcWork.left;
                }
                // 上下方位选择带滞回：优先保持当前一侧，只有当前侧放不下
                // 且另一侧放得下时才翻转，避免候选数量变化导致来回跳。
                let fits_below = oy + 2 + h <= mi.rcWork.bottom;
                let fits_above = oy - h - 2 >= mi.rcWork.top;
                let want_above = if self.above.get() {
                    if fits_above {
                        true
                    } else {
                        !fits_below
                    }
                } else if fits_below {
                    false
                } else {
                    true
                };
                y = if want_above { oy - h - 2 } else { oy + 2 };
                self.above.set(want_above);
                if y < mi.rcWork.top {
                    y = mi.rcWork.top;
                }
            }
            let alpha = (cfg().appearance.opacity.clamp(0, 100) as u32) * 255 / 100;
            // 每次都调用（含 SWP_SHOWWINDOW），保证窗口一定显示、透明度一定生效；
            // 不做“去重”优化，避免隐藏后重现或首次显示时漏调用导致候选框不可见。
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            // 圆角：用窗口区域裁剪（layered 窗口角落真正透明）
            let radius = cfg().appearance.corner_radius.clamp(0, 24) as i32;
            if radius > 0 {
                let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius * 2, radius * 2);
                if !rgn.0.is_null() {
                    SetWindowRgn(self.hwnd, Some(rgn), true);
                }
            } else {
                SetWindowRgn(self.hwnd, None, true);
            }
            crate::tsf_log!(
                "candidate_place: origin=({ox},{oy}) -> pos=({x},{y}) size=({w},{h}) above={}",
                self.above.get()
            );
            SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha as u8, LWA_ALPHA);
            SetTimer(Some(self.hwnd), CARET_TIMER_ID, CARET_TIMER_MS, None);
        }
        self.positioned.set(true);
        self.shown.set(true);
    }

    fn measure(&self) -> (i32, i32) {
        let items = self.items.borrow();
        let comments = self.comments.borrow();
        let c = cfg().appearance;
        let horizontal = c.layout == "horizontal";
        let show_comment = c.show_comment;
        let mut max_w = self.min_w;
        let mut total_w = self.pad_x * 2;
        let count = items.len().max(1);
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            if !dc.0.is_null() {
                SelectObject(dc, HGDIOBJ(self.font.0));
                for (i, item) in items.iter().enumerate() {
                    let label = format!("{}.{}", i + 1, item);
                    let comment = if show_comment {
                        comments.get(i).cloned().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let mut sz = SIZE::default();
                    let label16: Vec<u16> =
                        label.encode_utf16().chain(std::iter::once(0)).collect();
                    GetTextExtentPoint32W(dc, &label16, &mut sz);
                    let mut total = self.pad_x * 2 + sz.cx + 24;
                    if !comment.is_empty() {
                        let comment16: Vec<u16> =
                            comment.encode_utf16().chain(std::iter::once(0)).collect();
                        GetTextExtentPoint32W(dc, &comment16, &mut sz);
                        total += sz.cx;
                    }
                    if total > max_w {
                        max_w = total;
                    }
                    // 横排：整条宽度 = 各项内容宽度 + 项间距
                    total_w += total - self.pad_x * 2 + self.gap;
                }
                ReleaseDC(Some(self.hwnd), dc);
            }
        }
        if horizontal {
            total_w -= self.gap; // 最后一个项后面不留间距
            return (total_w.max(self.min_w), self.pad_y + self.row_h + self.pad_y);
        }
        let h = self.pad_y + (count as i32) * self.row_h + self.pad_y;
        (max_w, h)
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        if hdc.0.is_null() {
            return;
        }
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(self.hwnd, &mut rc);
            let mem = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, rc.right - rc.left, rc.bottom - rc.top);
            SelectObject(mem, HGDIOBJ(bmp.0));
            SelectObject(mem, HGDIOBJ(self.font.0));

            let c = cfg().appearance;
            let radius = c.corner_radius.clamp(0, 24) as i32;
            if radius > 0 {
                let rgn = CreateRoundRectRgn(0, 0, rc.right + 1, rc.bottom + 1, radius * 2, radius * 2);
                if !rgn.0.is_null() {
                    let bg = CreateSolidBrush(COLORREF(parse_color(&c.bg, 0x00FFFFFF)));
                    FillRgn(mem, rgn, bg);
                    DeleteObject(HGDIOBJ(bg.0));
                    let border = CreateSolidBrush(COLORREF(parse_color(&c.border, 0x00C8C8C8)));
                    FrameRgn(mem, rgn, border, 1, 1);
                    DeleteObject(HGDIOBJ(border.0));
                    DeleteObject(HGDIOBJ(rgn.0));
                }
            } else {
                let bg = CreateSolidBrush(COLORREF(parse_color(&c.bg, 0x00FFFFFF)));
                FillRect(mem, &rc, bg);
                DeleteObject(HGDIOBJ(bg.0));
                let border = CreateSolidBrush(COLORREF(parse_color(&c.border, 0x00C8C8C8)));
                FrameRect(mem, &rc, border);
                DeleteObject(HGDIOBJ(border.0));
            }

            let items = self.items.borrow();
            let comments = self.comments.borrow();
            let count = items.len();
            let selected = self.selected.get();
            // 布局：竖排每项占一整行；横排按内容宽度排成一行（x 依次累加，cell_w = 内容宽）
            let mut layout: Vec<(i32, i32, i32)> = Vec::with_capacity(count); // (x, y, cell_w)
            if c.layout == "horizontal" {
                let mut x = self.pad_x;
                for i in 0..count {
                    let label = if c.show_index {
                        format!("{}.", i + 1)
                    } else {
                        String::new()
                    };
                    let lw = text_width(mem, &wide(&label));
                    let iw = text_width(mem, &wide(&items[i]));
                    let cw = if c.show_comment {
                        text_width(mem, &wide(comments.get(i).map(|s| s.as_str()).unwrap_or("")))
                    } else {
                        0
                    };
                    let cell_w = lw + 6 + iw + if cw > 0 { 10 + cw } else { 0 };
                    layout.push((x, self.pad_y, cell_w));
                    x += cell_w + self.gap;
                }
            } else {
                for i in 0..count {
                    layout.push((
                        self.pad_x,
                        self.pad_y + (i as i32) * self.row_h,
                        rc.right - 2 * self.pad_x,
                    ));
                }
            }
            let mut hits: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(count);
            for (i, &(x, y, cell_w)) in layout.iter().enumerate() {
                let is_sel = i == selected;
                let cell_rect = if c.layout == "horizontal" {
                    // 横排：高亮/命中只包住这一项
                    RECT {
                        left: (x - 6).max(1),
                        top: y,
                        right: (x + cell_w + 6).min(rc.right - 1),
                        bottom: y + self.row_h,
                    }
                } else {
                    RECT {
                        left: 1,
                        top: y,
                        right: rc.right - 1,
                        bottom: y + self.row_h,
                    }
                };
                hits.push((
                    cell_rect.left,
                    cell_rect.top,
                    cell_rect.right,
                    cell_rect.bottom,
                ));
                if is_sel {
                    let hl = CreateSolidBrush(COLORREF(parse_color(&c.selected_bg, 0x002A6FDB)));
                    FillRect(mem, &cell_rect, hl);
                    DeleteObject(HGDIOBJ(hl.0));
                }
                SetBkMode(mem, TRANSPARENT);
                let label = if c.show_index {
                    format!("{}.", i + 1)
                } else {
                    String::new()
                };
                let label16 = wide(&label);
                let item = &items[i];
                let item16 = wide(item);
                let comment = if c.show_comment {
                    comments.get(i).cloned().unwrap_or_default()
                } else {
                    String::new()
                };
                let comment16 = wide(&comment);
                let text_y = y + (self.row_h - self.font_height(mem)) / 2;
                SetTextColor(
                    mem,
                    COLORREF(if is_sel {
                        parse_color(&c.selected_text, 0x00FFFFFF)
                    } else {
                        parse_color(&c.comment, 0x00888888)
                    }),
                );
                TextOutW(mem, x, text_y, &label16);
                let label_w = text_width(mem, &label16);
                SetTextColor(
                    mem,
                    COLORREF(if is_sel {
                        parse_color(&c.selected_text, 0x00FFFFFF)
                    } else {
                        parse_color(&c.text, 0x00222222)
                    }),
                );
                TextOutW(mem, x + label_w + 6, text_y, &item16);
                if !comment.is_empty() {
                    let item_w = text_width(mem, &item16);
                    SetTextColor(mem, COLORREF(parse_color(&c.comment, 0x00999999)));
                    TextOutW(
                        mem,
                        x + label_w + 6 + item_w + 10,
                        text_y,
                        &comment16,
                    );
                }
            }
            *self.hit_rects.borrow_mut() = hits;

            let page = self.page.get();
            let page_size = self.page_size.get().max(1);
            let total_pages = (count + page_size - 1) / page_size;
            if total_pages > 1 {
                let text = format!("{}/{}", page + 1, total_pages);
                let text16: Vec<u16> =
                    text.encode_utf16().chain(std::iter::once(0)).collect();
                let mut sz = SIZE::default();
                GetTextExtentPoint32W(mem, &text16, &mut sz);
                SetTextColor(mem, COLORREF(parse_color(&c.comment, 0x00999999)));
                TextOutW(mem, rc.right - self.pad_x - sz.cx, rc.bottom - self.pad_y - sz.cy, &text16);
            }
            BitBlt(
                hdc,
                0,
                0,
                rc.right - rc.left,
                rc.bottom - rc.top,
                Some(mem),
                0,
                0,
                SRCCOPY,
            );
            DeleteObject(HGDIOBJ(bmp.0));
            DeleteDC(mem);
            EndPaint(self.hwnd, &ps);
        }
    }

    fn font_height(&self, hdc: HDC) -> i32 {
        unsafe {
            let mut tm = TEXTMETRICW::default();
            GetTextMetricsW(hdc, &mut tm);
            tm.tmHeight
        }
    }

    fn on_click(&mut self, index: usize) {
        let shared = match self.shared.lock() {
            Ok(s) => s.clone(),
            Err(_) => return,
        };
        let Some(shared) = shared else { return };
        // 服务接管输入时，候选与组合状态都在服务里：把**显示下标**交给它，
        // 它自己换算 Rime 下标并返回结果。
        if crate::svc::ready() {
            if let Some(r) = crate::svc::select(index) {
                // 不记上屏文本（日志可能进诊断包）：只记长度
                crate::tsf_log!(
                    "candidate click: 服务返回 {} 字",
                    r.commit.chars().count()
                );
                if r.commit.is_empty() && !r.preedit.is_empty() {
                    // 部分选词（多音节输入里选了只覆盖一部分的候选）：服务那边
                    // 组合串只剩没选的部分（"寸zai" → "zai"），候选也换成那部分。
                    // 只更新组合串与候选，**不结束组合**：用户接着挨个选后面的词。
                    let n_overlay = r.overlay_len.min(r.candidates.len());
                    if let Ok(mut st) = shared.lock() {
                        st.overlay = r.candidates[..n_overlay].to_vec();
                        let expect = r.candidates.len().saturating_sub(n_overlay);
                        st.cand_map = if r.cand_map.len() == expect {
                            r.cand_map.clone()
                        } else {
                            (n_overlay..r.candidates.len()).collect()
                        };
                        st.v_mode = None;
                    }
                    schedule_compose(&shared, r.preedit.clone(), r.caret);
                    self.update(
                        r.candidates.clone(),
                        r.comments.clone(),
                        r.selected,
                        r.page,
                        r.page_size.max(1),
                        None,
                        false,
                        false,
                    );
                    return;
                }
                if let Ok(mut st) = shared.lock() {
                    st.overlay.clear();
                    st.v_mode = None;
                    st.cand_map.clear();
                }
                schedule_commit(&shared, r.commit);
                return;
            }
            crate::tsf_log!("candidate click: 服务不可用，落到本进程逻辑");
        }
        // 叠加候选（快捷输入 / 联想 / v 模式）：点它就上屏，不走 Rime
        let overlay = match shared.lock() {
            Ok(st) => st.overlay.clone(),
            Err(_) => Vec::new(),
        };
        if index < overlay.len() {
            let text = overlay[index].clone();
            crate::tsf_log!("candidate click: 叠加候选 {} 字", text.chars().count());
            if let Ok(mut st) = shared.lock() {
                st.overlay.clear();
                st.v_mode = None;
                st.cand_map.clear();
            }
            if let Some(arc) = engine::ensure_engine() {
                if let Ok(mut e) = arc.lock() {
                    e.clear_composition(); // 丢掉 rq / v123 之类的组合
                }
            }
            schedule_commit(&shared, text);
            return;
        }
        // 黑名单过滤过候选，显示下标要用映射表换回 Rime 下标
        let disp = index - overlay.len();
        let index = match shared.lock() {
            Ok(st) => st.cand_map.get(disp).copied().unwrap_or(disp),
            Err(_) => disp,
        };
        let mut commit = String::new();
        // 部分选词：librime 把选中的词并进组合串、剩下的拼音留在组合里。
        // 记下新的组合串与候选，稍后只更新组合、不结束输入（继续挨个选词）。
        let mut partial: Option<(String, usize, Vec<(String, String)>, usize, usize, usize)> = None;
        if let Some(eng) = engine::ensure_engine() {
            if let Ok(mut e) = eng.lock() {
                // 显示下标是**当前页**内的下标：必须用「当前页选词」接口，
                // 用全局的 select_candidate 在翻页后会选到第一页的词。
                if e.select_candidate_on_current_page(index) {
                    commit = e.get_commit_text();
                    if commit.is_empty() && e.is_composing() {
                        if let Some(s) = e.get_context() {
                            let sep = xunyin_rime::config::load_config().input.separator();
                            let (preedit, caret) = xunyin_rime::preedit::format(
                                &s.preedit,
                                s.cursor_pos.min(s.preedit.len()),
                                &sep,
                            );
                            partial = Some((
                                preedit,
                                caret,
                                s.candidates
                                    .iter()
                                    .map(|c| (c.text.clone(), c.comment.clone()))
                                    .collect(),
                                s.highlighted.max(0) as usize,
                                s.page_no.max(0) as usize,
                                s.page_size.max(0) as usize,
                            ));
                        }
                    }
                }
            }
        }
        if let Some((preedit, caret, cands, highlighted, page, page_size)) = partial {
            let (texts, comments, map, selected) = partial_screen(cands, highlighted);
            if let Ok(mut st) = shared.lock() {
                st.overlay.clear();
                st.cand_map = map;
                st.v_mode = None;
            }
            schedule_compose(&shared, preedit, caret);
            self.update(
                texts,
                comments,
                selected,
                page,
                page_size.max(1),
                None,
                false,
                false,
            );
            return;
        }
        schedule_commit(&shared, commit);
    }
}

/// 部分选词后的新一屏候选：按删词黑名单过滤，并给出「显示下标 → Rime 下标」映射。
pub fn partial_screen(
    cands: Vec<(String, String)>,
    highlighted: usize,
) -> (Vec<String>, Vec<String>, Vec<usize>, usize) {
    let mut texts = Vec::new();
    let mut comments = Vec::new();
    let mut map = Vec::new();
    for (i, (t, c)) in cands.into_iter().enumerate() {
        if xunyin_rime::blocklist::is_blocked(&t) {
            continue;
        }
        map.push(i);
        texts.push(t);
        comments.push(c);
    }
    let selected = map.iter().position(|&ri| ri == highlighted).unwrap_or(0);
    (texts, comments, map, selected)
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
        if !self.font.0.is_null() {
            unsafe {
                DeleteObject(HGDIOBJ(self.font.0));
            }
        }
    }
}

fn create_hwnd() -> HWND {
    unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let class_name: Vec<u16> = WND_CLASS.encode_utf16().chain(std::iter::once(0)).collect();
        match CreateWindowExW(
            WINDOW_EX_STYLE(
                WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_LAYERED.0,
            ),
            PCWSTR(class_name.as_ptr()),
            w!("XunyinCandidates"),
            WINDOW_STYLE(WS_POPUP.0),
            0,
            0,
            1,
            1,
            None,
            None,
            Some(HINSTANCE(hmod.0)),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(_) => HWND(std::ptr::null_mut()),
        }
    }
}

/// 取某点所在显示器的 DPI（多显示器不同缩放下各自适配）。
fn dpi_for_point(x: i32, y: i32) -> i32 {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(mon, &mut mi.monitorInfo).as_bool() {
            return 96;
        }
        let dc = CreateDCW(PCWSTR(mi.szDevice.as_ptr()), PCWSTR(mi.szDevice.as_ptr()), None, None);
        if dc.0.is_null() {
            return 96;
        }
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY).max(96);
        DeleteDC(dc);
        dpi
    }
}

/// 创建界面字体并按给定显示器 DPI 缩放行高。
fn create_font(font_pt: u32, dpi: i32, family: &str) -> (HFONT, i32) {
    unsafe {
        let dpi = dpi.max(96);
        let height = -(dpi * font_pt as i32 / 72);
        let family = if family.trim().is_empty() {
            "Microsoft YaHei UI"
        } else {
            family.trim()
        };
        let name: Vec<u16> = family
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let font = CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(name.as_ptr()),
        );
        let row_h = dpi * (font_pt as i32 + 10) / 72;
        (font, row_h)
    }
}

fn text_width(hdc: HDC, text: &[u16]) -> i32 {
    unsafe {
        let mut sz = SIZE::default();
        GetTextExtentPoint32W(hdc, text, &mut sz);
        sz.cx
    }
}

/// 这个字符用 `family` 字体画得出来吗（有字形、能出墨）。
///
/// GDI 的坑：字体里缺字形时 `TextOutW` **不报错、也不画 .notdef 方框**，而是
/// 什么都不画 —— 候选框里就是一个空白选项，点下去却上屏一个看不见的字
/// （真实案例：𠲍 U+20C8D，这台机器上所有字体都没有这个字形）。
/// 判断办法：把字符单独画到一张小白图上，数有没有非白像素。
/// 结果按 (字体, 字符) 缓存，每个字只会真正画一次。
fn glyph_renders(family: &str, ch: char) -> bool {
    use std::collections::HashMap;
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
    const SIZE_PX: i32 = 32;
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return 1; // 探测不了就当能画，别误伤正常候选
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, SIZE_PX, SIZE_PX);
        let old_bmp = SelectObject(mem, HGDIOBJ(bmp.0));
        let white = CreateSolidBrush(COLORREF(0x00FF_FFFF));
        let rc = RECT {
            left: 0,
            top: 0,
            right: SIZE_PX,
            bottom: SIZE_PX,
        };
        FillRect(mem, &rc, white);
        DeleteObject(HGDIOBJ(white.0));
        let face = wide(family);
        let font = CreateFontW(
            -24,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        );
        let old_font = SelectObject(mem, HGDIOBJ(font.0));
        SetTextColor(mem, COLORREF(0));
        SetBkMode(mem, TRANSPARENT);
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf);
        TextOutW(mem, 4, 4, units);
        // GetDIBits 要求位图没被选进 DC，先把旧位图选回去
        SelectObject(mem, old_bmp);
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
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
            Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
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
        // 先选回旧字体/旧位图，DeleteObject 才删得掉（选在 DC 里的对象删不掉）
        SelectObject(mem, old_font);
        SelectObject(mem, old_bmp);
        DeleteObject(HGDIOBJ(font.0));
        DeleteObject(HGDIOBJ(bmp.0));
        DeleteDC(mem);
        ReleaseDC(None, screen);
        ink
    }
}

/// 候选框显示用的文本：画不出来的字符换成「□」，别让选项看起来是空的。
fn display_text(family: &str, text: &str) -> String {
    let family = if family.trim().is_empty() {
        "Microsoft YaHei UI"
    } else {
        family.trim()
    };
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_whitespace() || glyph_renders(family, ch) {
            out.push(ch);
        } else {
            out.push('□');
        }
    }
    out
}

/// 文本 → 以 0 结尾的 UTF-16（GDI 的 TextOutW/GetTextExtentPoint32W 用）。
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 把候选窗实例指针存入 GWLP_USERDATA（x86 上 LONG_PTR 为 32 位，需适配）。
unsafe fn set_window_data(hwnd: HWND, ptr: usize) {
    #[cfg(target_pointer_width = "64")]
    {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
    }
    #[cfg(target_pointer_width = "32")]
    {
        SetWindowLongW(hwnd, GWLP_USERDATA, ptr as i32);
    }
}

/// 读取候选窗实例指针。
unsafe fn get_window_data(hwnd: HWND) -> usize {
    #[cfg(target_pointer_width = "64")]
    {
        GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize
    }
    #[cfg(target_pointer_width = "32")]
    {
        GetWindowLongW(hwnd, GWLP_USERDATA) as usize
    }
}

extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let userdata = get_window_data(hwnd);
        if userdata == 0 {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        // 候选窗只由 TSF 线程创建与访问（静态互斥锁串行化），此处可变借用安全。
        let this = &mut *(userdata as *mut CandidateWindow);
        match msg {
            WM_PAINT => {
                this.paint();
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER => {
                if wparam.0 as usize == CARET_TIMER_ID {
                    this.on_timer();
                } else if wparam.0 as usize == ASSOC_TIMER_ID {
                    // 联想窗停留 3 秒后自动收起
                    crate::tsf_log!("candidate_window: assoc timer hide");
                    this.hide();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let x = ((lparam.0 & 0xFFFF) as i16) as i32;
                let y = (((lparam.0 >> 16) & 0xFFFF) as i16) as i32;
                let hit = {
                    let rects = this.hit_rects.borrow();
                    rects
                        .iter()
                        .position(|&(l, t, r, b)| x >= l && x < r && y >= t && y < b)
                };
                if let Some(i) = hit {
                    this.on_click(i);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                set_window_data(hwnd, 0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

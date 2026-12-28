// 优动漫 PAINT 调色面板实时几何检测、窗口定位与安全背景点击。

use super::*;
/// 实时检测到的优动漫颜色面板几何（客户区物理像素，不依赖固定布局）：
/// 优动漫 4.0.5 在不同窗口宽度下侧栏宽度和色环位置会变化，旧版写死的
/// (166.4, ch-116) 在宽窗口下会偏 15px 以上，导致像素校验永远失败或点击落到色块边缘。
/// 实测当前 4.0.5：色环外半径约 93.5px，内侧为 HSV 方形渐变（左白右纯色、上亮下暗）。
#[derive(Clone, Copy, Debug)]
pub(super) struct UdmPanelGeom {
    pub(super) cx: f64,
    pub(super) cy: f64,
    pub(super) outer_r: f64,
}

impl UdmPanelGeom {
    pub(super) fn mid_r(&self) -> f64 {
        self.outer_r * 0.925
    }
    pub(super) fn square_half(&self) -> f64 {
        (self.outer_r * 0.545 - 2.0).max(6.0)
    }
    pub(super) fn bounds(&self) -> (i32, i32, i32, i32) {
        let pad = self.outer_r + 8.0;
        ((self.cx - pad).round() as i32, (self.cy - pad).round() as i32, (self.cx + pad).round() as i32, (self.cy + pad).round() as i32)
    }
    /// 色环角度映射（实测 UDM 4.0.5：正右方 150°、顺时针递增；色相 0° 在左上 210° 方向）
    /// 与 HSV 方形渐变：X=饱和度(左0右1)，Y=明度(上1下0)。返回 (ringX, ringY, squareX, squareY)。
    pub(super) fn points(&self, h: f64, s: f64, v: f64) -> (i32, i32, i32, i32) {
        let r = self.mid_r();
        let theta = (h - 150.0).to_radians();
        let rx = self.cx + r * theta.cos();
        let ry = self.cy + r * theta.sin();
        let half = self.square_half();
        let sc = s.clamp(0.0, 1.0);
        let vc = v.clamp(0.0, 1.0);
        let tx = self.cx - half + sc * 2.0 * half;
        let ty = self.cy - half + (1.0 - vc) * 2.0 * half;
        (rx.round() as i32, ry.round() as i32, tx.round() as i32, ty.round() as i32)
    }
}

/// 从屏幕实时定位优动漫客户区左下角的色环：只对饱和彩色像素做连通域，
/// 选出近似正圆、内部稀疏的连通域作为色环（内嵌色块是独立实心连通域，不会撑大外框），
/// 再按 16 个角度校验饱和色相随角度连续变化，防止把其它彩色 UI 误判为色环。
pub(super) fn detect_udm_panel_geometry(hwnd: isize) -> Option<UdmPanelGeom> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BI_RGB,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let h = HWND(hwnd as *mut std::ffi::c_void);
    let mut rc = RECT::default();
    if unsafe { GetClientRect(h, &mut rc) }.is_err() {
        return None;
    }
    let cw = rc.right - rc.left;
    let ch = rc.bottom - rc.top;
    if cw < 240 || ch < 260 {
        return None;
    }
    // 抓取区域必须随窗口 DPI 缩放：125%/150% 缩放下色环直径接近 240–290 物理像素，
    // 固定 220px 高、300px 宽会把色环顶部/右侧裁掉，连通域中心和半径随之偏移，点击落空。
    let scale = udm_window_scale(hwnd).max(1.0);
    let region_h = (260.0 * scale).round().min(ch as f64) as i32;
    let y0 = (ch - region_h).max(0);
    let w = cw.min((340.0 * scale).round() as i32);
    let hgt = ch - y0;
    if w < 200 || hgt < 180 {
        return None;
    }
    // 通过 PrintWindow(PW_CLIENTONLY|PW_RENDERFULLCONTENT) 抓取目标窗口自身客户区：
    // 窗口被其他窗口遮挡、处于后台或运行在独立桌面时也能正确识别色环，不依赖桌面截屏或前台状态。
    let desktop = HWND(std::ptr::null_mut());
    let desktop_dc = unsafe { GetDC(desktop) };
    if desktop_dc.0.is_null() {
        return None;
    }
    let mem_dc = unsafe { CreateCompatibleDC(desktop_dc) };
    if mem_dc.0.is_null() {
        unsafe { ReleaseDC(desktop, desktop_dc) };
        return None;
    }
    let bmp = unsafe { CreateCompatibleBitmap(desktop_dc, cw, ch) };
    if bmp.0.is_null() {
        unsafe {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(desktop, desktop_dc);
        }
        return None;
    }
    let old = unsafe { SelectObject(mem_dc, bmp) };
    unsafe extern "system" {
        fn PrintWindow(hwnd: isize, hdc: isize, flags: u32) -> i32;
    }
    let printed = unsafe { PrintWindow(hwnd, mem_dc.0 as isize, 3) } != 0;
    let mut full = vec![0u8; (cw * ch * 4) as usize];
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = cw;
    bmi.bmiHeader.biHeight = -ch;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;
    let lines = if printed {
        unsafe {
            GetDIBits(
                mem_dc,
                bmp,
                0,
                ch as u32,
                Some(full.as_mut_ptr() as *mut std::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        }
    } else {
        0
    };
    unsafe {
        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(desktop, desktop_dc);
    }
    if lines == 0 {
        return None;
    }
    let mut buf = vec![0u8; (w * hgt * 4) as usize];
    for row in 0..hgt {
        let src = ((y0 + row) * cw * 4) as usize;
        let dst = (row * w * 4) as usize;
        buf[dst..dst + (w * 4) as usize].copy_from_slice(&full[src..src + (w * 4) as usize]);
    }
    let pixel = |x: i32, y: i32| -> (u8, u8, u8) {
        let idx = ((y * w + x) * 4) as usize;
        if idx + 3 >= buf.len() {
            return (0, 0, 0);
        }
        (buf[idx + 2], buf[idx + 1], buf[idx])
    };
    let mut mask = vec![false; (w * hgt) as usize];
    for y in 0..hgt {
        for x in 0..w {
            let (r, g, b) = pixel(x, y);
            let mx = r.max(g).max(b) as i32;
            let mn = r.min(g).min(b) as i32;
            mask[(y * w + x) as usize] = mx > 90 && mx - mn > 70;
        }
    }
    let mut seen = vec![false; (w * hgt) as usize];
    let mut best: Option<(u32, i32, i32, i32, i32)> = None;
    for sy in 0..hgt {
        for sx in 0..w {
            let idx0 = (sy * w + sx) as usize;
            if !mask[idx0] || seen[idx0] {
                continue;
            }
            let mut q = std::collections::VecDeque::new();
            q.push_back((sx, sy));
            seen[idx0] = true;
            let (mut min_x, mut max_x, mut min_y, mut max_y, mut count) = (sx, sx, sy, sy, 0u32);
            while let Some((cx0, cy0)) = q.pop_front() {
                count += 1;
                min_x = min_x.min(cx0);
                max_x = max_x.max(cx0);
                min_y = min_y.min(cy0);
                max_y = max_y.max(cy0);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let nx = cx0 + dx;
                        let ny = cy0 + dy;
                        if nx < 0 || ny < 0 || nx >= w || ny >= hgt {
                            continue;
                        }
                        let ni = (ny * w + nx) as usize;
                        if mask[ni] && !seen[ni] {
                            seen[ni] = true;
                            q.push_back((nx, ny));
                        }
                    }
                }
            }
            let bw = max_x - min_x + 1;
            let bh = max_y - min_y + 1;
            if count < (600.0 * scale * scale) as u32 || bw < (120.0 * scale) as i32 || bh < (120.0 * scale) as i32 || bw > (260.0 * scale) as i32 || bh > (260.0 * scale) as i32 {
                continue;
            }
            let aspect = bw as f64 / bh as f64;
            let fill = count as f64 / (bw * bh) as f64;
            if !(0.78..=1.28).contains(&aspect) || !(0.08..=0.55).contains(&fill) {
                continue;
            }
            if best.map_or(true, |b| bw * bh > (b.3 - b.1 + 1) * (b.4 - b.2 + 1)) {
                best = Some((count, min_x, min_y, max_x, max_y));
            }
        }
    }
    let (_, min_x, min_y, max_x, max_y) = best?;
    let cx_local = (min_x + max_x) as f64 / 2.0;
    let cy_local = (min_y + max_y) as f64 / 2.0;
    let outer_r = ((max_x - min_x + 1) as f64 + (max_y - min_y + 1) as f64) / 4.0;
    if !(70.0 * scale..=160.0 * scale).contains(&outer_r) {
        return None;
    }
    // 像素校验使用截图区域局部坐标；返回给点击与光标命中框的几何必须换算回客户区坐标。
    let cx = cx_local;
    let cy = cy_local + y0 as f64;
    let mid_r = outer_r * 0.925;
    let mut valid = 0u32;
    let mut hue_bins = [false; 16];
    let mut ring = [(0.0_f64, 0.0_f64); 16];
    for i in 0..16u32 {
        let ang = i as f64 * 22.5;
        let (sin, cos) = ang.to_radians().sin_cos();
        for dr in [-6.0_f64, 0.0, 6.0] {
            let px = (cx_local + cos * (mid_r + dr)).round() as i32;
            let py = (cy_local + sin * (mid_r + dr)).round() as i32;
            if px < 0 || py < 0 || px >= w || py >= hgt {
                continue;
            }
            let (r, g, b) = pixel(px, py);
            let (hue, sat, val) = rgb_to_hsv_f(r, g, b);
            if sat > 0.18 && val > 0.12 {
                hue_bins[((hue / 22.5).floor() as usize).min(15)] = true;
                ring[valid as usize] = (ang, hue);
                valid += 1;
                break;
            }
        }
    }
    if valid < 12 || hue_bins.iter().filter(|b| **b).count() < 10 {
        return None;
    }
    let mut best_corr = 0.0_f64;
    for sign in [1.0_f64, -1.0_f64] {
        let (mut cs, mut sn) = (0.0_f64, 0.0_f64);
        for &(ang, hue) in ring.iter().take(valid as usize) {
            let phase = (hue - sign * ang).to_radians();
            cs += phase.cos();
            sn += phase.sin();
        }
        let corr = (cs * cs + sn * sn).sqrt() / valid as f64;
        if corr > best_corr {
            best_corr = corr;
        }
    }
    if best_corr < 0.72 {
        return None;
    }
    Some(UdmPanelGeom { cx, cy, outer_r })
}

pub(super) fn find_udm_main_window(pid: u32) -> Option<isize> {
    win::list_windows()
        .into_iter()
        .filter(|w| w.pid == pid)
        .max_by_key(|w| w.title.len())
        .map(|w| w.hwnd)
}

pub(super) fn udm_window_scale(hwnd: isize) -> f64 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let dpi = unsafe { GetDpiForWindow(HWND(hwnd as *mut std::ffi::c_void)) };
    if dpi >= 48 {
        dpi as f64 / 96.0
    } else {
        1.0
    }
}

pub(super) fn udm_client_height(hwnd: isize) -> Option<i32> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut rc = RECT::default();
    unsafe { GetClientRect(HWND(hwnd as *mut std::ffi::c_void), &mut rc).ok()? };
    Some(rc.bottom - rc.top)
}

pub(super) fn udm_gui_thread_id(hwnd: isize) -> u32 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut std::ffi::c_void), Some(&mut pid)) };
    if tid != 0 { tid } else { 0 }
}

pub(super) fn udm_hwnd_pid(hwnd: isize) -> u32 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut std::ffi::c_void), Some(&mut pid)) };
    pid
}

/// 目标窗口客户区尺寸（用于判断色环几何缓存是否因窗口缩放失效）。
pub(super) fn udm_client_size(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut rc = RECT::default();
    if unsafe { GetClientRect(HWND(hwnd as *mut std::ffi::c_void), &mut rc) }.is_err() {
        return None;
    }
    Some((rc.right - rc.left, rc.bottom - rc.top))
}

/// 目标优动漫 GUI 线程当前是否持有鼠标捕获（例如拖动控件/弹窗，或上一次合成点击残留）。
/// 返回捕获窗口句柄；没有捕获或查询失败返回 None。
pub(super) fn udm_thread_capture(hwnd: isize) -> Option<isize> {
    use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
    let tid = udm_gui_thread_id(hwnd);
    if tid == 0 {
        return None;
    }
    let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    if unsafe { GetGUIThreadInfo(tid, &mut gti) }.is_ok() && !gti.hwndCapture.0.is_null() {
        Some(gti.hwndCapture.0 as isize)
    } else {
        None
    }
}

/// 向优动漫原生色环/色三角投递一次后台鼠标点击（客户区坐标）。
/// 用 PostMessage 发送 move/down/up，不移动真实光标、不抢占前台，窗口被遮挡或位于独立桌面时也可同步；
/// 优动漫 4.0.5 自绘控件接受该消息序列并刷新原生色轮和读数，随后上层会用内存精确校准画笔颜色。
pub(super) fn post_udm_click(hwnd: isize, pid: u32, x: i32, y: i32) -> Result<(), String> {
    unsafe extern "system" {
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    let x = x.max(0);
    let y = y.max(0);
    let lp = (((y & 0xFFFF) << 16) | (x & 0xFFFF)) as isize;
    let post = |msg: u32, wp: usize| -> bool { (unsafe { PostMessageW(hwnd, msg, wp, lp) }) != 0 };
    if !post(0x0200, 0) {
        return Err("向优动漫发送鼠标移动失败".into());
    }
    // move/down/up 在目标 GUI 队列中顺序处理；缩短固定等待（原 4+60ms → 2+12ms），
    // 仍保留一次事件循环切换间隔，兼容自绘 Skia 控件按下/抬起间重绘。
    std::thread::sleep(Duration::from_millis(2));
    if !post(0x0201, 1) {
        return Err("向优动漫发送鼠标按下失败".into());
    }
    std::thread::sleep(Duration::from_millis(12));
    let up_ok = post(0x0202, 0);
    // 确认合成点击产生的鼠标捕获已释放（正常 <5ms）。
    for _ in 0..20 {
        if udm_thread_capture(hwnd).map_or(true, |cap| udm_hwnd_pid(cap) != pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    if !up_ok {
        return Err("向优动漫发送鼠标抬起失败".into());
    }
    Ok(())
}


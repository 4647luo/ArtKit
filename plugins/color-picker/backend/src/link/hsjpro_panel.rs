// 画世界 Pro 调色面板窗口捕获、色环/色块定位与安全点击检测（Windows 窗口与 GDI 访问）。

use super::*;
/// 目标 GUI 线程当前是否持有鼠标捕获（拖动中或上一轮合成点击残留）。返回捕获窗口。
pub(super) fn thread_capture(hwnd: isize) -> Option<isize> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO};
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut std::ffi::c_void), Some(&mut pid)) };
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

pub(super) fn window_pid(hwnd: isize) -> u32 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut std::ffi::c_void), Some(&mut pid)) };
    pid
}

/// 目标窗口客户区尺寸（用于判断色环几何缓存是否因窗口缩放失效）。
pub(super) fn client_size(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut rc = RECT::default();
    if unsafe { GetClientRect(HWND(hwnd as *mut std::ffi::c_void), &mut rc) }.is_err() {
        return None;
    }
    Some((rc.right - rc.left, rc.bottom - rc.top))
}

/// 向画世界 Pro 原生色环/色块投递一次后台鼠标点击（客户区坐标）。
/// 用 PostMessage 发送 move/down/up，不移动真实光标、不抢前台、不改变窗口激活状态；
/// 画世界 Pro 的 Qt 6 / QML 面板可正常接收并刷新色环/色块，窗口被遮挡或位于独立桌面时也可同步。
pub(super) fn post_click(hwnd: isize, pid: u32, x: i32, y: i32) -> Result<(), String> {
    unsafe extern "system" {
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    if let Some(_cap) = thread_capture(hwnd).filter(|cap| window_pid(*cap) == pid) {
        return Err("画世界 Pro 正在拖动或仍持有鼠标捕获，已跳过合成点击".into());
    }
    let x = x.max(0);
    let y = y.max(0);
    let lp = (((y & 0xFFFF) << 16) | (x & 0xFFFF)) as isize;
    let post = |msg: u32, wp: usize| -> bool { (unsafe { PostMessageW(hwnd, msg, wp, lp) }) != 0 };
    if !post(0x0200, 0) {
        return Err("向画世界 Pro 发送鼠标移动失败".into());
    }
    // PostMessage 的 move/down/up 在同一 GUI 队列中按顺序处理，无需长固定等待：
    // 只留一次性事件循环切换的短间隔，降低单次点击阻塞（原 3+50ms → 2+12ms）。
    std::thread::sleep(Duration::from_millis(2));
    if !post(0x0201, 1) {
        return Err("向画世界 Pro 发送鼠标按下失败".into());
    }
    std::thread::sleep(Duration::from_millis(12));
    let up_ok = post(0x0202, 0);
    for _ in 0..24 {
        if thread_capture(hwnd).map_or(true, |cap| window_pid(cap) != pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    if !up_ok {
        return Err("向画世界 Pro 发送鼠标抬起失败".into());
    }
    if thread_capture(hwnd).map_or(false, |cap| window_pid(cap) == pid) {
        return Err("画世界 Pro 在点击后仍保持鼠标捕获，已停止后续面板点击".into());
    }
    Ok(())
}

/// DPI of the target window (1.0 = 96 DPI).  `PostMessageW` mouse coordinates are client
/// pixels; on scaled displays Qt lays the panel out in logical pixels × scale.
pub(super) fn window_scale(hwnd: isize) -> f64 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let dpi = unsafe { GetDpiForWindow(HWND(hwnd as *mut std::ffi::c_void)) };
    if dpi >= 48 {
        dpi as f64 / 96.0
    } else {
        1.0
    }
}

pub(super) fn find_main_window(pid: u32) -> Option<isize> {
    win::list_windows()
        .into_iter()
        .filter(|w| w.pid == pid)
        .max_by_key(|w| w.title.len())
        .map(|w| w.hwnd)
}

/// 在客户区左上角色板区域动态识别色环外接圆（物理客户区像素）。
/// 画世界 Pro 的 Qt 缩放不一定等于 GetDpiForWindow（实测 96 DPI 窗口仍是 1.25 倍布局），
/// 硬编码坐标在部分窗口/缩放下会点偏甚至点到其它界面；这里直接从屏幕抓图测出色环，
/// 既作为点击前“色环确实可见”的校验，也给出本次点击的准确中心与半径。
#[derive(Clone, Copy, Debug)]
pub(super) struct RingGeom {
    pub(super) cx: f64,
    pub(super) cy: f64,
    pub(super) outer_r: f64,
}

pub(super) fn detect_ring_geometry(hwnd: isize) -> Option<RingGeom> {
    let frame = capture_panel_frame(hwnd)?;
    let w = frame.w;
    let hgt = frame.h;
    let pixel = |x: i32, y: i32| -> (u8, u8, u8) {
        let Rgb { r, g, b } = frame.pixel(x, y);
        (r, g, b)
    };
    // 按连通域找色环：旧实现直接把左上角所有饱和彩色像素的外接框当色环，
    // 会把色环右上角的前景色块/工具栏图标一起框进来（实测把中心从 171,250 拉到
    // 162,229、半径从 146 拉到 157），导致色环和方形色块点击整体偏移、颜色偏暗。
    // 色环是一个中空圆环连通域（面积/外接框约 0.23），色块与前景色块是实心矩形，
    // 用“连通域 + 填充率 + 环形采样”即可稳定只选中色环。
    let mut mask = vec![false; (w * hgt) as usize];
    for y in 60..hgt {
        for x in 0..w {
            let (r, g, b) = pixel(x, y);
            let mx = r.max(g).max(b) as i32;
            let mn = r.min(g).min(b) as i32;
            if mx > 120 && mx - mn > 70 {
                mask[(y * w + x) as usize] = true;
            }
        }
    }
    let mut visited = vec![false; (w * hgt) as usize];
    let mut best: Option<(RingGeom, u32)> = None;
    for sy in 60..hgt {
        for sx in 0..w {
            let idx0 = (sy * w + sx) as usize;
            if !mask[idx0] || visited[idx0] {
                continue;
            }
            let mut q: std::collections::VecDeque<(i32, i32)> = std::collections::VecDeque::new();
            q.push_back((sx, sy));
            visited[idx0] = true;
            let mut count = 0u32;
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
            while let Some((x, y)) = q.pop_front() {
                count += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 60 || nx >= w || ny >= hgt {
                        continue;
                    }
                    let ni = (ny * w + nx) as usize;
                    if mask[ni] && !visited[ni] {
                        visited[ni] = true;
                        q.push_back((nx, ny));
                    }
                }
            }
            if count < 3000 {
                continue;
            }
            let bw = (max_x - min_x + 1) as f64;
            let bh = (max_y - min_y + 1) as f64;
            if !(180.0..=340.0).contains(&bw) || !(180.0..=340.0).contains(&bh) || (bw - bh).abs() > 14.0 {
                continue;
            }
            let fill = count as f64 / (bw * bh);
            if !(0.12..=0.32).contains(&fill) {
                continue;
            }
            let cx = (min_x + max_x) as f64 / 2.0;
            let cy = (min_y + max_y) as f64 / 2.0;
            let outer_r = ((bw + bh) / 4.0).clamp(0.0, 260.0);
            // 沿中圈采 12 个角度确认是真实色环。
            let mid_r = outer_r * 0.92;
            let mut valid = 0u32;
            let mut hue_bins = [false; 12];
            for i in 0..12u32 {
                let ang = i as f64 * 30.0;
                let (sin, cos) = ang.to_radians().sin_cos();
                for dr in [-3.0, 3.0] {
                    let px = (cx + cos * (mid_r + dr)).round() as i32;
                    let py = (cy + sin * (mid_r + dr)).round() as i32;
                    if px < 0 || py < 60 || px >= w || py >= hgt {
                        continue;
                    }
                    let (r, g, b) = pixel(px, py);
                    let (hue, sat, val) = rgb_to_hsv(r, g, b);
                    if sat > 0.15 && val > 0.10 {
                        valid += 1;
                        hue_bins[((hue / 30.0).floor() as usize) % 12] = true;
                    }
                }
            }
            if valid < 8 || hue_bins.iter().filter(|b| **b).count() < 5 {
                continue;
            }
            let geom = RingGeom { cx, cy, outer_r };
            if best.map_or(true, |(_, c)| count > c) {
                best = Some((geom, count));
            }
        }
    }
    best.map(|(g, _)| g)
}

/// 重新抓取画世界 Pro 左上角颜色面板像素（物理客户区坐标，最多 345×420）。
pub(super) struct PanelFrame {
    pub(super) w: i32,
    pub(super) h: i32,
    pub(super) buf: Vec<u8>,
}

impl PanelFrame {
    pub(super) fn pixel(&self, x: i32, y: i32) -> Rgb {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return Rgb { r: 0, g: 0, b: 0 };
        }
        let idx = ((y * self.w + x) * 4) as usize;
        Rgb { r: self.buf[idx + 2], g: self.buf[idx + 1], b: self.buf[idx] }
    }
}

pub(super) fn capture_panel_frame(hwnd: isize) -> Option<PanelFrame> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BI_RGB,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    unsafe extern "system" {
        fn PrintWindow(hwnd: isize, hdc: isize, flags: u32) -> i32;
    }
    let h = HWND(hwnd as *mut std::ffi::c_void);
    let mut rc = RECT::default();
    if unsafe { GetClientRect(h, &mut rc) }.is_err() {
        return None;
    }
    let cw = (rc.right - rc.left).max(0);
    let ch = (rc.bottom - rc.top).max(0);
    let w = cw.min(345);
    let hgt = ch.min(420);
    if w < 200 || hgt < 250 {
        return None;
    }
    // 用 PrintWindow(客户区+完整内容) 从窗口自身取图，再在 CPU 裁剪左上角颜色面板：
    // 窗口被遮挡、后台运行或位于独立桌面时仍能正确识别色环几何并校验点击点颜色。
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
    let printed = unsafe { PrintWindow(hwnd, mem_dc.0 as isize, 3) } != 0;
    static CAP_BUF: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    let mut guard = CAP_BUF.lock().unwrap_or_else(|e| e.into_inner());
    let full_len = (cw * ch * 4) as usize;
    if guard.len() < full_len {
        guard.resize(full_len, 0);
    }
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
                Some(guard.as_mut_ptr() as *mut std::ffi::c_void),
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
        let src = (row * cw * 4) as usize;
        let dst = (row * w * 4) as usize;
        buf[dst..dst + (w * 4) as usize].copy_from_slice(&guard[src..src + (w * 4) as usize]);
    }
    Some(PanelFrame { w, h: hgt, buf })
}

/// 色环白色圆点标记的圆心角（屏幕坐标系，0° 向右，顺时针）。
pub(super) fn detect_ring_marker_angle(frame: &PanelFrame, geom: RingGeom) -> Option<f64> {
    // 只取色环外圈中带（0.86R~1.00R）：方形色块右上角的高亮白色标记环在 s/v 很高时
    // 半径可达 ~0.81R，若从 0.78R 起算会被误当成色环标记，把质心角度拉偏 5~10°。
    let r_min = geom.outer_r * 0.86;
    let r_max = geom.outer_r * 1.00;
    let mut sx = 0.0f64;
    let mut sy = 0.0f64;
    let mut n = 0u32;
    let x0 = (geom.cx - r_max).floor().max(0.0) as i32;
    let x1 = (geom.cx + r_max).ceil().min(frame.w as f64) as i32;
    let y0 = (geom.cy - r_max).floor().max(0.0) as i32;
    let y1 = (geom.cy + r_max).ceil().min(frame.h as f64) as i32;
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = x as f64 - geom.cx;
            let dy = y as f64 - geom.cy;
            let r = (dx * dx + dy * dy).sqrt();
            if r < r_min || r > r_max {
                continue;
            }
            let c = frame.pixel(x, y);
            if c.r >= 235 && c.g >= 230 && c.b >= 225 {
                sx += x as f64;
                sy += y as f64;
                n += 1;
            }
        }
    }
    if n < 8 {
        return None;
    }
    Some((sy / n as f64 - geom.cy).atan2(sx / n as f64 - geom.cx).to_degrees().rem_euclid(360.0))
}

/// 读取色环白色标记对应的原生色相：实机实测内部 HSV 色相 = 标记圆心角 + 180°
/// （如标记 14.8° → 内部色相 194.8°、标记 122.6° → 内部色相 302.6°）。
/// 注意：画世界 Pro 色环上显示的渐变像素色相与内部 HSV 色相并不一致（色彩管理/渐变设计），
/// 不能拿环上显示像素色相当校准依据；校准只认标记角度 + 180°。
pub(super) fn ring_hue_at_marker(frame: &PanelFrame, geom: RingGeom) -> Option<f64> {
    detect_ring_marker_hue(frame, geom)
}

/// 从面板截图识别色环上的白色圆点标记，按线性假设反推色相（兼容旧调用；非线性环请用
/// `ring_hue_at_marker` / `target_ring_angle`）。
pub(super) fn detect_ring_marker_hue(frame: &PanelFrame, geom: RingGeom) -> Option<f64> {
    let angle = detect_ring_marker_angle(frame, geom)?;
    Some((angle + 180.0).rem_euclid(360.0))
}

pub(super) fn round_color_dist2(a: Rgb, b: Rgb) -> u32 {
    // 近似人眼加权（红米均值加权在绿/青区域更稳），只用于在色块里找最近像素。
    let dr = a.r as i32 - b.r as i32;
    let dg = a.g as i32 - b.g as i32;
    let db = a.b as i32 - b.b as i32;
    let rmean = (a.r as i32 + b.r as i32) / 2;
    ((((512 + rmean) * dr * dr) >> 8) + 4 * dg * dg + (((767 - rmean) * db * db) >> 8)).max(0) as u32
}

/// 从当前截图实测色环每个角度的真实显示色相，选一个最接近目标色相的角。
/// 画世界 Pro 的色环不是线性 HSV 环（实测 270°→H85、0°→H182、60°→H227），
/// 所以不能用旧公式 theta=h+180，必须按真实像素找映射。
pub(super) fn target_ring_angle(frame: &PanelFrame, geom: RingGeom, target: Rgb) -> Option<(f64, Rgb)> {
    let (target_h, _, _) = rgb_to_hsv(target.r, target.g, target.b);
    let mid_r = geom.outer_r * 0.92;
    let mut samples: Vec<(f64, f64, f64, Rgb)> = Vec::new(); // (angle, hue, sat, rgb)
    for i in 0..720u32 {
        let ang = i as f64 * 0.5;
        let (sin, cos) = ang.to_radians().sin_cos();
        let mut picked: Option<(f64, f64, Rgb)> = None;
        for dr in [-6.0, 0.0, 6.0] {
            let px = (geom.cx + cos * (mid_r + dr)).round() as i32;
            let py = (geom.cy + sin * (mid_r + dr)).round() as i32;
            if px < 0 || py < 0 || px >= frame.w || py >= frame.h {
                continue;
            }
            let rgb = frame.pixel(px, py);
            let (hue, sat, val) = rgb_to_hsv(rgb.r, rgb.g, rgb.b);
            if sat >= 0.22 && val >= 0.30 {
                if picked.map_or(true, |(_, ps, _)| sat > ps) {
                    picked = Some((hue, sat, rgb));
                }
            }
        }
        if let Some((hue, sat, rgb)) = picked {
            samples.push((ang, hue, sat, rgb));
        }
    }
    if samples.len() < 36 {
        return None;
    }
    let circ = |d: f64| -> f64 {
        let m = d.rem_euclid(360.0);
        m.min(360.0 - m)
    };
    // 当前色相标记（白色圆点）会盖住若干角度：优先在相邻有效采样间按色相插值跨过遮挡区。
    let n = samples.len();
    let mut interp: Option<(f64, f64, f64, Rgb)> = None; // (angle, residual, sat_weight, approx rgb)
    for i in 0..n {
        let (a1, h1, s1, rgb1) = samples[i];
        let (a2, h2, s2, _) = samples[(i + 1) % n];
        let mut gap = (a2 - a1).rem_euclid(360.0);
        if i + 1 == n {
            gap = (a2 + 360.0 - a1).rem_euclid(360.0);
        }
        if gap <= 0.01 || gap > 40.0 {
            continue;
        }
        // 从 h1 到 h2 的有符号色相差（取较短方向；色环相邻角度不会跨半圈以上）。
        let mut dh = (h2 - h1).rem_euclid(360.0);
        if dh > 180.0 {
            dh -= 360.0;
        }
        let mut dt = (target_h - h1).rem_euclid(360.0);
        if dt > 180.0 {
            dt -= 360.0;
        }
        let inside = if dh >= 0.0 { dt >= -0.25 && dt <= dh + 0.25 } else { dt <= 0.25 && dt >= dh - 0.25 };
        if inside && dh.abs() > 0.01 {
            let t = (dt / dh).clamp(0.0, 1.0);
            let angle = (a1 + gap * t).rem_euclid(360.0);
            let predicted_sat = (s1 + (s2 - s1) * t).min(1.0);
            let score = (target_h - (h1 + dh * t)).rem_euclid(360.0).min((h1 + dh * t - target_h).rem_euclid(360.0));
            let cand = (angle, score, -predicted_sat, rgb1);
            if interp.map_or(true, |best| {
                cand.1 < best.1 - 0.05 || ((cand.1 - best.1).abs() <= 0.05 && cand.2 < best.2)
            }) {
                interp = Some(cand);
            }
        }
    }
    if let Some((angle, residual, _, _)) = interp {
        // 仍用真实采样像素估算该角度附近可能的饱和度，实际点击点由调用者按 angle 计算。
        if residual.abs() <= 3.0 {
            let (sin, cos) = angle.to_radians().sin_cos();
            let px = (geom.cx + cos * mid_r).round() as i32;
            let py = (geom.cy + sin * mid_r).round() as i32;
            let rgb = frame.pixel(px, py);
            return Some((angle, rgb));
        }
    }
    let best = samples.iter().min_by(|a, b| {
        let da = circ(a.1 - target_h) - a.2 * 0.8;
        let db = circ(b.1 - target_h) - b.2 * 0.8;
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    })?;
    let rgb = frame.pixel(
        (geom.cx + mid_r * best.0.to_radians().cos()).round() as i32,
        (geom.cy + mid_r * best.0.to_radians().sin()).round() as i32,
    );
    Some((best.0, rgb))
}

/// 在方形色块内逐像素寻找与目标 RGB 最接近的位置（闭环：选色后重新截图再点）。
pub(super) fn target_square_point(frame: &PanelFrame, geom: RingGeom, target: Rgb) -> Option<(f64, f64, Rgb, u32)> {
    let half = geom.outer_r * 0.548;
    let x0 = (geom.cx - half + 3.0).ceil() as i32;
    let x1 = (geom.cx + half - 3.0).floor() as i32;
    let y0 = (geom.cy - half + 3.0).ceil() as i32;
    let y1 = (geom.cy + half - 3.0).floor() as i32;
    if x1 <= x0 || y1 <= y0 || x0 < 0 || y0 < 0 || x1 >= frame.w || y1 >= frame.h {
        return None;
    }
    let mut best: Option<(i32, i32, Rgb, u32)> = None;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let rgb = frame.pixel(x, y);
            let d = round_color_dist2(rgb, target);
            if best.map_or(true, |(_, _, _, bd)| d < bd) {
                best = Some((x, y, rgb, d));
            }
        }
    }
    best.map(|(x, y, rgb, d)| (x as f64, y as f64, rgb, d))
}

pub(super) fn panel_points_geom(h: f64, s: f64, v: f64, g: RingGeom) -> (f64, f64, f64, f64) {
    // 实机测量（2064×1159 客户区）：色环中心 (171,250)，外半径 146；
    // 中间 HSV 方形色块与色环同心，半边长 ≈ 0.548×外半径（80px），
    // 色环有效点击半径 ≈ 0.92×外半径（134.5px）。直接用动态测得的圆心/半径
    // 归一化计算，避免旧逻辑常量与当前布局缩放不一致导致点偏。
    let theta = (h + 180.0).to_radians();
    let mid_r = g.outer_r * 0.92;
    let rx = g.cx + mid_r * theta.cos();
    let ry = g.cy + mid_r * theta.sin();
    let half = g.outer_r * 0.548;
    let sx = g.cx + (s.clamp(0.0, 1.0) * 2.0 - 1.0) * half;
    let sy = g.cy + (1.0 - v.clamp(0.0, 1.0) * 2.0) * half;
    (rx, ry, sx, sy)
}

/// 合成点击前的统一安全门：窗口可见、非最小化、响应正常、未持有鼠标捕获，且能从窗口自身画面
/// 识别到色环。点击通过 PostMessage 后台投递，不依赖前台窗口和真实光标位置。
pub(super) fn wheel_click_safe_stage(hwnd: isize, pid: u32) -> u8 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    let h = HWND(hwnd as *mut std::ffi::c_void);
    let visible = unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() };
    if !visible || !winproc::window_responsive_for_pid(hwnd, pid) {
        return 1;
    }
    if thread_capture(hwnd).map_or(false, |cap| window_pid(cap) == pid) {
        return 3;
    }
    if detect_ring_geometry(hwnd).is_none() {
        return 4;
    }
    0
}

pub(super) fn wheel_click_safe(hwnd: isize, pid: u32) -> bool {
    wheel_click_safe_stage(hwnd, pid) == 0
}



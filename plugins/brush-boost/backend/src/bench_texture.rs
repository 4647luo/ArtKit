// 纹理笔刷参考内核：纸纹 / 颗粒 / 双重笔刷 / 图章复杂笔尖 / 水彩混色纹理。

use super::*;

// ---------------------------------------------------------------------------
// 纹理笔刷参考内核：纸纹 / 颗粒 / 双重笔刷 / 图章复杂笔尖 / 水彩混色纹理
// ---------------------------------------------------------------------------

const TEX_BRUSH_R: u32 = 72;
const TEX_BRUSH_G: u32 = 132;
const TEX_BRUSH_B: u32 = 208;
pub(super) const TEXTURE_BRUSH_PACKED: u32 = TEX_BRUSH_R | (TEX_BRUSH_G << 8) | (TEX_BRUSH_B << 16);

pub(super) fn d_tex_kind() -> String { "paper".into() }
pub(super) fn d_tex_tex_size() -> usize { 512 }
pub(super) fn d_tex_canvas_size() -> usize { 512 }
pub(super) fn d_tex_runs() -> usize { 3 }

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextureBenchParams {
    #[serde(default = "d_tex_kind")]
    pub kind: String,
    #[serde(default = "d_tex_tex_size")]
    pub texture_size: usize,
    #[serde(default = "d_tex_canvas_size")]
    pub canvas_size: usize,
    #[serde(default = "d_tex_runs")]
    pub runs: usize,
}

pub(super) fn kind_info(kind: &str) -> (u32, u32, &'static str, &'static str) {
    match kind.trim().to_ascii_lowercase().as_str() {
        "grain" | "noise" => (1, 1, "颗粒 / 噪点纹理", "2 次纹理采样 + 颗粒相乘调制（1 遍）"),
        "dual" | "dualbrush" => (2, 2, "双重笔刷", "3 次纹理采样叠印（2 遍），模拟主笔尖 + 副笔刷"),
        "stamp" | "complex" => (3, 3, "图章 / 复杂笔尖", "4 次纹理采样叠印（3 遍），模拟多图章笔尖"),
        "watercolor" | "water" | "mix" => (4, 2, "水彩 / 混色纹理", "4 次纹理采样 + 高权重颜料混色（2 遍）"),
        _ => (0, 1, "纸纹", "2 次纹理采样（主纹理 + 偏移纤维，1 遍）"),
    }
}

/// 生成确定性的纸张/颗粒纹理（低字节 0..255，alpha 255）。同一尺寸每次生成完全一致，便于逐位校验。
pub(super) fn generate_texture(tw: usize, th: usize) -> Vec<u32> {
    let mut out = vec![0u32; tw * th];
    let mut x: u32 = 0x51F1_5EED;
    for yy in 0..th {
        for xx in 0..tw {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let noise = x & 0xff;
            let fiber = ((xx as u32).wrapping_mul(37) ^ (yy as u32).wrapping_mul(91)) & 0xff;
            let grain = if (xx * 7 + yy * 13) % 11 == 0 { 235 } else { 128 };
            let v = ((noise * 3 + fiber * 5 + grain * 2) / 10) & 0xff;
            out[yy * tw + xx] = v | 0xFF00_0000;
        }
    }
    out
}

#[inline]
pub(super) fn tex_sample(tex: &[u32], tw: usize, th: usize, x: usize, y: usize, ox: u32, oy: u32) -> u32 {
    let xx = (x as u32 + ox) as usize % tw;
    let yy = (y as u32 + oy) as usize % th;
    tex[yy * tw + xx] & 0xff
}

/// 与 TEX_SHADER_SRC 完全一致的单像素纹理混合；全部为无符号整数运算，CPU/GPU 可逐位对比。
#[inline]
pub(super) fn tex_pixel_once(val: u32, tex: &[u32], tw: usize, th: usize, x: usize, y: usize, mode: u32) -> u32 {
    let s0 = tex_sample(tex, tw, th, x, y, 0, 0);
    let s1 = tex_sample(tex, tw, th, x, y, 17, 29);
    let s2 = tex_sample(tex, tw, th, x, y, 53, 7);
    let s3 = tex_sample(tex, tw, th, x, y, 5, 71);
    let t = match mode {
        0 => (s0 * 3 + s1 + 2) / 4,
        1 => (s0 * s1 + 127) / 255,
        2 => (s0 * 2 + s1 + s2 + 2) / 4,
        3 => (s0 + s1 * 2 + s2 + s3 + 2) / 5,
        _ => (s0 * 2 + s1 * 2 + s2 + s3 + 3) / 6,
    };
    let inv = 255 - t;
    let r = (TEX_BRUSH_R * t + (val & 255) * inv + 127) / 255;
    let g = (TEX_BRUSH_G * t + ((val >> 8) & 255) * inv + 127) / 255;
    let b = (TEX_BRUSH_B * t + ((val >> 16) & 255) * inv + 127) / 255;
    r | (g << 8) | (b << 16) | (val & 0xFF00_0000)
}

#[inline]
pub(super) fn tex_pixel(val: u32, tex: &[u32], tw: usize, th: usize, x: usize, y: usize, mode: u32, passes: u32) -> u32 {
    let mut v = val;
    for _ in 0..passes.max(1) {
        v = tex_pixel_once(v, tex, tw, th, x, y, mode);
    }
    v
}

pub(super) fn texture_rows(
    src: &[u32],
    tex: &[u32],
    dst: &mut [u32],
    w: usize,
    h: usize,
    tw: usize,
    th: usize,
    mode: u32,
    passes: u32,
    y0: usize,
    y1: usize,
) {
    for y in y0..y1.min(h) {
        let base = y * w;
        for x in 0..w {
            dst[base + x] = tex_pixel(src[base + x], tex, tw, th, x, y, mode, passes);
        }
    }
}

pub(super) fn texture_multi(
    src: &[u32],
    tex: &[u32],
    w: usize,
    h: usize,
    tw: usize,
    th: usize,
    threads: usize,
    mode: u32,
    passes: u32,
    y_range: (usize, usize),
) -> Vec<u32> {
    let mut dst = vec![0u32; w * h];
    let ptr = SendPtr(dst.as_mut_ptr());
    let next = AtomicUsize::new(y_range.0);
    let end_row = y_range.1.min(h);
    let chunk = 8usize;
    std::thread::scope(|s| {
        let next = &next;
        for _ in 0..threads.max(1) {
            let p = ptr;
            s.spawn(move || loop {
                let y0 = next.fetch_add(chunk, Ordering::Relaxed);
                if y0 >= end_row {
                    break;
                }
                let y1 = (y0 + chunk).min(end_row);
                for y in y0..y1 {
                    let base = y * w;
                    for x in 0..w {
                        let v = tex_pixel(src[base + x], tex, tw, th, x, y, mode, passes);
                        unsafe {
                            p.write(base + x, v);
                        }
                    }
                }
            });
        }
    });
    dst
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextureBenchReport {
    pub ok: bool,
    pub kind: String,
    pub kind_label: String,
    pub description: String,
    pub texture_size: usize,
    pub canvas_size: usize,
    pub pixels: usize,
    pub threads: usize,
    pub runs: usize,
    pub passes: u32,
    pub cpu_single: Timing,
    pub cpu_multi: Timing,
    pub gpu: Option<Timing>,
    pub hybrid: Option<Timing>,
    pub speedup_multi: f64,
    pub speedup_gpu: Option<f64>,
    pub speedup_hybrid: Option<f64>,
    pub checksum_single: String,
    pub checksum_multi: String,
    pub exact_match_multi: bool,
    pub gpu_device: String,
    pub gpu_available: bool,
    pub gpu_error: String,
    pub exact_match_gpu: bool,
    pub exact_match_hybrid: bool,
    pub note: String,
}

pub fn run_texture_benchmark(params: &TextureBenchParams) -> TextureBenchReport {
    let (mode, passes, kind_label, description) = kind_info(&params.kind);
    let kind = match mode {
        1 => "grain",
        2 => "dual",
        3 => "stamp",
        4 => "watercolor",
        _ => "paper",
    };
    let tw = params.texture_size.clamp(64, 1024);
    let size = params.canvas_size.clamp(256, 1024);
    let runs = params.runs.clamp(1, 5);
    let w = size;
    let h = size;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 16);
    let src = generate_src(w, h);
    let tex = generate_texture(tw, tw);

    let mut single_out = vec![0u32; w * h];
    let mut single_times = Vec::new();
    for _ in 0..runs {
        let t0 = Instant::now();
        texture_rows(&src, &tex, &mut single_out, w, h, tw, tw, mode, passes, 0, h);
        single_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let mut multi_out = vec![0u32; w * h];
    let mut multi_times = Vec::new();
    for _ in 0..runs {
        let t0 = Instant::now();
        multi_out = texture_multi(&src, &tex, w, h, tw, tw, threads, mode, passes, (0, h));
        multi_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let cs_single = fnv1a(&single_out);
    let cs_multi = fnv1a(&multi_out);
    let exact_multi = cs_single == cs_multi;
    let cpu_single = timing(single_times);
    let cpu_multi = timing(multi_times);
    let speedup_multi = if cpu_multi.avg_ms > 0.0 { cpu_single.avg_ms / cpu_multi.avg_ms } else { 0.0 };

    let mut gpu_device = String::new();
    let mut gpu_error = String::new();
    let mut gpu_timing: Option<Timing> = None;
    let mut hybrid_timing: Option<Timing> = None;
    let mut exact_gpu = false;
    let mut exact_hybrid = false;

    match GpuCtx::new() {
        Ok(gpu) => {
            gpu_device = gpu.device_name.clone();
            let warm = unsafe { gpu.run_texture_once(&src, &tex, w, h, tw, tw, mode, passes) };
            match warm {
                Ok((warm_out, _)) => {
                    exact_gpu = fnv1a(&warm_out) == cs_single;
                    let mut times = Vec::new();
                    let mut gpu_ok = true;
                    for _ in 0..runs {
                        match unsafe { gpu.run_texture_once(&src, &tex, w, h, tw, tw, mode, passes) } {
                            Ok((out, ms)) => {
                                if fnv1a(&out) != cs_single {
                                    exact_gpu = false;
                                }
                                times.push(ms);
                            }
                            Err(e) => {
                                gpu_error = e;
                                gpu_ok = false;
                                break;
                            }
                        }
                    }
                    if gpu_ok {
                        gpu_timing = Some(timing(times));
                    }

                    if gpu_ok {
                        let split = (h / 2).max(8).min(h - 8);
                        let mut h_times = Vec::new();
                        let mut h_ok = true;
                        let mut h_exact = true;
                        let src_full: &[u32] = &src;
                        let tex_full: &[u32] = &tex;
                        for run_idx in 0..=runs {
                            let t0 = if run_idx == 0 { None } else { Some(Instant::now()) };
                            let mut combined = vec![0u32; w * h];
                            let ptr = SendPtr(combined.as_mut_ptr());
                            let next = AtomicUsize::new(split);
                            let gpu_result: Result<Vec<u32>, String> = std::thread::scope(|s| {
                                for _ in 0..threads.max(1) {
                                    let next_ref = &next;
                                    let p = ptr;
                                    s.spawn(move || loop {
                                        let y0 = next_ref.fetch_add(8, Ordering::Relaxed);
                                        if y0 >= h {
                                            break;
                                        }
                                        let y1 = (y0 + 8).min(h);
                                        for y in y0..y1 {
                                            let base = y * w;
                                            for x in 0..w {
                                                let v = tex_pixel(src_full[base + x], tex_full, tw, tw, x, y, mode, passes);
                                                unsafe {
                                                    p.write(base + x, v);
                                                }
                                            }
                                        }
                                    });
                                }
                                unsafe {
                                    gpu.run_texture_once(&src_full[..w * split], tex_full, w, split, tw, tw, mode, passes)
                                }
                                .map(|(out, _)| out)
                            });
                            match gpu_result {
                                Ok(top_out) => {
                                    combined[..top_out.len()].copy_from_slice(&top_out);
                                    if fnv1a(&combined) != cs_single {
                                        h_exact = false;
                                        h_ok = false;
                                    }
                                    if let Some(t0) = t0 {
                                        h_times.push(t0.elapsed().as_secs_f64() * 1000.0);
                                    }
                                }
                                Err(e) => {
                                    gpu_error = e;
                                    h_ok = false;
                                    break;
                                }
                            }
                        }
                        if h_ok && !h_times.is_empty() {
                            exact_hybrid = h_exact;
                            hybrid_timing = Some(timing(h_times));
                        }
                    }
                }
                Err(e) => gpu_error = e,
            }
        }
        Err(e) => gpu_error = e,
    }

    let speedup_gpu = gpu_timing.as_ref().filter(|t| t.avg_ms > 0.0).map(|t| cpu_single.avg_ms / t.avg_ms);
    let speedup_hybrid = hybrid_timing.as_ref().filter(|t| t.avg_ms > 0.0).map(|t| cpu_single.avg_ms / t.avg_ms);
    let gpu_available_out = gpu_timing.is_some();

    TextureBenchReport {
        ok: true,
        kind: kind.into(),
        kind_label: kind_label.into(),
        description: description.into(),
        texture_size: tw,
        canvas_size: size,
        pixels: w * h,
        threads,
        runs,
        passes,
        cpu_single,
        cpu_multi,
        gpu: gpu_timing,
        hybrid: hybrid_timing,
        speedup_multi: (speedup_multi * 100.0).round() / 100.0,
        speedup_gpu: speedup_gpu.map(|v| (v * 100.0).round() / 100.0),
        speedup_hybrid: speedup_hybrid.map(|v| (v * 100.0).round() / 100.0),
        checksum_single: cs_single,
        checksum_multi: cs_multi,
        exact_match_multi: exact_multi,
        gpu_device,
        gpu_available: gpu_available_out,
        gpu_error,
        exact_match_gpu: exact_gpu,
        exact_match_hybrid: exact_hybrid,
        note: "纹理笔刷参考内核实测：按所选纹理类型执行真实的纹理采样、调制/叠印与整数混色，CPU 单线程 / 多线程 / D3D11 GPU / 混合四种方案逐位校验一致性。它用于验证本机并行收益与纹理负载特性，不是优动漫 / CSP 内部计时；ArtKit 不注入 DLL、不修改软件文件，真正软件内提速依赖官方性能设置与硬件并行，本功能负责外部适配、瓶颈定位与参数建议。".into(),
    }
}


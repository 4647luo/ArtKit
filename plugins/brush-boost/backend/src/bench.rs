//! 真实多核 / GPU 基准测试（独立参考内核，不修改优动漫 / CSP 内部引擎）：
//! - 单线程：逐行计算 5×5 笔刷式像素混合（RGBA8，整数运算，结果可逐位校验）
//! - 多线程：行分块 + AtomicUsize 工作窃取，无锁写不相交行
//! - GPU：Direct3D 11 Compute Shader（StructuredBuffer），包含上传 + 计算 + 回读
//! - 混合：GPU 处理上半画布的同时 CPU 多线程处理下半画布
//! 所有耗时均为本机真实测量；GPU 不可用时自动回退为 None 并返回真实错误信息。

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde::Serialize;
use windows::core::{s, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_SRV_DIMENSION_BUFFER,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS, D3D11_BUFFER_DESC, D3D11_BUFFER_SRV,
    D3D11_BUFFER_UAV, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ,
    D3D11_RESOURCE_MISC_BUFFER_STRUCTURED, D3D11_SDK_VERSION, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_SUBRESOURCE_DATA, D3D11_UAV_DIMENSION_BUFFER, D3D11_UNORDERED_ACCESS_VIEW_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Buffer, ID3D11ComputeShader,
    ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11UnorderedAccessView,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    pub runs: Vec<f64>,
    pub min_ms: f64,
    pub avg_ms: f64,
    pub max_ms: f64,
}

fn timing(mut runs: Vec<f64>) -> Timing {
    let n = runs.len().max(1) as f64;
    let sum: f64 = runs.iter().sum();
    let mut sorted = runs.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let min_ms = *sorted.first().unwrap_or(&0.0);
    let max_ms = *sorted.last().unwrap_or(&0.0);
    Timing {
        runs: runs.drain(..).map(|v| (v * 1000.0).round() / 1000.0).collect(),
        min_ms: (min_ms * 1000.0).round() / 1000.0,
        avg_ms: (sum / n * 1000.0).round() / 1000.0,
        max_ms: (max_ms * 1000.0).round() / 1000.0,
    }
}

fn fnv1a(data: &[u32]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for x in data {
        for b in x.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

pub fn generate_src(w: usize, h: usize) -> Vec<u32> {
    let n = w * h;
    let mut src = vec![0u32; n];
    let mut x: u32 = 0x9E3779B9;
    for slot in src.iter_mut() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *slot = x | 0xFF00_0000;
    }
    src
}

/// 与 GPU Shader 完全一致的 5×5 整数混合（RGBA8 打包在 u32 中，逐位可对比）。
#[inline]
fn compute_pixel(src: &[u32], w: usize, h: usize, x: usize, y: usize) -> u32 {
    let mut r: u32 = 0;
    let mut g: u32 = 0;
    let mut b: u32 = 0;
    for dy in -2i32..=2 {
        let yy = ((y as i32 + dy).clamp(0, h as i32 - 1)) as usize;
        let row = yy * w;
        for dx in -2i32..=2 {
            let xx = ((x as i32 + dx).clamp(0, w as i32 - 1)) as usize;
            let p = unsafe { *src.get_unchecked(row + xx) };
            r += p & 255;
            g += (p >> 8) & 255;
            b += (p >> 16) & 255;
        }
    }
    let c = src[y * w + x];
    (r / 25) | ((g / 25) << 8) | ((b / 25) << 16) | (c & 0xFF00_0000)
}

fn compute_rows(src: &[u32], dst: &mut [u32], w: usize, h: usize, y0: usize, y1: usize) {
    for y in y0..y1.min(h) {
        let base = y * w;
        for x in 0..w {
            dst[base + x] = compute_pixel(src, w, h, x, y);
        }
    }
}

/// 原始指针包装：工作窃取块按行切分，每个块写入互不相交的 dst 行区间。
#[derive(Clone, Copy)]
struct SendPtr(*mut u32);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}
impl SendPtr {
    /// 安全前提：调用方保证 idx 只被一个线程写入。
    #[inline]
    unsafe fn write(self, idx: usize, v: u32) {
        *self.0.add(idx) = v;
    }
}

fn compute_multi(src: &[u32], w: usize, h: usize, threads: usize, y_range: (usize, usize)) -> Vec<u32> {
    let n = w * h;
    let mut dst = vec![0u32; n];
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
                        let v = compute_pixel(src, w, h, x, y);
                        // 安全：y 行只被一个块写入，块之间行区间不相交。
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

// ---------------------------------------------------------------------------
// Direct3D 11 Compute Shader
// ---------------------------------------------------------------------------

const SHADER_SRC_WITH_CB: &str = r#"
StructuredBuffer<uint> src : register(t0);
RWStructuredBuffer<uint> dst : register(u0);
cbuffer Params : register(b0) {
    uint cb_w;
    uint cb_h;
};

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint W = cb_w;
    uint H = cb_h;
    uint x = id.x;
    uint y = id.y;
    if (x >= W || y >= H) return;
    uint r = 0;
    uint g = 0;
    uint b = 0;
    for (int dy = -2; dy <= 2; dy++) {
        int yy = clamp((int)y + dy, 0, (int)H - 1);
        for (int dx = -2; dx <= 2; dx++) {
            int xx = clamp((int)x + dx, 0, (int)W - 1);
            uint p = src[(uint)yy * W + (uint)xx];
            r += p & 255u;
            g += (p >> 8) & 255u;
            b += (p >> 16) & 255u;
        }
    }
    uint c = src[y * W + x];
    dst[y * W + x] = (r / 25u) | ((g / 25u) << 8) | ((b / 25u) << 16) | (c & 0xFF000000u);
}
"#;

const TEX_SHADER_SRC: &str = r#"
StructuredBuffer<uint> src : register(t0);
StructuredBuffer<uint> tex : register(t1);
RWStructuredBuffer<uint> dst : register(u0);
cbuffer Params : register(b0) {
    uint cb_w;
    uint cb_h;
    uint cb_tw;
    uint cb_th;
    uint cb_mode;
    uint cb_brush;
    uint cb_passes;
    uint cb_pad;
};

uint tex_sample(uint x, uint y, uint ox, uint oy, uint TW, uint TH) {
    uint xx = (x + ox) % TW;
    uint yy = (y + oy) % TH;
    return tex[yy * TW + xx] & 255u;
}

uint tex_pixel(uint val, uint TW, uint TH, uint x, uint y, uint mode) {
    uint s0 = tex_sample(x, y, 0u, 0u, TW, TH);
    uint s1 = tex_sample(x, y, 17u, 29u, TW, TH);
    uint s2 = tex_sample(x, y, 53u, 7u, TW, TH);
    uint s3 = tex_sample(x, y, 5u, 71u, TW, TH);
    uint t;
    if (mode == 0u) {
        t = (s0 * 3u + s1 + 2u) / 4u;
    } else if (mode == 1u) {
        t = (s0 * s1 + 127u) / 255u;
    } else if (mode == 2u) {
        t = (s0 * 2u + s1 + s2 + 2u) / 4u;
    } else if (mode == 3u) {
        t = (s0 + s1 * 2u + s2 + s3 + 2u) / 5u;
    } else {
        t = (s0 * 2u + s1 * 2u + s2 + s3 + 3u) / 6u;
    }
    uint inv = 255u - t;
    uint br = cb_brush & 255u;
    uint bg = (cb_brush >> 8) & 255u;
    uint bb = (cb_brush >> 16) & 255u;
    uint r = (br * t + (val & 255u) * inv + 127u) / 255u;
    uint g = (bg * t + ((val >> 8) & 255u) * inv + 127u) / 255u;
    uint b = (bb * t + ((val >> 16) & 255u) * inv + 127u) / 255u;
    return r | (g << 8) | (b << 16) | (val & 0xFF000000u);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint W = cb_w;
    uint H = cb_h;
    uint x = id.x;
    uint y = id.y;
    if (x >= W || y >= H) return;
    uint val = src[y * W + x];
    for (uint p = 0u; p < cb_passes; p++) {
        val = tex_pixel(val, cb_tw, cb_th, x, y, cb_mode);
    }
    dst[y * W + x] = val;
}
"#;

struct GpuCtx {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    shader: ID3D11ComputeShader,
    tex_shader: ID3D11ComputeShader,
    device_name: String,
}

fn compile_compute_shader(device: &ID3D11Device, src: &str) -> Result<ID3D11ComputeShader, String> {
    unsafe {
        let src_bytes = src.as_bytes();
        let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
        let mut err_blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
        let hr = D3DCompile(
            src_bytes.as_ptr() as *const c_void,
            src_bytes.len(),
            PCSTR::null(),
            None,
            None::<&windows::Win32::Graphics::Direct3D::ID3DInclude>,
            s!("main"),
            s!("cs_5_0"),
            0,
            0,
            &mut blob,
            Some(&mut err_blob),
        );
        if let Err(e) = hr {
            let mut detail = e.to_string();
            if let Some(eb) = err_blob {
                let p = eb.GetBufferPointer() as *const u8;
                let len = eb.GetBufferSize();
                let bytes = std::slice::from_raw_parts(p, len);
                detail = String::from_utf8_lossy(bytes).to_string();
            }
            return Err(format!("HLSL 编译失败：{detail}"));
        }
        let blob = blob.ok_or_else(|| "HLSL 编译结果为空".to_string())?;
        let bytecode = std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize());
        let mut shader: Option<ID3D11ComputeShader> = None;
        device
            .CreateComputeShader(bytecode, None, Some(&mut shader))
            .map_err(|e| format!("CreateComputeShader 失败：{e}"))?;
        shader.ok_or_else(|| "ComputeShader 为空".to_string())
    }
}

fn adapter_name() -> String {
    unsafe {
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            if let Ok(adapter) = factory.EnumAdapters1(0) {
                if let Ok(desc) = adapter.GetDesc1() {
                    let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
                    let name = String::from_utf16_lossy(&desc.Description[..end]);
                    if !name.trim().is_empty() {
                        return name;
                    }
                }
            }
        }
    }
    "未知显卡".into()
}

impl GpuCtx {
    fn new() -> Result<Self, String> {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE(std::ptr::null_mut()),
                D3D11_CREATE_DEVICE_FLAG(0),
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice 失败：{e}"))?;
            let device = device.ok_or_else(|| "D3D11 设备为空".to_string())?;
            let context = context.ok_or_else(|| "D3D11 上下文为空".to_string())?;

            let shader = compile_compute_shader(&device, SHADER_SRC_WITH_CB)?;
            let tex_shader = compile_compute_shader(&device, TEX_SHADER_SRC)?;
            Ok(Self { device, context, shader, tex_shader, device_name: adapter_name() })
        }
    }

    /// 运行一次 GPU 计算（上传 src、Dispatch、回读 dst），返回输出与耗时（毫秒）。
    /// `total_h` 是原完整画布高度（用于边界 clamp），`rows` 是本次处理的顶部行数
    /// （`rows == total_h` 表示整幅画布；混合模式下只传上半画布、但仍按完整高度 clamp）。
    unsafe fn run_once(
        &self,
        src: &[u32],
        w: usize,
        total_h: usize,
        rows: usize,
        input_rows: usize,
    ) -> Result<(Vec<u32>, f64), String> {
        let t0 = Instant::now();
        let n = w * rows;
        let input_n = w * input_rows;
        if src.len() < input_n {
            return Err(format!("GPU 输入行数不足：{} < {}", src.len(), input_n));
        }
        let byte_len = (n * 4) as u32;
        let input_byte_len = (input_n * 4) as u32;
        let device = &self.device;
        let context = &self.context;

        let src_desc = D3D11_BUFFER_DESC {
            ByteWidth: input_byte_len,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: 4,
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: src.as_ptr() as *const c_void,
            SysMemPitch: 0,
            SysMemSlicePitch: 0,
        };
        let mut src_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&src_desc, Some(&init), Some(&mut src_buf)).map_err(|e| format!("CreateBuffer(src)：{e}"))?;
        let src_buf = src_buf.unwrap();

        let dst_desc = D3D11_BUFFER_DESC {
            ByteWidth: byte_len,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: 4,
        };
        let mut dst_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&dst_desc, None, Some(&mut dst_buf)).map_err(|e| format!("CreateBuffer(dst)：{e}"))?;
        let dst_buf = dst_buf.unwrap();

        let staging_desc = D3D11_BUFFER_DESC {
            ByteWidth: byte_len,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut staging_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&staging_desc, None, Some(&mut staging_buf)).map_err(|e| format!("CreateBuffer(staging)：{e}"))?;
        let staging_buf = staging_buf.unwrap();

        let mut srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC::default();
        srv_desc.Format = DXGI_FORMAT_UNKNOWN;
        srv_desc.ViewDimension = D3D_SRV_DIMENSION_BUFFER;
        srv_desc.Anonymous.Buffer = D3D11_BUFFER_SRV {
            Anonymous1: windows::Win32::Graphics::Direct3D11::D3D11_BUFFER_SRV_0 { FirstElement: 0 },
            Anonymous2: windows::Win32::Graphics::Direct3D11::D3D11_BUFFER_SRV_1 { NumElements: input_n as u32 },
        };
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        device
            .CreateShaderResourceView(&src_buf, Some(&srv_desc), Some(&mut srv))
            .map_err(|e| format!("CreateSRV：{e}"))?;
        let srv = srv.unwrap();

        let mut uav_desc = D3D11_UNORDERED_ACCESS_VIEW_DESC::default();
        uav_desc.Format = DXGI_FORMAT_UNKNOWN;
        uav_desc.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
        uav_desc.Anonymous.Buffer = D3D11_BUFFER_UAV { FirstElement: 0, NumElements: n as u32, Flags: 0 };
        let mut uav: Option<ID3D11UnorderedAccessView> = None;
        device
            .CreateUnorderedAccessView(&dst_buf, Some(&uav_desc), Some(&mut uav))
            .map_err(|e| format!("CreateUAV：{e}"))?;
        let uav = uav.unwrap();

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: windows::Win32::Graphics::Direct3D11::D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let cb_data: [u32; 4] = [w as u32, total_h as u32, 0, 0];
        let cb_init = D3D11_SUBRESOURCE_DATA {
            pSysMem: cb_data.as_ptr() as *const c_void,
            SysMemPitch: 0,
            SysMemSlicePitch: 0,
        };
        let mut cb_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&cb_desc, Some(&cb_init), Some(&mut cb_buf)).map_err(|e| format!("CreateBuffer(cb)：{e}"))?;
        let cb_buf = cb_buf.unwrap();

        context.CSSetShader(&self.shader, None);
        context.CSSetShaderResources(0, Some(&[Some(srv.clone())]));
        let uav_arr = [Some(uav.clone())];
        context.CSSetUnorderedAccessViews(0, 1, Some(uav_arr.as_ptr()), None);
        context.CSSetConstantBuffers(0, Some(&[Some(cb_buf.clone())]));
        let gx = ((w as u32) + 7) / 8;
        let gy = ((rows as u32) + 7) / 8;
        context.Dispatch(gx, gy, 1);
        context.CopyResource(&staging_buf, &dst_buf);

        let mut mapped = windows::Win32::Graphics::Direct3D11::D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging_buf, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Map 回读失败：{e}"))?;
        let mut out = vec![0u32; n];
        std::ptr::copy_nonoverlapping(mapped.pData as *const u32, out.as_mut_ptr(), n);
        context.Unmap(&staging_buf, 0);

        // 解绑，避免下一轮覆盖或引用残留。
        let null_uav: [Option<ID3D11UnorderedAccessView>; 1] = [None];
        context.CSSetUnorderedAccessViews(0, 1, Some(null_uav.as_ptr()), None);
        let null_srvs: [Option<ID3D11ShaderResourceView>; 1] = [None];
        context.CSSetShaderResources(0, Some(&null_srvs));
        let _ = &src_buf;
        let _ = &dst_buf;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok((out, ms))
    }

    /// 纹理笔刷参考内核：上传画布 + 纹理，Dispatch，回读结果；返回输出与耗时（包含上传/计算/回读）。
    unsafe fn run_texture_once(
        &self,
        src: &[u32],
        tex: &[u32],
        w: usize,
        rows: usize,
        tw: usize,
        th: usize,
        mode: u32,
        passes: u32,
    ) -> Result<(Vec<u32>, f64), String> {
        let t0 = Instant::now();
        let n = w * rows;
        if src.len() < n {
            return Err(format!("纹理 GPU 输入画布不足：{} < {}", src.len(), n));
        }
        if tex.len() < tw * th {
            return Err("纹理 GPU 输入纹理不足".into());
        }
        let device = &self.device;
        let context = &self.context;

        let src_desc = D3D11_BUFFER_DESC {
            ByteWidth: (n * 4) as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: 4,
        };
        let src_init = D3D11_SUBRESOURCE_DATA {
            pSysMem: src.as_ptr() as *const c_void,
            SysMemPitch: 0,
            SysMemSlicePitch: 0,
        };
        let mut src_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&src_desc, Some(&src_init), Some(&mut src_buf)).map_err(|e| format!("CreateBuffer(tex src)：{e}"))?;
        let src_buf = src_buf.unwrap();

        let tex_n = tw * th;
        let tex_desc = D3D11_BUFFER_DESC {
            ByteWidth: (tex_n * 4) as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: 4,
        };
        let tex_init = D3D11_SUBRESOURCE_DATA {
            pSysMem: tex.as_ptr() as *const c_void,
            SysMemPitch: 0,
            SysMemSlicePitch: 0,
        };
        let mut tex_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&tex_desc, Some(&tex_init), Some(&mut tex_buf)).map_err(|e| format!("CreateBuffer(tex pattern)：{e}"))?;
        let tex_buf = tex_buf.unwrap();

        let dst_desc = D3D11_BUFFER_DESC {
            ByteWidth: (n * 4) as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
            StructureByteStride: 4,
        };
        let mut dst_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&dst_desc, None, Some(&mut dst_buf)).map_err(|e| format!("CreateBuffer(tex dst)：{e}"))?;
        let dst_buf = dst_buf.unwrap();

        let staging_desc = D3D11_BUFFER_DESC {
            ByteWidth: (n * 4) as u32,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut staging_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&staging_desc, None, Some(&mut staging_buf)).map_err(|e| format!("CreateBuffer(tex staging)：{e}"))?;
        let staging_buf = staging_buf.unwrap();

        let make_srv = |buf: &ID3D11Buffer, count: usize| -> Result<ID3D11ShaderResourceView, String> {
            let mut srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC::default();
            srv_desc.Format = DXGI_FORMAT_UNKNOWN;
            srv_desc.ViewDimension = D3D_SRV_DIMENSION_BUFFER;
            srv_desc.Anonymous.Buffer = D3D11_BUFFER_SRV {
                Anonymous1: windows::Win32::Graphics::Direct3D11::D3D11_BUFFER_SRV_0 { FirstElement: 0 },
                Anonymous2: windows::Win32::Graphics::Direct3D11::D3D11_BUFFER_SRV_1 { NumElements: count as u32 },
            };
            let mut srv: Option<ID3D11ShaderResourceView> = None;
            device
                .CreateShaderResourceView(buf, Some(&srv_desc), Some(&mut srv))
                .map_err(|e| format!("CreateSRV：{e}"))?;
            srv.ok_or_else(|| "SRV 为空".to_string())
        };
        let srv_src = make_srv(&src_buf, n)?;
        let srv_tex = make_srv(&tex_buf, tex_n)?;

        let mut uav_desc = D3D11_UNORDERED_ACCESS_VIEW_DESC::default();
        uav_desc.Format = DXGI_FORMAT_UNKNOWN;
        uav_desc.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
        uav_desc.Anonymous.Buffer = D3D11_BUFFER_UAV { FirstElement: 0, NumElements: n as u32, Flags: 0 };
        let mut uav: Option<ID3D11UnorderedAccessView> = None;
        device
            .CreateUnorderedAccessView(&dst_buf, Some(&uav_desc), Some(&mut uav))
            .map_err(|e| format!("CreateUAV：{e}"))?;
        let uav = uav.unwrap();

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: 32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: windows::Win32::Graphics::Direct3D11::D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let cb_data: [u32; 8] = [w as u32, rows as u32, tw as u32, th as u32, mode, TEXTURE_BRUSH_PACKED, passes, 0];
        let cb_init = D3D11_SUBRESOURCE_DATA {
            pSysMem: cb_data.as_ptr() as *const c_void,
            SysMemPitch: 0,
            SysMemSlicePitch: 0,
        };
        let mut cb_buf: Option<ID3D11Buffer> = None;
        device.CreateBuffer(&cb_desc, Some(&cb_init), Some(&mut cb_buf)).map_err(|e| format!("CreateBuffer(tex cb)：{e}"))?;
        let cb_buf = cb_buf.unwrap();

        context.CSSetShader(&self.tex_shader, None);
        let srv_arr = [Some(srv_src.clone()), Some(srv_tex.clone())];
        context.CSSetShaderResources(0, Some(&srv_arr));
        let uav_arr = [Some(uav.clone())];
        context.CSSetUnorderedAccessViews(0, 1, Some(uav_arr.as_ptr()), None);
        context.CSSetConstantBuffers(0, Some(&[Some(cb_buf.clone())]));
        let gx = ((w as u32) + 7) / 8;
        let gy = ((rows as u32) + 7) / 8;
        context.Dispatch(gx, gy, 1);
        context.CopyResource(&staging_buf, &dst_buf);

        let mut mapped = windows::Win32::Graphics::Direct3D11::D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging_buf, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Map 回读失败：{e}"))?;
        let mut out = vec![0u32; n];
        std::ptr::copy_nonoverlapping(mapped.pData as *const u32, out.as_mut_ptr(), n);
        context.Unmap(&staging_buf, 0);

        let null_uav: [Option<ID3D11UnorderedAccessView>; 1] = [None];
        context.CSSetUnorderedAccessViews(0, 1, Some(null_uav.as_ptr()), None);
        let null_srvs: [Option<ID3D11ShaderResourceView>; 2] = [None, None];
        context.CSSetShaderResources(0, Some(&null_srvs));
        let _ = &src_buf;
        let _ = &tex_buf;
        let _ = &dst_buf;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok((out, ms))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchReport {
    pub ok: bool,
    pub width: usize,
    pub height: usize,
    pub pixels: usize,
    pub threads: usize,
    pub runs: usize,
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

fn run_cpu_bench(src: &[u32], w: usize, h: usize, threads: usize, runs: usize) -> (Timing, Timing, Vec<u32>, Vec<u32>) {
    let mut single_out = vec![0u32; w * h];
    let mut single_times = Vec::new();
    for _ in 0..runs {
        let t0 = Instant::now();
        compute_rows(src, &mut single_out, w, h, 0, h);
        single_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let mut multi_out = vec![0u32; w * h];
    let mut multi_times = Vec::new();
    for _ in 0..runs {
        let t0 = Instant::now();
        multi_out = compute_multi(src, w, h, threads, (0, h));
        multi_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    (timing(single_times), timing(multi_times), single_out, multi_out)
}

// ---------------------------------------------------------------------------
// 大尺寸笔刷评估：按用户填写参数运行真实参考内核，对比参数对计算耗时的影响
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrushParams {
    #[serde(default)]
    pub name: String,
    #[serde(default = "d_diameter")]
    pub diameter: f64,
    #[serde(default = "d_spacing")]
    pub spacing: f64,
    #[serde(default = "d_tex_size")]
    pub texture_size: u32,
    #[serde(default = "d_tip_count")]
    pub tip_count: u32,
    #[serde(default = "d_complexity")]
    pub texture_complexity: u32,
    #[serde(default)]
    pub watercolor: bool,
    #[serde(default)]
    pub mixing: bool,
    #[serde(default)]
    pub airbrush: bool,
    #[serde(default = "d_stabilization")]
    pub stabilization: f64,
    #[serde(default = "d_canvas_mp")]
    pub canvas_mp: f64,
    #[serde(default = "d_layers")]
    pub layers: u32,
}

fn d_diameter() -> f64 { 200.0 }
fn d_spacing() -> f64 { 10.0 }
fn d_tex_size() -> u32 { 256 }
fn d_tip_count() -> u32 { 1 }
fn d_complexity() -> u32 { 2 }
fn d_stabilization() -> f64 { 15.0 }
fn d_canvas_mp() -> f64 { 8.0 }
fn d_layers() -> u32 { 3 }

impl Default for BrushParams {
    fn default() -> Self {
        Self {
            name: "当前笔刷".into(),
            diameter: d_diameter(),
            spacing: d_spacing(),
            texture_size: d_tex_size(),
            tip_count: d_tip_count(),
            texture_complexity: d_complexity(),
            watercolor: false,
            mixing: false,
            airbrush: false,
            stabilization: d_stabilization(),
            canvas_mp: d_canvas_mp(),
            layers: d_layers(),
        }
    }
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub priority: String,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrushAnalysis {
    pub ok: bool,
    pub params: BrushParams,
    pub measured_ms: f64,
    pub baseline_ms: f64,
    pub relative_to_default: f64,
    pub score: u32,
    pub level: String,
    pub threads: usize,
    pub workload_size: usize,
    pub passes: u32,
    pub factors: Vec<String>,
    pub recommendations: Vec<Recommendation>,
    pub note: String,
}

fn measure_workload(p: &BrushParams, threads: usize) -> (f64, usize, u32) {
    let diameter = p.diameter.clamp(8.0, 4096.0);
    let tex = p.texture_size.clamp(32, 2048) as f64;
    let complexity = p.texture_complexity.clamp(1, 5);
    let passes: u32 = (1 + complexity
        + if p.watercolor { 2 } else { 0 }
        + if p.mixing { 2 } else { 0 }
        + if p.airbrush { 1 } else { 0 }
        + (p.tip_count.clamp(1, 16) as f64).log2().ceil() as u32)
        .clamp(2, 16);
    let base = (diameter * (0.55 + tex / 2048.0)).sqrt() * 18.0;
    let size = (base.round() as usize).clamp(160, 640);
    let src = generate_src(size, size);
    let mut dst = vec![0u32; size * size];

    // 2 次正式测量取最小，避免单次抖动。
    let mut best = f64::MAX;
    for _ in 0..2 {
        let t0 = Instant::now();
        for _ in 0..passes {
            dst = compute_multi(&src, size, size, threads, (0, size));
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if ms < best {
            best = ms;
        }
    }
    let _ = std::hint::black_box(&dst);
    ((best * 1000.0).round() / 1000.0, size, passes)
}

/// 用真实多线程参考内核跑与笔刷参数相关的负载；评分相对“默认中等笔刷”基线计算。
/// 结果是 ArtKit 参考内核耗时，不是优动漫内部计时。
pub fn analyze_brush(p: &BrushParams) -> BrushAnalysis {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 16);
    let (measured_ms, size, passes) = measure_workload(p, threads);
    let (baseline_ms, _, _) = measure_workload(&BrushParams::default(), threads);
    let ratio = measured_ms / baseline_ms.max(0.05);
    // 与默认中等笔刷（200px / 256 纹理 / 复杂度 2）相比：1×≈25 分，4× 及以上≈100 分。
    let score = ((ratio / 4.0) * 100.0).clamp(0.0, 100.0).round() as u32;
    let level = if score < 20 {
        "低"
    } else if score < 45 {
        "中"
    } else if score < 70 {
        "高"
    } else {
        "极高"
    }
    .to_string();
    let diameter = p.diameter.clamp(8.0, 4096.0);
    let complexity = p.texture_complexity.clamp(1, 5);

    let mut factors = vec![
        format!("笔刷直径约 {:.0} px（覆盖面积随半径平方增长）", diameter),
        format!("纹理分辨率 {} px · 复杂度 {}/5 · 笔尖数 {}", p.texture_size, complexity, p.tip_count.max(1)),
        format!("间距 {:.1}% · 画布 {:.1} MP · 图层 {}", p.spacing, p.canvas_mp, p.layers),
    ];
    if p.watercolor {
        factors.push("水彩边缘/混色已开启".into());
    }
    if p.mixing {
        factors.push("颜色混合已开启".into());
    }
    if p.airbrush {
        factors.push("喷枪/连续喷涂已开启".into());
    }
    if p.stabilization > 0.0 {
        factors.push(format!("抖动修正 {:.0}%", p.stabilization));
    }

    let mut recs: Vec<Recommendation> = Vec::new();
    let mut add = |priority: &str, title: &str, detail: &str| {
        recs.push(Recommendation { priority: priority.into(), title: title.into(), detail: detail.into() });
    };
    if diameter >= 300.0 {
        add(
            "高",
            "超大笔尖是首要负载来源",
            "笔尖每增大一倍，覆盖像素约增至 4 倍。优先保持「全部逻辑线程」并使用 ArtKit「自动性能模式」，绘制时避免长时间保持 500px 以上笔尖；必要时缩小笔尖并放大画布视图。",
        );
    }
    if p.texture_size >= 512 || complexity >= 4 {
        add(
            "高",
            "纹理/图章采样偏重",
            "高分辨率纹理与多笔尖叠层会放大每个盖印的采样与缓存压力。可在软件内先备份原笔尖，再尝试降低纹理尺寸或简化纹理叠层；ArtKit 不会改动你的笔刷素材。",
        );
    }
    if p.watercolor {
        add(
            "高",
            "水彩边缘与混色计算",
            "水彩边缘/混色会引入邻域扩散与额外混合计算，官方说明它是笔刷速度的主要影响因素之一。建议在软件内保持水彩边界「在拖拽后处理」开启、底子混色避免「渗出」，并降低水彩边缘强度或缩小笔刷尺寸；ArtKit 不改动你的笔刷素材。",
        );
    }
    if p.mixing {
        add(
            "中",
            "颜色混合的开销",
            "混色需要持续读取画布与邻近像素并回写；降低混色强度/色延长度，或在铺色阶段临时关闭混色可降低单位时间计算量。",
        );
    }
    if p.airbrush {
        add("中", "喷枪连续喷涂", "连续喷涂相当于不断产生新盖印；拉大间距、降低喷射速率或缩短单次停留时间可减少密集计算。");
    }
    if p.spacing > 0.0 && p.spacing <= 6.0 {
        add("中", "笔刷间距偏小", "小间距意味着每单位长度盖印数量成倍增加；在不明显改变笔触的前提下适当增大间距可显著减少盖印数。");
    }
    if p.layers >= 10 {
        add("中", "多图层叠加", "绘制时隐藏或合并暂时不用的图层，可降低图层合成、内存带宽与缓存占用。");
    }
    if p.stabilization >= 60.0 {
        add("低", "高抖动修正", "高稳定性会增加输入路径排队，可能带来跟随感延迟；如果追求低延迟可以适当降低。");
    }
    if p.canvas_mp >= 20.0 {
        add("中", "高分辨率画布", "高分辨率画布会放大内存带宽与刷新压力；绘制时关闭其他高占用程序，并让 ArtKit 进入自动性能模式。");
    }
    add(
        "提示",
        "不修改软件与笔刷文件",
        "以上建议仅供你在优动漫 PAINT / CSP 内手动调整；ArtKit 只读检测并保存你自己的参数基线，不会写入笔刷素材、笔刷数据库或修改颜色混合结果。",
    );
    recs.sort_by_key(|r| match r.priority.as_str() {
        "高" => 0,
        "中" => 1,
        "低" => 2,
        _ => 3,
    });

    BrushAnalysis {
        ok: true,
        params: BrushParams {
            name: p.name.clone(),
            diameter,
            spacing: p.spacing,
            texture_size: p.texture_size,
            tip_count: p.tip_count,
            texture_complexity: complexity,
            watercolor: p.watercolor,
            mixing: p.mixing,
            airbrush: p.airbrush,
            stabilization: p.stabilization,
            canvas_mp: p.canvas_mp,
            layers: p.layers,
        },
    measured_ms,
        baseline_ms,
        relative_to_default: (ratio * 100.0).round() / 100.0,
        score,
        level,
        threads,
        workload_size: size,
        passes,
        factors,
        recommendations: recs,
        note: "这是按笔刷参数运行的真实参考内核实测（多核 5×5 整数混合、按参数缩放尺寸/遍数），评分相对同机现场测得的默认中等笔刷（200px / 256 纹理 / 复杂度 2）计算；不是优动漫 / CSP 内部计时，也不会改变原始笔触效果。".into(),
    }
}

pub fn run_benchmark(width: usize, height: usize, runs: usize) -> BenchReport {
    let w = width.clamp(256, 4096);
    let h = height.clamp(256, 4096);
    let runs = runs.clamp(1, 6);
    let src = generate_src(w, h);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 16);
    let (cpu_single, cpu_multi, single_out, multi_out) = run_cpu_bench(&src, w, h, threads, runs);
    let cs_single = fnv1a(&single_out);
    let cs_multi = fnv1a(&multi_out);
    let exact_multi = cs_single == cs_multi;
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
            // 预热一次，排除首次着色器/驱动初始化。
            let warm = unsafe { gpu.run_once(&src, w, h, h, h) };
            match warm {
                Ok((warm_out, _)) => {
                    let mut gpu_ok = true;
                    exact_gpu = fnv1a(&warm_out) == cs_single;
                    let mut times = Vec::new();
                    for _ in 0..runs {
                        match unsafe { gpu.run_once(&src, w, h, h, h) } {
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

                    // CPU + GPU 混合：GPU 处理上半画布，CPU 多线程同时处理下半画布。
                    if gpu_ok {
                        let split = (h / 2).max(8).min(h - 8);
                        // 上传上半画布 + 2 行邻域，避免边界行在 GPU 里越界读成 0。
                        let input_rows = (split + 2).min(h);
                        let top_n = w * input_rows;
                        let top_src = &src[..top_n];
                        let src_full: &[u32] = &src;
                        let chunk = 8usize;
                        let next = AtomicUsize::new(split);
                        let mut h_times = Vec::new();
                        let mut h_ok = true;
                        let mut h_exact = true;
                        for run_idx in 0..=runs {
                            // run_idx == 0 为预热，不计入计时。
                            let t0 = if run_idx == 0 { None } else { Some(Instant::now()) };
                            let mut bottom = vec![0u32; w * h];
                            let bottom_ptr = SendPtr(bottom.as_mut_ptr());
                            next.store(split, Ordering::Relaxed);
                            let gpu_result: Result<Vec<u32>, String> = std::thread::scope(|s| {
                                for _ in 0..threads {
                                    let next_ref = &next;
                                    let ptr = bottom_ptr;
                                    s.spawn(move || loop {
                                        let y0 = next_ref.fetch_add(chunk, Ordering::Relaxed);
                                        if y0 >= h {
                                            break;
                                        }
                                        let y1 = (y0 + chunk).min(h);
                                        for y in y0..y1 {
                                            let base = y * w;
                                            for x in 0..w {
                                                let v = compute_pixel(src_full, w, h, x, y);
                                                unsafe {
                                                    ptr.write(base + x, v);
                                                }
                                            }
                                        }
                                    });
                                }
                                // 主线程同时提交 GPU 上半部分任务。
                                unsafe { gpu.run_once(top_src, w, h, split, input_rows) }.map(|(out, _)| out)
                            });
                            match gpu_result {
                                Ok(top_out) => {
                                    bottom[..top_out.len()].copy_from_slice(&top_out);
                                    let ok = fnv1a(&bottom) == cs_single;
                                    if !ok {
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
                Err(e) => {
                    gpu_error = e;
                }
            }
        }
        Err(e) => {
            gpu_error = e;
        }
    }

    let speedup_gpu = gpu_timing.as_ref().filter(|t| t.avg_ms > 0.0).map(|t| cpu_single.avg_ms / t.avg_ms);
    let speedup_hybrid = hybrid_timing.as_ref().filter(|t| t.avg_ms > 0.0).map(|t| cpu_single.avg_ms / t.avg_ms);
    let gpu_available_out = gpu_timing.is_some();

    BenchReport {
        ok: true,
        width: w,
        height: h,
        pixels: w * h,
        threads,
        runs,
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
        note: "独立参考内核（5×5 整数笔刷式混合）实测，用于评估本机多核/GPU 并行收益与验证数据一致性；不代表优动漫 / CSP 内部引擎耗时，也不会修改其文件。GPU 耗时包含上传、计算与回读。".into(),
    }
}

#[path = "bench_texture.rs"]
mod bench_texture;
pub use bench_texture::*;
use bench_texture::TEXTURE_BRUSH_PACKED;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_multi_matches_single_all_kinds() {
        let w = 128usize;
        let h = 128usize;
        let tw = 64usize;
        let src = generate_src(w, h);
        let tex = generate_texture(tw, tw);
        for mode in 0..5u32 {
            let passes = match mode { 2 => 2, 3 => 3, 4 => 2, _ => 1 };
            let mut single = vec![0u32; w * h];
            texture_rows(&src, &tex, &mut single, w, h, tw, tw, mode, passes, 0, h);
            let multi = texture_multi(&src, &tex, w, h, tw, tw, 4, mode, passes, (0, h));
            assert_eq!(fnv1a(&single), fnv1a(&multi), "mode {mode} 多线程结果必须逐位一致");
        }
    }
}
//! Optional wgpu compute path for painting scaled ARGB32 surfaces.
//! Reproduces Cairo's fixed-point sampling in WGSL into a Cairo surface;
//! `TINSHELL_GPU_IMAGES=0` disables it, `=all` drops the size threshold.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Wake, Waker};

use cairo::{Format, ImageSurface, Matrix};

use crate::{Canvas, Rect};

/// Environment switch for the GPU image sampling path.
const GPU_IMAGES_ENV: &str = "TINSHELL_GPU_IMAGES";
const SHADER_SOURCE: &str = include_str!("gpu_image.wgsl");
const MIN_SOURCE_PIXELS: i64 = 512 * 512;
const MAX_TEMP_PIXELS: i64 = 16 * 1024 * 1024;
const PARAMS_BYTES: u64 = 8192;
const WORKGROUP_SIZE: u32 = 128;
const TABLE_OFFSET: usize = 32;

#[derive(Debug, Clone, Copy)]
struct Affine {
    xx: f64,
    xy: f64,
    x0: f64,
    yx: f64,
    yy: f64,
    y0: f64,
}

impl Affine {
    fn from_matrix(matrix: Matrix) -> Self {
        Self {
            xx: matrix.xx(),
            xy: matrix.xy(),
            x0: matrix.x0(),
            yx: matrix.yx(),
            yy: matrix.yy(),
            y0: matrix.y0(),
        }
    }

    fn translate(self, tx: f64, ty: f64) -> Self {
        Self {
            x0: self.x0 + self.xx * tx + self.xy * ty,
            y0: self.y0 + self.yx * tx + self.yy * ty,
            ..self
        }
    }

    fn invert(self) -> Option<Self> {
        if self.xy == 0.0 && self.yx == 0.0 {
            if self.xx == 0.0 || self.yy == 0.0 {
                return None;
            }
            let xx = 1.0 / self.xx;
            let yy = 1.0 / self.yy;
            return Some(Self {
                xx,
                xy: 0.0,
                x0: -self.x0 * xx,
                yx: 0.0,
                yy,
                y0: -self.y0 * yy,
            });
        }
        let det = self.xx * self.yy - self.xy * self.yx;
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        Some(Self {
            xx: self.yy / det,
            xy: -self.xy / det,
            x0: -(self.yy * self.x0 - self.xy * self.y0) / det,
            yx: -self.yx / det,
            yy: self.xx / det,
            y0: -(-self.yx * self.x0 + self.xx * self.y0) / det,
        })
    }

    fn transform_point(self, x: f64, y: f64) -> (f64, f64) {
        (
            self.xx * x + self.xy * y + self.x0,
            self.yx * x + self.yy * y + self.y0,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    Off,
    LargeSources,
    All,
}

fn parse_gate(value: Option<&str>) -> Gate {
    match value.map(str::trim) {
        None => Gate::LargeSources,
        Some("all") => Gate::All,
        Some("0" | "off" | "false" | "no" | "disabled") => Gate::Off,
        Some("1" | "true" | "on" | "yes") => Gate::LargeSources,
        Some(_) => Gate::Off,
    }
}

fn gate() -> Gate {
    parse_gate(std::env::var(GPU_IMAGES_ENV).ok().as_deref())
}

fn fixed_from_double(value: f64, magic: f64) -> i32 {
    let bits = (value + magic).to_bits();
    (bits & 0xffff_ffff) as u32 as i32
}

fn fixed_16_16(value: f64) -> i32 {
    fixed_from_double(value, 103_079_215_104.0)
}

fn fixed_8(value: f64) -> i32 {
    fixed_from_double(value, 26_388_279_066_624.0)
}

fn has_unity_scale(matrix: Affine) -> bool {
    let within = |a: f64, b: f64| (a - b).abs() < 1.0 / 256.0;
    if within(matrix.xy, 0.0) && within(matrix.yx, 0.0) {
        within(matrix.xx.abs(), 1.0) && within(matrix.yy.abs(), 1.0)
    } else if within(matrix.xx, 0.0) && within(matrix.yy, 0.0) {
        within(matrix.xy.abs(), 1.0) && within(matrix.yx.abs(), 1.0)
    } else {
        false
    }
}

fn is_pixel_exact(matrix: Affine) -> bool {
    has_unity_scale(matrix) && (fixed_8(matrix.x0) & 0xff) == 0 && (fixed_8(matrix.y0) & 0xff) == 0
}

fn use_bilinear(x: f64, y: f64, translation: f64) -> bool {
    let h = x * x + y * y;
    if h < 1.0 / (0.75 * 0.75) {
        return true;
    }
    h > 3.99 && h < 4.01 && fixed_8(x * y) == 0 && (fixed_8(translation) & 0xff) == 0
}

fn transform_point(matrix: &[i32; 6], vx: i32, vy: i32) -> (i32, i32) {
    let m00 = i64::from(matrix[0]);
    let m01 = i64::from(matrix[1]);
    let m02 = i64::from(matrix[2]);
    let m10 = i64::from(matrix[3]);
    let m11 = i64::from(matrix[4]);
    let m12 = i64::from(matrix[5]);
    let hi0 = m00 * i64::from(vx >> 16) + m01 * i64::from(vy >> 16) + m02;
    let lo0 = m00 * i64::from(vx & 0xffff) + m01 * i64::from(vy & 0xffff);
    let hi1 = m10 * i64::from(vx >> 16) + m11 * i64::from(vy >> 16) + m12;
    let lo1 = m10 * i64::from(vx & 0xffff) + m11 * i64::from(vy & 0xffff);
    (
        (hi0 + ((lo0 + 0x8000) >> 16)) as i32,
        (hi1 + ((lo1 + 0x8000) >> 16)) as i32,
    )
}

/// Reproduce Cairo's `_cairo_matrix_to_pixman_matrix_offset` for an
/// axis-aligned device-to-pattern transform.
fn cairo_pixman_transform(t: Affine, xc: f64, yc: f64) -> ([i32; 6], i32, i32) {
    let mut m = t;
    let mut ix = 0i32;
    let mut iy = 0i32;
    if t.x0 != 0.0 || t.y0 != 0.0 {
        let mut tx = t.x0;
        let mut ty = t.y0;
        let mut norm = tx.abs().max(ty.abs());
        for i in [-1.0, 1.0] {
            for j in [-1.0, 1.0] {
                let den = (t.xx + i) * (t.yy + j) - t.xy * t.yx;
                if den.abs() < f64::EPSILON {
                    continue;
                }
                let x = (t.y0 * t.xy - t.x0 * (t.yy + j)) / den;
                let y = (t.x0 * t.yx - t.y0 * (t.xx + i)) / den;
                let candidate = x.abs().max(y.abs());
                if norm > candidate {
                    norm = candidate;
                    tx = x;
                    ty = y;
                }
            }
        }
        tx = tx.floor();
        ty = ty.floor();
        ix = (-tx) as i32;
        iy = (-ty) as i32;
        m = t.translate(tx, ty);
    }
    let mut matrix = [
        fixed_16_16(m.xx),
        fixed_16_16(m.xy),
        fixed_16_16(m.x0),
        fixed_16_16(m.yx),
        fixed_16_16(m.yy),
        fixed_16_16(m.y0),
    ];
    if has_unity_scale(m) {
        return (matrix, ix, iy);
    }
    let Some(inv) = m.invert() else {
        return (matrix, ix, iy);
    };
    for _ in 0..5 {
        let vx = fixed_16_16(xc);
        let vy = fixed_16_16(yc);
        let (px, py) = transform_point(&matrix, vx, vy);
        let x = f64::from(px) / 65536.0;
        let y = f64::from(py) / 65536.0;
        let (x2, y2) = inv.transform_point(x, y);
        let ex = x2 - xc;
        let ey = y2 - yc;
        let dx = fixed_16_16(m.xx * ex + m.xy * ey);
        let dy = fixed_16_16(m.yx * ex + m.yy * ey);
        matrix[2] -= dx;
        matrix[5] -= dy;
        if dx == 0 && dy == 0 {
            break;
        }
    }
    (matrix, ix, iy)
}

fn box_kernel(x: f64, r: f64) -> f64 {
    let cap = r.min(1.0);
    let left = (r + 1.0) / 2.0 - x;
    let right = (r + 1.0) / 2.0 + x;
    cap.min(left).min(right).max(0.0)
}

fn box_width(r: f64) -> i32 {
    if r < 1.0 { 2 } else { (r + 1.0).ceil() as i32 }
}

fn axis_filter(scale: f64) -> (Vec<i32>, i32, i32, i32) {
    let width = box_width(scale);
    let mut subsample = 0i32;
    if width > 1 {
        while scale * f64::from(1i32 << subsample) <= 128.0 {
            subsample += 1;
        }
    }
    let phases = 1usize << subsample;
    let mut table = Vec::with_capacity(phases * width as usize);
    if width <= 1 {
        table.resize(phases, 65536);
    } else {
        let step = 1.0 / phases as f64;
        for phase in 0..phases {
            let frac = (phase as f64 + 0.5) * step;
            let x1 = (frac - f64::from(width) / 2.0 - 0.5).ceil() - frac + 0.5;
            let mut row = Vec::with_capacity(width as usize);
            let mut total = 0.0f64;
            for j in 0..width {
                let value = box_kernel(x1 + f64::from(j), scale);
                total += value;
                row.push((value * 65536.0) as i32);
            }
            let inv_total = 1.0 / total;
            let mut new_total = 0i32;
            for entry in &mut row {
                *entry = (f64::from(*entry) * inv_total) as i32;
                new_total += *entry;
            }
            row[width as usize / 2] += 65536 - new_total;
            table.extend_from_slice(&row);
        }
    }
    let offset = ((width << 16) - 65536) >> 1;
    (table, width, subsample, offset)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Bilinear,
    Convolve,
}

struct SamplerParams {
    filter: Filter,
    header: Vec<i32>,
    table: Vec<i32>,
}

fn filter_axis_scale(scale: f64) -> f64 {
    if !scale.is_finite() || scale >= 16.0 {
        16.0
    } else if scale < 1.0 / 0.75 {
        1.0
    } else {
        scale
    }
}

fn convolve_filter_tables(t: Affine, header: &mut [i32]) -> Vec<i32> {
    let dx = filter_axis_scale(t.xx.hypot(t.xy));
    let dy = filter_axis_scale(t.yx.hypot(t.yy));
    let (x_table, x_width, x_sub, x_off) = axis_filter(dx);
    let (y_table, y_width, y_sub, y_off) = axis_filter(dy);
    header[12] = x_width;
    header[13] = y_width;
    header[14] = x_sub;
    header[15] = y_sub;
    header[16] = x_off;
    header[17] = y_off;
    let mut table = Vec::new();
    table.extend_from_slice(&x_table);
    table.extend_from_slice(&y_table);
    table
}

/// Compute the fixed-point sampling plan for a device-to-pattern transform.
fn sampler_params(
    t: Affine,
    device_origin: (i32, i32),
    temp_size: (i32, i32),
    source_size: (i32, i32),
    center: (f64, f64),
    straight: bool,
) -> Option<SamplerParams> {
    if is_pixel_exact(t) {
        return None;
    }
    let filter = if use_bilinear(t.xx, t.xy, t.x0) && use_bilinear(t.yx, t.yy, t.y0) {
        Filter::Bilinear
    } else {
        Filter::Convolve
    };
    let (matrix, ix, iy) = cairo_pixman_transform(t, center.0, center.1);
    if matrix[1] != 0 || matrix[3] != 0 {
        return None;
    }
    let m00 = matrix[0];
    let m11 = matrix[4];
    let half_x = ((i64::from(m00) * 32768 + 0x8000) >> 16) as i32;
    let half_y = ((i64::from(m11) * 32768 + 0x8000) >> 16) as i32;
    let off_x = matrix[2].checked_add(half_x)?;
    let off_y = matrix[5].checked_add(half_y)?;
    let (x0, y0) = device_origin;
    let (width, height) = temp_size;
    let max_x = m00
        .checked_mul(x0.checked_add(ix)?.checked_add(width)?)?
        .checked_add(off_x)?;
    let min_x = m00.checked_mul(x0.checked_add(ix)?)?.checked_add(off_x)?;
    let max_y = m11
        .checked_mul(y0.checked_add(iy)?.checked_add(height)?)?
        .checked_add(off_y)?;
    let min_y = m11.checked_mul(y0.checked_add(iy)?)?.checked_add(off_y)?;
    let limit = i32::MAX - 0x20000;
    for value in [min_x, max_x, min_y, max_y] {
        if value.abs() >= limit {
            return None;
        }
    }
    let mut header = vec![0i32; TABLE_OFFSET];
    header[0] = x0;
    header[1] = y0;
    header[2] = width;
    header[3] = height;
    header[4] = source_size.0;
    header[5] = source_size.1;
    header[6] = m00;
    header[7] = off_x;
    header[8] = m11;
    header[9] = off_y;
    header[10] = ix;
    header[11] = iy;
    header[18] = i32::from(straight);
    let table = match filter {
        Filter::Bilinear => Vec::new(),
        Filter::Convolve => convolve_filter_tables(t, &mut header),
    };
    Some(SamplerParams {
        filter,
        header,
        table,
    })
}

fn pop_error_scopes(device: &wgpu::Device) -> bool {
    let internal = block_on(device.pop_error_scope());
    let out_of_memory = block_on(device.pop_error_scope());
    let validation = block_on(device.pop_error_scope());
    internal.is_none() && out_of_memory.is_none() && validation.is_none()
}

#[derive(Clone, Copy)]
enum RunSource<'a> {
    Surface(&'a ImageSurface),
    Rgba {
        width: i32,
        height: i32,
        bytes: &'a [u8],
    },
}

impl RunSource<'_> {
    fn dimensions(self) -> (i32, i32) {
        match self {
            Self::Surface(surface) => (surface.width(), surface.height()),
            Self::Rgba { width, height, .. } => (width, height),
        }
    }
}

struct DeviceState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    bilinear: wgpu::ComputePipeline,
    convolve: wgpu::ComputePipeline,
    input: Option<wgpu::Buffer>,
    output: Option<wgpu::Buffer>,
    readback: Option<wgpu::Buffer>,
    params: wgpu::Buffer,
    params_bytes: Vec<u8>,
    bind_group: Option<wgpu::BindGroup>,
    faulted: Arc<AtomicBool>,
    #[cfg(test)]
    bind_groups_created: u64,
}

impl DeviceState {
    fn new_guarded() -> Option<Self> {
        Self::new_with_shader_guarded(wgpu::Backends::VULKAN, SHADER_SOURCE)
    }

    fn new_with_shader_guarded(
        backends: wgpu::Backends,
        shader_source: &'static str,
    ) -> Option<Self> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::new_with_shader(backends, shader_source)
        }))
        .ok()
        .flatten()
    }

    fn new_with_shader(backends: wgpu::Backends, shader_source: &'static str) -> Option<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .ok()?;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("tinshell-gpu-image"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .ok()?;
        let faulted = Arc::new(AtomicBool::new(false));
        let handler_faulted = Arc::clone(&faulted);
        device.on_uncaptured_error(Arc::new(move |error| {
            handler_faulted.store(true, Ordering::Release);
            eprintln!("[gpu-images] device error, using Cairo: {error}");
        }));
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        device.push_error_scope(wgpu::ErrorFilter::Internal);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tinshell-gpu-image"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tinshell-gpu-image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tinshell-gpu-image"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let make_pipeline = |entry: &'static str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let bilinear = make_pipeline("bilinear");
        let convolve = make_pipeline("convolve");
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tinshell-gpu-image-params"),
            size: PARAMS_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !pop_error_scopes(&device) || faulted.load(Ordering::Acquire) {
            return None;
        }
        Some(Self {
            device,
            queue,
            layout,
            bilinear,
            convolve,
            input: None,
            output: None,
            readback: None,
            params,
            params_bytes: Vec::new(),
            bind_group: None,
            faulted,
            #[cfg(test)]
            bind_groups_created: 0,
        })
    }

    fn ensure_buffer(
        device: &wgpu::Device,
        slot: &mut Option<wgpu::Buffer>,
        len: u64,
        usage: wgpu::BufferUsages,
        label: &str,
    ) -> bool {
        let needed = len.max(4096).div_ceil(4) * 4;
        let needs_new = slot.as_ref().is_none_or(|buffer| buffer.size() < needed);
        if needs_new {
            *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: needed,
                usage,
                mapped_at_creation: false,
            }));
        }
        needs_new
    }

    fn run(
        &mut self,
        source: RunSource<'_>,
        params: &SamplerParams,
        temp_width: i32,
        temp_height: i32,
    ) -> Option<Vec<u8>> {
        if self.faulted.load(Ordering::Acquire) {
            return None;
        }
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let result = self.run_scoped(source, params, temp_width, temp_height);
        let scoped_ok = pop_error_scopes(&self.device);
        if !scoped_ok || self.faulted.load(Ordering::Acquire) {
            self.faulted.store(true, Ordering::Release);
            return None;
        }
        result
    }

    fn source_extents(
        source: RunSource<'_>,
        temp_width: i32,
        temp_height: i32,
    ) -> Option<(u64, u64)> {
        let (source_width, source_height) = source.dimensions();
        if source_width <= 0 || source_height <= 0 {
            return None;
        }
        let source_len = (source_width as u64)
            .checked_mul(source_height as u64)?
            .checked_mul(4)?;
        if source_len == 0 {
            return None;
        }
        if let RunSource::Surface(surface) = source
            && surface.stride() as u64 != source_width as u64 * 4
        {
            return None;
        }
        let output_len = (temp_width as u64)
            .checked_mul(temp_height as u64)?
            .checked_mul(4)?;
        Some((source_len, output_len))
    }

    fn allocate_buffers(&mut self, source_len: u64, output_len: u64) -> (bool, bool) {
        let input_reallocated = Self::ensure_buffer(
            &self.device,
            &mut self.input,
            source_len,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            "tinshell-gpu-image-input",
        );
        let output_reallocated = Self::ensure_buffer(
            &self.device,
            &mut self.output,
            output_len,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            "tinshell-gpu-image-output",
        );
        Self::ensure_buffer(
            &self.device,
            &mut self.readback,
            output_len,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            "tinshell-gpu-image-readback",
        );
        (input_reallocated, output_reallocated)
    }

    fn upload_params(&mut self, params: &SamplerParams) {
        let params_len = (params.header.len() + params.table.len()) * 4;
        self.params_bytes.clear();
        self.params_bytes.reserve(params_len);
        for value in params.header.iter().chain(params.table.iter()) {
            self.params_bytes.extend_from_slice(&value.to_le_bytes());
        }
        self.queue.write_buffer(&self.params, 0, &self.params_bytes);
    }

    fn upload_source(&self, source: RunSource<'_>, source_len: u64) -> bool {
        let Some(input) = self.input.as_ref() else {
            return false;
        };
        let mut write_ok = false;
        match source {
            RunSource::Surface(surface) => {
                if surface
                    .with_data(|data| {
                        if data.len() >= source_len as usize {
                            self.queue
                                .write_buffer(input, 0, &data[..source_len as usize]);
                            write_ok = true;
                        }
                    })
                    .is_err()
                {
                    return false;
                }
            }
            RunSource::Rgba { bytes, .. } => {
                if bytes.len() >= source_len as usize {
                    self.queue
                        .write_buffer(input, 0, &bytes[..source_len as usize]);
                    write_ok = true;
                }
            }
        }
        write_ok
    }

    fn ensure_bind_group(&mut self, input_reallocated: bool, output_reallocated: bool) {
        if self.bind_group.is_some() && !input_reallocated && !output_reallocated {
            return;
        }
        let (Some(input), Some(output)) = (self.input.as_ref(), self.output.as_ref()) else {
            return;
        };
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tinshell-gpu-image"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params.as_entire_binding(),
                },
            ],
        });
        self.bind_group = Some(bind_group);
        #[cfg(test)]
        {
            self.bind_groups_created += 1;
        }
    }

    fn dispatch(
        &self,
        bind_group: &wgpu::BindGroup,
        filter: Filter,
        temp_width: i32,
        temp_height: i32,
        output_len: u64,
    ) -> Option<Vec<u8>> {
        let output = self.output.as_ref()?;
        let readback = self.readback.as_ref()?;
        let pixels = u32::try_from(i64::from(temp_width) * i64::from(temp_height)).ok()?;
        let groups = pixels.div_ceil(WORKGROUP_SIZE);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tinshell-gpu-image"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("tinshell-gpu-image"),
                timestamp_writes: None,
            });
            pass.set_pipeline(match filter {
                Filter::Bilinear => &self.bilinear,
                Filter::Convolve => &self.convolve,
            });
            pass.set_bind_group(0, bind_group, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        encoder.copy_buffer_to_buffer(output, 0, readback, 0, output_len);
        self.queue.submit([encoder.finish()]);
        let slice = readback.slice(..output_len);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        receiver.recv().ok()?.ok()?;
        let mapped = slice.get_mapped_range();
        let bytes = mapped.to_vec();
        drop(mapped);
        readback.unmap();
        Some(bytes)
    }

    fn run_scoped(
        &mut self,
        source: RunSource<'_>,
        params: &SamplerParams,
        temp_width: i32,
        temp_height: i32,
    ) -> Option<Vec<u8>> {
        let (source_len, output_len) = Self::source_extents(source, temp_width, temp_height)?;
        let (input_reallocated, output_reallocated) = self.allocate_buffers(source_len, output_len);
        self.input.as_ref()?;
        self.output.as_ref()?;
        self.readback.as_ref()?;
        self.upload_params(params);
        if !self.upload_source(source, source_len) {
            return None;
        }
        self.ensure_bind_group(input_reallocated, output_reallocated);
        let bind_group = self.bind_group.as_ref()?;
        self.dispatch(
            bind_group,
            params.filter,
            temp_width,
            temp_height,
            output_len,
        )
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(std::sync::Arc::new(ThreadWaker(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

static GPU: OnceLock<Option<Mutex<DeviceState>>> = OnceLock::new();
static WARMING: AtomicBool = AtomicBool::new(false);

fn device_state() -> Option<&'static Mutex<DeviceState>> {
    if WARMING.load(Ordering::Acquire) {
        return GPU.get().and_then(Option::as_ref);
    }
    GPU.get_or_init(|| DeviceState::new_guarded().map(Mutex::new))
        .as_ref()
}

struct WarmingGuard;

impl Drop for WarmingGuard {
    fn drop(&mut self) {
        WARMING.store(false, Ordering::Release);
    }
}

fn warm_gpu_images_for(gate: Gate) -> bool {
    if gate == Gate::Off || GPU.get().is_some() {
        return false;
    }
    if WARMING.swap(true, Ordering::AcqRel) {
        return false;
    }
    let spawned = std::thread::Builder::new()
        .name("gpu-image-warm".to_string())
        .spawn(|| {
            let _guard = WarmingGuard;
            let state = DeviceState::new_guarded().map(Mutex::new);
            if state.is_none() {
                eprintln!("[gpu-images] unavailable, using Cairo image scaling");
            }
            let _ = GPU.set(state);
        });
    if spawned.is_err() {
        WARMING.store(false, Ordering::Release);
        return false;
    }
    true
}

/// Start background wgpu device initialization so the first eligible image does
/// not pay device creation on a frame deadline. Returns true when a warm-up was
/// started; disabled gates do nothing.
pub fn warm_gpu_images() -> bool {
    warm_gpu_images_for(gate())
}

fn gate_allows(gate: Gate, pixels: i64) -> bool {
    match gate {
        Gate::Off => false,
        Gate::LargeSources => pixels >= MIN_SOURCE_PIXELS,
        Gate::All => true,
    }
}

fn region_pattern_matrix(source: Rect, dest: Rect) -> Matrix {
    let sx = source.width / dest.width;
    let sy = source.height / dest.height;
    Matrix::new(
        sx,
        0.0,
        0.0,
        sy,
        source.x - dest.x * sx,
        source.y - dest.y * sy,
    )
}

pub(crate) fn try_paint_region(
    canvas: &Canvas,
    surface: &ImageSurface,
    source: Rect,
    dest: Rect,
    alpha: f64,
) -> bool {
    if !gate_allows(
        gate(),
        i64::from(surface.width()) * i64::from(surface.height()),
    ) {
        return false;
    }
    try_paint_region_with(canvas, surface, source, dest, alpha, |_| true)
}

pub(crate) fn try_paint_region_matrix(
    canvas: &Canvas,
    surface: &ImageSurface,
    pattern_matrix: Matrix,
    dest: Rect,
    alpha: f64,
) -> bool {
    if !gate_allows(
        gate(),
        i64::from(surface.width()) * i64::from(surface.height()),
    ) {
        return false;
    }
    try_paint_region_matrix_with(canvas, surface, pattern_matrix, dest, alpha, |_| true)
}

pub(crate) fn try_paint_straight_region(
    canvas: &Canvas,
    width: u32,
    height: u32,
    rgba: &[u8],
    dest: Rect,
    alpha: f64,
) -> bool {
    if !gate_allows(gate(), i64::from(width) * i64::from(height)) {
        return false;
    }
    try_paint_straight_region_with(canvas, width, height, rgba, dest, alpha, |_| true)
}

fn try_paint_region_with(
    canvas: &Canvas,
    surface: &ImageSurface,
    source: Rect,
    dest: Rect,
    alpha: f64,
    allow: impl FnOnce(&SamplerParams) -> bool,
) -> bool {
    if dest.width <= 0.0 || dest.height <= 0.0 {
        return false;
    }
    let pattern_matrix = region_pattern_matrix(source, dest);
    try_paint_region_matrix_with(canvas, surface, pattern_matrix, dest, alpha, allow)
}

fn try_paint_region_matrix_with(
    canvas: &Canvas,
    surface: &ImageSurface,
    pattern_matrix: Matrix,
    dest: Rect,
    alpha: f64,
    allow: impl FnOnce(&SamplerParams) -> bool,
) -> bool {
    if surface.format() != Format::ARgb32 {
        return false;
    }
    try_paint_source_with(
        canvas,
        PaintSource::Surface(surface),
        pattern_matrix,
        dest,
        alpha,
        allow,
        false,
    )
}

fn try_paint_straight_region_with(
    canvas: &Canvas,
    width: u32,
    height: u32,
    rgba: &[u8],
    dest: Rect,
    alpha: f64,
    allow: impl FnOnce(&SamplerParams) -> bool,
) -> bool {
    let Some(source_width) = i32::try_from(width).ok() else {
        return false;
    };
    let Some(source_height) = i32::try_from(height).ok() else {
        return false;
    };
    if source_width <= 0 || source_height <= 0 {
        return false;
    }
    let Some(source_len) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return false;
    };
    if rgba.len() < source_len || dest.width <= 0.0 || dest.height <= 0.0 {
        return false;
    }
    let source = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let pattern_matrix = region_pattern_matrix(source, dest);
    try_paint_source_with(
        canvas,
        PaintSource::Straight {
            width: source_width,
            height: source_height,
            rgba,
        },
        pattern_matrix,
        dest,
        alpha,
        allow,
        true,
    )
}

enum PaintSource<'a> {
    Surface(&'a ImageSurface),
    Straight {
        width: i32,
        height: i32,
        rgba: &'a [u8],
    },
}

impl<'a> PaintSource<'a> {
    fn dimensions(&self) -> (i32, i32) {
        match self {
            Self::Surface(surface) => (surface.width(), surface.height()),
            Self::Straight { width, height, .. } => (*width, *height),
        }
    }

    fn into_run_source(self) -> RunSource<'a> {
        match self {
            Self::Surface(surface) => RunSource::Surface(surface),
            Self::Straight {
                width,
                height,
                rgba,
            } => RunSource::Rgba {
                width,
                height,
                bytes: rgba,
            },
        }
    }
}

struct PaintPlan {
    ctm: Matrix,
    transform: Affine,
    origin: (i32, i32),
    size: (i32, i32),
    center: (f64, f64),
}

fn plan_paint(cr: &cairo::Context, pattern_matrix: Matrix, dest: Rect) -> Option<PaintPlan> {
    let ctm = cr.matrix();
    if ctm.xy() != 0.0
        || ctm.yx() != 0.0
        || ctm.xx() <= 0.0
        || ctm.yy() <= 0.0
        || !ctm.xx().is_finite()
        || !ctm.yy().is_finite()
    {
        return None;
    }
    let inv_ctm = ctm.try_invert().ok()?;
    let transform = Affine::from_matrix(Matrix::multiply(&inv_ctm, &pattern_matrix));
    let (device_x0, device_y0) = transform_point_plain(&ctm, dest.x, dest.y);
    let (device_x1, device_y1) =
        transform_point_plain(&ctm, dest.x + dest.width, dest.y + dest.height);
    let (left, right) = (device_x0.min(device_x1), device_x0.max(device_x1));
    let (top, bottom) = (device_y0.min(device_y1), device_y0.max(device_y1));
    let x0 = left.floor() as i32;
    let y0 = top.floor() as i32;
    let x1 = right.ceil() as i32;
    let y1 = bottom.ceil() as i32;
    let temp_width = x1 - x0;
    let temp_height = y1 - y0;
    if temp_width <= 0 || temp_height <= 0 {
        return None;
    }
    if i64::from(temp_width) * i64::from(temp_height) > MAX_TEMP_PIXELS {
        return None;
    }
    // Cairo converts the pattern matrix relative to the integer extents of
    // the clipped painted area, which can differ from the fractional rect.
    let (cx0, cy0, cx1, cy1) = cr.clip_extents().unwrap_or((left, top, right, bottom));
    let (clip_x0, clip_y0) = transform_point_plain(&ctm, cx0, cy0);
    let (clip_x1, clip_y1) = transform_point_plain(&ctm, cx1, cy1);
    let (clip_left, clip_right) = (clip_x0.min(clip_x1), clip_x0.max(clip_x1));
    let (clip_top, clip_bottom) = (clip_y0.min(clip_y1), clip_y0.max(clip_y1));
    let ext_left = left.max(clip_left).floor() as i32;
    let ext_right = right.min(clip_right).ceil() as i32;
    let ext_top = top.max(clip_top).floor() as i32;
    let ext_bottom = bottom.min(clip_bottom).ceil() as i32;
    let center = (
        f64::from(ext_left + ext_right) * 0.5,
        f64::from(ext_top + ext_bottom) * 0.5,
    );
    Some(PaintPlan {
        ctm,
        transform,
        origin: (x0, y0),
        size: (temp_width, temp_height),
        center,
    })
}

fn run_paint(source: PaintSource<'_>, params: &SamplerParams, size: (i32, i32)) -> Option<Vec<u8>> {
    let state = device_state()?;
    let mut state = state.lock().ok()?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.run(source.into_run_source(), params, size.0, size.1)
    }))
    .ok()
    .flatten()
}

fn composite_region(
    canvas: &Canvas,
    plan: &PaintPlan,
    dest: Rect,
    alpha: f64,
    bytes: &[u8],
) -> bool {
    let Ok(mut temp) = ImageSurface::create(Format::ARgb32, plan.size.0, plan.size.1) else {
        return false;
    };
    {
        let Ok(mut data) = temp.data() else {
            return false;
        };
        if data.len() < bytes.len() {
            return false;
        }
        data[..bytes.len()].copy_from_slice(bytes);
    }
    temp.mark_dirty();
    let pattern = cairo::SurfacePattern::create(&temp);
    pattern.set_extend(cairo::Extend::Pad);
    pattern.set_filter(cairo::Filter::Good);
    // A 1/256 pixel nudge keeps Cairo on its generic transformed-source
    // compositing path (matching a scaled pattern's mask rounding) while
    // pixman's 7-bit bilinear weight stays zero, so pixels copy exactly.
    const PATH_NUDGE: f64 = 1.0 / 256.0;
    let ctm = plan.ctm;
    pattern.set_matrix(Matrix::new(
        ctm.xx(),
        ctm.yx(),
        ctm.xy(),
        ctm.yy(),
        ctm.x0() - f64::from(plan.origin.0) + PATH_NUDGE,
        ctm.y0() - f64::from(plan.origin.1) + PATH_NUDGE,
    ));
    crate::image::paint_pattern(canvas, &pattern, dest, alpha);
    true
}

fn try_paint_source_with(
    canvas: &Canvas,
    source: PaintSource<'_>,
    pattern_matrix: Matrix,
    dest: Rect,
    alpha: f64,
    allow: impl FnOnce(&SamplerParams) -> bool,
    straight: bool,
) -> bool {
    let (source_width, source_height) = source.dimensions();
    if source_width <= 0 || source_height <= 0 {
        return false;
    }
    let Some(plan) = plan_paint(canvas.context(), pattern_matrix, dest) else {
        return false;
    };
    let Some(params) = sampler_params(
        plan.transform,
        plan.origin,
        plan.size,
        (source_width, source_height),
        plan.center,
        straight,
    ) else {
        return false;
    };
    if !allow(&params) {
        return false;
    }
    let Some(bytes) = run_paint(source, &params, plan.size) else {
        return false;
    };
    composite_region(canvas, &plan, dest, alpha, &bytes)
}

fn transform_point_plain(matrix: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (
        matrix.xx() * x + matrix.xy() * y + matrix.x0(),
        matrix.yx() * x + matrix.yy() * y + matrix.y0(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_surface(width: i32, height: i32) -> ImageSurface {
        let stride = Format::ARgb32.stride_for_width(width as u32).unwrap();
        let mut data = vec![0u8; stride as usize * height as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = y as usize * stride as usize + x as usize * 4;
                let a = if (x * 7 + y * 3) % 11 == 0 {
                    128u8
                } else if (x + y) % 5 == 0 {
                    200
                } else {
                    255
                };
                let r = ((x * 13 + y * 5) % 256) as u8;
                let g = ((x * 3 + y * 17) % 256) as u8;
                let b = (((x * 11) ^ (y * 9)) % 256) as u8;
                let premultiply = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
                data[offset] = premultiply(b);
                data[offset + 1] = premultiply(g);
                data[offset + 2] = premultiply(r);
                data[offset + 3] = a;
            }
        }
        ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride).unwrap()
    }

    #[test]
    fn unsupported_surface_format_falls_back_to_cairo() {
        let surface = ImageSurface::create(Format::Rgb24, 24, 20).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            cr.set_source_rgba(0.2, 0.4, 0.8, 1.0);
            let _ = cr.paint();
        }
        surface.flush();
        let dest = Rect::new(2.0, 1.0, 16.0, 12.0);
        let source = Rect::new(0.0, 0.0, 24.0, 20.0);
        let paint = |gpu: bool| -> Vec<u8> {
            let (target, cr) = Canvas::new_surface(24, 20).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(crate::Paint::new(0.0, 0.0, 0.0, 0.0));
            if gpu {
                assert!(!try_paint_region_with(
                    &canvas,
                    &surface,
                    source,
                    dest,
                    1.0,
                    |_| true
                ));
                crate::image::paint_image_region(&canvas, &surface, source, dest, 1.0);
            } else {
                let sx = source.width / dest.width;
                let sy = source.height / dest.height;
                let pattern = cairo::SurfacePattern::create(&surface);
                pattern.set_extend(cairo::Extend::Pad);
                pattern.set_matrix(Matrix::new(
                    sx,
                    0.0,
                    0.0,
                    sy,
                    source.x - dest.x * sx,
                    source.y - dest.y * sy,
                ));
                crate::image::paint_pattern(&canvas, &pattern, dest, 1.0);
            }
            target.flush();
            let mut bytes = Vec::new();
            target
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        assert_eq!(paint(true), paint(false));
    }

    fn render(reference: bool, sw: i32, sh: i32, dest: Rect, scale: f64, alpha: f64) -> Vec<u8> {
        let surface = source_surface(sw, sh);
        let target_width = ((dest.x + dest.width) * scale + 4.0) as i32;
        let target_height = ((dest.y + dest.height) * scale + 4.0) as i32;
        let (target, cr) = Canvas::new_surface(target_width, target_height).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(crate::Paint::new(0.0, 0.0, 0.0, 0.0));
        cr.scale(scale, scale);
        let source = Rect::new(0.0, 0.0, f64::from(sw), f64::from(sh));
        if reference {
            let sx = source.width / dest.width;
            let sy = source.height / dest.height;
            let pattern = cairo::SurfacePattern::create(&surface);
            pattern.set_extend(cairo::Extend::Pad);
            pattern.set_matrix(Matrix::new(
                sx,
                0.0,
                0.0,
                sy,
                source.x - dest.x * sx,
                source.y - dest.y * sy,
            ));
            crate::image::paint_pattern(&canvas, &pattern, dest, alpha);
        } else {
            assert!(
                try_paint_region_with(&canvas, &surface, source, dest, alpha, |_| true),
                "GPU path declined"
            );
        }
        target.flush();
        let mut bytes = Vec::new();
        target
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    fn wait_for_device() -> Option<&'static Mutex<DeviceState>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            if let Some(state) = device_state() {
                return Some(state);
            }
            if !WARMING.load(Ordering::Acquire) && GPU.get().is_some() {
                return None;
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn gate_parses_default_enabled_off_and_all() {
        assert_eq!(parse_gate(None), Gate::LargeSources);
        assert_eq!(parse_gate(Some("1")), Gate::LargeSources);
        assert_eq!(parse_gate(Some("on")), Gate::LargeSources);
        assert_eq!(parse_gate(Some(" true ")), Gate::LargeSources);
        assert_eq!(parse_gate(Some("all")), Gate::All);
        for off in ["0", "off", "false", "no", "disabled", "unexpected"] {
            assert_eq!(parse_gate(Some(off)), Gate::Off, "value {off}");
        }
    }

    #[test]
    fn warm_up_initializes_the_device_in_the_background() {
        assert!(!warm_gpu_images_for(Gate::Off));
        warm_gpu_images_for(Gate::LargeSources);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while WARMING.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!WARMING.load(Ordering::Acquire), "warm-up did not finish");
        assert!(GPU.get().is_some(), "warm-up did not store a device state");
    }

    #[test]
    fn shader_failure_falls_back_to_cairo_without_panicking() {
        assert!(
            DeviceState::new_with_shader_guarded(wgpu::Backends::VULKAN, "not valid wgsl")
                .is_none()
        );
    }

    #[test]
    fn missing_adapter_returns_none_for_cairo_fallback() {
        assert!(
            DeviceState::new_with_shader_guarded(wgpu::Backends::empty(), SHADER_SOURCE).is_none()
        );
    }

    #[test]
    fn gpu_sampler_reuses_bind_group_for_unchanged_dimensions() {
        let Some(state) = wait_for_device() else {
            return;
        };
        let source = vec![255u8; 8 * 8 * 4];
        let source_rect = Rect::new(0.0, 0.0, 8.0, 8.0);
        let dest = Rect::new(0.0, 0.0, 6.0, 6.0);
        let transform = Affine::from_matrix(region_pattern_matrix(source_rect, dest));
        let params = sampler_params(transform, (0, 0), (6, 6), (8, 8), (3.0, 3.0), true)
            .expect("non-exact transform has sampler params");
        let run = RunSource::Rgba {
            width: 8,
            height: 8,
            bytes: &source,
        };
        let mut state = state.lock().unwrap();
        let first = state.run_scoped(run, &params, 6, 6).unwrap();
        let created = state.bind_groups_created;
        let second = state.run_scoped(run, &params, 6, 6).unwrap();
        assert_eq!(state.bind_groups_created, created);
        assert_eq!(first, second);
    }

    #[test]
    fn unsupported_transform_paints_the_same_pixels_as_cairo() {
        let surface = source_surface(80, 60);
        let dest = Rect::new(4.0, 3.0, 30.0, 20.0);
        let source = Rect::new(0.0, 0.0, 80.0, 60.0);
        let paint = |gpu: bool| -> Vec<u8> {
            let (target, cr) = Canvas::new_surface(60, 50).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(crate::Paint::new(0.0, 0.0, 0.0, 0.0));
            cr.translate(10.0, 8.0);
            cr.rotate(0.2);
            if gpu {
                assert!(!try_paint_region_with(
                    &canvas,
                    &surface,
                    source,
                    dest,
                    0.75,
                    |_| true
                ));
                crate::image::paint_image_region(&canvas, &surface, source, dest, 0.75);
            } else {
                let sx = source.width / dest.width;
                let sy = source.height / dest.height;
                let pattern = cairo::SurfacePattern::create(&surface);
                pattern.set_extend(cairo::Extend::Pad);
                pattern.set_matrix(Matrix::new(
                    sx,
                    0.0,
                    0.0,
                    sy,
                    source.x - dest.x * sx,
                    source.y - dest.y * sy,
                ));
                crate::image::paint_pattern(&canvas, &pattern, dest, 0.75);
            }
            target.flush();
            let mut bytes = Vec::new();
            target
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        assert_eq!(paint(true), paint(false));
    }

    #[test]
    fn gpu_sampling_matches_cairo_for_bilinear_and_box_downscales() {
        if wait_for_device().is_none() {
            return;
        }
        let cases = [
            (
                "box-live",
                1920,
                1080,
                Rect::new(0.0, 0.0, 640.0, 360.0),
                2.0,
                1.0,
            ),
            (
                "box-frac",
                1000,
                750,
                Rect::new(10.0, 5.0, 333.0, 250.0),
                2.0,
                1.0,
            ),
            ("up", 128, 96, Rect::new(3.0, 2.0, 320.0, 200.0), 2.0, 1.0),
            (
                "alpha",
                160,
                120,
                Rect::new(1.0, 1.0, 200.0, 150.0),
                2.0,
                0.5,
            ),
            (
                "box-frac-edge",
                400,
                300,
                Rect::new(0.5, 0.25, 133.0, 100.0),
                2.0,
                1.0,
            ),
        ];
        for (name, sw, sh, dest, scale, alpha) in cases {
            let reference = render(true, sw, sh, dest, scale, alpha);
            let gpu = render(false, sw, sh, dest, scale, alpha);
            let differences: Vec<usize> = reference
                .iter()
                .zip(gpu.iter())
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .map(|(index, _)| index)
                .collect();
            assert_eq!(
                differences.len(),
                0,
                "{name}: GPU and Cairo differ at {:?} ({:?} vs {:?})",
                &differences[..differences.len().min(4)],
                differences.first().map(|&i| reference[i]),
                differences.first().map(|&i| gpu[i]),
            );
        }
    }

    fn straight_rgba(width: i32, height: i32) -> Vec<u8> {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let a = if (x * 7 + y * 3) % 11 == 0 {
                    128u8
                } else if (x + y) % 5 == 0 {
                    200
                } else {
                    255
                };
                let r = ((x * 13 + y * 5) % 256) as u8;
                let g = ((x * 3 + y * 17) % 256) as u8;
                let b = (((x * 11) ^ (y * 9)) % 256) as u8;
                data.extend_from_slice(&[r, g, b, a]);
            }
        }
        data
    }

    fn premultiplied_rgba_surface(width: i32, height: i32, rgba: &[u8]) -> ImageSurface {
        let stride = Format::ARgb32.stride_for_width(width as u32).unwrap();
        let mut data = vec![0u8; stride as usize * height as usize];
        for index in 0..(width * height) as usize {
            let source = index * 4;
            let a = rgba[source + 3];
            let premultiply = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
            let (r, g, b) = (
                premultiply(rgba[source]),
                premultiply(rgba[source + 1]),
                premultiply(rgba[source + 2]),
            );
            let offset = index * 4;
            if cfg!(target_endian = "little") {
                data[offset] = b;
                data[offset + 1] = g;
                data[offset + 2] = r;
                data[offset + 3] = a;
            } else {
                data[offset] = a;
                data[offset + 1] = r;
                data[offset + 2] = g;
                data[offset + 3] = b;
            }
        }
        ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride).unwrap()
    }

    fn render_straight(gpu: bool, sw: i32, sh: i32, dest: Rect, scale: f64, alpha: f64) -> Vec<u8> {
        let rgba = straight_rgba(sw, sh);
        let surface = premultiplied_rgba_surface(sw, sh, &rgba);
        let target_width = ((dest.x + dest.width) * scale + 4.0) as i32;
        let target_height = ((dest.y + dest.height) * scale + 4.0) as i32;
        let (target, cr) = Canvas::new_surface(target_width, target_height).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(crate::Paint::new(0.0, 0.0, 0.0, 0.0));
        cr.scale(scale, scale);
        if gpu {
            assert!(
                try_paint_straight_region_with(
                    &canvas,
                    sw as u32,
                    sh as u32,
                    &rgba,
                    dest,
                    alpha,
                    |_| true,
                ),
                "straight GPU path declined"
            );
        } else {
            let source = Rect::new(0.0, 0.0, f64::from(sw), f64::from(sh));
            let pattern = cairo::SurfacePattern::create(&surface);
            pattern.set_extend(cairo::Extend::Pad);
            pattern.set_filter(cairo::Filter::Good);
            pattern.set_matrix(region_pattern_matrix(source, dest));
            crate::image::paint_pattern(&canvas, &pattern, dest, alpha);
        }
        target.flush();
        let mut bytes = Vec::new();
        target
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    #[test]
    fn straight_rgba_gpu_premultiply_matches_cpu_reference() {
        if wait_for_device().is_none() {
            return;
        }
        let cases = [
            (
                "straight-bilinear",
                640,
                480,
                Rect::new(3.0, 2.0, 500.0, 375.0),
                2.0,
                1.0,
            ),
            (
                "straight-convolve",
                640,
                480,
                Rect::new(5.0, 4.0, 333.0, 250.0),
                2.0,
                1.0,
            ),
            (
                "straight-convolve-noninteger",
                640,
                480,
                Rect::new(0.0, 0.0, 400.0, 300.0),
                1.0,
                1.0,
            ),
            (
                "straight-alpha",
                320,
                240,
                Rect::new(1.0, 1.0, 300.0, 225.0),
                2.0,
                0.5,
            ),
            (
                "straight-up",
                128,
                96,
                Rect::new(3.0, 2.0, 320.0, 200.0),
                2.0,
                1.0,
            ),
        ];
        for (name, sw, sh, dest, scale, alpha) in cases {
            let reference = render_straight(false, sw, sh, dest, scale, alpha);
            let gpu = render_straight(true, sw, sh, dest, scale, alpha);
            assert_eq!(reference, gpu, "{name}: premultiplied frame differs");
        }
    }

    #[test]
    fn gpu_still_matrix_matches_cairo_for_gtk_f32_scaling() {
        if wait_for_device().is_none() {
            return;
        }
        let surface = source_surface(600, 400);
        let cases = [
            (Rect::new(2.0, 1.0, 100.0, 60.0), 1.0, true),
            (Rect::new(2.5, 1.25, 160.0, 100.0), 1.0, true),
            (Rect::new(2.0, 1.0, 400.0, 267.0), 1.0, true),
            (Rect::new(2.0, 1.0, 400.5, 267.0), 1.0, true),
            (Rect::new(2.0, 1.0, 163.3, 107.7), 1.0, false),
            (Rect::new(2.0, 1.0, 163.3, 107.7), 1.0, true),
            (Rect::new(2.5, 1.25, 163.3, 107.7), 1.0, true),
            (Rect::new(12.5, 8.25, 247.0, 165.0), 1.0, true),
        ];
        for (dest, alpha, f32_matrix) in cases {
            let matrix = if f32_matrix {
                let scale_x = f64::from(surface.width() as f32 / dest.width as f32);
                let scale_y = f64::from(surface.height() as f32 / dest.height as f32);
                let origin_x = f64::from(dest.x as f32);
                let origin_y = f64::from(dest.y as f32);
                Matrix::new(
                    scale_x,
                    0.0,
                    0.0,
                    scale_y,
                    -origin_x * scale_x,
                    -origin_y * scale_y,
                )
            } else {
                region_pattern_matrix(
                    Rect::new(
                        0.0,
                        0.0,
                        f64::from(surface.width()),
                        f64::from(surface.height()),
                    ),
                    dest,
                )
            };
            let paint = |gpu: bool| -> Vec<u8> {
                let (target, cr) = Canvas::new_surface(900, 600).unwrap();
                let canvas = Canvas::new(&cr);
                canvas.clear(crate::Paint::new(0.0, 0.0, 0.0, 0.0));
                cr.scale(2.0, 2.0);
                cr.rectangle(0.0, 0.0, 450.0, 300.0);
                cr.clip();
                if gpu {
                    assert!(
                        try_paint_region_matrix_with(
                            &canvas,
                            &surface,
                            matrix,
                            dest,
                            alpha,
                            |_| true
                        ),
                        "still GPU path declined"
                    );
                } else {
                    let pattern = cairo::SurfacePattern::create(&surface);
                    pattern.set_extend(cairo::Extend::Pad);
                    pattern.set_filter(cairo::Filter::Good);
                    pattern.set_matrix(matrix);
                    crate::image::paint_pattern(&canvas, &pattern, dest, alpha);
                }
                target.flush();
                let mut bytes = Vec::new();
                target
                    .with_data(|data| bytes.extend_from_slice(data))
                    .unwrap();
                bytes
            };
            let reference = paint(false);
            let gpu = paint(true);
            if reference != gpu {
                let diffs: Vec<usize> = reference
                    .iter()
                    .zip(gpu.iter())
                    .enumerate()
                    .filter_map(|(index, (a, b))| (a != b).then_some(index))
                    .collect();
                let first = diffs[0];
                let coords: Vec<(usize, usize, u8, u8)> = diffs
                    .iter()
                    .take(8)
                    .map(|&i| {
                        let pixel = i / 4;
                        (pixel % 900, pixel / 900, reference[i], gpu[i])
                    })
                    .collect();
                panic!(
                    "still matrix differs at {dest:?}: {} bytes, first {first} coords {coords:?}",
                    diffs.len()
                );
            }
        }
    }
}

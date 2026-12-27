// Exact CPU-reference sampling of an ARGB32 surface on the GPU.
//
// The two entry points reproduce Cairo's default GOOD filter: pixman
// bilinear for scales up to 1.333, and Cairo's separable box convolution
// for larger downscales. All weights and coordinates use fixed-point
// integers so every output byte matches the pixman reference.

@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read_write> output: array<u32>;
@group(0) @binding(2) var<storage, read> params: array<i32>;

fn clamp_index(value: i32, limit: i32) -> i32 {
    if value < 0 {
        return 0;
    }
    if value >= limit {
        return limit - 1;
    }
    return value;
}

fn premultiply(channel: u32, alpha: u32) -> u32 {
    return (channel * alpha + 127u) / 255u;
}

fn load_pixel(x: i32, y: i32, width: i32, height: i32) -> u32 {
    let px = clamp_index(x, width);
    let py = clamp_index(y, height);
    let pixel = source[u32(py * width + px)];
    if params[18] == 0 {
        return pixel;
    }
    let r = pixel & 0xffu;
    let g = (pixel >> 8u) & 0xffu;
    let b = (pixel >> 16u) & 0xffu;
    let a = (pixel >> 24u) & 0xffu;
    return pack(
        premultiply(b, a),
        premultiply(g, a),
        premultiply(r, a),
        a,
    );
}

fn pack(b: u32, g: u32, r: u32, a: u32) -> u32 {
    return min(b, 255u) | (min(g, 255u) << 8u) | (min(r, 255u) << 16u) | (min(a, 255u) << 24u);
}

fn transform_coordinates(index: u32, temp_w: i32) -> vec2<i32> {
    let x = i32(index % u32(temp_w));
    let y = i32(index / u32(temp_w));
    let gx = params[0] + x + params[10];
    let gy = params[1] + y + params[11];
    return vec2<i32>(
        params[6] * gx + params[7],
        params[8] * gy + params[9],
    );
}

@compute @workgroup_size(128)
fn bilinear(@builtin(global_invocation_id) id: vec3<u32>) {
    let temp_w = params[2];
    let temp_h = params[3];
    let count = u32(temp_w * temp_h);
    if id.x >= count {
        return;
    }
    let width = params[4];
    let height = params[5];
    let coord = transform_coordinates(id.x, temp_w);
    let x1 = coord.x - 32768;
    let y1 = coord.y - 32768;
    let distx = (x1 >> 9u) & 127;
    let disty = (y1 >> 9u) & 127;
    let xi = x1 >> 16u;
    let yi = y1 >> 16u;
    let tl = load_pixel(xi, yi, width, height);
    let tr = load_pixel(xi + 1, yi, width, height);
    let bl = load_pixel(xi, yi + 1, width, height);
    let br = load_pixel(xi + 1, yi + 1, width, height);
    let dx = u32(distx << 1u);
    let dy = u32(disty << 1u);
    let w_tl = (256u - dx) * (256u - dy);
    let w_tr = dx * (256u - dy);
    let w_bl = (256u - dx) * dy;
    let w_br = dx * dy;
    var b = ((tl & 0xffu) * w_tl + (tr & 0xffu) * w_tr + (bl & 0xffu) * w_bl + (br & 0xffu) * w_br) >> 16u;
    var g = (((tl >> 8u) & 0xffu) * w_tl + ((tr >> 8u) & 0xffu) * w_tr + ((bl >> 8u) & 0xffu) * w_bl + ((br >> 8u) & 0xffu) * w_br) >> 16u;
    var r = (((tl >> 16u) & 0xffu) * w_tl + ((tr >> 16u) & 0xffu) * w_tr + ((bl >> 16u) & 0xffu) * w_bl + ((br >> 16u) & 0xffu) * w_br) >> 16u;
    var a = (((tl >> 24u) & 0xffu) * w_tl + ((tr >> 24u) & 0xffu) * w_tr + ((bl >> 24u) & 0xffu) * w_bl + ((br >> 24u) & 0xffu) * w_br) >> 16u;
    b = min(b, 255u);
    g = min(g, 255u);
    r = min(r, 255u);
    a = min(a, 255u);
    output[id.x] = pack(b, g, r, a);
}

@compute @workgroup_size(128)
fn convolve(@builtin(global_invocation_id) id: vec3<u32>) {
    let temp_w = params[2];
    let temp_h = params[3];
    let count = u32(temp_w * temp_h);
    if id.x >= count {
        return;
    }
    let width = params[4];
    let height = params[5];
    let xwidth = params[12];
    let ywidth = params[13];
    let xsub = params[14];
    let ysub = params[15];
    let xoff = params[16];
    let yoff = params[17];
    let xshift = 16u - u32(xsub);
    let yshift = 16u - u32(ysub);
    let coord = transform_coordinates(id.x, temp_w);
    let xq = ((coord.x >> xshift) << xshift) + i32((1u << xshift) >> 1u);
    let yq = ((coord.y >> yshift) << yshift) + i32((1u << yshift) >> 1u);
    let px = (xq & 0xffff) >> xshift;
    let py = (yq & 0xffff) >> yshift;
    let x1 = (xq - 1 - xoff) >> 16u;
    let y1 = (yq - 1 - yoff) >> 16u;
    let x_table = 32u;
    let y_table = x_table + (1u << u32(xsub)) * u32(xwidth);
    let x_row = u32(px * xwidth);
    let y_row = y_table + u32(py * ywidth);
    var s_b: u32 = 0u;
    var s_g: u32 = 0u;
    var s_r: u32 = 0u;
    var s_a: u32 = 0u;
    for (var i: i32 = 0; i < ywidth; i = i + 1) {
        let fy = params[y_row + u32(i)];
        if fy == 0 {
            continue;
        }
        let sy = clamp_index(y1 + i, height);
        for (var j: i32 = 0; j < xwidth; j = j + 1) {
            let fx = params[x_table + x_row + u32(j)];
            if fx == 0 {
                continue;
            }
            let sx = clamp_index(x1 + j, width);
            let pixel = load_pixel(sx, sy, width, height);
            let f = ((u32(fx) * u32(fy)) + 0x8000u) >> 16u;
            s_b += (pixel & 0xffu) * f;
            s_g += ((pixel >> 8u) & 0xffu) * f;
            s_r += ((pixel >> 16u) & 0xffu) * f;
            s_a += ((pixel >> 24u) & 0xffu) * f;
        }
    }
    output[id.x] = pack(
        (s_b + 0x8000u) >> 16u,
        (s_g + 0x8000u) >> 16u,
        (s_r + 0x8000u) >> 16u,
        (s_a + 0x8000u) >> 16u,
    );
}

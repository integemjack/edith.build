// 渲染 3D 图标：Friday 的波浪环做成立体的——半透明发光的环、中间一颗深色玻璃球。光线追踪（反光、折射都是算的）。底是透明的，纯色的底板由 make_icon.py 垫。
// 用法：icon3d <出.png> [边长 1024] [每点几束光 1500]。make_icon.py 叫它，再缩成各处要的尺寸。
import Foundation
import ImageIO
import Metal
import UniformTypeIdentifiers

let shader = """
#include <metal_stdlib>
using namespace metal;

constant float PI = 3.14159265;
struct Args { uint size, frame; };

struct Rng { uint s; };
static float rnd(thread Rng &r) { r.s = r.s * 747796405u + 2891336453u; uint w = ((r.s >> ((r.s >> 28) + 4)) ^ r.s) * 277803737u; return float((w >> 22) ^ w) / 4294967296.0; }
static float3 ball(thread Rng &r) { float z = 1 - 2 * rnd(r), a = 2 * PI * rnd(r), q = sqrt(max(0.0, 1 - z * z)); return float3(q * cos(a), q * sin(a), z); }

// ---- 形状：画面是 -1 到 1，环歪着一点 ----
constant float3 RING = float3(0, 0, 0.44);
static float3 turn(float3 p) {
    p -= RING;
    float a = 0.36, b = -0.26;                                     // 前后仰、左右转
    p.yz = float2(cos(a) * p.y + sin(a) * p.z, -sin(a) * p.y + cos(a) * p.z);
    p.xz = float2(cos(b) * p.x + sin(b) * p.z, -sin(b) * p.x + cos(b) * p.z);
    return p;
}
static float wave(float t) { return 0.78 * cos(7 * (t - 1.48)) + 0.22 * cos(3 * t + 0.6); }
static float ring(float3 p) {
    float3 q = turn(p);
    float t = atan2(q.y, q.x), w = wave(t);
    float r = 0.146 + 0.027 * w;                                   // 里圈是圆的，外圈起伏
    float2 c = float2(length(q.xy) - (0.385 + r), q.z - 0.014 * sin(7 * (t - 1.48)));
    return (length(c * float2(1, 1.12)) - r) * 0.72;
}
static float orb(float3 p) { return length(p - RING) - 0.325; }
static float map(float3 p, thread int &id) {
    float a = ring(p), b = orb(p);
    id = a < b ? 0 : 1;
    return min(a, b);
}
static float3 normal(float3 p, int id) {
    float2 e = float2(0.0007, 0); float3 g;
    for (int i = 0; i < 3; i++) { float3 d = i == 0 ? e.xyy : i == 1 ? e.yxy : e.yyx;
        g[i] = id == 0 ? ring(p + d) - ring(p - d) : orb(p + d) - orb(p - d); }
    return normalize(g);
}

// ---- 颜色：沿着环转，和 Friday 的一样（紫、绿、粉、蓝） ----
static float3 lin(uint h) { float3 c = float3(h >> 16 & 255, h >> 8 & 255, h & 255) / 255.0; return pow(c, 2.2); }
static float3 hue(float3 p) {
    float3 q = turn(p); float t = atan2(q.y, q.x); if (t < 0) t += 2 * PI;
    const float at[8] = {0.0, 0.70, 1.45, 2.06, 2.70, 3.38, 4.69, 5.50};
    const uint c[8] = {0x7A5CFF, 0xA658FF, 0x5C9CF0, 0x1FD9B4, 0x9A86D8, 0xFF3F9E, 0x2391FF, 0x4F6BFF};
    for (int i = 0; i < 8; i++) { float a = at[i], b = i == 7 ? 2 * PI : at[i + 1];
        if (t >= a && t < b) return mix(lin(c[i]), lin(c[(i + 1) % 8]), smoothstep(0.0, 1.0, (t - a) / (b - a))); }
    return lin(c[0]);
}

// ---- 周围的光：头顶一块大柔光、左边一条、右下一点冷光 ----
static float box(float3 d, float3 at, float2 size, float soft) {
    float3 z = normalize(at), x = normalize(cross(float3(0, 1, 0.01), z)), y = cross(z, x);
    float k = dot(d, z); if (k <= 0) return 0;
    float2 q = abs(float2(dot(d, x), dot(d, y)) / k) - size;
    return smoothstep(soft, 0.0, max(q.x, q.y));
}
static float3 sky(float3 d) {
    float3 c = mix(float3(0.010, 0.010, 0.020), float3(0.10, 0.11, 0.17), 0.5 + 0.5 * d.y);
    c += 5.0 * float3(1.0, 0.98, 0.95) * box(d, float3(-0.25, 1.0, 0.75), float2(0.62, 0.26), 0.12);
    c += 3.2 * float3(0.85, 0.92, 1.0) * box(d, float3(-1.0, 0.15, 0.55), float2(0.10, 0.75), 0.08);
    c += 0.7 * float3(0.55, 0.62, 1.0) * box(d, float3(0.9, -0.8, 0.5), float2(0.22, 0.16), 0.45);
    return c;
}

static float fresnel(float c, float n) { float f = (n - 1) / (n + 1); f *= f; return f + (1 - f) * pow(clamp(1 - c, 0.0, 1.0), 5.0); }

static float4 shoot(float3 o, float3 d, thread Rng &r) {
    float3 light = 0, left = 1; float seen = 0;
    for (int bounce = 0; bounce < 14; bounce++) {
        float t = 0; int id = 0; bool hit = false;
        for (int i = 0; i < 160 && t < 9; i++) { float h = map(o + d * t, id); if (h < 0.0004) { hit = true; break; } t += h; }
        if (!hit) { if (bounce == 0) return 0; light += left * sky(d); break; }
        seen = 1;
        float3 p = o + d * t, n = normal(p, id);
        float c = max(0.0, -dot(d, n));
        if (id == 0) {
            // 环：表面一层清漆，里面是有颜色、自己发光的浑玻璃
            if (rnd(r) < fresnel(c, 1.45)) { d = reflect(d, n); o = p + n * 0.002; continue; }
            d = normalize(refract(d, n, 1 / 1.45)); o = p - n * 0.003;
            bool out = false;
            for (int k = 0; k < 40 && !out; k++) {
                float far = 0; for (int i = 0; i < 60; i++) { float h = -ring(o + d * far); if (h < 0.0004) break; far += max(h, 0.0004); }
                float fly = -log(max(1e-6, 1 - rnd(r))) / 9.0, step = min(far, fly);  // 9：多浑
                float3 tint = hue(o + d * step * 0.5);
                light += left * tint * step * 3.0;                                        // 自己发的光
                left *= exp(-(1.06 - pow(tint, float3(0.5))) * step * 14.0);
                o += d * step;
                if (fly < far) { d = ball(r); continue; }
                float3 m = normal(o, 0); float3 through = refract(d, -m, 1.45);
                if (dot(through, through) < 0.5 || rnd(r) < fresnel(abs(dot(d, m)), 1.45)) { d = reflect(d, -m); o -= m * 0.003; continue; }
                d = normalize(through); o += m * 0.003; out = true;
            }
            if (!out) break;
        } else {
            // 球：近黑的紫玻璃，光亮
            if (rnd(r) < fresnel(c, 1.6)) { d = reflect(d, n); o = p + n * 0.002; continue; }
            left *= lin(0x3B3568) * 0.8; d = normalize(n + ball(r) * 0.999); o = p + n * 0.002;
        }
        float keep = min(1.0, max(left.x, max(left.y, left.z)) * 1.2 + 0.1);
        if (bounce > 3) { if (rnd(r) > keep) break; left /= keep; }
    }
    return float4(min(light, 14.0), seen);
}

kernel void trace(texture2d<float, access::read_write> sum [[texture(0)]], constant Args &a [[buffer(0)]], uint2 at [[thread_position_in_grid]]) {
    Rng r = {at.x * 1973u + at.y * 9277u + a.frame * 26699u + 1u}; rnd(r); rnd(r);
    float2 uv = (float2(at) + float2(rnd(r), rnd(r))) / float(a.size) * 2 - 1; uv.y = -uv.y;
    float3 eye = float3(0, 0, 6.2), d = normalize(float3(uv * 1.004, 0) - eye);
    float4 c = shoot(eye, d, r);
    if (any(isnan(c))) c = 0;
    sum.write(sum.read(at) + c, at);
}
"""

let args = CommandLine.arguments
guard args.count > 1 else { print("icon3d <出.png> [边长] [每点几束光]"); exit(1) }
let size = args.count > 2 ? Int(args[2])! : 1024, rays = args.count > 3 ? Int(args[3])! : 1500
let gpu = MTLCreateSystemDefaultDevice()!, queue = gpu.makeCommandQueue()!
let trace: MTLComputePipelineState
do { trace = try gpu.makeComputePipelineState(function: gpu.makeLibrary(source: shader, options: nil).makeFunction(name: "trace")!) } catch { print(error); exit(1) }
let about = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .rgba32Float, width: size, height: size, mipmapped: false)
about.usage = [.shaderRead, .shaderWrite]; about.storageMode = .shared
let sum = gpu.makeTexture(descriptor: about)!
var zero = [Float](repeating: 0, count: size * size * 4)
sum.replace(region: MTLRegionMake2D(0, 0, size, size), mipmapLevel: 0, withBytes: &zero, bytesPerRow: size * 16)
for frame in 0..<rays {
    let work = queue.makeCommandBuffer()!, pen = work.makeComputeCommandEncoder()!
    var a = (UInt32(size), UInt32(frame))
    pen.setComputePipelineState(trace); pen.setTexture(sum, index: 0); pen.setBytes(&a, length: 8, index: 0)
    pen.dispatchThreads(MTLSize(width: size, height: size, depth: 1), threadsPerThreadgroup: MTLSize(width: 8, height: 8, depth: 1))
    pen.endEncoding(); work.commit(); work.waitUntilCompleted()
    if let error = work.error { print(error); exit(1) }
}
sum.getBytes(&zero, bytesPerRow: size * 16, from: MTLRegionMake2D(0, 0, size, size), mipmapLevel: 0)
var out = [UInt8](repeating: 0, count: size * size * 4)
func film(_ x: Float) -> Float { let v = x * 0.95; return min(1, max(0, (v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14))) } // ACES
for i in 0..<size * size {
    let alpha = zero[i * 4 + 3] / Float(rays)
    guard alpha > 0 else { continue }
    for k in 0..<3 { out[i * 4 + k] = UInt8(powf(film(zero[i * 4 + k] / alpha / Float(rays)), 1 / 2.2) * alpha * 255 + 0.5) }
    out[i * 4 + 3] = UInt8(alpha * 255 + 0.5)
}
let context = CGContext(data: &out, width: size, height: size, bitsPerComponent: 8, bytesPerRow: size * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
let file = CGImageDestinationCreateWithURL(URL(fileURLWithPath: args[1]) as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(file, context.makeImage()!, nil); CGImageDestinationFinalize(file)

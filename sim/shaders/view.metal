#include <metal_stdlib>
using namespace metal;

// ---------- 正解画像: 同じ式を丸めずに計算し、1 画素を 4x4 に分けて平均する ----------
struct RefU { float2 center; float r_out; float r_in; float refract; int stride; int pad; int w; };

static float3 unpack565(ushort c) {
    return float3(float(c >> 11) / 31.0, float((c >> 5) & 63) / 63.0, float(c & 31) / 31.0);
}

static float3 bilinear(device const ushort* s, constant RefU& u, float2 p) {
    p += float(u.pad);
    int2 i = int2(floor(p)); float2 f = p - float2(i);
    device const ushort* q = s + i.y * u.stride + i.x;
    return mix(mix(unpack565(q[0]), unpack565(q[1]), f.x),
               mix(unpack565(q[u.stride]), unpack565(q[u.stride + 1]), f.x), f.y);
}

// core/src/glass.rs の profile と同じ式
static float3 glass_profile(constant RefU& u, float2 v) {
    float d = max(length(v), 1e-3f);
    float s = (d - (u.r_out + u.r_in) * 0.5) / ((u.r_out - u.r_in) * 0.5);
    float2 n = v / d;
    float edge = clamp(min(u.r_out - d, d - u.r_in), 0.0f, 1.0f);
    float k = -u.refract * sin(M_PI_F * s) * edge;
    float lit = -(n.x * 0.6 + n.y * 0.8);
    float rim = pow(abs(s), 6.0f) * (6.0 + 12.0 * max(lit * (s < 0 ? -1.0f : 1.0f), 0.0f));
    float t = (s - 0.35) / 0.16;
    float spec = exp(-t * t) * max(lit, 0.0f) * max(lit, 0.0f) * 17.0;
    return float3(n * k, clamp((1.5f + rim + spec) * edge, 0.0f, 31.0f));
}

kernel void reference(device const ushort* scene [[buffer(0)]], device float4* out [[buffer(1)]],
                      constant RefU& u [[buffer(2)]], uint2 g [[thread_position_in_grid]]) {
    float3 sum = 0; float2 pix = float2(g);
    float2 v0 = pix - u.center; float d0 = length(v0);
    bool in_glass = d0 <= u.r_out && d0 > u.r_in;
    if (!in_glass) { sum = bilinear(scene, u, pix) * 16; }
    else for (int j = 0; j < 4; j++) for (int i = 0; i < 4; i++) {
        float2 p = pix + (float2(i, j) + 0.5) / 4.0 - 0.5;
        float3 q = glass_profile(u, p - u.center);
        sum += min(bilinear(scene, u, p + q.xy) + q.z / 31.0, 1.0f);
    }
    out[g.y * u.w + g.x] = float4(sum / 16.0, in_glass ? 1.0 : 0.0);
}

// ---------- スタックちゃん本体の立体表示（距離関数） ----------
struct ViewU { float yaw; float pitch; float cam_yaw; float cam_pitch; uint w; uint h; };

static float rbox(float3 p, float3 b, float r) {
    float3 q = abs(p) - b + r;
    return length(max(q, 0.0f)) + min(max(q.x, max(q.y, q.z)), 0.0f) - r;
}
static float3 rotY(float3 p, float a) { float c = cos(a), s = sin(a); return float3(c * p.x - s * p.z, p.y, s * p.x + c * p.z); }
static float3 rotX(float3 p, float a) { float c = cos(a), s = sin(a); return float3(p.x, c * p.y - s * p.z, s * p.y + c * p.z); }

// 頭の座標へ。単位は cm。首の軸は高さ 4.6
static float3 to_head(float3 p, constant ViewU& u) {
    p = rotY(p, u.yaw);
    p.y -= 4.6;
    p = rotX(p, u.pitch);
    p.y -= 2.9;
    return p;
}

// x = 距離, y = 材質 (0 床, 1 白い殻, 2 黒い前面, 3 画面, 4 首)
static float2 scene_sd(float3 p, constant ViewU& u) {
    float2 r = float2(p.y, 0);
    float base = rbox(p - float3(0, 1.75, 0), float3(2.9, 1.7, 2.6), 0.8);
    if (base < r.x) r = float2(base, 1);
    float3 y = rotY(p, u.yaw);
    float neck = max(length(y.xz) - 1.5, abs(y.y - 3.9) - 0.9);
    if (neck < r.x) r = float2(neck, 4);
    float3 h = to_head(p, u);
    float shell = rbox(h - float3(0, 0, -0.35), float3(3.0, 2.85, 2.0), 0.65);
    if (shell < r.x) r = float2(shell, 1);
    float front = rbox(h - float3(0, 0, 1.55), float3(2.72, 2.72, 0.42), 0.3);
    if (front < r.x) r = float2(front, 2);
    return r;
}

static float3 normal_at(float3 p, constant ViewU& u) {
    float2 e = float2(0.004, -0.004);
    return normalize(e.xyy * scene_sd(p + e.xyy, u).x + e.yyx * scene_sd(p + e.yyx, u).x
                   + e.yxy * scene_sd(p + e.yxy, u).x + e.xxx * scene_sd(p + e.xxx, u).x);
}

static float3 shade(float2 uv, device const uint* lcd, constant ViewU& u) {
    float cy = cos(u.cam_yaw), sy = sin(u.cam_yaw), cp = cos(u.cam_pitch), sp = sin(u.cam_pitch);
    float3 at = float3(0, 4.7, 0);
    float3 ro = at + float3(sy * cp, sp, cy * cp) * 25.0;
    float3 f = normalize(at - ro), rt = normalize(cross(f, float3(0, 1, 0))), up = cross(rt, f);
    float3 rd = normalize(f * 2.5 + rt * uv.x + up * uv.y);
    float3 sky = mix(float3(0.055, 0.065, 0.085), float3(0.11, 0.13, 0.17), clamp(uv.y * 0.5 + 0.5, 0.0f, 1.0f));
    float t = 14; float2 m = 0; bool hit = false;
    for (int i = 0; i < 110; i++) {
        m = scene_sd(ro + rd * t, u);
        if (m.x < 0.002) { hit = true; break; }
        t += m.x; if (t > 70) break;
    }
    if (!hit) return sky;
    float3 p = ro + rd * t, n = normal_at(p, u);
    float3 l = normalize(float3(-0.5, 0.9, 0.75));
    float sh = 1, st = 0.1;
    for (int i = 0; i < 40 && st < 14; i++) { float d = scene_sd(p + n * 0.02 + l * st, u).x; sh = min(sh, 9 * d / st); st += clamp(d, 0.05f, 0.8f); if (sh < 0.01) break; }
    sh = clamp(sh, 0.0f, 1.0f);
    float ao = clamp(0.35 + 0.65 * scene_sd(p + n * 0.7, u).x / 0.7, 0.0, 1.0);
    float diff = max(dot(n, l), 0.0f) * sh;
    float3 alb = m.y < 0.5 ? float3(0.16, 0.18, 0.22) : m.y < 1.5 ? float3(0.86, 0.86, 0.84) : m.y < 2.5 ? float3(0.02) : float3(0.24);
    float3 c = alb * (diff * 0.95 + ao * (0.28 + 0.14 * n.y));
    if (m.y > 0.5) c += pow(max(dot(reflect(rd, n), l), 0.0f), 40.0f) * 0.25 * sh;
    if (m.y < 0.5) c = mix(sky, c, exp(-dot(p.xz, p.xz) * 0.006));
    if (m.y > 1.5 && m.y < 2.5) {
        float3 h = to_head(p, u);
        float2 q = float2(h.x / 4.08 + 0.5, 0.5 - (h.y - 0.25) / 3.06); // 2.0 型 = 4.08 x 3.06 cm
        if (h.z > 1.9 && all(q >= 0) && all(q < 1)) {
            uint v = lcd[uint(q.y * 240) * 320 + uint(q.x * 320)];
            float3 s = float3((v >> 16) & 255, (v >> 8) & 255, v & 255) / 255.0;
            return s + c * 0.4; // 画面は表示色のまま出す
        }
    }
    return c;
}

kernel void robot(device const uint* lcd [[buffer(0)]], device uint* out [[buffer(1)]],
                  constant ViewU& u [[buffer(2)]], uint2 g [[thread_position_in_grid]]) {
    float3 c = 0;
    for (int j = 0; j < 2; j++) for (int i = 0; i < 2; i++) {
        float2 p = float2(g) + (float2(i, j) + 0.5) / 2.0;
        c += shade(float2(p.x * 2 - u.w, u.h - p.y * 2) / float(u.h), lcd, u);
    }
    uint3 q = uint3(clamp(c / 4.0, 0.0, 1.0) * 255.0 + 0.5);
    out[g.y * u.w + g.x] = q.x << 16 | q.y << 8 | q.z;
}

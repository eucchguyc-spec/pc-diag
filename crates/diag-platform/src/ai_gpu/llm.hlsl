// One 4 KiB page: 896 packed words, 64 Q4 scales, 64 half2 KV pairs.
// Each word acts as two finite half weights or eight Q4 nibbles. Both
// paths traverse identical pages, so switching mix needs no new resources.
#if NATIVE
#define Real half
#define Real4 half4
#elif MIN16
#define Real min16float
#define Real4 min16float4
#else
#define Real float
#define Real4 float4
#endif

cbuffer Args : register(b0) { uint Seed; uint Quantized; }
RWByteAddressBuffer Weights : register(u0);
RWByteAddressBuffer Results : register(u1);
ByteAddressBuffer Incoming : register(t0);

uint hash32(uint x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    return x ^ (x >> 16);
}

[numthreads(256,1,1)]
void Initialize(uint group : SV_GroupID, uint lane : SV_GroupIndex) {
    [unroll] for (uint i = 0; i != 4; ++i) {
        uint n = i * 256 + lane;
        uint word = group * 1024 + n;
        uint h = hash32(Seed ^ word);
        float2 val = (float2(h >> 16, h & 65535) - 32768.0) / 524288.0;
        uint packed = f32tof16(val.x) | (f32tof16(val.y) << 16);
        if (n >= 896 && n < 960)
            packed = asuint((1.0 + float(h & 255u) / 256.0) / 192.0);
        Weights.Store(word * 4, packed);
    }
}

float2 unpack2(uint w) {
    return float2(f16tof32(w), f16tof32(w >> 16));
}

float4 unpack4(uint w, float scale) {
    uint4 q = (uint4(w, w >> 4, w >> 8, w >> 12) & 15u);
    return (float4(q) - 8.0) * scale;
}

// The sticky bit covers every output. The activation vector integrates
// normalized page outputs over all slabs, including the final partial slab.
groupshared float Partial[256];
void reduce_page(uint group, uint lane, float sum) {
    Partial[lane] = sum;
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint stride = 128; stride > 0; stride >>= 1) {
        if (lane < stride) Partial[lane] += Partial[lane + stride];
        GroupMemoryBarrierWithGroupSync();
    }
    if (lane == 0) {
        uint index = group * 4;
        float value = asfloat(Results.Load(index)) + Partial[0] * 0.00390625;
        if ((asuint(value) & 0x7f800000u) == 0x7f800000u)
            Results.InterlockedOr(65536, 1u);
        Results.Store(index, asuint(value));
    }
}

[numthreads(256,1,1)]
void Decode(uint group : SV_GroupID, uint lane : SV_GroupIndex) {
    uint page = group * 4096;
    float scale = asfloat(Weights.Load(page + 4 * (896 + (lane & 63))));
    Real4 dots = (Real4)0;
    float previous = asfloat(Incoming.Load(((group + lane) & 4095) * 4));
    [unroll] for (uint i = 0; i < 4; ++i) {
        uint n = lane + i * 256;
        if (n < 896) {
            uint packed = Weights.Load(page + 4 * n);
            uint kv = page + 4 * (960 + ((lane + i * 4) & 63));
            float2 k = unpack2(Weights.Load(kv)) + previous;
            if (Quantized != 0) {
                uint kv4 = page + 4 * (960 + ((n + i * 4) & 60));
                uint4 block = Weights.Load4(kv4);
                Real4 a = (Real4)(float4(unpack2(block.x), unpack2(block.y)) + previous);
                Real4 b = (Real4)(float4(unpack2(block.z), unpack2(block.w)) + previous);
                dots += (Real4)unpack4(packed, scale) * a;
                dots += (Real4)unpack4(packed >> 16, scale) * b;
            } else {
                dots += (Real4)float4(unpack2(packed), 0, 0) * (Real4)float4(k, 0, 0);
            }
        }
    }
    reduce_page(group, lane, dot((float4)dots, (float4)1));
}

groupshared Real4 MatrixA[16][16];
groupshared Real4 MatrixB[16][16];

// Tile a 64x64x64 GEMM as four 16-wide products. One thread owns 4x4
// independent accumulators, reusing both input tiles in group-local storage.
[numthreads(16,16,1)]
void Prefill(uint group : SV_GroupID, uint lane : SV_GroupIndex) {
    uint r = lane >> 4, c = lane & 15u;
    Real4 d0 = (Real4)0, d1 = (Real4)0, d2 = (Real4)0, d3 = (Real4)0;
    [loop] for (uint block = 0; block < 4; ++block) {
        uint page = (group * 4 + block) * 4096;
        uint2 kv = Weights.Load2(page + 3840 + (lane & 31u) * 8);
        float4 activation = asfloat(Incoming.Load4((lane + block * 256) * 16));
        MatrixA[r][c] = (Real4)(float4(unpack2(kv.x), unpack2(kv.y)) + activation);
        if (Quantized != 0) {
            float scale = asfloat(Weights.Load(page + 4 * (896 + (lane & 63))));
            uint w = Weights.Load(page + (lane >> 1) * 4);
            MatrixB[r][c] = (Real4)unpack4(w >> ((lane & 1) * 16), scale);
        } else {
            uint2 w = Weights.Load2(page + lane * 8);
            MatrixB[r][c] = (Real4)float4(unpack2(w.x), unpack2(w.y));
        }
        GroupMemoryBarrierWithGroupSync();
        [unroll] for (uint k = 0; k < 16; ++k) {
            Real4 a = MatrixA[k][r], b = MatrixB[k][c];
            d0 += a.x * b;
            d1 += a.y * b;
            d2 += a.z * b;
            d3 += a.w * b;
        }
        GroupMemoryBarrierWithGroupSync();
    }
    float4 sum = (float4)d0 + (float4)d1 + (float4)d2 + (float4)d3;
    reduce_page(group, lane, dot(sum, (float4)0.0625));
}

// An exact integer GEMM in the selected floating-point path. Operands
// come from a GPU buffer, preventing constant folding by the compiler.
[numthreads(16,16,1)]
void Golden(uint lane : SV_GroupIndex) {
    Real sum = (Real)0;
    [unroll] for (uint i = 0; i < 16; ++i) {
        Real a = (Real)asfloat(Incoming.Load(((lane & 240) + i) * 4));
        Real b = (Real)asfloat(Incoming.Load((256 + 16*i + (lane & 15)) * 4));
        sum += a*b;
    }
    Results.Store(lane * 4, asuint((float)sum));
}

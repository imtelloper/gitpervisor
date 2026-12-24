// DXGI 캡쳐의 GPU 변화 지도(capture_dxgi_change_map.rs): CPU 가 되읽을 장과 마지막으로 되읽은 장을 8x8 블록으로 견주고,
// 다른 화소는 그 자리에서 고쳐 써 "마지막 장"을 늘 맞춰 두고, 바뀐 블록마다 비트 하나를 켠다.
//
// 실리는 것은 옆의 바이트코드다 — 호스트에서 셰이더 컴파일러를 부르지 않는다(첫 장이 늦지 않고 DLL 탐색이 없다).
// 이 파일을 고치면 이 폴더에서 Windows SDK 의 fxc 로 다시 만들고, capture_dxgi_change_map.rs 의 CHANGE_MAP_SHADER_SOURCE_FNV 를 고친다:
//   fxc /nologo /T cs_5_0 /E main /O3 /Qstrip_debug /Qstrip_reflect /Fo capture_dxgi_change_map.dxbc capture_dxgi_change_map.hlsl

cbuffer Frame : register(b0)
{
    uint width;
    uint height;
    uint unused0;
    uint unused1;
};

// B8G8R8A8_UNORM 은 UINT 보기가 없다 — 읽히는 float 은 n / 255 이고 round() 가 n 을 돌려준다(시험이 어댑터마다 0..255 전부를 본다).
Texture2D<float4> current : register(t0);
// 마지막으로 되읽은 장의 0x00RRGGBB — 인코더의 `bgra & 0x00FFFFFF` 와 같은 값이다(알파는 견주지 않는다).
RWTexture2D<uint> previous : register(u0);
// 블록 하나에 비트 하나: 줄 = 블록 줄, 칸 = 블록 열 / 32, 비트 = 블록 열 % 32.
RWTexture2D<uint> changed : register(u1);

groupshared uint block_changed;

[numthreads(8, 8, 1)]
void main(uint3 block : SV_GroupID, uint3 at : SV_GroupThreadID, uint index : SV_GroupIndex)
{
    if (index == 0)
        block_changed = 0;
    GroupMemoryBarrierWithGroupSync();
    uint2 p = block.xy * 8 + at.xy;
    if (p.x < width && p.y < height)
    {
        uint3 c = (uint3)round(current.Load(int3(p, 0)).rgb * 255.0);
        uint now = (c.r << 16) | (c.g << 8) | c.b;
        if (now != previous[p])
        {
            previous[p] = now;
            InterlockedOr(block_changed, 1u);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (index == 0 && block_changed != 0)
        InterlockedOr(changed[uint2(block.x / 32, block.y)], 1u << (block.x % 32));
}

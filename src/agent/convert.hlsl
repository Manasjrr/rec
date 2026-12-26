// Image du bureau (BGRA) vers NV12, en BT.709 : luminosité, puis couleur à demi-définition.
// Compilé d'avance (fxc /T vs_4_0 et /T ps_4_0) : rien à compiler au démarrage.
Texture2D image : register(t0);
SamplerState lin : register(s0);

static const float3 K = float3(0.2126, 0.7152, 0.0722);

// Un seul triangle, plus grand que l'image.
float4 vs(uint i : SV_VertexID) : SV_Position {
    return float4(i == 2 ? 3 : -1, i == 1 ? 3 : -1, 0, 1);
}

float4 ps_y(float4 p : SV_Position) : SV_Target {
    return (16 + 219 * dot(image.Load(int3(p.xy, 0)).rgb, K)) / 255;
}

// Lu au coin de quatre pixels, l'échantillonneur en rend la moyenne.
float4 ps_uv(float4 p : SV_Position) : SV_Target {
    float2 size;
    image.GetDimensions(size.x, size.y);
    float3 c = image.SampleLevel(lin, p.xy * 2 / size, 0).rgb;
    float y = dot(c, K);
    return float4(128 + 224 * (c.b - y) / 1.8556, 128 + 224 * (c.r - y) / 1.5748, 0, 255) / 255;
}

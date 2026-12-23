// Dessine le curseur de Windows, absent de l'image fournie par Desktop Duplication.
// Compilé d'avance (fxc /T vs_4_0 et /T ps_4_0) : rien à compiler au démarrage.
cbuffer C : register(b0) { float4 rect; } // gauche, haut, droite, bas (repère écran -1..1)
Texture2D tex : register(t0);
SamplerState smp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

V vs(uint i : SV_VertexID)
{
    V o;
    o.uv = float2(i & 1, i >> 1);
    o.pos = float4(lerp(rect.xy, rect.zw, o.uv), 0, 1);
    return o;
}

float4 ps(V v) : SV_Target
{
    float4 c = tex.Sample(smp, v.uv);
    return float4(c.rgb * c.a, c.a);
}

float4 main(float4 pos : SV_Position, float2 uv : TEXCOORD0, float3 bary : SV_Barycentrics) : SV_Target { return float4(uv, bary.z, 1); }

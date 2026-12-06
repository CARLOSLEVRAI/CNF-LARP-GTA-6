struct O { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
O main(uint id : SV_VertexID) { O o; o.uv = float2((id << 1) & 2, id & 2); o.pos = float4(o.uv * 2 - 1, 0, 1); return o; }

//! Whether the host driver can compile a pixel shader that reads
//! `SV_Barycentrics`, asked once when the device is made.
//!
//! NVIDIA's 621.24 (32.0.16.2124, RTX 5080) reports
//! `BarycentricsSupported` and then refuses every pipeline whose pixel
//! shader reads the value, with `E_OUTOFMEMORY` and a breakpoint inside
//! `nvgpucomp64.dll`, whatever the shader model (6.1 to 6.8) and with
//! memory free: a two-line pixel shader from `dxc` in a program of ours
//! alone is refused the same. `GetAttributeAtVertex` compiles. The
//! translation reads barycentrics wherever the console's program
//! interpolates by hand (some 7% of the title's pixel shaders in a sample
//! of 500: reticle, wind, particle shadows, hair, bloom), so on such a
//! driver those draws are lost.
//!
//! The probe is that small pipeline (`baryprobe/*.hlsl`, compiled with the
//! Windows SDK's `dxc -T vs_6_6` / `ps_6_6` and an empty root signature).
//! For pipelines with the same pixel input, [`refused`] lets the pipeline maker keep a
//! refusal for want of memory as final instead of making it again
//! (`pipeline::make`): on such a driver it is the driver's answer, not
//! the memory's. Other allocation errors remain retryable.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

static VERTEX: &[u8] = include_bytes!("baryprobe/probe.vertex.dxil");
static PIXEL: &[u8] = include_bytes!("baryprobe/probe.pixel.dxil");
static ROOT: &[u8] = include_bytes!("baryprobe/probe.rootsig.bin");

static REFUSED: AtomicBool = AtomicBool::new(false);

/// Whether the driver refused the probe: it cannot compile a read of
/// `SV_Barycentrics`.
pub(crate) fn refused() -> bool {
    REFUSED.load(Relaxed)
}

/// Only this native pixel input reproduces the probe failure. The computed
/// fallback also uses the barycentrics feature bit for attributeAtVertex.
pub(super) fn known_refusal(probe_failed: bool, pixel_dxil: Option<&[u8]>) -> bool {
    use larp_shader::{Container, FourCC};

    if !probe_failed {
        return false;
    }
    let signature = pixel_dxil.and_then(|dxil| {
        let container = Container::parse(dxil).ok()?;
        let data = container.part(FourCC::ISG1)?.data;
        let count = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) as usize;
        data.get(offset..)?.get(..count.checked_mul(32)?)
    });
    // ISG1 stores D3D_NAME at byte 12 of each 32-byte signature record.
    const BARYCENTRICS: [u8; 4] = 23u32.to_le_bytes();
    signature.is_some_and(|rows| rows.chunks_exact(32).any(|row| row[12..16] == BARYCENTRICS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_allocations_still_retry_after_failed_probe() {
        assert!(known_refusal(true, Some(PIXEL)));
        assert!(!known_refusal(false, Some(PIXEL)));
        assert!(!known_refusal(true, None));
        assert!(!known_refusal(true, Some(VERTEX)));
    }
}

/// Makes the probe's pipeline on `device` and says what the driver answered.
pub(crate) fn run(device: &ID3D12Device) {
    let mut o3 = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    // SAFETY: a plain query that fills our structure.
    let supported = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS3, (&raw mut o3).cast(), size_of_val(&o3) as u32)
    }
    .is_ok()
        && o3.BarycentricsSupported.as_bool();
    // SAFETY: the blobs live for the program; the description points at
    // them and at the root signature for the length of the call.
    let made = unsafe {
        device.CreateRootSignature::<ID3D12RootSignature>(0, ROOT).and_then(|root| {
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: D3D12_SHADER_BYTECODE { pShaderBytecode: VERTEX.as_ptr().cast(), BytecodeLength: VERTEX.len() },
                PS: D3D12_SHADER_BYTECODE { pShaderBytecode: PIXEL.as_ptr().cast(), BytecodeLength: PIXEL.len() },
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
            desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 15;
            device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        })
    };
    match made {
        Ok(_) => tracing::info!(supported, "barycentrics: the driver compiles a pixel shader that reads SV_Barycentrics"),
        Err(e) => {
            REFUSED.store(true, Relaxed);
            // Before anything is translated: the shader cache's key reads it.
            larp_shader::emit::set_computed_barycentrics(true);
            tracing::warn!(
                supported,
                error = %e,
                computed = larp_shader::emit::computed_barycentrics(),
                "barycentrics: this driver refuses every pixel shader that reads SV_Barycentrics (a two-line probe of \
                 ours is refused). The weights are computed from the vertices' clip positions instead \
                 (LARP_COMPUTED_BARYCENTRICS=0 turns that off; the title's draws that interpolate by hand, some 7% \
                 of its pixel shaders, are then lost). Only refusals of native barycentric pixel pipelines skip the allocation retry"
            );
        }
    }
}

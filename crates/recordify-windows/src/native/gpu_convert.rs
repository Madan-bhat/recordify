//! D3D11 VideoProcessor: desktop BGRA/DXGI → NV12 at output size.

use std::mem::ManuallyDrop;

use recordify_core::CaptureError;
use windows::core::Interface;
use windows::Win32::Foundation::{RECT, TRUE};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_YCbCrA,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};

pub struct GpuConverter {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    #[allow(dead_code)]
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    #[allow(dead_code)]
    venum: ID3D11VideoProcessorEnumerator,
    vproc: ID3D11VideoProcessor,
    bgra: ID3D11Texture2D,
    in_view: ID3D11VideoProcessorInputView,
    nv12: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    pool_i: usize,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
}

impl GpuConverter {
    pub fn new(
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        fps: u32,
        vertical: bool,
        pool: usize,
    ) -> Result<Self, CaptureError> {
        let out_w = out_w.max(2) & !1;
        let out_h = out_h.max(2) & !1;
        let in_w = in_w.max(2);
        let in_h = in_h.max(2);
        let fps = fps.max(1);
        let pool = pool.max(2);

        unsafe {
            let vdev: ID3D11VideoDevice = device
                .cast()
                .map_err(|e| CaptureError::new(format!("ID3D11VideoDevice: {e}")))?;
            let vctx: ID3D11VideoContext = ctx
                .cast()
                .map_err(|e| CaptureError::new(format!("ID3D11VideoContext: {e}")))?;

            let bgra = create_bgra(device, in_w, in_h)?;

            let cdesc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: fps,
                    Denominator: 1,
                },
                InputWidth: in_w,
                InputHeight: in_h,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: fps,
                    Denominator: 1,
                },
                OutputWidth: out_w,
                OutputHeight: out_h,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let venum = vdev
                .CreateVideoProcessorEnumerator(&cdesc)
                .map_err(|e| CaptureError::new(format!("VP enumerator: {e}")))?;
            let vproc = vdev
                .CreateVideoProcessor(&venum, 0)
                .map_err(|e| CaptureError::new(format!("VideoProcessor: {e}")))?;

            if let Ok(vc1) = vctx.cast::<ID3D11VideoContext1>() {
                vc1.VideoProcessorSetStreamColorSpace1(
                    &vproc,
                    0,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                vc1.VideoProcessorSetOutputColorSpace1(
                    &vproc,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                );
            } else {
                let input = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
                let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (1 << 2) | (1 << 4),
                };
                vctx.VideoProcessorSetStreamColorSpace(&vproc, 0, &input);
                vctx.VideoProcessorSetOutputColorSpace(&vproc, &output);
            }

            let black = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 {
                    YCbCr: D3D11_VIDEO_COLOR_YCbCrA {
                        Y: 0.0625,
                        Cb: 0.5,
                        Cr: 0.5,
                        A: 1.0,
                    },
                },
            };
            vctx.VideoProcessorSetOutputBackgroundColor(&vproc, TRUE, &black);

            let (src, dst) = rects(in_w, in_h, out_w, out_h, vertical);
            vctx.VideoProcessorSetStreamSourceRect(&vproc, 0, TRUE, Some(&src));
            vctx.VideoProcessorSetStreamDestRect(&vproc, 0, TRUE, Some(&dst));

            let in_view = create_input_view(&vdev, &venum, &bgra)?;

            let td = D3D11_TEXTURE2D_DESC {
                Width: out_w,
                Height: out_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let ovd = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut nv12 = Vec::with_capacity(pool);
            for _ in 0..pool {
                let mut t = None;
                device
                    .CreateTexture2D(&td, None, Some(&mut t))
                    .map_err(|e| CaptureError::new(format!("CreateTexture2D NV12: {e}")))?;
                let t = t.ok_or_else(|| CaptureError::new("No NV12 texture"))?;
                let mut v = None;
                vdev.CreateVideoProcessorOutputView(&t, &venum, &ovd, Some(&mut v))
                    .map_err(|e| CaptureError::new(format!("VP output view: {e}")))?;
                nv12.push((t, v.ok_or_else(|| CaptureError::new("No VP output view"))?));
            }

            Ok(Self {
                device: device.clone(),
                ctx: ctx.clone(),
                vdev,
                vctx,
                venum,
                vproc,
                bgra,
                in_view,
                nv12,
                pool_i: 0,
                in_w,
                in_h,
                out_w,
                out_h,
            })
        }
    }

    pub fn out_size(&self) -> (u32, u32) {
        (self.out_w, self.out_h)
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Copy desktop texture into the BGRA staging surface, then Blt to the next NV12 pool slot.
    pub fn convert(&mut self, src: &ID3D11Texture2D) -> Result<&ID3D11Texture2D, CaptureError> {
        unsafe {
            let mut desc = Default::default();
            src.GetDesc(&mut desc);
            if desc.Width == self.in_w && desc.Height == self.in_h {
                self.ctx.CopyResource(&self.bgra, src);
            } else {
                use windows::Win32::Graphics::Direct3D11::D3D11_BOX;
                let box_ = D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: desc.Width.min(self.in_w),
                    bottom: desc.Height.min(self.in_h),
                    back: 1,
                };
                self.ctx
                    .CopySubresourceRegion(&self.bgra, 0, 0, 0, 0, src, 0, Some(&box_));
            }

            let i = self.pool_i % self.nv12.len();
            self.pool_i = self.pool_i.wrapping_add(1);
            let (tex, view) = &self.nv12[i];

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: TRUE,
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: ManuallyDrop::new(Some(self.in_view.clone())),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let streams = [stream];
            let r = self.vctx.VideoProcessorBlt(&self.vproc, view, 0, &streams);
            let [mut s] = streams;
            ManuallyDrop::drop(&mut s.pInputSurface);
            ManuallyDrop::drop(&mut s.pInputSurfaceRight);
            r.map_err(|e| CaptureError::new(format!("VideoProcessorBlt: {e}")))?;
            Ok(tex)
        }
    }
}

fn create_bgra(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D, CaptureError> {
    let td = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&td, None, Some(&mut t)) }
        .map_err(|e| CaptureError::new(format!("CreateTexture2D BGRA: {e}")))?;
    t.ok_or_else(|| CaptureError::new("No BGRA texture"))
}

unsafe fn create_input_view(
    vdev: &ID3D11VideoDevice,
    venum: &ID3D11VideoProcessorEnumerator,
    tex: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorInputView, CaptureError> {
    let ivd = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
        FourCC: 0,
        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_VPIV {
                MipSlice: 0,
                ArraySlice: 0,
            },
        },
    };
    let mut v = None;
    vdev.CreateVideoProcessorInputView(tex, venum, &ivd, Some(&mut v))
        .map_err(|e| CaptureError::new(format!("VP input view: {e}")))?;
    v.ok_or_else(|| CaptureError::new("No VP input view"))
}

fn rects(in_w: u32, in_h: u32, out_w: u32, out_h: u32, vertical: bool) -> (RECT, RECT) {
    let dst = RECT {
        left: 0,
        top: 0,
        right: out_w as i32,
        bottom: out_h as i32,
    };
    if !vertical {
        let src = RECT {
            left: 0,
            top: 0,
            right: in_w as i32,
            bottom: in_h as i32,
        };
        return (src, dst);
    }
    // Cover-crop to output aspect (Shorts).
    let iw = in_w as f64;
    let ih = in_h as f64;
    let ow = out_w as f64;
    let oh = out_h as f64;
    let src_aspect = iw / ih;
    let out_aspect = ow / oh;
    let (x0, y0, cw, ch) = if src_aspect > out_aspect {
        let crop_w = (ih * out_aspect).round().max(2.0);
        let x0 = ((iw - crop_w) * 0.5).round().max(0.0);
        (x0 as i32, 0, crop_w as i32, in_h as i32)
    } else {
        let crop_h = (iw / out_aspect).round().max(2.0);
        let y0 = ((ih - crop_h) * 0.5).round().max(0.0);
        (0, y0 as i32, in_w as i32, crop_h as i32)
    };
    let src = RECT {
        left: x0 & !1,
        top: y0 & !1,
        right: (x0 + cw).min(in_w as i32),
        bottom: (y0 + ch).min(in_h as i32),
    };
    (src, dst)
}

//! Media Foundation hardware H.264 encoder (NV12 GPU surfaces → Annex-B).

use std::mem::ManuallyDrop;

use recordify_core::{CaptureError, EncodedFrame, VideoCodec};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_ADAPTER_DESC1;
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High, ICodecAPI, IMF2DBuffer, IMFActivate,
    IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFTransform, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateSample,
    MFMediaType_Video, MFNominalRange_16_235, MFStartup, MFTEnum2, MFTEnumEx, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransferMatrix_BT709, MFVideoTransFunc_709, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_EVENT_FLAG_NO_WAIT, MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, MFT_FRIENDLY_NAME_Attribute,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO, MFSTARTUP_FULL,
    METransformHaveOutput, METransformNeedInput, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
    CODECAPI_AVEncMPVGOPSize,
};
use windows::Win32::System::Com::CoTaskMemFree;

pub struct HwEncoder {
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    _mgr: IMFDXGIDeviceManager,
    width: u32,
    height: u32,
    fps: u32,
    frame_dur_hns: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwEvent {
    NeedInput,
    HaveOutput,
    Other,
    None,
}

impl HwEncoder {
    pub fn startup() -> Result<(), CaptureError> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
            .map_err(|e| CaptureError::new(format!("MFStartup: {e}")))
    }

    pub fn new(
        device: &ID3D11Device,
        adapter_desc: &DXGI_ADAPTER_DESC1,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
    ) -> Result<Self, CaptureError> {
        let width = width.max(2) & !1;
        let height = height.max(2) & !1;
        let fps = fps.max(1);
        let gop = fps;
        let bitrate = bitrate.max(500_000);

        unsafe {
            let out_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;

            let luid = [
                adapter_desc.AdapterLuid.LowPart.to_le_bytes(),
                (adapter_desc.AdapterLuid.HighPart as u32).to_le_bytes(),
            ]
            .concat();
            let mut attrs = None;
            if MFCreateAttributes(&mut attrs, 1).is_ok() {
                if let Some(a) = &attrs {
                    if a.SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid).is_ok() {
                        let _ = MFTEnum2(
                            MFT_CATEGORY_VIDEO_ENCODER,
                            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                            None,
                            Some(&out_info),
                            a,
                            &mut acts,
                            &mut count,
                        );
                    }
                }
            }
            if count == 0 || acts.is_null() {
                count = 0;
                MFTEnumEx(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                    None,
                    Some(&out_info),
                    &mut acts,
                    &mut count,
                )
                .map_err(|e| CaptureError::new(format!("MFTEnumEx: {e}")))?;
            }
            if count == 0 || acts.is_null() {
                return Err(CaptureError::new(
                    "No hardware H.264 encoder (MFT) found on this GPU",
                ));
            }

            let list = std::slice::from_raw_parts_mut(acts, count as usize);
            let want = format!("VEN_{:04X}", adapter_desc.VendorId);
            let vendor_of = |a: &IMFActivate| {
                let mut buf = [0u16; 64];
                let mut n = 0u32;
                let _ = a.GetString(&MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, &mut buf, Some(&mut n));
                String::from_utf16_lossy(&buf[..n as usize])
            };
            let idx = list
                .iter()
                .position(|a| a.as_ref().is_some_and(|a| vendor_of(a).eq_ignore_ascii_case(&want)))
                .unwrap_or(0);
            let mut order: Vec<usize> = vec![idx];
            order.extend((0..list.len()).filter(|&i| i != idx));

            let mut picked: Option<IMFTransform> = None;
            let mut last_err = String::new();
            for i in order {
                let Some(act) = list[i].clone() else { continue };
                let mut name_buf = [0u16; 256];
                let mut name_len = 0u32;
                let _ = act.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name_buf, Some(&mut name_len));
                let ename =
                    String::from_utf16_lossy(&name_buf[..(name_len as usize).min(name_buf.len())]);
                match act.ActivateObject::<IMFTransform>() {
                    Ok(m) => {
                        log::info!("mf: H.264 encoder '{}' ({})", ename.trim(), vendor_of(&act));
                        picked = Some(m);
                        break;
                    }
                    Err(x) => {
                        last_err = format!("ActivateObject: {x}");
                        log::warn!(
                            "mf: encoder '{}' didn't start ({last_err}) — trying next",
                            ename.trim()
                        );
                    }
                }
            }
            for a in list.iter_mut() {
                drop(a.take());
            }
            CoTaskMemFree(Some(acts as *const _));
            let mft = picked.ok_or_else(|| {
                CaptureError::new(if last_err.is_empty() {
                    "null activate".into()
                } else {
                    last_err
                })
            })?;

            let attrs = mft
                .GetAttributes()
                .map_err(|e| CaptureError::new(format!("GetAttributes: {e}")))?;
            attrs
                .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                .map_err(|e| CaptureError::new(format!("ASYNC_UNLOCK: {e}")))?;
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);

            let mut token = 0u32;
            let mut mgr = None;
            MFCreateDXGIDeviceManager(&mut token, &mut mgr)
                .map_err(|e| CaptureError::new(format!("DXGIDeviceManager: {e}")))?;
            let mgr = mgr.ok_or_else(|| CaptureError::new("no device manager"))?;
            mgr.ResetDevice(device, token)
                .map_err(|e| CaptureError::new(format!("ResetDevice: {e}")))?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)
                .map_err(|e| CaptureError::new(format!("SET_D3D_MANAGER: {e}")))?;

            if let Ok(api) = mft.cast::<ICodecAPI>() {
                set_codec(&api, &CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32);
                set_codec(&api, &CODECAPI_AVEncCommonMeanBitRate, bitrate);
                set_codec(&api, &CODECAPI_AVEncMPVGOPSize, gop);
                set_codec(&api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
                log::info!("mf: CBR {:.1} Mbps, GOP {gop}", bitrate as f64 / 1e6);
            }

            let size = ((width as u64) << 32) | height as u64;
            let rate = ((fps as u64) << 32) | 1;

            let ot = MFCreateMediaType().map_err(|e| CaptureError::new(format!("MFCreateMediaType: {e}")))?;
            ot.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| CaptureError::new(format!("out major: {e}")))?;
            ot.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| CaptureError::new(format!("out subtype: {e}")))?;
            ot.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .map_err(|e| CaptureError::new(format!("out bitrate: {e}")))?;
            ot.SetUINT64(&MF_MT_FRAME_SIZE, size)
                .map_err(|e| CaptureError::new(format!("out size: {e}")))?;
            ot.SetUINT64(&MF_MT_FRAME_RATE, rate)
                .map_err(|e| CaptureError::new(format!("out rate: {e}")))?;
            ot.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)
                .map_err(|e| CaptureError::new(format!("out par: {e}")))?;
            ot.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| CaptureError::new(format!("out il: {e}")))?;
            let _ = ot.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            let _ = ot.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
            let _ = ot.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
            let _ = ot.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
            ot.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                .map_err(|e| CaptureError::new(format!("out profile: {e}")))?;
            mft.SetOutputType(0, &ot, 0)
                .map_err(|e| CaptureError::new(format!("SetOutputType: {e}")))?;

            let it = MFCreateMediaType().map_err(|e| CaptureError::new(format!("MFCreateMediaType: {e}")))?;
            it.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| CaptureError::new(format!("in major: {e}")))?;
            it.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| CaptureError::new(format!("in subtype: {e}")))?;
            it.SetUINT64(&MF_MT_FRAME_SIZE, size)
                .map_err(|e| CaptureError::new(format!("in size: {e}")))?;
            it.SetUINT64(&MF_MT_FRAME_RATE, rate)
                .map_err(|e| CaptureError::new(format!("in rate: {e}")))?;
            it.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)
                .map_err(|e| CaptureError::new(format!("in par: {e}")))?;
            it.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| CaptureError::new(format!("in il: {e}")))?;
            let _ = it.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            let _ = it.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
            let _ = it.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
            let _ = it.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
            mft.SetInputType(0, &it, 0)
                .map_err(|e| CaptureError::new(format!("SetInputType: {e}")))?;

            let events: IMFMediaEventGenerator = mft
                .cast()
                .map_err(|e| CaptureError::new(format!("event generator: {e}")))?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|e| CaptureError::new(format!("BEGIN_STREAMING: {e}")))?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|e| CaptureError::new(format!("START_OF_STREAM: {e}")))?;

            Ok(Self {
                mft,
                events,
                _mgr: mgr,
                width,
                height,
                fps,
                frame_dur_hns: 10_000_000i64 / fps as i64,
            })
        }
    }

    pub fn next_event(&self) -> Result<HwEvent, CaptureError> {
        match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(ev) => {
                let kind = unsafe { ev.GetType() }
                    .map_err(|e| CaptureError::new(format!("GetType: {e}")))?;
                if kind == METransformNeedInput.0 as u32 {
                    Ok(HwEvent::NeedInput)
                } else if kind == METransformHaveOutput.0 as u32 {
                    Ok(HwEvent::HaveOutput)
                } else {
                    Ok(HwEvent::Other)
                }
            }
            Err(_) => Ok(HwEvent::None),
        }
    }

    pub fn feed(&self, tex: &ID3D11Texture2D, pts_secs: f64) -> Result<(), CaptureError> {
        unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)
                .map_err(|e| CaptureError::new(format!("DXGISurfaceBuffer: {e}")))?;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                if let Ok(len) = b2.GetContiguousLength() {
                    let _ = buf.SetCurrentLength(len);
                }
            }
            let sample =
                MFCreateSample().map_err(|e| CaptureError::new(format!("MFCreateSample: {e}")))?;
            sample
                .AddBuffer(&buf)
                .map_err(|e| CaptureError::new(format!("AddBuffer: {e}")))?;
            let time = (pts_secs.max(0.0) * 10_000_000.0) as i64;
            sample
                .SetSampleTime(time)
                .map_err(|e| CaptureError::new(format!("SetSampleTime: {e}")))?;
            sample
                .SetSampleDuration(self.frame_dur_hns)
                .map_err(|e| CaptureError::new(format!("SetSampleDuration: {e}")))?;
            self.mft
                .ProcessInput(0, &sample, 0)
                .map_err(|e| CaptureError::new(format!("ProcessInput: {e}")))
        }
    }

    pub fn drain(&self) -> Result<Option<EncodedFrame>, CaptureError> {
        unsafe {
            let mut bufs = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, &mut bufs, &mut status);
            let sample = ManuallyDrop::take(&mut bufs[0].pSample);
            let _events = ManuallyDrop::take(&mut bufs[0].pEvents);
            if let Err(err) = r {
                if err.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    let t = self
                        .mft
                        .GetOutputAvailableType(0, 0)
                        .map_err(|e| CaptureError::new(format!("GetOutputAvailableType: {e}")))?;
                    self.mft
                        .SetOutputType(0, &t, 0)
                        .map_err(|e| CaptureError::new(format!("SetOutputType (change): {e}")))?;
                    return Ok(None);
                }
                return Err(CaptureError::new(format!("ProcessOutput: {err}")));
            }
            let Some(sample) = sample else {
                return Ok(None);
            };
            let buf = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| CaptureError::new(format!("ContiguousBuffer: {e}")))?;
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            buf.Lock(&mut p, None, Some(&mut len))
                .map_err(|e| CaptureError::new(format!("Lock: {e}")))?;
            let mut data = Vec::new();
            data.extend_from_slice(std::slice::from_raw_parts(p, len as usize));
            let _ = buf.Unlock();
            if data.is_empty() {
                return Ok(None);
            }
            let pts_hns = sample.GetSampleTime().unwrap_or(0);
            let pts_secs = pts_hns as f64 / 10_000_000.0;
            let keyframe = is_h264_keyframe(&data);
            Ok(Some(EncodedFrame {
                data,
                pts_secs,
                duration_secs: 1.0 / f64::from(self.fps),
                keyframe,
                width: self.width,
                height: self.height,
                codec: VideoCodec::H264,
                annex_b: true,
                codec_config: None,
            }))
        }
    }
}

fn set_codec(api: &ICodecAPI, guid: &GUID, v: u32) {
    let _ = unsafe { api.SetValue(guid, &VARIANT::from(v)) };
}

fn is_h264_keyframe(bytes: &[u8]) -> bool {
    bytes.windows(5).any(|w| w[0..4] == [0, 0, 0, 1] && (w[4] & 0x1f) == 5)
        || bytes.windows(4).any(|w| w[0..3] == [0, 0, 1] && (w[3] & 0x1f) == 5)
}

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    kCMFormatDescriptionColorPrimaries_ITU_R_709_2, kCMFormatDescriptionTransferFunction_ITU_R_709_2,
    kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2, kCMSampleAttachmentKey_NotSync, kCMTimeInvalid, kCMVideoCodecType_H264, kCMVideoCodecType_HEVC, CMSampleBuffer,
    CMTime,
};
use objc2_core_video::CVImageBuffer;
use objc2_video_toolbox::{
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_DataRateLimits,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTCompressionPropertyKey_TransferFunction,
    kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTInvalidSessionErr, kVTProfileLevel_H264_High_AutoLevel,
    kVTProfileLevel_HEVC_Main_AutoLevel, kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
    VTCompressionSession, VTEncodeInfoFlags, VTSessionCopyProperty, VTSessionSetProperty,
};
use recordify_core::VideoCodec;

use crate::cf;

pub type OutputHandler = Box<dyn Fn(&CMSampleBuffer) + Send + Sync>;

#[derive(Debug)]
pub struct EncoderError(pub i32);

impl std::fmt::Display for EncoderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Could not create a hardware video encoder (OSStatus {}).", self.0)
    }
}

impl std::error::Error for EncoderError {}

/// Real-time hardware encoder. Not thread-safe for encoding: call `encode` from one queue.
pub struct VideoEncoder {
    session: CFRetained<VTCompressionSession>,
    // Boxed twice so the callback context is a thin, stable pointer.
    _output: Box<OutputHandler>,
    pub width: u32,
    pub height: u32,
    pub bitrate: u32,
    finished: bool,
}

// VTCompressionSession is safe to use from any thread; we serialize encode calls ourselves.
unsafe impl Send for VideoEncoder {}

unsafe extern "C-unwind" fn output_callback(
    refcon: *mut c_void,
    _frame_refcon: *mut c_void,
    status: i32,
    flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    if status != 0 || flags.contains(VTEncodeInfoFlags::FrameDropped) || sample.is_null() || refcon.is_null() {
        return;
    }
    let handler = unsafe { &*(refcon as *const OutputHandler) };
    handler(unsafe { &*sample });
}

impl VideoEncoder {
    pub fn new(
        width: u32,
        height: u32,
        frames_per_second: u32,
        bitrate: u32,
        codec: VideoCodec,
        output: OutputHandler,
    ) -> Result<Self, EncoderError> {
        let output = Box::new(output);
        let spec = cf::dict(&[(
            unsafe { kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder },
            CFBoolean::new(true).as_ref(),
        )]);
        let codec_type = match codec {
            VideoCodec::H264 => kCMVideoCodecType_H264,
            VideoCodec::Hevc => kCMVideoCodecType_HEVC,
        };
        let mut raw: *mut VTCompressionSession = ptr::null_mut();
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width as i32,
                height as i32,
                codec_type,
                Some(spec.as_opaque()),
                None,
                None,
                Some(output_callback),
                &*output as *const OutputHandler as *mut c_void,
                NonNull::from(&mut raw),
            )
        };
        let session = NonNull::new(raw).filter(|_| status == 0).ok_or(EncoderError(status))?;
        let session = unsafe { CFRetained::from_raw(session) };

        let profile = unsafe {
            match codec {
                VideoCodec::H264 => kVTProfileLevel_H264_High_AutoLevel,
                VideoCodec::Hevc => kVTProfileLevel_HEVC_Main_AutoLevel,
            }
        };
        let rate_limits = cf::array(&[&*CFNumber::new_i64(i64::from(bitrate) * 2 / 8), &*CFNumber::new_i32(1)]);
        let set = |key: &CFString, value: &CFType| unsafe {
            VTSessionSetProperty(&session, key, Some(value));
        };
        unsafe {
            set(kVTCompressionPropertyKey_RealTime, CFBoolean::new(true));
            set(kVTCompressionPropertyKey_ProfileLevel, profile);
            // No B-frames: decode order equals presentation order, so any keyframe is a clean cut point.
            set(kVTCompressionPropertyKey_AllowFrameReordering, CFBoolean::new(false));
            set(kVTCompressionPropertyKey_AverageBitRate, &CFNumber::new_i64(i64::from(bitrate)));
            set(kVTCompressionPropertyKey_DataRateLimits, &rate_limits);
            set(kVTCompressionPropertyKey_ExpectedFrameRate, &CFNumber::new_i32(frames_per_second as i32));
            set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &CFNumber::new_i32(frames_per_second as i32));
            set(kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, &CFNumber::new_i32(1));
            set(kVTCompressionPropertyKey_ColorPrimaries, kCMFormatDescriptionColorPrimaries_ITU_R_709_2);
            set(kVTCompressionPropertyKey_TransferFunction, kCMFormatDescriptionTransferFunction_ITU_R_709_2);
            set(kVTCompressionPropertyKey_YCbCrMatrix, kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2);
            session.prepare_to_encode_frames();
        }
        Ok(Self { session, _output: output, width, height, bitrate, finished: false })
    }

    pub fn is_hardware_accelerated(&self) -> bool {
        let mut value: *const CFBoolean = ptr::null();
        let status = unsafe {
            VTSessionCopyProperty(
                &self.session,
                kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
                None,
                &mut value as *mut _ as *mut c_void,
            )
        };
        if status != 0 || value.is_null() {
            return false;
        }
        let value = unsafe { CFRetained::from_raw(NonNull::new_unchecked(value as *mut CFBoolean)) };
        value.as_bool()
    }

    /// Returns false when the session was invalidated and the encoder must be recreated.
    pub fn encode(&self, image: &CVImageBuffer, pts: CMTime, duration: CMTime) -> bool {
        if self.finished {
            return false;
        }
        let status =
            unsafe { self.session.encode_frame(image, pts, duration, None, ptr::null_mut(), ptr::null_mut()) };
        status != kVTInvalidSessionErr
    }

    /// Emits all pending frames, then tears the session down.
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        unsafe {
            self.session.complete_frames(kCMTimeInvalid);
            self.session.invalidate();
        }
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        self.finish();
    }
}

pub fn is_keyframe(sample: &CMSampleBuffer) -> bool {
    let Some(attachments) = (unsafe { sample.sample_attachments_array(false) }) else { return true };
    let key: &CFType = unsafe { kCMSampleAttachmentKey_NotSync };
    cf::first_attachment_bool(&attachments, key).is_none_or(|not_sync| !not_sync)
}

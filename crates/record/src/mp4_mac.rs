//! H.264 MP4 encoder using AVAssetWriter (hardware-accelerated VideoToolbox).

use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus,
    AVFileTypeMPEG4, AVMediaTypeVideo, AVVideoAverageBitRateKey, AVVideoCodecKey,
    AVVideoCodecTypeH264, AVVideoCompressionPropertiesKey, AVVideoHeightKey, AVVideoWidthKey,
};
use objc2_core_foundation::CFDictionary;
use objc2_core_media::CMTime;
use objc2_core_video::{
    kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_32BGRA, CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferPool, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use crate::Sink;

pub struct Mp4 {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    w: u32,
    h: u32,
    fps: u32,
}

fn writer_error(writer: &AVAssetWriter, fallback: &str) -> String {
    unsafe { writer.error() }
        .map(|e| e.localizedDescription().to_string())
        .unwrap_or_else(|| fallback.to_string())
}

impl Mp4 {
    pub fn new(path: &Path, w: u32, h: u32, fps: u32, kbps: u32) -> Result<Mp4, String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        // AVAssetWriter fails if the destination file already exists.
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }

        let path_str = path.to_str().ok_or("output path is not valid UTF-8")?;
        let ns_path = NSString::from_str(path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        let file_type = unsafe { AVFileTypeMPEG4.ok_or("AVFileTypeMPEG4 unavailable")? };
        let media_type = unsafe { AVMediaTypeVideo.ok_or("AVMediaTypeVideo unavailable")? };
        let codec_h264 = unsafe { AVVideoCodecTypeH264.ok_or("AVVideoCodecTypeH264 unavailable")? };
        let codec_key = unsafe { AVVideoCodecKey.ok_or("AVVideoCodecKey unavailable")? };
        let width_key = unsafe { AVVideoWidthKey.ok_or("AVVideoWidthKey unavailable")? };
        let height_key = unsafe { AVVideoHeightKey.ok_or("AVVideoHeightKey unavailable")? };
        let comp_key = unsafe {
            AVVideoCompressionPropertiesKey.ok_or("AVVideoCompressionPropertiesKey unavailable")?
        };
        let bitrate_key =
            unsafe { AVVideoAverageBitRateKey.ok_or("AVVideoAverageBitRateKey unavailable")? };

        let writer = unsafe {
            AVAssetWriter::initWithURL_fileType_error(AVAssetWriter::alloc(), &url, file_type)
        }
        .map_err(|e| e.localizedDescription().to_string())?;

        let bitrate = NSNumber::new_u32(kbps.clamp(500, 100_000) * 1000);
        let comp_props: Retained<NSDictionary<NSString, AnyObject>> = {
            let keys: &[&NSString] = &[bitrate_key];
            let vals: &[&AnyObject] = &[&*bitrate];
            NSDictionary::from_slices(keys, vals)
        };

        let width_num = NSNumber::new_u32(w);
        let height_num = NSNumber::new_u32(h);
        let output_settings: Retained<NSDictionary<NSString, AnyObject>> = {
            let keys: &[&NSString] = &[codec_key, width_key, height_key, comp_key];
            let vals: &[&AnyObject] = &[codec_h264, &*width_num, &*height_num, &*comp_props];
            NSDictionary::from_slices(keys, vals)
        };

        let input = unsafe {
            AVAssetWriterInput::initWithMediaType_outputSettings(
                AVAssetWriterInput::alloc(),
                media_type,
                Some(&output_settings),
            )
        };
        unsafe {
            input.setExpectsMediaDataInRealTime(true);
        }

        let pb_fmt = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let pb_w = NSNumber::new_u32(w);
        let pb_h = NSNumber::new_u32(h);
        let pb_attrs: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
            let fmt_key = &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
            let w_key = &*(kCVPixelBufferWidthKey as *const _ as *const NSString);
            let h_key = &*(kCVPixelBufferHeightKey as *const _ as *const NSString);
            let keys: &[&NSString] = &[fmt_key, w_key, h_key];
            let vals: &[&AnyObject] = &[&*pb_fmt, &*pb_w, &*pb_h];
            NSDictionary::from_slices(keys, vals)
        };

        let adaptor = unsafe {
            AVAssetWriterInputPixelBufferAdaptor::initWithAssetWriterInput_sourcePixelBufferAttributes(
                AVAssetWriterInputPixelBufferAdaptor::alloc(),
                &input,
                Some(&pb_attrs),
            )
        };

        unsafe {
            if !writer.canAddInput(&input) {
                return Err("AVAssetWriter rejected the H.264 video input".into());
            }
            writer.addInput(&input);
            if !writer.startWriting() {
                return Err(writer_error(&writer, "AVAssetWriter failed to start writing"));
            }
            writer.startSessionAtSourceTime(CMTime::new(0, fps as i32));
        }

        Ok(Mp4 { writer, input, adaptor, w, h, fps })
    }

    fn alloc_pixel_buffer(&self) -> Result<objc2_core_foundation::CFRetained<CVPixelBuffer>, String> {
        let mut pb_out: *mut CVPixelBuffer = ptr::null_mut();
        let rc = if let Some(pool) = unsafe { self.adaptor.pixelBufferPool() } {
            unsafe {
                CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut pb_out))
            }
        } else {
            unsafe {
                CVPixelBufferCreate(
                    None,
                    self.w as usize,
                    self.h as usize,
                    kCVPixelFormatType_32BGRA,
                    None::<&CFDictionary>,
                    NonNull::from(&mut pb_out),
                )
            }
        };
        if rc != 0 || pb_out.is_null() {
            return Err(format!("failed to allocate CVPixelBuffer (code {rc})"));
        }
        unsafe {
            objc2_core_foundation::CFRetained::from_raw(NonNull::new_unchecked(pb_out))
        }
        .pipe(Ok)
    }
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

impl Sink for Mp4 {
    fn frame(&mut self, bgra: &[u8], index: u64) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !unsafe { self.input.isReadyForMoreMediaData() } {
            if unsafe { self.writer.status() } == AVAssetWriterStatus::Failed {
                return Err(writer_error(&self.writer, "AVAssetWriter failed"));
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for AVAssetWriter encoder".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }

        let pb = self.alloc_pixel_buffer()?;
        let lock_rc =
            unsafe { CVPixelBufferLockBaseAddress(&pb, CVPixelBufferLockFlags(0)) };
        if lock_rc != 0 {
            return Err(format!("CVPixelBufferLockBaseAddress failed (code {lock_rc})"));
        }

        let dst_base = CVPixelBufferGetBaseAddress(&pb) as *mut u8;
        let dst_stride = CVPixelBufferGetBytesPerRow(&pb);
        let src_stride = self.w as usize * 4;
        let copy_res = if dst_base.is_null() || src_stride > dst_stride {
            Err("invalid CVPixelBuffer memory layout".to_string())
        } else if bgra.len() < src_stride * self.h as usize {
            Err("input BGRA frame smaller than expected".to_string())
        } else {
            for y in 0..self.h as usize {
                let src_row = &bgra[y * src_stride..(y + 1) * src_stride];
                let dst_row = unsafe {
                    std::slice::from_raw_parts_mut(dst_base.add(y * dst_stride), src_stride)
                };
                dst_row.copy_from_slice(src_row);
            }
            Ok(())
        };

        unsafe {
            CVPixelBufferUnlockBaseAddress(&pb, CVPixelBufferLockFlags(0));
        }
        copy_res?;

        let pts = unsafe { CMTime::new(index as i64, self.fps as i32) };
        let ok = unsafe { self.adaptor.appendPixelBuffer_withPresentationTime(&pb, pts) };
        if !ok {
            return Err(writer_error(
                &self.writer,
                "AVAssetWriter failed to append video frame",
            ));
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        unsafe {
            self.input.markAsFinished();
        }
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let block = RcBlock::new(move || {
            let _ = tx.try_send(());
        });
        unsafe {
            self.writer.finishWritingWithCompletionHandler(&block);
        }
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "timed out finalizing MP4 file".to_string())?;
        if unsafe { self.writer.status() } != AVAssetWriterStatus::Completed {
            return Err(writer_error(&self.writer, "AVAssetWriter did not complete"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_synthetic_h264_mp4() {
        let dir = std::env::temp_dir().join(format!("snapit-mp4mac-{}", std::process::id()));
        let path = dir.join("test.mp4");
        let (w, h) = (160u32, 120u32);
        let mut enc: Box<dyn Sink> = Box::new(Mp4::new(&path, w, h, 15, 1500).expect("new"));
        for i in 0..10u64 {
            let mut frame = vec![0u8; (w * h * 4) as usize];
            let v = (i * 25) as u8;
            for px in frame.chunks_exact_mut(4) {
                px[0] = v;
                px[1] = 255u8.saturating_sub(v);
                px[2] = 128;
                px[3] = 255;
            }
            enc.frame(&frame, i).expect("frame");
        }
        enc.finish().expect("finish");
        let bytes = std::fs::read(&path).expect("read");
        assert!(bytes.len() > 8, "MP4 output too small");
        assert_eq!(&bytes[4..8], b"ftyp", "missing MP4 ftyp box");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! ScreenCaptureKit capture for one display, cropped to a region as BGRA frames.

use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, AnyThread, DefinedClass};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    kCVPixelFormatType_32BGRA, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamOutput, SCStreamOutputType,
};
use snapit_gfx::Rect;

struct FrameState {
    bytes: Vec<u8>,
    seq: u64,
    stopped: bool,
}

struct DelegateIvars {
    state: Arc<Mutex<FrameState>>,
    width: usize,
    height: usize,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SnapItStreamOutput"]
    #[ivars = DelegateIvars]
    struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamDelegate for StreamOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop_with_error(&self, _stream: &SCStream, _error: &NSError) {
            if let Ok(mut st) = self.ivars().state.lock() {
                st.stopped = true;
            }
        }
    }

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output_sample_buffer_of_type(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            output_type: SCStreamOutputType,
        ) {
            if output_type != SCStreamOutputType::Screen {
                return;
            }
            let Some(pixel_buf) = (unsafe { sample_buffer.image_buffer() }) else {
                return;
            };
            let ivars = self.ivars();
            let lock_rc = unsafe {
                CVPixelBufferLockBaseAddress(&pixel_buf, CVPixelBufferLockFlags::ReadOnly)
            };
            if lock_rc != 0 {
                return;
            }
            let base = CVPixelBufferGetBaseAddress(&pixel_buf) as *const u8;
            let src_w = CVPixelBufferGetWidth(&pixel_buf);
            let src_h = CVPixelBufferGetHeight(&pixel_buf);
            let src_stride = CVPixelBufferGetBytesPerRow(&pixel_buf);

            if !base.is_null() && src_w > 0 && src_h > 0 {
                let copy_w = src_w.min(ivars.width);
                let copy_h = src_h.min(ivars.height);
                let dst_stride = ivars.width * 4;
                let row_bytes = copy_w * 4;
                if row_bytes <= src_stride {
                    if let Ok(mut st) = ivars.state.lock() {
                        if st.bytes.len() == dst_stride * ivars.height {
                            for y in 0..copy_h {
                                let src_row = unsafe {
                                    std::slice::from_raw_parts(base.add(y * src_stride), row_bytes)
                                };
                                let dst_off = y * dst_stride;
                                st.bytes[dst_off..dst_off + row_bytes].copy_from_slice(src_row);
                            }
                            st.seq = st.seq.wrapping_add(1);
                        }
                    }
                }
            }

            unsafe {
                CVPixelBufferUnlockBaseAddress(&pixel_buf, CVPixelBufferLockFlags::ReadOnly);
            }
        }
    }
);

impl StreamOutput {
    fn new(state: Arc<Mutex<FrameState>>, width: usize, height: usize) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { state, width, height });
        unsafe { objc2::msg_send![super(this), init] }
    }
}

pub struct Capture {
    stream: Retained<SCStream>,
    _output: Retained<StreamOutput>,
    state: Arc<Mutex<FrameState>>,
    seen_seq: u64,
    pixels: Vec<u8>,
}

fn ns_err(err: &NSError) -> String {
    err.localizedDescription().to_string()
}

fn find_display(display_id: u32) -> Result<Retained<SCDisplay>, String> {
    let (tx, rx) = mpsc::sync_channel::<Result<Retained<SCDisplay>, String>>(1);
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let res = if !error.is_null() {
                Err(ns_err(unsafe { &*error }))
            } else if content.is_null() {
                Err("ScreenCaptureKit returned no shareable content".into())
            } else {
                let content = unsafe { &*content };
                let displays = unsafe { content.displays() };
                let found = displays.iter().find(|d| unsafe { d.displayID() } == display_id);
                match found {
                    Some(d) => Ok(d),
                    None => Err(format!(
                        "display {display_id} not available for screen recording"
                    )),
                }
            };
            let _ = tx.try_send(res);
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false,
            false,
            &block,
        );
    }
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "timed out querying ScreenCaptureKit displays (check Screen Recording permission)".to_string())?
}

impl Capture {
    /// Starts ScreenCaptureKit capture for `region` (local pixels inside `monitor_rect`).
    pub fn new(
        monitor: isize,
        monitor_rect: Rect,
        region: Rect,
        cursor: bool,
        fps: u32,
    ) -> Result<Capture, String> {
        let display_id = if monitor == 0 {
            CGMainDisplayID()
        } else {
            monitor as u32
        };
        let display = find_display(display_id)?;

        // SCStreamConfiguration::sourceRect is in logical points, while width/height are pixels.
        let bounds = CGDisplayBounds(display_id);
        let scale_x = if monitor_rect.w > 0 && bounds.size.width > 0.0 {
            bounds.size.width / monitor_rect.w as f64
        } else {
            1.0
        };
        let scale_y = if monitor_rect.h > 0 && bounds.size.height > 0.0 {
            bounds.size.height / monitor_rect.h as f64
        } else {
            1.0
        };
        let source_rect = CGRect::new(
            CGPoint::new(region.x as f64 * scale_x, region.y as f64 * scale_y),
            CGSize::new(region.w as f64 * scale_x, region.h as f64 * scale_y),
        );

        let w = region.w as usize;
        let h = region.h as usize;
        let fps = fps.clamp(1, 60);

        let empty_windows = NSArray::new();
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &empty_windows,
            )
        };

        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(w);
            config.setHeight(h);
            config.setSourceRect(source_rect);
            config.setPixelFormat(kCVPixelFormatType_32BGRA);
            config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
            config.setShowsCursor(cursor);
            config.setCapturesAudio(false);
            config.setQueueDepth(3);
        }

        let buf_len = w * h * 4;
        let state = Arc::new(Mutex::new(FrameState { bytes: vec![0; buf_len], seq: 0, stopped: false }));
        let output = StreamOutput::new(state.clone(), w, h);
        let delegate_proto: &ProtocolObject<dyn SCStreamDelegate> = ProtocolObject::from_ref(&*output);
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(delegate_proto),
            )
        };
        let queue = DispatchQueue::new("com.jrankintech.snapit.sck", None);
        let output_proto: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*output);

        unsafe {
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    output_proto,
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|e| ns_err(&e))?;
        }

        let (start_tx, start_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let start_block = RcBlock::new(move |error: *mut NSError| {
            let res = if !error.is_null() {
                Err(ns_err(unsafe { &*error }))
            } else {
                Ok(())
            };
            let _ = start_tx.try_send(res);
        });
        unsafe {
            stream.startCaptureWithCompletionHandler(Some(&start_block));
        }
        start_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "timed out starting ScreenCaptureKit stream".to_string())??;

        Ok(Capture { stream, _output: output, state, seen_seq: 0, pixels: vec![0; buf_len] })
    }

    /// Copies the newest available frame into `pixels`. Returns false if none arrived.
    pub fn latest(&mut self) -> Result<bool, String> {
        let Ok(st) = self.state.lock() else {
            return Ok(false);
        };
        if st.stopped {
            return Err("screen recording was stopped by macOS".into());
        }
        if st.seq == self.seen_seq {
            return Ok(false);
        }
        self.pixels.copy_from_slice(&st.bytes);
        self.seen_seq = st.seq;
        Ok(true)
    }

    /// The most recent frame, BGRA, top-down, `region.w * 4` bytes per row.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let block = RcBlock::new(move |_error: *mut NSError| {
            let _ = tx.try_send(());
        });
        unsafe {
            self.stream.stopCaptureWithCompletionHandler(Some(&block));
        }
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
}

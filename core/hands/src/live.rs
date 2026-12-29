//! A live picture of one window. Only the newest frame is kept, in memory; what callers get is
//! which part of the window changed, so nothing has to be read while nothing happens.

use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::{CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{SCStream, SCStreamDelegate, SCStreamOutput, SCStreamOutputType};

use crate::capture;

/// The longest side of a frame: enough to see that something changed, cheap to compare.
const SIZE: usize = 640;
/// Pixels that must differ, so that a blinking cursor is no change.
const ENOUGH: usize = 24;

#[derive(Default)]
struct Latest {
    width: usize,
    px: Vec<u8>,
    /// Frames that differed from the one before.
    changes: u64,
    /// The part that changed last, as shares of the window: x, y, width, height.
    area: Option<[f64; 4]>,
    stopped: bool,
}

impl Latest {
    fn take(&mut self, w: usize, px: Vec<u8>) {
        if w == self.width && px.len() == self.px.len() {
            if let Some(a) = changed(&self.px, &px, w) {
                self.changes += 1;
                self.area = Some(a);
            }
        } else {
            // The first frame, or the window got another size.
            self.changes += 1;
            self.area = Some([0.0, 0.0, 1.0, 1.0]);
        }
        self.width = w;
        self.px = px;
    }
}

/// Where two frames of the same size differ, if by enough.
fn changed(a: &[u8], b: &[u8], w: usize) -> Option<[f64; 4]> {
    let (mut n, mut x0, mut y0, mut x1, mut y1) = (0, usize::MAX, usize::MAX, 0, 0);
    for (i, (p, q)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
        if p != q && (0..3).any(|k| p[k].abs_diff(q[k]) > 32) {
            let (x, y) = (i % w, i / w);
            n += 1;
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
    }
    let h = (a.len() / 4 / w.max(1)).max(1) as f64;
    (n >= ENOUGH).then(|| [x0 as f64 / w as f64, y0 as f64 / h, (x1 - x0 + 1) as f64 / w as f64, (y1 - y0 + 1) as f64 / h])
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "OpenDiveLiveOutput"]
    #[ivars = Arc<Mutex<Latest>>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn frame(&self, _stream: &SCStream, b: &CMSampleBuffer, _kind: SCStreamOutputType) {
            // While nothing changes the system sends samples without a picture.
            let Some(img) = (unsafe { b.image_buffer() }) else { return };
            if unsafe { CVPixelBufferLockBaseAddress(&img, CVPixelBufferLockFlags::ReadOnly) } != 0 {
                return;
            }
            let (w, h, row, base) = (CVPixelBufferGetWidth(&img), CVPixelBufferGetHeight(&img), CVPixelBufferGetBytesPerRow(&img), CVPixelBufferGetBaseAddress(&img) as *const u8);
            let mut px = Vec::with_capacity(w * h * 4);
            if !base.is_null() && row >= w * 4 {
                for y in 0..h {
                    px.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(y * row), w * 4) });
                }
            }
            unsafe { CVPixelBufferUnlockBaseAddress(&img, CVPixelBufferLockFlags::ReadOnly) };
            if !px.is_empty() {
                self.ivars().lock().unwrap().take(w, px);
            }
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, _error: &NSError) {
            self.ivars().lock().unwrap().stopped = true;
        }
    }
);

pub struct Live {
    pub window: u32,
    stream: Retained<SCStream>,
    _output: Retained<Output>,
    latest: Arc<Mutex<Latest>>,
}

impl Live {
    pub fn start(window: u32) -> Result<Live, String> {
        let (filter, config) = capture::source(window, SIZE, Duration::from_secs(3))?;
        // At most five frames a second.
        unsafe { config.setMinimumFrameInterval(CMTime { value: 1, timescale: 5, flags: CMTimeFlags::Valid, epoch: 0 }) };
        unsafe { config.setPixelFormat(u32::from_be_bytes(*b"BGRA")) };
        let latest = Arc::new(Mutex::new(Latest::default()));
        let output = Output::alloc().set_ivars(latest.clone());
        let output: Retained<Output> = unsafe { msg_send![super(output), init] };
        let stream = unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, Some(ProtocolObject::from_ref(&*output))) };
        let queue = DispatchQueue::new("app.opendive.live", None);
        unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*output), SCStreamOutputType::Screen, Some(&queue)) }.map_err(|e| e.localizedDescription().to_string())?;
        let (tx, rx) = mpsc::channel::<Option<String>>();
        let done = RcBlock::new(move |e: *mut NSError| {
            let _ = tx.send((!e.is_null()).then(|| unsafe { (*e).localizedDescription().to_string() }));
        });
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        // From here on dropping it stops the stream.
        let live = Live { window, stream, _output: output, latest };
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(None) => Ok(live),
            Ok(Some(e)) => Err(e),
            Err(_) => Err("screen capture did not answer".into()),
        }
    }

    /// How often the window changed so far, where last, and whether the stream still runs.
    pub fn state(&self) -> (u64, Option<[f64; 4]>, bool) {
        let l = self.latest.lock().unwrap();
        (l.changes, l.area, !l.stopped)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_found_where_it_is() {
        let a = vec![0u8; 100 * 50 * 4];
        let mut l = Latest::default();
        l.take(100, a.clone());
        l.take(100, a.clone());
        assert_eq!(l.changes, 1, "the first frame counts, the same one again does not");
        let mut b = a.clone();
        for y in 10..20 {
            for x in 40..60 {
                b[(y * 100 + x) * 4..][..3].fill(200);
            }
        }
        l.take(100, b.clone());
        assert_eq!((l.changes, l.area), (2, Some([0.4, 0.2, 0.2, 0.2])));
        // A cursor's worth of pixels is nothing.
        b[..10 * 4].fill(200);
        l.take(100, b);
        assert_eq!(l.changes, 2);
    }
}

//! WKWebView owns its page. Only the WebKit snapshot API gets to read
//! those pixels. Never capture the desktop, a window or another view.
use super::{MainThreadMarker, NativePane, RcBlock};
use mellow_host::{Frame, Size};
use objc2_app_kit::NSImage;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSError, NSPoint, NSRect, NSSize};
use std::sync::mpsc::{self, Receiver};

fn pixels(captured: &NSImage, target: Size) -> Option<Frame> {
    let _mtm = MainThreadMarker::new()?;
    // SAFETY: Read the representation supplied by WebKit on the main
    // thread. No proposed destination rect, drawing context or hints.
    let cg =
        unsafe { captured.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    let width = CGImage::width(Some(&cg));
    let height = CGImage::height(Some(&cg));
    if !(160..=4096).contains(&width) || !(120..=2560).contains(&height) {
        return None;
    }
    let size = Size::new(width as u32, height as u32);
    if !target.accepts(size) {
        return None;
    }
    // SAFETY: kCGColorSpaceSRGB is a system constant on all supported Macs.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let stride = width * 4;
    let mut buffer = vec![0u8; height * stride];
    // SAFETY: The bounded allocation owns every byte of the declared
    // rows. It is not read, mutated or reallocated until the context is
    // released. On Apple silicon and Intel this layout is BGRA.
    let context = unsafe {
        CGBitmapContextCreate(
            buffer.as_mut_ptr().cast(),
            width,
            height,
            8,
            stride,
            Some(&space),
            CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0,
        )
    }?;
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(width as f64, height as f64));
    CGContext::draw_image(Some(&context), bounds, Some(&cg));
    drop(context);
    Some(Frame {
        size,
        pixels: buffer,
    })
}

impl NativePane {
    pub(in super::super) fn snapshot_generation(&self, size: Size) -> Option<u64> {
        let window = self.view.window()?;
        let bounds = self.view.bounds().size;
        (self.visible
            && !self.down.get()
            && self.current()
            && window.isVisible()
            && !self.view.isHiddenOrHasHiddenAncestor()
            && (window.backingScaleFactor() - f64::from(size.factor())).abs() < 0.001
            && (bounds.width - f64::from(size.width())).abs() < 0.5
            && (bounds.height - f64::from(size.height())).abs() < 0.5)
            .then_some(self.generation)
    }

    pub(in super::super) fn snapshot(&self, size: Size) -> Option<Receiver<Option<Frame>>> {
        self.snapshot_generation(size)?;
        let (send, receive) = mpsc::sync_channel(1);
        let done = RcBlock::new(move |result: *mut NSImage, error: *mut NSError| {
            let frame = if error.is_null() && MainThreadMarker::new().is_some() {
                // SAFETY: The callback lends us its optional NSImage until
                // it returns. Only an owned copy crosses the channel.
                unsafe { result.as_ref() }.and_then(|image| pixels(image, size))
            } else {
                None
            };
            let _ = send.try_send(frame);
        });
        // SAFETY: The default configuration uses the visible bounds of
        // this main-thread view at native scale. The block owns no view,
        // comparison or shell state. Closing a pane drops the receiver.
        unsafe {
            self.view
                .takeSnapshotWithConfiguration_completionHandler(None, &done)
        };
        Some(receive)
    }
}

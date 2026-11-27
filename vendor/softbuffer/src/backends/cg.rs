//! Softbuffer implementation using CoreGraphics.
//!
//! memo の変更（vendor/softbuffer/PATCHED.md）: 描画先の配列をフレームごとに確保せず、
//! サイズが変わるまで 1 枚を使い回す。配列は malloc を通さず mmap で確保し、手放したらすぐ OS へ返す。
use crate::backend_interface::*;
use crate::error::InitError;
use crate::{Rect, SoftBufferError};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker, Message};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGImageComponentInfo, CGImagePixelFormatInfo,
};
use objc2_foundation::{
    ns_string, NSDictionary, NSKeyValueChangeKey, NSKeyValueChangeNewKey,
    NSKeyValueObservingOptions, NSNumber, NSObject, NSObjectNSKeyValueObserverRegistration,
    NSString, NSValue,
};
use objc2_quartz_core::{kCAGravityTopLeft, CALayer, CATransaction};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};

use std::ffi::c_void;
use std::marker::PhantomData;
use std::mem::size_of;
use std::num::NonZeroU32;
use std::ops::Deref;
use std::ptr::{self, slice_from_raw_parts_mut, NonNull};
use std::sync::OnceLock;

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SoftbufferObserver"]
    #[ivars = SendCALayer]
    #[derive(Debug)]
    struct Observer;

    /// NSKeyValueObserving
    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            self.update(key_path, change);
        }
    }
);

impl Observer {
    fn new(layer: &CALayer) -> Retained<Self> {
        let this = Self::alloc().set_ivars(SendCALayer(layer.retain()));
        unsafe { msg_send![super(this), init] }
    }

    fn update(
        &self,
        key_path: Option<&NSString>,
        change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
    ) {
        let layer = self.ivars();

        let change =
            change.expect("requested a change dictionary in `addObserver`, but none was provided");
        let new = change
            .objectForKey(unsafe { NSKeyValueChangeNewKey })
            .expect("requested change dictionary did not contain `NSKeyValueChangeNewKey`");

        // NOTE: Setting these values usually causes a quarter second animation to occur, which is
        // undesirable.
        //
        // However, since we're setting them inside an observer, there already is a transaction
        // ongoing, and as such we don't need to wrap this in a `CATransaction` ourselves.

        if key_path == Some(ns_string!("contentsScale")) {
            let new = new.downcast::<NSNumber>().unwrap();
            let scale_factor = new.as_cgfloat();

            // Set the scale factor of the layer to match the root layer when it changes (e.g. if
            // moved to a different monitor, or monitor settings changed).
            layer.setContentsScale(scale_factor);
        } else if key_path == Some(ns_string!("bounds")) {
            let new = new.downcast::<NSValue>().unwrap();
            let bounds = new.get_rect().expect("new bounds value was not CGRect");

            // Set `bounds` and `position` so that the new layer is inside the superlayer.
            //
            // This differs from just setting the `bounds`, as it also takes into account any
            // translation that the superlayer may have that we'd want to preserve.
            layer.setFrame(bounds);
        } else {
            panic!("unknown observed keypath {key_path:?}");
        }
    }
}

#[derive(Debug)]
pub struct CGImpl<D, W> {
    /// Our layer.
    layer: SendCALayer,
    /// The layer that our layer was created from.
    ///
    /// Can also be retrieved from `layer.superlayer()`.
    root_layer: SendCALayer,
    observer: Retained<Observer>,
    color_space: CFRetained<CGColorSpace>,
    /// The width of the underlying buffer.
    width: usize,
    /// The height of the underlying buffer.
    height: usize,
    /// The buffer that we render into. Created lazily, and recreated only when the size changes.
    ///
    /// We use single-buffering because QuartzCore copies internally before sending the buffer to
    /// the compositor (so we wouldn't gain anything by double-buffering).
    buffer: Option<Buffer>,
    window_handle: W,
    _display: PhantomData<D>,
}

impl<D, W> Drop for CGImpl<D, W> {
    fn drop(&mut self) {
        // SAFETY: Registered in `new`, must be removed before the observer is deallocated.
        unsafe {
            self.root_layer
                .removeObserver_forKeyPath(&self.observer, ns_string!("contentsScale"));
            self.root_layer
                .removeObserver_forKeyPath(&self.observer, ns_string!("bounds"));
        }
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for CGImpl<D, W> {
    type Context = D;
    type Buffer<'a>
        = BufferImpl<'a, D, W>
    where
        Self: 'a;

    fn new(window_src: W, _display: &D) -> Result<Self, InitError<W>> {
        // `NSView`/`UIView` can only be accessed from the main thread.
        let _mtm = MainThreadMarker::new().ok_or(SoftBufferError::PlatformError(
            Some("can only access Core Graphics handles from the main thread".to_string()),
            None,
        ))?;

        let root_layer = match window_src.window_handle()?.as_raw() {
            RawWindowHandle::AppKit(handle) => {
                // SAFETY: The pointer came from `WindowHandle`, which ensures that the
                // `AppKitWindowHandle` contains a valid pointer to an `NSView`.
                //
                // We use `NSObject` here to avoid importing `objc2-app-kit`.
                let view: &NSObject = unsafe { handle.ns_view.cast().as_ref() };

                // Force the view to become layer backed
                let _: () = unsafe { msg_send![view, setWantsLayer: Bool::YES] };

                // SAFETY: `-[NSView layer]` returns an optional `CALayer`
                let layer: Option<Retained<CALayer>> = unsafe { msg_send![view, layer] };
                layer.expect("failed making the view layer-backed")
            }
            RawWindowHandle::UiKit(handle) => {
                // SAFETY: The pointer came from `WindowHandle`, which ensures that the
                // `UiKitWindowHandle` contains a valid pointer to an `UIView`.
                //
                // We use `NSObject` here to avoid importing `objc2-ui-kit`.
                let view: &NSObject = unsafe { handle.ui_view.cast().as_ref() };

                // SAFETY: `-[UIView layer]` returns `CALayer`
                let layer: Retained<CALayer> = unsafe { msg_send![view, layer] };
                layer
            }
            _ => return Err(InitError::Unsupported(window_src)),
        };

        // Add a sublayer, to avoid interfering with the root layer, since setting the contents of
        // e.g. a view-controlled layer is brittle.
        let layer = CALayer::new();
        root_layer.addSublayer(&layer);

        // Set the anchor point and geometry. Softbuffer's uses a coordinate system with the origin
        // in the top-left corner.
        //
        // NOTE: This doesn't really matter unless we start modifying the `position` of our layer
        // ourselves, but it's nice to have in place.
        layer.setAnchorPoint(CGPoint::new(0.0, 0.0));
        layer.setGeometryFlipped(true);

        // Do not use auto-resizing mask.
        //
        // This is done to work around a bug in macOS 14 and above, where views using auto layout
        // may end up setting fractional values as the bounds, and that in turn doesn't propagate
        // properly through the auto-resizing mask and with contents gravity.
        //
        // Instead, we keep the bounds of the layer in sync with the root layer using an observer,
        // see below.
        //
        // layer.setAutoresizingMask(kCALayerHeightSizable | kCALayerWidthSizable);

        let observer = Observer::new(&layer);
        // Observe changes to the root layer's bounds and scale factor, and apply them to our layer.
        //
        // The previous implementation updated the scale factor inside `resize`, but this works
        // poorly with transactions, and is generally inefficient. Instead, we update the scale
        // factor only when needed because the super layer's scale factor changed.
        //
        // Note that inherent in this is an explicit design decision: We control the `bounds` and
        // `contentsScale` of the layer directly, and instead let the `resize` call that the user
        // controls only be the size of the underlying buffer.
        //
        // SAFETY: Observer deregistered in `Drop` before the observer object is deallocated.
        unsafe {
            root_layer.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("contentsScale"),
                NSKeyValueObservingOptions::New | NSKeyValueObservingOptions::Initial,
                ptr::null_mut(),
            );
            root_layer.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("bounds"),
                NSKeyValueObservingOptions::New | NSKeyValueObservingOptions::Initial,
                ptr::null_mut(),
            );
        }

        // Set the content so that it is placed in the top-left corner if it does not have the same
        // size as the surface itself.
        //
        // TODO(madsmtm): Consider changing this to `kCAGravityResize` to stretch the content if
        // resized to something that doesn't fit, see #177.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });

        // Initialize color space here, to reduce work later on.
        let color_space = CGColorSpace::new_device_rgb().unwrap();

        // Grab initial width and height from the layer (whose properties have just been initialized
        // by the observer using `NSKeyValueObservingOptionInitial`).
        let size = layer.bounds().size;
        let scale_factor = layer.contentsScale();
        let width = (size.width * scale_factor) as usize;
        let height = (size.height * scale_factor) as usize;

        Ok(Self {
            layer: SendCALayer(layer),
            root_layer: SendCALayer(root_layer),
            observer,
            color_space,
            width,
            height,
            buffer: None,
            _display: PhantomData,
            window_handle: window_src,
        })
    }

    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    fn resize(&mut self, width: NonZeroU32, height: NonZeroU32) -> Result<(), SoftBufferError> {
        let width = width.get() as usize;
        let height = height.get() as usize;
        if self.width != width || self.height != height {
            // Recreate the buffer on the next `buffer_mut`. It's fine to release the old one here,
            // `CALayer.contents` keeps a reference to it around as long as it's still in use.
            self.buffer = None;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    fn buffer_mut(&mut self) -> Result<BufferImpl<'_, D, W>, SoftBufferError> {
        let (width, height) = (self.width, self.height);
        self.buffer
            .get_or_insert_with(|| Buffer::new(width, height));
        Ok(BufferImpl { imp: self })
    }
}

#[derive(Debug)]
pub struct BufferImpl<'a, D, W> {
    imp: &'a mut CGImpl<D, W>,
}

impl<D, W> BufferImpl<'_, D, W> {
    fn buffer(&self) -> &Buffer {
        self.imp
            .buffer
            .as_ref()
            .expect("the buffer is created in `buffer_mut`")
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> BufferInterface for BufferImpl<'_, D, W> {
    fn width(&self) -> NonZeroU32 {
        NonZeroU32::new(self.imp.width as u32).unwrap()
    }

    fn height(&self) -> NonZeroU32 {
        NonZeroU32::new(self.imp.height as u32).unwrap()
    }

    #[inline]
    fn pixels(&self) -> &[u32] {
        // SAFETY: See `Buffer`.
        unsafe { &*self.buffer().pixels() }
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: See `Buffer`. `&mut self` borrows the surface mutably, so there is no other
        // reference to the pixels on our side.
        unsafe { &mut *self.buffer().pixels() }
    }

    fn age(&self) -> u8 {
        self.buffer().age
    }

    fn present(self) -> Result<(), SoftBufferError> {
        let imp = self.imp;
        let buffer = imp
            .buffer
            .as_mut()
            .expect("the buffer is created in `buffer_mut`");

        // The buffer's contents have now been set by the user.
        buffer.age = 1;

        // `CGBitmapInfo` consists of a combination of `CGImageAlphaInfo`, `CGImageComponentInfo`
        // `CGImageByteOrderInfo` and `CGImagePixelFormatInfo` (see e.g. `CGBitmapInfoMake`).
        //
        // TODO: Use `CGBitmapInfo::new` once the next version of objc2-core-graphics is released.
        let bitmap_info = CGBitmapInfo(
            CGImageAlphaInfo::NoneSkipFirst.0
                | CGImageComponentInfo::Integer.0
                | CGImageByteOrderInfo::Order32Little.0
                | CGImagePixelFormatInfo::Packed.0,
        );

        // CGImage is (intended to be) immutable, so we re-create it on each present.
        // SAFETY: The `decode` pointer is NULL.
        let image = unsafe {
            CGImage::new(
                imp.width,
                imp.height,
                8,
                32,
                imp.width * 4,
                Some(&imp.color_space),
                bitmap_info,
                Some(&buffer.data_provider),
                ptr::null(),
                false,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
        .unwrap();

        // The CALayer has a default action associated with a change in the layer contents, causing
        // a quarter second fade transition to happen every time a new buffer is applied. This can
        // be avoided by wrapping the operation in a transaction and disabling all actions.
        CATransaction::begin();
        CATransaction::setDisableActions(true);

        // SAFETY: The contents is `CGImage`, which is a valid class for `contents`.
        unsafe { imp.layer.setContents(Some(image.as_ref())) };

        CATransaction::commit();

        Ok(())
    }

    fn present_with_damage(self, _damage: &[Rect]) -> Result<(), SoftBufferError> {
        self.present()
    }
}

/// A single buffer, reused for every frame until the size changes.
///
/// The pixels are owned by `data_provider`, which frees them in `release` once neither we nor any
/// `CGImage` (e.g. the one in `CALayer.contents`) reference the provider anymore. So the memory
/// stays valid for as long as anything may read it, also across `resize`.
///
/// We write to the pixels only between `buffer_mut` and `present`, on the thread that owns the
/// surface. QuartzCore reads `CALayer.contents` when the transaction is committed, which happens at
/// the end of that thread's run loop iteration, and copies it into its own backing store before
/// sending it to the compositor. So in practice the reads never overlap our writes.
///
/// We don't use `CGDataProviderCreateDirect` with locking callbacks (like softbuffer's master
/// branch) because CoreGraphics then copies the pixels into a temporary buffer of the same size on
/// every commit, and the freed temporary stays in the process's memory footprint.
///
/// The pixels are allocated with `mmap` instead of the global allocator: macOS's malloc keeps
/// freed large allocations around (dirty, counted in the footprint) for reuse, so every window
/// size that was ever used would otherwise stay in memory after a resize.
#[derive(Debug)]
struct Buffer {
    data_provider: CFRetained<CGDataProvider>,
    pixels: NonNull<u32>,
    len: usize,
    /// 0 until the buffer has been presented once, then 1 (single-buffering).
    age: u8,
}

// SAFETY: The pixels are only accessed through `&mut CGImpl` (see `BufferImpl`), and by
// CoreGraphics as described above.
unsafe impl Send for Buffer {}
// SAFETY: Same as above.
unsafe impl Sync for Buffer {}

impl Buffer {
    fn new(width: usize, height: usize) -> Self {
        unsafe extern "C-unwind" fn release(
            _info: *mut c_void,
            data: NonNull<c_void>,
            size: usize,
        ) {
            // SAFETY: `data` and `size` are the mapping created below, which nothing uses anymore.
            unsafe { unmap_pixels(data, size) };
        }

        let len = width * height;
        let size = len * size_of::<u32>();
        let pixels = map_pixels(size);

        // SAFETY: The data pointer and length are valid. Ownership moves to the provider, which
        // unmaps the data in `release`. The info pointer can be NULL, `release` doesn't use it.
        let data_provider = unsafe {
            CGDataProvider::with_data(ptr::null_mut(), pixels.as_ptr().cast(), size, Some(release))
        }
        .unwrap();
        let pixels = pixels.cast::<u32>();

        Self {
            data_provider,
            pixels,
            len,
            age: 0,
        }
    }

    /// The pixels. Dereferencing the pointer must not create overlapping references, and must
    /// follow the rules described on `Buffer` for when the pixels may be written.
    fn pixels(&self) -> *mut [u32] {
        slice_from_raw_parts_mut(self.pixels.as_ptr(), self.len)
    }
}

/// Allocate `size` zeroed bytes that are returned to the OS as soon as they are unmapped.
fn map_pixels(size: usize) -> NonNull<c_void> {
    // `mmap` rejects a zero length. Map at least one page, `unmap_pixels` rounds the same way.
    let len = mapped_len(size);
    // SAFETY: An anonymous private mapping with a valid length has no other preconditions.
    let ptr = unsafe {
        mmap(
            ptr::null_mut(),
            len,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON,
            -1,
            0,
        )
    };
    if ptr == MAP_FAILED {
        std::alloc::handle_alloc_error(std::alloc::Layout::from_size_align(len, 1).unwrap());
    }
    // SAFETY: `mmap` returns `MAP_FAILED` on failure, never null.
    unsafe { NonNull::new_unchecked(ptr) }
}

/// # Safety
///
/// `ptr` and `size` must come from `map_pixels`, and the memory must no longer be used.
unsafe fn unmap_pixels(ptr: NonNull<c_void>, size: usize) {
    // SAFETY: Upheld by the caller.
    unsafe { munmap(ptr.as_ptr(), mapped_len(size)) };
}

fn mapped_len(size: usize) -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();
    // SAFETY: `getpagesize` has no preconditions.
    let page = *PAGE_SIZE.get_or_init(|| unsafe { getpagesize() } as usize);
    size.max(1).div_ceil(page) * page
}

// From <sys/mman.h> on Apple platforms (libSystem, always linked). Declared here instead of
// depending on the `libc` crate, to keep this crate's manifest identical to upstream.
const PROT_READ: i32 = 0x01;
const PROT_WRITE: i32 = 0x02;
const MAP_PRIVATE: i32 = 0x0002;
const MAP_ANON: i32 = 0x1000;
const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, offset: i64)
        -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn getpagesize() -> i32;
}

#[derive(Debug)]
struct SendCALayer(Retained<CALayer>);

// SAFETY: CALayer is dubiously thread safe, like most things in Core Animation.
// But since we make sure to do our changes within a CATransaction, it is
// _probably_ fine for us to use CALayer from different threads.
//
// See also:
// https://developer.apple.com/documentation/quartzcore/catransaction/1448267-lock?language=objc
// https://stackoverflow.com/questions/76250226/how-to-render-content-of-calayer-on-a-background-thread
unsafe impl Send for SendCALayer {}
// SAFETY: Same as above.
unsafe impl Sync for SendCALayer {}

impl Deref for SendCALayer {
    type Target = CALayer;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

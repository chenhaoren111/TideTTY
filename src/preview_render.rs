//! Decode one page off the UI thread. Only the BGRA buffer crosses back to GPUI.
//! Quartz receives bytes, never a URL, file path, PDF viewer or action handler.

use std::sync::Arc;

pub(crate) struct Frame {
    pub width: u32,
    pub height: u32,
    pub pages: usize,
    /// Top row first, straight alpha, as expected by GPUI's image renderer.
    pub bgra: Vec<u8>,
}

#[cfg(test)]
pub(crate) fn render(bytes: &[u8], page: usize, max_edge: u32) -> Result<Frame, String> {
    render_shared(&Arc::new(bytes.to_vec()), page, max_edge)
}

pub(crate) fn render_shared(
    bytes: &Arc<Vec<u8>>,
    page: usize,
    max_edge: u32,
) -> Result<Frame, String> {
    if bytes.is_empty() || bytes.len() > crate::files::PREVIEW_LIMIT || max_edge == 0 {
        return Err("文件为空或超过预览限制".into());
    }
    // At most 36 MiB for the output, independent of zoom or display size.
    #[cfg(target_os = "macos")]
    {
        quartz::decode(bytes, page, max_edge.min(3072)).map_err(String::from)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = page;
        Err("此预览需要 macOS".into())
    }
}

#[cfg(target_os = "macos")]
mod quartz {
    use super::{Arc, Frame};
    use std::{ffi::c_void, ptr::null};

    type Result<T> = std::result::Result<T, &'static str>;
    type Ref = *const c_void;
    const BAD_IMAGE: &str = "图片损坏或格式不支持";
    const BAD_PDF: &str = "无法读取此 PDF";
    const BAD_PAGE: &str = "页码超出范围";
    const DRAW_FAILED: &str = "无法创建预览画布";
    const MEDIA_BOX: i32 = 0;
    const CROP_BOX: i32 = 1;
    const SINT32: isize = 3;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }
    #[repr(C)]
    struct Transform([f64; 6]);

    // These are the public 64-bit SDK signatures. All Create/Copy objects
    // below have Core Foundation ownership, including CGImage and CGContext.
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(obj: Ref);
        fn CFGetTypeID(obj: Ref) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: Ref, ty: isize, out: *mut i32) -> u8;
        fn CFNumberCreate(alloc: Ref, ty: isize, value: *const i32) -> Ref;
        fn CFStringGetCString(s: Ref, buf: *mut u8, len: isize, encoding: u32) -> u8;
        fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
        fn CFDictionaryCreate(
            alloc: Ref,
            keys: *const Ref,
            values: *const Ref,
            len: isize,
            key_callbacks: Ref,
            value_callbacks: Ref,
        ) -> Ref;
        static kCFBooleanTrue: Ref;
        static kCFBooleanFalse: Ref;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithDataProvider(provider: Ref, options: Ref) -> Ref;
        fn CGImageSourceGetType(source: Ref) -> Ref;
        fn CGImageSourceCopyPropertiesAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
        fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
        fn CGImageSourceGetStatusAtIndex(source: Ref, index: usize) -> i32;
        static kCGImageSourceShouldCache: Ref;
        static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
        static kCGImageSourceCreateThumbnailWithTransform: Ref;
        static kCGImageSourceThumbnailMaxPixelSize: Ref;
        static kCGImagePropertyPixelWidth: Ref;
        static kCGImagePropertyPixelHeight: Ref;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGBitmapContextCreate(
            data: *mut u8,
            width: usize,
            height: usize,
            bits: usize,
            stride: usize,
            space: Ref,
            flags: u32,
        ) -> Ref;
        fn CGContextDrawImage(context: Ref, rect: Rect, image: Ref);
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
        fn CGDataProviderCreateWithData(
            info: *mut c_void,
            data: Ref,
            size: usize,
            release: unsafe extern "C" fn(*mut c_void, Ref, usize),
        ) -> Ref;
        fn CGPDFDocumentCreateWithProvider(provider: Ref) -> Ref;
        fn CGPDFDocumentIsUnlocked(document: Ref) -> bool;
        fn CGPDFDocumentGetNumberOfPages(document: Ref) -> usize;
        fn CGPDFDocumentGetPage(document: Ref, index: usize) -> Ref;
        fn CGPDFPageGetBoxRect(page: Ref, which: i32) -> Rect;
        fn CGPDFPageGetRotationAngle(page: Ref) -> i32;
        fn CGPDFPageGetDrawingTransform(
            page: Ref,
            which: i32,
            rect: Rect,
            rotate: i32,
            preserve_aspect: bool,
        ) -> Transform;
        fn CGRectIntersection(a: Rect, b: Rect) -> Rect;
        fn CGContextScaleCTM(context: Ref, sx: f64, sy: f64);
        fn CGContextConcatCTM(context: Ref, transform: Transform);
        fn CGContextDrawPDFPage(context: Ref, page: Ref);
    }

    struct Owned(Ref);
    impl Owned {
        // SAFETY: Only use for +1 CF objects (Create/Copy rule), not Get results.
        unsafe fn take(value: Ref, error: &'static str) -> Result<Self> {
            if value.is_null() {
                Err(error)
            } else {
                Ok(Self(value))
            }
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: take checked the pointer and this wrapper is never cloned.
            unsafe { CFRelease(self.0) }
        }
    }

    fn provider(bytes: &Arc<Vec<u8>>) -> Result<Owned> {
        unsafe extern "C" fn release(info: *mut c_void, _: Ref, _: usize) {
            // SAFETY: info is exactly one strong reference transferred below.
            // Quartz may release it on any thread after the viewer has closed.
            unsafe { drop(Arc::from_raw(info.cast::<Vec<u8>>())) }
        }

        let info = Arc::into_raw(Arc::clone(bytes)).cast_mut().cast();
        // SAFETY: the extra Arc keeps the immutable Vec and its buffer alive
        // until Quartz releases the provider, even if a decoder retains it.
        unsafe {
            let raw =
                CGDataProviderCreateWithData(info, bytes.as_ptr().cast(), bytes.len(), release);
            if raw.is_null() {
                // No provider took ownership of the extra reference.
                drop(Arc::from_raw(info.cast::<Vec<u8>>()));
                return Err(DRAW_FAILED);
            }
            Owned::take(raw, DRAW_FAILED)
        }
    }

    #[test]
    fn provider_owns_source_until_its_last_release() {
        let bytes = Arc::new(super::tests::pdf());
        let weak = Arc::downgrade(&bytes);
        let first = provider(&bytes).unwrap();
        let second = provider(&bytes).unwrap();
        drop(bytes);
        drop(first);
        assert!(weak.upgrade().is_some());
        let page = pdf(&second, 0, 100).unwrap();
        drop(second);
        assert!(weak.upgrade().is_none());
        assert_eq!((page.width, page.height), (100, 60));
    }

    pub(super) fn decode(bytes: &Arc<Vec<u8>>, index: usize, edge: u32) -> Result<Frame> {
        let source = provider(bytes)?;
        if bytes.starts_with(b"%PDF-") {
            pdf(&source, index, edge)
        } else if index != 0 {
            Err(BAD_PAGE)
        } else {
            image(&source, edge)
        }
    }

    fn pdf(provider: &Owned, index: usize, edge: u32) -> Result<Frame> {
        // SAFETY: provider, document and its borrowed, one-based page stay live
        // until drawing finishes. Each invocation owns a separate document.
        unsafe {
            let doc = Owned::take(CGPDFDocumentCreateWithProvider(provider.0), BAD_PDF)?;
            if !CGPDFDocumentIsUnlocked(doc.0) {
                return Err("此 PDF 需要密码，无法预览");
            }
            let pages = CGPDFDocumentGetNumberOfPages(doc.0);
            if pages == 0 {
                return Err(BAD_PDF);
            }
            if index >= pages {
                return Err(BAD_PAGE);
            }
            let page = CGPDFDocumentGetPage(doc.0, index + 1);
            if page.is_null() {
                return Err(BAD_PDF);
            }
            let mut crop = CGRectIntersection(
                CGPDFPageGetBoxRect(page, CROP_BOX),
                CGPDFPageGetBoxRect(page, MEDIA_BOX),
            );
            if !crop.x.is_finite()
                || !crop.y.is_finite()
                || !(0.0 < crop.width && crop.width.is_finite())
                || !(0.0 < crop.height && crop.height.is_finite())
            {
                return Err(BAD_PDF);
            }
            if CGPDFPageGetRotationAngle(page).rem_euclid(180) == 90 {
                std::mem::swap(&mut crop.width, &mut crop.height);
            }
            let scale = f64::from(edge) / crop.width.max(crop.height);
            if !scale.is_finite() || scale <= 0.0 {
                return Err(BAD_PDF);
            }
            let dim = |v: f64| (v * scale).round().max(1.) as usize;
            canvas(
                dim(crop.width),
                dim(crop.height),
                pages,
                true,
                |ctx, rect| {
                    // Quartz only scales down. Set the raster density separately
                    // so vector content fills the viewport even at high zoom.
                    CGContextScaleCTM(ctx, scale, scale);
                    let area = Rect {
                        x: (rect.width / scale - crop.width) / 2.,
                        y: (rect.height / scale - crop.height) / 2.,
                        width: crop.width,
                        height: crop.height,
                    };
                    let transform = CGPDFPageGetDrawingTransform(page, CROP_BOX, area, 0, true);
                    if !transform.0.iter().all(|v| v.is_finite()) {
                        return Err(BAD_PDF);
                    }
                    CGContextConcatCTM(ctx, transform);
                    CGContextDrawPDFPage(ctx, page);
                    Ok(())
                },
            )
        }
    }

    fn image(provider: &Owned, edge: u32) -> Result<Frame> {
        // SAFETY: the source and property dictionary outlive their borrowed
        // values. Only the first frame is decoded, and only to a bounded bitmap.
        unsafe {
            let source = Owned::take(
                CGImageSourceCreateWithDataProvider(provider.0, null()),
                BAD_IMAGE,
            )?;
            let ty = CGImageSourceGetType(source.0);
            let mut name = [0u8; 64];
            const UTF8: u32 = 0x0800_0100;
            if ty.is_null()
                || CFStringGetCString(ty, name.as_mut_ptr(), name.len() as isize, UTF8) == 0
                || !matches!(
                    name.split(|&b| b == 0).next().unwrap_or_default(),
                    b"public.jpeg"
                        | b"public.png"
                        | b"public.tiff"
                        | b"public.heic"
                        | b"public.heif"
                        | b"com.compuserve.gif"
                        | b"org.webmproject.webp"
                        | b"com.microsoft.bmp"
                )
            {
                return Err(BAD_IMAGE);
            }
            let props = Owned::take(
                CGImageSourceCopyPropertiesAtIndex(source.0, 0, null()),
                BAD_IMAGE,
            )?;
            let dimension = |key| {
                let n = CFDictionaryGetValue(props.0, key);
                let mut value = 0;
                if n.is_null()
                    || CFGetTypeID(n) != CFNumberGetTypeID()
                    || CFNumberGetValue(n, SINT32, &mut value) == 0
                    || value <= 0
                {
                    return Err(BAD_IMAGE);
                }
                Ok(value as u64)
            };
            let w = dimension(kCGImagePropertyPixelWidth)?;
            let h = dimension(kCGImagePropertyPixelHeight)?;
            // Some codecs can allocate full-size intermediates during subsampling.
            if w.max(h) > 65_535 || w * h > 48_000_000 {
                return Err("图片尺寸过大，无法预览");
            }
            let size = u64::from(edge).min(w.max(h)) as i32;
            let limit = Owned::take(CFNumberCreate(null(), SINT32, &size), BAD_IMAGE)?;
            let keys = [
                kCGImageSourceShouldCache,
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ];
            let values = [kCFBooleanFalse, kCFBooleanTrue, kCFBooleanTrue, limit.0];
            let opts = Owned::take(
                CFDictionaryCreate(
                    null(),
                    keys.as_ptr(),
                    values.as_ptr(),
                    keys.len() as isize,
                    &raw const kCFTypeDictionaryKeyCallBacks,
                    &raw const kCFTypeDictionaryValueCallBacks,
                ),
                BAD_IMAGE,
            )?;
            let thumb = Owned::take(
                CGImageSourceCreateThumbnailAtIndex(source.0, 0, opts.0),
                BAD_IMAGE,
            )?;
            if CGImageSourceGetStatusAtIndex(source.0, 0) != 0 {
                return Err(BAD_IMAGE);
            }
            let width = CGImageGetWidth(thumb.0);
            let height = CGImageGetHeight(thumb.0);
            if width.max(height) > edge as usize {
                return Err(BAD_IMAGE);
            }
            canvas(width, height, 1, false, |ctx, rect| {
                CGContextDrawImage(ctx, rect, thumb.0);
                Ok(())
            })
        }
    }

    fn canvas(
        width: usize,
        height: usize,
        pages: usize,
        white: bool,
        draw: impl FnOnce(Ref, Rect) -> Result<()>,
    ) -> Result<Frame> {
        if width == 0 || height == 0 || width.max(height) > 3072 {
            return Err(DRAW_FAILED);
        }
        let mut bgra = vec![if white { 255 } else { 0 }; width * height * 4];
        // SAFETY: both dimensions are capped. The 8-bit BGRA context writes
        // directly to the vector and is dropped before Rust accesses it again.
        unsafe {
            const PREMULTIPLIED_FIRST_LE: u32 = (2 << 12) | 2;
            let space = Owned::take(CGColorSpaceCreateDeviceRGB(), DRAW_FAILED)?;
            let ctx = Owned::take(
                CGBitmapContextCreate(
                    bgra.as_mut_ptr(),
                    width,
                    height,
                    8,
                    width * 4,
                    space.0,
                    PREMULTIPLIED_FIRST_LE,
                ),
                DRAW_FAILED,
            )?;
            draw(
                ctx.0,
                Rect {
                    x: 0.,
                    y: 0.,
                    width: width as f64,
                    height: height as f64,
                },
            )?;
        }
        if !white {
            for pixel in bgra.as_chunks_mut::<4>().0 {
                let a = u16::from(pixel[3]);
                if a != 0 && a != 255 {
                    for channel in &mut pixel[..3] {
                        *channel = ((u16::from(*channel) * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
        }
        Ok(Frame {
            width: width as u32,
            height: height as u32,
            pages,
            bgra,
        })
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod tests {
    use super::*;
    use std::{fmt::Write, io::Cursor};

    // Two pages sharing one vector drawing. The crop has a non-zero origin,
    // and the second page is rotated 90 degrees clockwise.
    pub(crate) fn pdf() -> Vec<u8> {
        let marks = "1 0 0 rg 2 1 5 6 re f\n0 0 1 rg 7 4 5 3 re f\n";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /Resources << >> /MediaBox [0 0 16 8] /CropBox [2 1 12 7] >>",
            "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /Rotate 90 /Contents 5 0 R >>",
            &format!("<< /Length {} >>\nstream\n{marks}endstream", marks.len()),
        ];
        let mut doc = String::from("%PDF-1.4\n");
        let mut offsets = String::from("0000000000 65535 f \n");
        for (i, value) in objects.iter().enumerate() {
            writeln!(offsets, "{:010} 00000 n ", doc.len()).unwrap();
            writeln!(doc, "{} 0 obj\n{value}\nendobj", i + 1).unwrap();
        }
        let start = doc.len();
        writeln!(
            doc,
            "xref\n0 6\n{offsets}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
        )
        .unwrap();
        doc.into_bytes()
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> &[u8] {
        let start = (y * frame.width as usize + x) * 4;
        &frame.bgra[start..start + 4]
    }

    #[test]
    fn failed_render_releases_source() {
        for (data, page) in [(pdf(), 2), (b"not an image".to_vec(), 0)] {
            let bytes = Arc::new(data);
            assert!(render_shared(&bytes, page, 100).is_err());
            assert_eq!(Arc::strong_count(&bytes), 1);
        }
    }

    #[test]
    fn pdf_reads_one_cropped_rotated_page_in_display_order() {
        let bytes = pdf();
        let first = render(&bytes, 0, 100).unwrap();
        assert_eq!((first.pages, first.width, first.height), (2, 100, 60));
        assert!(pixel(&first, 12, 45)[2] > 220 && pixel(&first, 12, 45)[0] < 45);
        assert!(pixel(&first, 80, 15)[0] > 220 && pixel(&first, 80, 15)[2] < 45);
        assert_eq!(pixel(&first, 80, 45), &[255; 4]);
        let second = render(&bytes, 1, 100).unwrap();
        assert_eq!((second.pages, second.width, second.height), (2, 60, 100));
        assert!(pixel(&second, 15, 12)[0] < 45);
        assert!(pixel(&second, 45, 80)[2] < 45);
        assert_eq!(pixel(&second, 15, 80), &[255; 4]);
        assert!(render(&bytes, usize::MAX, 128).is_err());
        assert_eq!(render(&bytes, 0, u32::MAX).unwrap().width, 3072);
    }

    #[test]
    fn image_thumb_is_bgra_straight_alpha_and_never_upscaled() {
        use image::{ImageFormat, RgbaImage};
        let image = RgbaImage::from_raw(
            2,
            2,
            vec![255, 0, 0, 255, 255, 0, 0, 128, 0, 0, 255, 255, 0, 255, 0, 0],
        )
        .unwrap();
        let mut encoded = Cursor::new(Vec::new());
        image.write_to(&mut encoded, ImageFormat::Png).unwrap();
        let bytes = encoded.into_inner();
        let frame = render(&bytes, 0, 1024).unwrap();
        assert_eq!((frame.width, frame.height, frame.pages), (2, 2, 1));
        assert!(pixel(&frame, 0, 0)[0] < 45 && pixel(&frame, 0, 0)[2] > 220);
        assert!(pixel(&frame, 1, 0)[2] > 220 && pixel(&frame, 1, 0)[3] == 128);
        assert!(pixel(&frame, 0, 1)[0] > 220 && pixel(&frame, 0, 1)[2] < 45);
        assert_eq!(pixel(&frame, 1, 1)[3], 0);
        assert!(render(&bytes, 1, 32).is_err());
        assert!(render(&bytes, 0, 0).is_err());
        assert!(render(&bytes[..40], 0, 32).is_err());
        assert!(render(b"not a bitmap", 0, 32).is_err());
    }

    #[test]
    fn gif_and_bmp_preview_a_single_frame() {
        let gif =
            b"GIF89a\x01\0\x01\0\x80\0\0\xff\0\0\0\xff\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
        let mut bmp = Vec::from(*b"BM");
        for field in [
            58_u32,
            0,
            54,
            40,
            1,
            1,
            (24 << 16) | 1,
            0,
            4,
            0,
            0,
            0,
            0,
            0xff0000,
        ] {
            bmp.extend_from_slice(&field.to_le_bytes());
        }
        for bytes in [&gif[..], &bmp] {
            let f = render(bytes, 0, 128).unwrap();
            assert_eq!((f.width, f.height, f.pages), (1, 1, 1));
            assert!(f.bgra[2] > 220 && f.bgra[0] < 45);
        }
    }

    #[test]
    fn raster_formats_respect_the_requested_edge() {
        use image::{ImageFormat::*, RgbImage};
        let image = RgbImage::new(96, 48);
        for format in [Png, Jpeg, WebP, Tiff] {
            let mut encoded = Cursor::new(Vec::new());
            image.write_to(&mut encoded, format).unwrap();
            let f =
                render(&encoded.into_inner(), 0, 32).unwrap_or_else(|e| panic!("{format:?}: {e}"));
            assert_eq!((f.width, f.height), (32, 16), "{format:?}");
        }
    }
}

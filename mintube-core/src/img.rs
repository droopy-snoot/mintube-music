/// Decoded RGBA8 square or rectangular bitmap produced via OS-native decoder (WIC on Windows, GdkPixbuf on Linux).
#[derive(Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[cfg(windows)]
mod win {
    use super::RgbaImage;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    #[repr(C)]
    struct WicRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }

    const CLSID_WIC_IMAGING_FACTORY: Guid = Guid {
        d1: 0xCACAF262,
        d2: 0x9370,
        d3: 0x4615,
        d4: [0xA1, 0x3B, 0x9F, 0x55, 0x39, 0xDA, 0x4C, 0x0A],
    };
    const IID_IWIC_IMAGING_FACTORY: Guid = Guid {
        d1: 0xEC5EC8A9,
        d2: 0xC395,
        d3: 0x4314,
        d4: [0x9C, 0x77, 0x54, 0xD7, 0xA9, 0x35, 0xFF, 0x70],
    };
    const GUID_WIC_PIXEL_FORMAT_32BPP_BGRA: Guid = Guid {
        d1: 0x6FDDC324,
        d2: 0x4E03,
        d3: 0x4BFE,
        d4: [0xB1, 0x85, 0x3D, 0x77, 0x76, 0x8D, 0xC9, 0x0F],
    };
    const CLSCTX_INPROC_SERVER: u32 = 1;
    const COINIT_MULTITHREADED: u32 = 0;
    const WIC_DECODE_METADATA_CACHE_ON_DEMAND: u32 = 0;
    const WIC_BITMAP_INTERPOLATION_HIGH_QUALITY_CUBIC: u32 = 4;
    const WIC_BITMAP_DITHER_TYPE_NONE: u32 = 0;
    const WIC_BITMAP_PALETTE_TYPE_CUSTOM: u32 = 0;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    /// Minimal RAII wrapper for a raw COM interface pointer.
    struct ComPtr(*mut c_void);
    impl ComPtr {
        #[inline]
        unsafe fn vtbl(&self, slot: usize) -> *const c_void {
            let vtable = *(self.0 as *const *const *const c_void);
            *vtable.add(slot)
        }
    }
    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                        std::mem::transmute(self.vtbl(2));
                    release(self.0);
                }
            }
        }
    }

    /// Decode JPEG/PNG/WebP/GIF bytes via Windows Imaging Component and resize-to-fill a `side x side` RGBA8 square.
    pub fn decode_to_square_rgba(bytes: &[u8], side: u32) -> Option<RgbaImage> {
        if bytes.is_empty() || side == 0 {
            return None;
        }
        unsafe {
            let _ = CoInitializeEx(null_mut(), COINIT_MULTITHREADED);

            let mut factory_raw: *mut c_void = null_mut();
            if CoCreateInstance(
                &CLSID_WIC_IMAGING_FACTORY,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IWIC_IMAGING_FACTORY,
                &mut factory_raw,
            ) < 0
                || factory_raw.is_null()
            {
                return None;
            }
            let factory = ComPtr(factory_raw);

            // CreateStream (slot 14)
            let create_stream: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(factory.vtbl(14));
            let mut stream_raw: *mut c_void = null_mut();
            if create_stream(factory.0, &mut stream_raw) < 0 || stream_raw.is_null() {
                return None;
            }
            let stream = ComPtr(stream_raw);

            // IWICStream::InitializeFromMemory (slot 16)
            let init_mem: unsafe extern "system" fn(*mut c_void, *const u8, u32) -> i32 =
                std::mem::transmute(stream.vtbl(16));
            if init_mem(
                stream.0,
                bytes.as_ptr(),
                bytes.len().min(u32::MAX as usize) as u32,
            ) < 0
            {
                return None;
            }

            // CreateDecoderFromStream (slot 4)
            let create_dec: unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *const Guid,
                u32,
                *mut *mut c_void,
            ) -> i32 = std::mem::transmute(factory.vtbl(4));
            let mut dec_raw: *mut c_void = null_mut();
            if create_dec(
                factory.0,
                stream.0,
                null(),
                WIC_DECODE_METADATA_CACHE_ON_DEMAND,
                &mut dec_raw,
            ) < 0
                || dec_raw.is_null()
            {
                return None;
            }
            let dec = ComPtr(dec_raw);

            // IWICBitmapDecoder::GetFrame (slot 13)
            let get_frame: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(dec.vtbl(13));
            let mut frame_raw: *mut c_void = null_mut();
            if get_frame(dec.0, 0, &mut frame_raw) < 0 || frame_raw.is_null() {
                return None;
            }
            let frame = ComPtr(frame_raw);

            // IWICBitmapSource::GetSize (slot 3)
            let get_size: unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32) -> i32 =
                std::mem::transmute(frame.vtbl(3));
            let (mut src_w, mut src_h) = (0u32, 0u32);
            if get_size(frame.0, &mut src_w, &mut src_h) < 0 || src_w == 0 || src_h == 0 {
                return None;
            }

            let (scale_w, scale_h) = super::cover_scale(src_w, src_h, side);

            // CreateBitmapScaler (slot 11)
            let create_scaler: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(factory.vtbl(11));
            let mut scaler_raw: *mut c_void = null_mut();
            if create_scaler(factory.0, &mut scaler_raw) < 0 || scaler_raw.is_null() {
                return None;
            }
            let scaler = ComPtr(scaler_raw);

            // IWICBitmapScaler::Initialize (slot 8)
            let init_scaler: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32) -> i32 =
                std::mem::transmute(scaler.vtbl(8));
            if init_scaler(
                scaler.0,
                frame.0,
                scale_w,
                scale_h,
                WIC_BITMAP_INTERPOLATION_HIGH_QUALITY_CUBIC,
            ) < 0
            {
                return None;
            }

            // CreateFormatConverter (slot 10)
            let create_conv: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(factory.vtbl(10));
            let mut conv_raw: *mut c_void = null_mut();
            if create_conv(factory.0, &mut conv_raw) < 0 || conv_raw.is_null() {
                return None;
            }
            let conv = ComPtr(conv_raw);

            // IWICFormatConverter::Initialize (slot 8)
            let init_conv: unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *const Guid,
                u32,
                *mut c_void,
                f64,
                u32,
            ) -> i32 = std::mem::transmute(conv.vtbl(8));
            if init_conv(
                conv.0,
                scaler.0,
                &GUID_WIC_PIXEL_FORMAT_32BPP_BGRA,
                WIC_BITMAP_DITHER_TYPE_NONE,
                null_mut(),
                0.0,
                WIC_BITMAP_PALETTE_TYPE_CUSTOM,
            ) < 0
            {
                return None;
            }

            // CopyPixels (slot 7) with center-crop rect.
            let copy_pixels: unsafe extern "system" fn(
                *mut c_void,
                *const WicRect,
                u32,
                u32,
                *mut u8,
            ) -> i32 = std::mem::transmute(conv.vtbl(7));
            let crop = WicRect {
                x: ((scale_w - side) / 2) as i32,
                y: ((scale_h - side) / 2) as i32,
                width: side as i32,
                height: side as i32,
            };
            let stride = side * 4;
            let mut data = vec![0u8; (stride * side) as usize];
            if copy_pixels(conv.0, &crop, stride, data.len() as u32, data.as_mut_ptr()) < 0 {
                return None;
            }
            // Convert BGRA -> RGBA in place.
            for px in data.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            Some(RgbaImage {
                width: side,
                height: side,
                data,
            })
        }
    }
}

#[cfg(not(windows))]
mod unix {
    use super::RgbaImage;
    use std::ffi::{c_int, c_void};
    use std::ptr::null_mut;

    const GDK_INTERP_BILINEAR: c_int = 2;

    #[link(name = "gdk_pixbuf-2.0")]
    extern "C" {
        fn gdk_pixbuf_loader_new() -> *mut c_void;
        fn gdk_pixbuf_loader_write(
            loader: *mut c_void,
            buf: *const u8,
            count: usize,
            error: *mut *mut c_void,
        ) -> c_int;
        fn gdk_pixbuf_loader_close(loader: *mut c_void, error: *mut *mut c_void) -> c_int;
        fn gdk_pixbuf_loader_get_pixbuf(loader: *mut c_void) -> *mut c_void;
        fn gdk_pixbuf_get_width(pixbuf: *const c_void) -> c_int;
        fn gdk_pixbuf_get_height(pixbuf: *const c_void) -> c_int;
        fn gdk_pixbuf_get_rowstride(pixbuf: *const c_void) -> c_int;
        fn gdk_pixbuf_get_n_channels(pixbuf: *const c_void) -> c_int;
        fn gdk_pixbuf_get_pixels(pixbuf: *const c_void) -> *const u8;
        fn gdk_pixbuf_scale_simple(
            src: *const c_void,
            dest_width: c_int,
            dest_height: c_int,
            interp_type: c_int,
        ) -> *mut c_void;
    }

    #[link(name = "gobject-2.0")]
    extern "C" {
        fn g_object_unref(object: *mut c_void);
    }

    struct GObject(*mut c_void);
    impl Drop for GObject {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    g_object_unref(self.0);
                }
            }
        }
    }

    /// Decode JPEG/PNG/WebP/GIF bytes via system `gdk-pixbuf-2.0` and resize-to-fill a `side x side` RGBA8 square.
    pub fn decode_to_square_rgba(bytes: &[u8], side: u32) -> Option<RgbaImage> {
        if bytes.is_empty() || side == 0 {
            return None;
        }
        unsafe {
            let loader_raw = gdk_pixbuf_loader_new();
            if loader_raw.is_null() {
                return None;
            }
            let loader = GObject(loader_raw);

            if gdk_pixbuf_loader_write(loader.0, bytes.as_ptr(), bytes.len(), null_mut()) == 0 {
                let _ = gdk_pixbuf_loader_close(loader.0, null_mut());
                return None;
            }
            if gdk_pixbuf_loader_close(loader.0, null_mut()) == 0 {
                return None;
            }

            // Borrowed reference owned by `loader`; valid while `loader` lives.
            let src = gdk_pixbuf_loader_get_pixbuf(loader.0);
            if src.is_null() {
                return None;
            }
            let src_w = gdk_pixbuf_get_width(src);
            let src_h = gdk_pixbuf_get_height(src);
            if src_w <= 0 || src_h <= 0 {
                return None;
            }

            let (scale_w, scale_h) = super::cover_scale(src_w as u32, src_h as u32, side);
            let scaled_raw = gdk_pixbuf_scale_simple(
                src,
                scale_w as c_int,
                scale_h as c_int,
                GDK_INTERP_BILINEAR,
            );
            if scaled_raw.is_null() {
                return None;
            }
            let scaled = GObject(scaled_raw);

            let n_ch = gdk_pixbuf_get_n_channels(scaled.0);
            let rowstride = gdk_pixbuf_get_rowstride(scaled.0);
            let pixels = gdk_pixbuf_get_pixels(scaled.0);
            if pixels.is_null() || (n_ch != 3 && n_ch != 4) || rowstride <= 0 {
                return None;
            }

            let crop_x = ((scale_w - side) / 2) as usize;
            let crop_y = ((scale_h - side) / 2) as usize;
            let ch = n_ch as usize;
            let stride = rowstride as usize;
            let s_usize = side as usize;
            let mut data = vec![0u8; s_usize * s_usize * 4];
            for y in 0..s_usize {
                let row_ptr = pixels.add((crop_y + y) * stride + crop_x * ch);
                let row = std::slice::from_raw_parts(row_ptr, s_usize * ch);
                let dst = &mut data[y * s_usize * 4..(y + 1) * s_usize * 4];
                if ch == 4 {
                    dst.copy_from_slice(row);
                } else {
                    for (px_in, px_out) in row.chunks_exact(3).zip(dst.chunks_exact_mut(4)) {
                        px_out[0] = px_in[0];
                        px_out[1] = px_in[1];
                        px_out[2] = px_in[2];
                        px_out[3] = 255;
                    }
                }
            }

            Some(RgbaImage {
                width: side,
                height: side,
                data,
            })
        }
    }
}

/// Scale proportionally so the shorter edge matches `side` (for center-cropping to `side x side`).
fn cover_scale(src_w: u32, src_h: u32, side: u32) -> (u32, u32) {
    if src_w >= src_h {
        let sw = ((src_w as f64 * side as f64) / src_h as f64)
            .round()
            .max(side as f64) as u32;
        (sw, side)
    } else {
        let sh = ((src_h as f64 * side as f64) / src_w as f64)
            .round()
            .max(side as f64) as u32;
        (side, sh)
    }
}

#[cfg(windows)]
pub use win::decode_to_square_rgba;

#[cfg(not(windows))]
pub use unix::decode_to_square_rgba;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_embedded_project_png() {
        let png = include_bytes!("../assets/mintube.png");
        let img = decode_to_square_rgba(png, 48).expect("image decode failed");
        assert_eq!(img.width, 48);
        assert_eq!(img.height, 48);
        assert_eq!(img.data.len(), 48 * 48 * 4);
        // Center pixel should be bright mint from the middle bar.
        let idx = (24 * 48 + 24) * 4;
        assert!(
            img.data[idx + 1] > 150,
            "expected mint green at center, got {:?}",
            &img.data[idx..idx + 4]
        );
    }

    #[test]
    fn cover_scale_preserves_shorter_edge() {
        assert_eq!(cover_scale(100, 50, 20), (40, 20));
        assert_eq!(cover_scale(50, 100, 20), (20, 40));
        assert_eq!(cover_scale(64, 64, 48), (48, 48));
    }
}

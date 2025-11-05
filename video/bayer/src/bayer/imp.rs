use std::sync::LazyLock;
use gst::glib;
use gst::prelude::*;
use gst::subclass::prelude::*;
use gst_base::subclass::prelude::*;
use gst_video::VideoFrameExt;
use gst_video::VideoFrameRef;
use rayon::prelude::*;


// SIMD feature detection
cfg_if::cfg_if! {
    if #[cfg(target_arch = "x86_64")] {
        use std::arch::x86_64::*;

        #[target_feature(enable = "avx2")]
        unsafe fn has_avx2() -> bool {
            is_x86_feature_detected!("avx2")
        }

        #[target_feature(enable = "sse2")]
        unsafe fn has_sse2() -> bool {
            is_x86_feature_detected!("sse2")
        }
    } else if #[cfg(target_arch = "aarch64")] {
        use std::arch::aarch64::*;

        fn has_neon() -> bool {
            std::arch::is_aarch64_feature_detected!("neon")
        }
    }
}

static CAT: LazyLock<gst::DebugCategory> = LazyLock::new(|| {
    gst::DebugCategory::new(
        "rsbayer2rgb",
        gst::DebugColorFlags::empty(),
        Some("Bayer to RGB converter"),
    )
});

#[derive(Default)]
pub struct RsBayer2Rgb {
    state: std::sync::Mutex<Option<State>>,
}

struct State {
    in_info: InputInfo,
    out_info: gst_video::VideoInfo,
}

struct InputInfo {
    width: usize,
    height: usize,
    stride: usize,
}

impl RsBayer2Rgb {}

#[glib::object_subclass]
impl ObjectSubclass for RsBayer2Rgb {
    const NAME: &'static str = "GstRsBayer2Rgb";
    type Type = super::RsBayer2Rgb;
    type ParentType = gst_base::BaseTransform;  // Changed from VideoFilter
}

impl ObjectImpl for RsBayer2Rgb {}
impl GstObjectImpl for RsBayer2Rgb {}

impl ElementImpl for RsBayer2Rgb {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static ELEMENT_METADATA: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new(
                "Bayer to RGB Converter",
                "Filter/Converter/Video",
                "Converts Bayer RGGB to RGB using parallel bilinear interpolation",
                "Your Name <your.email@example.com>",
            )
        });
        Some(&*ELEMENT_METADATA)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        static PAD_TEMPLATES: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(|| {
            let sink_caps = gst::Caps::builder("video/x-bayer")
                .field("format", "rggb")
                .field("width", gst::IntRange::new(1, i32::MAX))
                .field("height", gst::IntRange::new(1, i32::MAX))
                .field("framerate", gst::FractionRange::new(
                    gst::Fraction::new(0, 1),
                    gst::Fraction::new(i32::MAX, 1),
                ))
                .build();

            let sink_pad_template = gst::PadTemplate::new(
                "sink",
                gst::PadDirection::Sink,
                gst::PadPresence::Always,
                &sink_caps,
            )
            .unwrap();

            let src_caps = gst_video::VideoCapsBuilder::new()
                .format_list([
                    gst_video::VideoFormat::Rgb,
                    gst_video::VideoFormat::Bgr,
                    gst_video::VideoFormat::Rgbx,
                    gst_video::VideoFormat::Bgrx,
                    gst_video::VideoFormat::Rgba,
                    gst_video::VideoFormat::Bgra,
                ])
                .build();

            let src_pad_template = gst::PadTemplate::new(
                "src",
                gst::PadDirection::Src,
                gst::PadPresence::Always,
                &src_caps,
            )
            .unwrap();

            vec![src_pad_template, sink_pad_template]
        });

        PAD_TEMPLATES.as_ref()
    }
}

impl BaseTransformImpl for RsBayer2Rgb {
    const MODE: gst_base::subclass::BaseTransformMode =
        gst_base::subclass::BaseTransformMode::NeverInPlace;
    const PASSTHROUGH_ON_SAME_CAPS: bool = false;
    const TRANSFORM_IP_ON_PASSTHROUGH: bool = false;

    fn transform_caps(
        &self,
        direction: gst::PadDirection,
        caps: &gst::Caps,
        filter: Option<&gst::Caps>,
    ) -> Option<gst::Caps> {
        let other_caps = if direction == gst::PadDirection::Src {
            // Transform src caps to sink caps (RGB -> Bayer)
            let mut result = gst::Caps::new_empty();

            for s in caps.iter() {
                let width = s.get::<i32>("width").ok();
                let height = s.get::<i32>("height").ok();
                let framerate = s.get::<gst::Fraction>("framerate").ok();

                let mut new_s = gst::Structure::builder("video/x-bayer")
                    .field("format", "rggb");

                if let Some(w) = width {
                    new_s = new_s.field("width", w);
                }
                if let Some(h) = height {
                    new_s = new_s.field("height", h);
                }
                if let Some(fr) = framerate {
                    new_s = new_s.field("framerate", fr);
                }

                result.get_mut().unwrap().append_structure(new_s.build());
            }
            result
        } else {
            // Transform sink caps to src caps (Bayer -> RGB)
            let mut result = gst::Caps::new_empty();

            for s in caps.iter() {
                let width = s.get::<i32>("width").ok();
                let height = s.get::<i32>("height").ok();
                let framerate = s.get::<gst::Fraction>("framerate").ok();

                // Create RGB variants
                for format in [
                    gst_video::VideoFormat::Rgb,
                    gst_video::VideoFormat::Bgr,
                    gst_video::VideoFormat::Rgbx,
                    gst_video::VideoFormat::Bgrx,
                ] {
                    let mut new_s = gst::Structure::builder("video/x-raw")
                        .field("format", format.to_str());

                    if let Some(w) = width {
                        new_s = new_s.field("width", w);
                    }
                    if let Some(h) = height {
                        new_s = new_s.field("height", h);
                    }
                    if let Some(fr) = framerate {
                        new_s = new_s.field("framerate", fr);
                    }

                    result.get_mut().unwrap().append_structure(new_s.build());
                }
            }
            result
        };

        gst::info!(
            CAT,
            imp = self,
            "Transformed caps from {} to {} in direction {:?}",
            caps,
            other_caps,
            direction
        );

        if let Some(filter) = filter {
            Some(filter.intersect_with_mode(&other_caps, gst::CapsIntersectMode::First))
        } else {
            Some(other_caps)
        }
    }

    fn set_caps(
        &self,
        incaps: &gst::Caps,
        outcaps: &gst::Caps,
    ) -> Result<(), gst::LoggableError> {
        gst::info!(CAT, imp = self, "Input caps: {}", incaps);
        gst::info!(CAT, imp = self, "Output caps: {}", outcaps);

        // Parse Bayer input caps manually (VideoInfo doesn't support Bayer)
        let s = incaps.structure(0).unwrap();
        let width = s.get::<i32>("width")
            .map_err(|_| gst::loggable_error!(CAT, "No width in caps"))? as usize;
        let height = s.get::<i32>("height")
            .map_err(|_| gst::loggable_error!(CAT, "No height in caps"))? as usize;

        // For Bayer, stride is typically width (1 byte per pixel) but may be padded
        // Use width as stride - GStreamer will pad if needed
        let stride = width;

        let in_info = InputInfo {
            width,
            height,
            stride,
        };

        // Parse RGB output caps using VideoInfo
        let out_info = gst_video::VideoInfo::from_caps(outcaps)
            .map_err(|_| gst::loggable_error!(CAT, "Failed to parse output caps"))?;

        gst::info!(CAT, imp = self, "Input: {}x{}, stride: {}", width, height, stride);
        gst::info!(CAT, imp = self, "Output: {:?}, stride: {}", out_info.format(), out_info.stride()[0]);

        *self.state.lock().unwrap() = Some(State { in_info, out_info });

        Ok(())
    }

    fn transform(
        &self,
        inbuf: &gst::Buffer,
        outbuf: &mut gst::BufferRef,
    ) -> Result<gst::FlowSuccess, gst::FlowError> {
        let state = self.state.lock().unwrap();
        let state = state.as_ref().ok_or(gst::FlowError::NotNegotiated)?;

        // Map input buffer (Bayer data)
        let in_map = inbuf.map_readable().map_err(|_| gst::FlowError::Error)?;
        let in_data = in_map.as_slice();

        // Map output buffer (RGB data) - wrapping in VideoFrame for convenience
        let mut out_frame = gst_video::VideoFrameRef::from_buffer_ref_writable(
            outbuf,
            &state.out_info,
        )
        .map_err(|_| gst::FlowError::Error)?;

        let out_stride = out_frame.plane_stride()[0] as usize;
        let out_format = out_frame.format().clone();
        let out_data = out_frame.plane_data_mut(0).unwrap();

        gst::trace!(
            CAT,
            imp = self,
            "Transform: {}x{}, in_stride={}, out_stride={}, format={:?}",
            state.in_info.width,
            state.in_info.height,
            state.in_info.stride,
            out_stride,
            out_format
        );

        // Dispatch based on output format
        match out_format {
            gst_video::VideoFormat::Rgb => {
                demosaic_rggb_parallel_dispatch(
                    in_data,
                    out_data,
                    state.in_info.width,
                    state.in_info.height,
                    state.in_info.stride,
                    out_stride,
                    3,
                    |out_p, r, g, b| {
                        out_p[0] = r;
                        out_p[1] = g;
                        out_p[2] = b;
                    },
                );
            }
            gst_video::VideoFormat::Bgr => {
                demosaic_rggb_parallel_dispatch(
                    in_data,
                    out_data,
                    state.in_info.width,
                    state.in_info.height,
                    state.in_info.stride,
                    out_stride,
                    3,
                    |out_p, r, g, b| {
                        out_p[0] = b;
                        out_p[1] = g;
                        out_p[2] = r;
                    },
                );
            }
            gst_video::VideoFormat::Rgbx | gst_video::VideoFormat::Rgba => {
                demosaic_rggb_parallel_dispatch(
                    in_data,
                    out_data,
                    state.in_info.width,
                    state.in_info.height,
                    state.in_info.stride,
                    out_stride,
                    4,
                    |out_p, r, g, b| {
                        out_p[0] = r;
                        out_p[1] = g;
                        out_p[2] = b;
                        out_p[3] = 255;
                    },
                );
            }
            gst_video::VideoFormat::Bgrx | gst_video::VideoFormat::Bgra => {
                demosaic_rggb_parallel_dispatch(
                    in_data,
                    out_data,
                    state.in_info.width,
                    state.in_info.height,
                    state.in_info.stride,
                    out_stride,
                    4,
                    |out_p, r, g, b| {
                        out_p[0] = b;
                        out_p[1] = g;
                        out_p[2] = r;
                        out_p[3] = 255;
                    },
                );
            }
            _ => {
                gst::error!(CAT, imp = self, "Unsupported output format: {:?}", out_format);
                return Err(gst::FlowError::NotNegotiated);
            }
        }

        Ok(gst::FlowSuccess::Ok)
    }
}
// Parallel demosaicing function
fn demosaic_rggb_parallel<F>(
    in_data: &[u8],
    out_data: &mut [u8],
    width: usize,
    height: usize,
    in_stride: usize,
    out_stride: usize,
    bytes_per_pixel: usize,
    write_pixel: F,
) where
    F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
{
    let out_line_bytes = width * bytes_per_pixel;

    // Process rows in parallel (skip first and last for edge handling)
    out_data
        .par_chunks_mut(out_stride)
        .enumerate()
        .skip(1)
        .take(height - 2)
        .for_each(|(y, out_line)| {
            for x in 1..width - 1 {
                let (r, g, b) = demosaic_pixel_rggb(in_data, in_stride, x, y);

                let out_idx = x * bytes_per_pixel;
                if out_idx + bytes_per_pixel <= out_line_bytes {
                    write_pixel(&mut out_line[out_idx..], r, g, b);
                }
            }
        });

    // Handle edge rows (first and last) without parallelization
    // First row
    for x in 0..width {
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, 0);
        let out_idx = x * bytes_per_pixel;
        if out_idx + bytes_per_pixel <= out_line_bytes {
            write_pixel(&mut out_data[out_idx..], r, g, b);
        }
    }

    // Last row
    let last_row_offset = (height - 1) * out_stride;
    for x in 0..width {
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, height - 1);
        let out_idx = x * bytes_per_pixel;
        if out_idx + bytes_per_pixel <= out_line_bytes && last_row_offset + out_idx < out_data.len() {
            write_pixel(&mut out_data[last_row_offset + out_idx..], r, g, b);
        }
    }

    // Handle edge columns in already processed rows
    for y in 1..height - 1 {
        // First column
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, 0, y);
        let out_offset = y * out_stride;
        if out_offset + bytes_per_pixel <= out_data.len() {
            write_pixel(&mut out_data[out_offset..], r, g, b);
        }

        // Last column
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, width - 1, y);
        let out_offset = y * out_stride + (width - 1) * bytes_per_pixel;
        if out_offset + bytes_per_pixel <= out_data.len() {
            write_pixel(&mut out_data[out_offset..], r, g, b);
        }
    }
}

// Bilinear interpolation for RGGB Bayer pattern
fn demosaic_pixel_rggb(bayer: &[u8], stride: usize, x: usize, y: usize) -> (u8, u8, u8) {
    let idx = y * stride + x;

    if y % 2 == 0 {
        // Even row: R G R G R G...
        if x % 2 == 0 {
            // Red pixel position
            let r = bayer[idx];
            let g = (bayer[idx - 1] as u16
                + bayer[idx + 1] as u16
                + bayer[idx - stride] as u16
                + bayer[idx + stride] as u16)
                / 4;
            let b = (bayer[idx - stride - 1] as u16
                + bayer[idx - stride + 1] as u16
                + bayer[idx + stride - 1] as u16
                + bayer[idx + stride + 1] as u16)
                / 4;
            (r, g as u8, b as u8)
        } else {
            // Green pixel (Gr) position
            let r = (bayer[idx - 1] as u16 + bayer[idx + 1] as u16) / 2;
            let g = bayer[idx];
            let b = (bayer[idx - stride] as u16 + bayer[idx + stride] as u16) / 2;
            (r as u8, g, b as u8)
        }
    } else {
        // Odd row: G B G B G B...
        if x % 2 == 0 {
            // Green pixel (Gb) position
            let r = (bayer[idx - stride] as u16 + bayer[idx + stride] as u16) / 2;
            let g = bayer[idx];
            let b = (bayer[idx - 1] as u16 + bayer[idx + 1] as u16) / 2;
            (r as u8, g, b as u8)
        } else {
            // Blue pixel position
            let r = (bayer[idx - stride - 1] as u16
                + bayer[idx - stride + 1] as u16
                + bayer[idx + stride - 1] as u16
                + bayer[idx + stride + 1] as u16)
                / 4;
            let g = (bayer[idx - 1] as u16
                + bayer[idx + 1] as u16
                + bayer[idx - stride] as u16
                + bayer[idx + stride] as u16)
                / 4;
            let b = bayer[idx];
            (r as u8, g as u8, b)
        }
    }
}

// Edge pixel handling (simple replication)
fn demosaic_pixel_edge(
    bayer: &[u8],
    stride: usize,
    width: usize,
    height: usize,
    x: usize,
    y: usize,
) -> (u8, u8, u8) {
    // Clamp coordinates to valid range
    let x_clamped = x.clamp(1, width - 2);
    let y_clamped = y.clamp(1, height - 2);

    // Use the clamped coordinates for interpolation
    demosaic_pixel_rggb(bayer, stride, x_clamped, y_clamped)
}

// SIMD dispatch function
fn demosaic_rggb_parallel_dispatch<F>(
    in_data: &[u8],
    out_data: &mut [u8],
    width: usize,
    height: usize,
    in_stride: usize,
    out_stride: usize,
    bytes_per_pixel: usize,
    write_pixel: F,
) where
    F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
{
    cfg_if::cfg_if! {
        if #[cfg(target_arch = "x86_64")] {
            // x86_64 SIMD dispatch
            unsafe {
                if is_x86_feature_detected!("avx2") {
                    gst::debug!(CAT, "Using AVX2 SIMD implementation");
                    return demosaic_rggb_parallel_avx2(in_data, out_data, width, height,
                                                     in_stride, out_stride, bytes_per_pixel, write_pixel);
                } else if is_x86_feature_detected!("sse2") {
                    gst::debug!(CAT, "Using SSE2 SIMD implementation");
                    return demosaic_rggb_parallel_sse2(in_data, out_data, width, height,
                                                     in_stride, out_stride, bytes_per_pixel, write_pixel);
                }
            }
        } else if #[cfg(target_arch = "aarch64")] {
            // ARM NEON dispatch
            if std::arch::is_aarch64_feature_detected!("neon") {
                gst::debug!(CAT, "Using NEON SIMD implementation");
                unsafe {
                    return demosaic_rggb_parallel_neon(in_data, out_data, width, height,
                                                   in_stride, out_stride, bytes_per_pixel, write_pixel);
    }
}

// ARM NEON SIMD implementations
cfg_if::cfg_if! {
    if #[cfg(target_arch = "aarch64")] {
        // NEON-optimized pixel interpolation for RGGB Bayer pattern
        #[target_feature(enable = "neon")]
        unsafe fn demosaic_pixel_rggb_neon(
            bayer: &[u8],
            stride: usize,
            x: usize,
            y: usize
        ) -> (u8, u8, u8) {
            // For now, fallback to scalar implementation
            // Full NEON implementation will be added in next iteration
            demosaic_pixel_rggb(bayer, stride, x, y)
        }

        // Process 16 pixels at once using NEON
        #[target_feature(enable = "neon")]
        unsafe fn process_16_pixels_neon(
            bayer: &[u8],
            stride: usize,
            x: usize,
            y: usize,
            out_pixels: &mut [u8],
            bytes_per_pixel: usize,
            write_pixel: &dyn Fn(&mut [u8], u8, u8, u8),
        ) {
            // Load 16 pixels from different positions in the Bayer pattern
            // This is a simplified version - full implementation would handle
            // all the different Bayer pattern positions (R, Gr, Gb, B)

            let base_idx = y * stride + x;

            // Load center pixels and neighbors using NEON
            let center = vld1q_u8(bayer.as_ptr().add(base_idx));

            // For red pixels (even row, even column)
            if y % 2 == 0 && x % 2 == 0 {
                // Load neighbors for green and blue interpolation
                let top = vld1q_u8(bayer.as_ptr().add(base_idx - stride));
                let bottom = vld1q_u8(bayer.as_ptr().add(base_idx + stride));

                // Convert to 16-bit for averaging
                let center_16 = vmovl_u8(vget_low_u8(center));
                let top_16 = vmovl_u8(vget_low_u8(top));
                let bottom_16 = vmovl_u8(vget_low_u8(bottom));

                // Average top and bottom for green (simplified)
                let green_avg = vshrq_n_u16(vaddq_u16(top_16, bottom_16), 1);

                // Store results (simplified - full version would handle all 16 pixels)
                let mut r_result = [0u8; 16];
                let mut g_result = [0u8; 16];
                let mut b_result = [0u8; 16];

                vst1q_u8(r_result.as_mut_ptr(), center);
                vst1q_u8(g_result.as_mut_ptr(), vcombine_u8(vqmovn_u16(green_avg), vdup_n_u8(0)));

                // Write pixels to output
                for i in 0..16.min(out_pixels.len() / bytes_per_pixel) {
                    let out_idx = i * bytes_per_pixel;
                    write_pixel(&mut out_pixels[out_idx..], r_result[i], g_result[i], b_result[i]);
                }
            } else {
                // Fallback to scalar for other patterns
                for i in 0..16.min(out_pixels.len() / bytes_per_pixel) {
                    let (r, g, b) = demosaic_pixel_rggb(bayer, stride, x + i, y);
                    let out_idx = i * bytes_per_pixel;
                    write_pixel(&mut out_pixels[out_idx..], r, g, b);
                }
            }
        }

        // Full NEON parallel implementation
        unsafe fn demosaic_rggb_parallel_neon_impl<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            let out_line_bytes = width * bytes_per_pixel;

            // Process rows in parallel with NEON optimization
            out_data
                .par_chunks_mut(out_stride)
                .enumerate()
                .skip(1)
                .take(height - 2)
                .for_each(|(y, out_line)| {
                    let mut x = 1;

                    // Process 16 pixels at a time using NEON
                    while x + 16 < width - 1 {
                        let mut temp_out = [0u8; 16 * 4]; // Max 4 bytes per pixel
                        process_16_pixels_neon(
                            in_data,
                            in_stride,
                            x,
                            y,
                            &mut temp_out,
                            bytes_per_pixel,
                            &write_pixel,
                        );

                        // Copy results to output
                        for i in 0..16 {
                            let out_idx = (x + i) * bytes_per_pixel;
                            if out_idx + bytes_per_pixel <= out_line_bytes {
                                out_line[out_idx..out_idx + bytes_per_pixel]
                                    .copy_from_slice(&temp_out[i * bytes_per_pixel..(i + 1) * bytes_per_pixel]);
                            }
                        }

                        x += 16;
                    }

                    // Handle remaining pixels with scalar implementation
                    for x_rem in x..width - 1 {
                        let (r, g, b) = demosaic_pixel_rggb(in_data, in_stride, x_rem, y);
                        let out_idx = x_rem * bytes_per_pixel;
                        if out_idx + bytes_per_pixel <= out_line_bytes {
                            write_pixel(&mut out_line[out_idx..], r, g, b);
                        }
                    }
                });

            // Handle edges with scalar implementation
            // First row
            for x in 0..width {
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, 0);
                let out_idx = x * bytes_per_pixel;
                if out_idx + bytes_per_pixel <= out_line_bytes {
                    write_pixel(&mut out_data[out_idx..], r, g, b);
                }
            }

            // Last row
            let last_row_offset = (height - 1) * out_stride;
            for x in 0..width {
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, height - 1);
                let out_idx = x * bytes_per_pixel;
                if out_idx + bytes_per_pixel <= out_line_bytes && last_row_offset + out_idx < out_data.len() {
                    write_pixel(&mut out_data[last_row_offset + out_idx..], r, g, b);
                }
            }

            // Handle edge columns in already processed rows
            for y in 1..height - 1 {
                // First column
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, 0, y);
                let out_offset = y * out_stride;
                if out_offset + bytes_per_pixel <= out_data.len() {
                    write_pixel(&mut out_data[out_offset..], r, g, b);
                }

                // Last column
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, width - 1, y);
                let out_offset = y * out_stride + (width - 1) * bytes_per_pixel;
                if out_offset + bytes_per_pixel <= out_data.len() {
                    write_pixel(&mut out_data[out_offset..], r, g, b);
                }
            }
        }
    }
}
    }
}

// x86_64 AVX2 SIMD implementations
cfg_if::cfg_if! {
    if #[cfg(target_arch = "x86_64")] {
        // AVX2-optimized pixel interpolation for RGGB Bayer pattern
        #[target_feature(enable = "avx2")]
        unsafe fn demosaic_pixel_rggb_avx2(
            bayer: &[u8],
            stride: usize,
            x: usize,
            y: usize
        ) -> (u8, u8, u8) {
            // For now, fallback to scalar implementation
            // Full AVX2 implementation will be added in next iteration
            demosaic_pixel_rggb(bayer, stride, x, y)
        }

        // Process 8 pixels at once using AVX2
        #[target_feature(enable = "avx2")]
        unsafe fn process_8_pixels_avx2(
            bayer: &[u8],
            stride: usize,
            x: usize,
            y: usize,
            out_pixels: &mut [u8],
            bytes_per_pixel: usize,
            write_pixel: &dyn Fn(&mut [u8], u8, u8, u8),
        ) {
            // Load 8 pixels from different positions in the Bayer pattern
            // This is a simplified version - full implementation would handle
            // all the different Bayer pattern positions (R, Gr, Gb, B)

            let base_idx = y * stride + x;

            // Load center pixels and neighbors using SIMD
            let center = _mm256_loadu_si256(bayer.as_ptr().add(base_idx) as *const __m256i);

            // For red pixels (even row, even column)
            if y % 2 == 0 && x % 2 == 0 {
                // Load neighbors for green and blue interpolation
                let top = _mm256_loadu_si256(bayer.as_ptr().add(base_idx - stride) as *const __m256i);
                let bottom = _mm256_loadu_si256(bayer.as_ptr().add(base_idx + stride) as *const __m256i);

                // Convert to 16-bit for averaging
                let center_16 = _mm256_cvtepu8_epi16(_mm256_castsi256_si128(center));
                let top_16 = _mm256_cvtepu8_epi16(_mm256_castsi256_si128(top));
                let bottom_16 = _mm256_cvtepu8_epi16(_mm256_castsi256_si128(bottom));

                // Average top and bottom for green (simplified)
                let green_avg = _mm256_srli_epi16(_mm256_add_epi16(top_16, bottom_16), 1);

                // Store results (simplified - full version would handle all 8 pixels)
                let mut r_result = [0u8; 8];
                let mut g_result = [0u8; 8];
                let mut b_result = [0u8; 8];

                _mm_storeu_si128(r_result.as_mut_ptr() as *mut __m128i,
                                _mm256_castsi256_si128(center_16));
                _mm_storeu_si128(g_result.as_mut_ptr() as *mut __m128i,
                                _mm256_castsi256_si128(green_avg));

                // Write pixels to output
                for i in 0..8.min(out_pixels.len() / bytes_per_pixel) {
                    let out_idx = i * bytes_per_pixel;
                    write_pixel(&mut out_pixels[out_idx..], r_result[i], g_result[i], b_result[i]);
                }
            } else {
                // Fallback to scalar for other patterns
                for i in 0..8.min(out_pixels.len() / bytes_per_pixel) {
                    let (r, g, b) = demosaic_pixel_rggb(bayer, stride, x + i, y);
                    let out_idx = i * bytes_per_pixel;
                    write_pixel(&mut out_pixels[out_idx..], r, g, b);
                }
            }
        }

        // Full AVX2 parallel implementation
        unsafe fn demosaic_rggb_parallel_avx2_impl<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            let out_line_bytes = width * bytes_per_pixel;

            // Process rows in parallel with AVX2 optimization
            out_data
                .par_chunks_mut(out_stride)
                .enumerate()
                .skip(1)
                .take(height - 2)
                .for_each(|(y, out_line)| {
                    let mut x = 1;

                    // Process 8 pixels at a time using AVX2
                    while x + 8 < width - 1 {
                        let mut temp_out = [0u8; 8 * 4]; // Max 4 bytes per pixel
                        process_8_pixels_avx2(
                            in_data,
                            in_stride,
                            x,
                            y,
                            &mut temp_out,
                            bytes_per_pixel,
                            &write_pixel,
                        );

                        // Copy results to output
                        for i in 0..8 {
                            let out_idx = (x + i) * bytes_per_pixel;
                            if out_idx + bytes_per_pixel <= out_line_bytes {
                                out_line[out_idx..out_idx + bytes_per_pixel]
                                    .copy_from_slice(&temp_out[i * bytes_per_pixel..(i + 1) * bytes_per_pixel]);
                            }
                        }

                        x += 8;
                    }

                    // Handle remaining pixels with scalar implementation
                    for x_rem in x..width - 1 {
                        let (r, g, b) = demosaic_pixel_rggb(in_data, in_stride, x_rem, y);
                        let out_idx = x_rem * bytes_per_pixel;
                        if out_idx + bytes_per_pixel <= out_line_bytes {
                            write_pixel(&mut out_line[out_idx..], r, g, b);
                        }
                    }
                });

            // Handle edges with scalar implementation
            // First row
            for x in 0..width {
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, 0);
                let out_idx = x * bytes_per_pixel;
                if out_idx + bytes_per_pixel <= out_line_bytes {
                    write_pixel(&mut out_data[out_idx..], r, g, b);
                }
            }

            // Last row
            let last_row_offset = (height - 1) * out_stride;
            for x in 0..width {
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, height - 1);
                let out_idx = x * bytes_per_pixel;
                if out_idx + bytes_per_pixel <= out_line_bytes && last_row_offset + out_idx < out_data.len() {
                    write_pixel(&mut out_data[last_row_offset + out_idx..], r, g, b);
                }
            }

            // Handle edge columns in already processed rows
            for y in 1..height - 1 {
                // First column
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, 0, y);
                let out_offset = y * out_stride;
                if out_offset + bytes_per_pixel <= out_data.len() {
                    write_pixel(&mut out_data[out_offset..], r, g, b);
                }

                // Last column
                let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, width - 1, y);
                let out_offset = y * out_stride + (width - 1) * bytes_per_pixel;
                if out_offset + bytes_per_pixel <= out_data.len() {
                    write_pixel(&mut out_data[out_offset..], r, g, b);
                }
            }
        }
    }
}
    // Fallback to scalar implementation
    gst::debug!(CAT, "Using scalar implementation");
    demosaic_rggb_parallel_scalar(in_data, out_data, width, height,
                                in_stride, out_stride, bytes_per_pixel, write_pixel)
}

// SIMD function declarations
cfg_if::cfg_if! {
    if #[cfg(target_arch = "x86_64")] {
        // x86_64 AVX2 implementations
        #[target_feature(enable = "avx2")]
        unsafe fn demosaic_rggb_parallel_avx2<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            demosaic_rggb_parallel_avx2_impl(in_data, out_data, width, height,
                                            in_stride, out_stride, bytes_per_pixel, write_pixel)
        }

        unsafe fn demosaic_rggb_parallel_avx2_impl<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            // AVX2 implementation will be added here
            // For now, fallback to scalar implementation
            demosaic_rggb_parallel_scalar(in_data, out_data, width, height,
                                          in_stride, out_stride, bytes_per_pixel, write_pixel)
        }

        // SSE2 fallback
        #[target_feature(enable = "sse2")]
        unsafe fn demosaic_rggb_parallel_sse2<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            demosaic_rggb_parallel_scalar(in_data, out_data, width, height,
                                        in_stride, out_stride, bytes_per_pixel, write_pixel)
        }
    } else if #[cfg(target_arch = "aarch64")] {
        // ARM NEON implementations
        #[target_feature(enable = "neon")]
        unsafe fn demosaic_rggb_parallel_neon<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            demosaic_rggb_parallel_neon_impl(in_data, out_data, width, height,
                                           in_stride, out_stride, bytes_per_pixel, write_pixel)
        }

        unsafe fn demosaic_rggb_parallel_neon_impl<F>(
            in_data: &[u8],
            out_data: &mut [u8],
            width: usize,
            height: usize,
            in_stride: usize,
            out_stride: usize,
            bytes_per_pixel: usize,
            write_pixel: F,
        ) where
            F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
        {
            // NEON implementation will be added here
            // For now, fallback to scalar implementation
            demosaic_rggb_parallel_scalar(in_data, out_data, width, height,
                                          in_stride, out_stride, bytes_per_pixel, write_pixel)
        }
    }
}

// Scalar implementation (renamed from original demosaic_rggb_parallel)
fn demosaic_rggb_parallel_scalar<F>(
    in_data: &[u8],
    out_data: &mut [u8],
    width: usize,
    height: usize,
    in_stride: usize,
    out_stride: usize,
    bytes_per_pixel: usize,
    write_pixel: F,
) where
    F: Fn(&mut [u8], u8, u8, u8) + Sync + Send,
{
    let out_line_bytes = width * bytes_per_pixel;

    // Process rows in parallel (skip first and last for edge handling)
    out_data
        .par_chunks_mut(out_stride)
        .enumerate()
        .skip(1)
        .take(height - 2)
        .for_each(|(y, out_line)| {
            for x in 1..width - 1 {
                let (r, g, b) = demosaic_pixel_rggb(in_data, in_stride, x, y);

                let out_idx = x * bytes_per_pixel;
                if out_idx + bytes_per_pixel <= out_line_bytes {
                    write_pixel(&mut out_line[out_idx..], r, g, b);
                }
            }
        });

    // Handle edge rows (first and last) without parallelization
    // First row
    for x in 0..width {
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, 0);
        let out_idx = x * bytes_per_pixel;
        if out_idx + bytes_per_pixel <= out_line_bytes {
            write_pixel(&mut out_data[out_idx..], r, g, b);
        }
    }

    // Last row
    let last_row_offset = (height - 1) * out_stride;
    for x in 0..width {
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, x, height - 1);
        let out_idx = x * bytes_per_pixel;
        if out_idx + bytes_per_pixel <= out_line_bytes && last_row_offset + out_idx < out_data.len() {
            write_pixel(&mut out_data[last_row_offset + out_idx..], r, g, b);
        }
    }

    // Handle edge columns in already processed rows
    for y in 1..height - 1 {
        // First column
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, 0, y);
        let out_offset = y * out_stride;
        if out_offset + bytes_per_pixel <= out_data.len() {
            write_pixel(&mut out_data[out_offset..], r, g, b);
        }

        // Last column
        let (r, g, b) = demosaic_pixel_edge(in_data, in_stride, width, height, width - 1, y);
        let out_offset = y * out_stride + (width - 1) * bytes_per_pixel;
        if out_offset + bytes_per_pixel <= out_data.len() {
            write_pixel(&mut out_data[out_offset..], r, g, b);
        }
    }
}


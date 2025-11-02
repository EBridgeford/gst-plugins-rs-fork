use std::sync::LazyLock;
use gst::glib;
use gst::prelude::*;
use gst::subclass::prelude::*;
use gst_base::subclass::prelude::*;
use gst_video::VideoFrameExt;
use gst_video::VideoFrameRef;
use rayon::prelude::*;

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
                demosaic_rggb_parallel(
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
                demosaic_rggb_parallel(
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
                demosaic_rggb_parallel(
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
                demosaic_rggb_parallel(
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


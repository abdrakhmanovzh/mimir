use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgb, RgbImage,
};
use serde::Serialize;
use thiserror::Error;

use crate::error::{PluginError, PluginResult};

const MAX_SOURCE_DIMENSION: u32 = 16_384;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const JPEG_QUALITY: u8 = 85;

pub const DEFAULT_THUMBNAIL_DIMENSION: u32 = 512;
pub const MAX_THUMBNAIL_DIMENSION: u32 = 4096;

#[derive(Debug, Error)]
enum ImageOpError {
    #[error("unrecognized or unsupported image format")]
    UnknownFormat,
    #[error("image processing failed: {0}")]
    Codec(#[from] ImageError),
}

impl From<ImageOpError> for PluginError {
    fn from(err: ImageOpError) -> Self {
        Self::Host(err.to_string())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThumbnailFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ThumbnailFormat {
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "png" => Some(Self::Png),
            "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }

    const fn image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Webp => ImageFormat::WebP,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThumbnailOptions {
    pub max_width: u32,
    pub max_height: u32,
    pub format: ThumbnailFormat,
}

impl Default for ThumbnailOptions {
    fn default() -> Self {
        Self {
            max_width: DEFAULT_THUMBNAIL_DIMENSION,
            max_height: DEFAULT_THUMBNAIL_DIMENSION,
            format: ThumbnailFormat::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ImageInfo {
    pub format: &'static str,
    pub mime_type: &'static str,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailResult {
    pub info: ImageInfo,
    pub bytes: Vec<u8>,
}

pub fn inspect(bytes: &[u8]) -> PluginResult<ImageInfo> {
    let reader = open(bytes)?;
    let format = reader.format().ok_or(ImageOpError::UnknownFormat)?;
    let (width, height) = reader.into_dimensions().map_err(ImageOpError::from)?;
    Ok(describe(format, width, height)?)
}

pub fn thumbnail(bytes: &[u8], options: ThumbnailOptions) -> PluginResult<ThumbnailResult> {
    let source = decode(bytes)?;
    let image = normalize(shrink_upright(source, options));
    let encoded = encode(&image, options.format)?;
    let info = describe(options.format.image_format(), image.width(), image.height())?;
    Ok(ThumbnailResult {
        info,
        bytes: encoded,
    })
}

fn open(bytes: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, ImageOpError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(ImageError::from)?;
    reader.limits(decode_limits());
    Ok(reader)
}

fn decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_DIMENSION);
    limits.max_image_height = Some(MAX_SOURCE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits
}

const fn describe(format: ImageFormat, width: u32, height: u32) -> Result<ImageInfo, ImageOpError> {
    let (format, mime_type) = match format {
        ImageFormat::Png => ("png", "image/png"),
        ImageFormat::Jpeg => ("jpeg", "image/jpeg"),
        ImageFormat::WebP => ("webp", "image/webp"),
        ImageFormat::Gif => ("gif", "image/gif"),
        _ => return Err(ImageOpError::UnknownFormat),
    };
    Ok(ImageInfo {
        format,
        mime_type,
        width,
        height,
    })
}

struct DecodedImage {
    pixels: DynamicImage,
    orientation: Orientation,
}

fn decode(bytes: &[u8]) -> Result<DecodedImage, ImageOpError> {
    let mut decoder = open(bytes)?.into_decoder()?;
    let mut limits = decode_limits();
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let pixels = DynamicImage::from_decoder(decoder)?;
    Ok(DecodedImage {
        pixels,
        orientation,
    })
}

fn shrink_upright(source: DecodedImage, options: ThumbnailOptions) -> DynamicImage {
    let DecodedImage {
        pixels,
        orientation,
    } = source;
    let (max_width, max_height) = match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (options.max_height, options.max_width),
        _ => (options.max_width, options.max_height),
    };
    let max_width = max_width.clamp(1, MAX_THUMBNAIL_DIMENSION);
    let max_height = max_height.clamp(1, MAX_THUMBNAIL_DIMENSION);

    let mut image = if pixels.width() <= max_width && pixels.height() <= max_height {
        pixels
    } else {
        pixels.thumbnail(max_width, max_height)
    };
    image.apply_orientation(orientation);
    image
}

fn normalize(image: DynamicImage) -> DynamicImage {
    if image.color().has_alpha() {
        DynamicImage::ImageRgba8(image.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(image.into_rgb8())
    }
}

fn encode(image: &DynamicImage, format: ThumbnailFormat) -> Result<Vec<u8>, ImageOpError> {
    let mut output = Cursor::new(Vec::new());
    match format {
        ThumbnailFormat::Png | ThumbnailFormat::Webp => {
            image.write_to(&mut output, format.image_format())?;
        }
        ThumbnailFormat::Jpeg => {
            let encoder = JpegEncoder::new_with_quality(&mut output, JPEG_QUALITY);
            flatten_onto_white(image).write_with_encoder(encoder)?;
        }
    }
    Ok(output.into_inner())
}

fn flatten_onto_white(image: &DynamicImage) -> RgbImage {
    let Some(rgba) = image.as_rgba8() else {
        return image.to_rgb8();
    };
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [red, green, blue, alpha] = rgba.get_pixel(x, y).0;
        Rgb([red, green, blue].map(|channel| blend_onto_white(channel, alpha)))
    })
}

fn blend_onto_white(channel: u8, alpha: u8) -> u8 {
    let white = u16::from(u8::MAX);
    let alpha = u16::from(alpha);
    let blended = (u16::from(channel) * alpha + white * (white - alpha)) / white;
    u8::try_from(blended).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    fn sample(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([200, 30, 60])))
            .write_to(&mut output, format)
            .unwrap();
        output.into_inner()
    }

    fn png_claiming_dimensions(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = sample(1, 1, ImageFormat::Png);
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = crc32(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&crc.to_be_bytes());
        bytes
    }

    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(u32::MAX, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                (crc >> 1) ^ (0xedb8_8320 * (crc & 1))
            })
        })
    }

    fn jpeg_with_exif_orientation(width: u32, height: u32, orientation: u8) -> Vec<u8> {
        let jpeg = sample(width, height, ImageFormat::Jpeg);
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0]);
        let length = u16::try_from(exif.len() + 2).unwrap();

        let mut output = jpeg[..2].to_vec();
        output.extend_from_slice(&[0xff, 0xe1]);
        output.extend_from_slice(&length.to_be_bytes());
        output.extend_from_slice(&exif);
        output.extend_from_slice(&jpeg[2..]);
        output
    }

    #[test]
    fn inspect_handles_supported_formats_header_only_and_rejects_garbage() {
        for (format, name, mime) in [
            (ImageFormat::Png, "png", "image/png"),
            (ImageFormat::Jpeg, "jpeg", "image/jpeg"),
            (ImageFormat::WebP, "webp", "image/webp"),
            (ImageFormat::Gif, "gif", "image/gif"),
        ] {
            let info = inspect(&sample(40, 20, format)).unwrap();
            assert_eq!(
                (info.format, info.mime_type, info.width, info.height),
                (name, mime, 40, 20)
            );
        }

        let header_only = inspect(&png_claiming_dimensions(16_000, 16_000)).unwrap();
        assert_eq!((header_only.width, header_only.height), (16_000, 16_000));
        assert!(matches!(
            inspect(b"not an image"),
            Err(PluginError::Host(_))
        ));
    }

    #[test]
    fn thumbnail_preserves_aspect_ratio_and_never_upscales() {
        let source = sample(400, 200, ImageFormat::Png);
        for (format, name) in [
            (ThumbnailFormat::Png, "png"),
            (ThumbnailFormat::Jpeg, "jpeg"),
            (ThumbnailFormat::Webp, "webp"),
        ] {
            let result = thumbnail(
                &source,
                ThumbnailOptions {
                    max_width: 100,
                    max_height: 100,
                    format,
                },
            )
            .unwrap();
            assert_eq!(inspect(&result.bytes).unwrap(), result.info);
            assert_eq!(
                (result.info.format, result.info.width, result.info.height),
                (name, 100, 50)
            );
        }

        let small = thumbnail(
            &sample(30, 10, ImageFormat::Gif),
            ThumbnailOptions::default(),
        )
        .unwrap();
        assert_eq!((small.info.width, small.info.height), (30, 10));
    }

    #[test]
    fn thumbnail_applies_exif_orientation_and_flattens_jpeg_alpha_onto_white() {
        let rotated = thumbnail(
            &jpeg_with_exif_orientation(400, 200, 6),
            ThumbnailOptions {
                max_width: 100,
                max_height: 100,
                format: ThumbnailFormat::Png,
            },
        )
        .unwrap();
        assert_eq!((rotated.info.width, rotated.info.height), (50, 100));

        let mut transparent = Cursor::new(Vec::new());
        RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]))
            .write_to(&mut transparent, ImageFormat::Png)
            .unwrap();
        let flattened = thumbnail(
            transparent.get_ref(),
            ThumbnailOptions {
                max_width: 8,
                max_height: 8,
                format: ThumbnailFormat::Jpeg,
            },
        )
        .unwrap();
        let pixel = image::load_from_memory(&flattened.bytes)
            .unwrap()
            .to_rgb8()
            .get_pixel(4, 4)
            .0;
        assert_eq!(pixel, [255, 255, 255]);
    }

    #[test]
    fn thumbnail_rejects_decompression_bombs_and_truncated_inputs() {
        let bomb_err = thumbnail(
            &png_claiming_dimensions(16_000, 16_000),
            ThumbnailOptions::default(),
        )
        .unwrap_err();
        assert!(bomb_err.to_string().contains("limit"), "{bomb_err}");

        let truncated = sample(64, 64, ImageFormat::Png);
        assert!(matches!(
            thumbnail(&truncated[..40], ThumbnailOptions::default()),
            Err(PluginError::Host(_))
        ));
    }
}

//! 对话图片送进模型前的缩放
//!
//! 手机截图和原图动辄三四千像素，原样内联会让请求体、耗时与图片 token
//! 一起膨胀，而聊天里"看懂这张图"用不着这么细。这里只处理已经内联的
//! `data:` 图片：按 `vision.detail` 决定最长边，超出才缩小（不放大）；
//! GIF 只取首帧，避免把整段动画塞进请求。
//!
//! 任何一步失败都原样返回——缩不动不该让她看不见这张图。

use std::io::Cursor;

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder};

use crate::config::VisionDetail;

/// JPEG 重编码质量：聊天截图里的小字在这个档位仍然清楚
const JPEG_QUALITY: u8 = 85;

/// 这一档细节允许的最长边；`None` 表示保持原图
fn max_side(detail: VisionDetail) -> Option<u32> {
    match detail {
        VisionDetail::Low => Some(512),
        VisionDetail::Auto => Some(1024),
        VisionDetail::High => Some(2048),
        VisionDetail::Original => None,
    }
}

/// 按细节档位缩放一张内联图片；非 `data:` 来源原样返回
pub(super) fn fit_to_detail(url: String, detail: VisionDetail) -> String {
    let Some(limit) = max_side(detail) else {
        return url;
    };
    shrink(&url, limit).unwrap_or(url)
}

/// 需要改写时返回新的 data URL，否则 `None`
fn shrink(url: &str, limit: u32) -> Option<String> {
    let (header, encoded) = url.strip_prefix("data:")?.split_once(',')?;
    let bytes = STANDARD.decode(encoded).ok()?;
    // `ImageReader` 自带解码内存上限，挡住"几 KB 解出几 GB"的图
    let reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let is_gif = header.starts_with("image/gif");
    let image = reader.decode().ok()?;
    let oversized = image.width().max(image.height()) > limit;
    if !oversized && !is_gif {
        return None;
    }
    let image = if oversized {
        image.thumbnail(limit, limit)
    } else {
        image
    };
    encode(&image)
}

/// 有透明通道用 PNG，其余用 JPEG
fn encode(image: &DynamicImage) -> Option<String> {
    let mut out = Vec::new();
    let mime = if image.color().has_alpha() {
        image
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .ok()?;
        "image/png"
    } else {
        JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .encode_image(&image.to_rgb8())
            .ok()?;
        "image/jpeg"
    };
    Some(format!("data:{mime};base64,{}", STANDARD.encode(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_url(width: u32, height: u32, format: ImageFormat, mime: &str) -> String {
        let mut bytes = Vec::new();
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut Cursor::new(&mut bytes), format)
            .expect("编码测试图片");
        format!("data:{mime};base64,{}", STANDARD.encode(bytes))
    }

    fn size_of(url: &str) -> (u32, u32) {
        let (_, encoded) = url.split_once(',').expect("data URL");
        let image = image::load_from_memory(&STANDARD.decode(encoded).expect("base64"))
            .expect("可解码");
        (image.width(), image.height())
    }

    #[test]
    fn oversized_image_is_shrunk_keeping_aspect() {
        let url = data_url(2000, 1000, ImageFormat::Png, "image/png");
        let out = fit_to_detail(url, VisionDetail::Auto);
        assert!(out.starts_with("data:image/jpeg;base64,"));
        assert_eq!(size_of(&out), (1024, 512));
    }

    #[test]
    fn small_image_and_original_detail_are_untouched() {
        let small = data_url(100, 80, ImageFormat::Png, "image/png");
        assert_eq!(fit_to_detail(small.clone(), VisionDetail::Low), small);
        let big = data_url(1600, 1600, ImageFormat::Png, "image/png");
        assert_eq!(fit_to_detail(big.clone(), VisionDetail::Original), big);
    }

    #[test]
    fn gif_is_reduced_to_a_still_frame() {
        let url = data_url(40, 40, ImageFormat::Gif, "image/gif");
        assert!(!fit_to_detail(url, VisionDetail::Auto).starts_with("data:image/gif"));
    }

    #[test]
    fn remote_and_broken_sources_pass_through() {
        for source in ["https://example.com/a.png", "data:image/png;base64,AAAA"] {
            assert_eq!(fit_to_detail(source.to_string(), VisionDetail::Low), source);
        }
    }
}

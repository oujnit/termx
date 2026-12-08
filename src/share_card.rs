//! Native image clipboard & 2x Retina tweet share-card screenshot renderer.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::model::{Tweet, sanitize_terminal_line, sanitize_terminal_text};

#[cfg(target_os = "macos")]
mod ffi {
    use std::os::raw::c_char;

    #[repr(C)]
    pub struct TermxCardSpec {
        pub reposted_by: *const c_char,
        pub reply_to: *const c_char,
        pub author_name: *const c_char,
        pub author_handle: *const c_char,
        pub author_verified: bool,
        pub author_avatar_path: *const c_char,
        pub translation_label: *const c_char,
        pub body_text: *const c_char,
        pub is_translation: bool,
        pub media_paths: [*const c_char; 4],
        pub media_count: usize,
        pub sensitive_warning_text: *const c_char,
        pub has_quoted: bool,
        pub quoted_author_name: *const c_char,
        pub quoted_author_handle: *const c_char,
        pub quoted_verified: bool,
        pub quoted_avatar_path: *const c_char,
        pub quoted_translation_label: *const c_char,
        pub quoted_body_text: *const c_char,
        pub quoted_is_translation: bool,
        pub quoted_media_path: *const c_char,
        pub quoted_sensitive_warning_text: *const c_char,
        pub timestamp_text: *const c_char,
        pub stats_text: *const c_char,
        pub footer_source: *const c_char,
        pub permalink_url: *const c_char,
    }

    unsafe extern "C" {
        pub fn termx_macos_copy_png_bytes(png_ptr: *const u8, png_len: usize) -> bool;
        pub fn termx_macos_copy_image_file(
            utf8_path: *const c_char,
            out_w: *mut u32,
            out_h: *mut u32,
        ) -> bool;
        pub fn termx_macos_render_tweet_card_png(
            spec: *const TermxCardSpec,
            out_len: *mut usize,
            out_px_w: *mut u32,
            out_px_h: *mut u32,
        ) -> *mut u8;
        pub fn termx_macos_free_buf(ptr: *mut u8);
        #[cfg(test)]
        pub fn termx_macos_decode_qr_from_png(
            png_ptr: *const u8,
            png_len: usize,
        ) -> *mut std::os::raw::c_char;
    }
}

/// Copies a local image file (`PNG` / `JPEG` / `WebP` / `GIF`) to the system clipboard
/// and returns its `(width, height)` pixel dimensions.
pub fn copy_image_file_to_clipboard(path: &Path) -> Result<(u32, u32)> {
    if !path.is_file() {
        bail!("图片文件不存在: {}", path.display());
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        // Fast native NSPasteboard path for standard formats
        if ext != "webp"
            && let Some(s) = path.to_str()
            && let Ok(c_path) = CString::new(s)
        {
            let mut w = 0_u32;
            let mut h = 0_u32;
            // SAFETY: `c_path` is a valid NUL-terminated UTF-8 string and `w`/`h` are valid stack pointers.
            let ok = unsafe { ffi::termx_macos_copy_image_file(c_path.as_ptr(), &mut w, &mut h) };
            if ok && w > 0 && h > 0 {
                return Ok((w, h));
            }
        }

        // Universal Rust `image` decode -> PNG -> NSPasteboard fallback (handles WebP & exotic streams)
        let decoded = image::open(path)
            .with_context(|| format!("解码图片失败: {}", path.display()))?;
        let w = decoded.width();
        let h = decoded.height();
        let mut png_bytes = Vec::new();
        decoded
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .context("编码 PNG 失败")?;
        // SAFETY: `png_bytes` points to valid contiguous memory of length `png_bytes.len()`.
        let ok = unsafe { ffi::termx_macos_copy_png_bytes(png_bytes.as_ptr(), png_bytes.len()) };
        if ok {
            return Ok((w, h));
        }
    }

    // Cross-platform `arboard` RGBA fallback
    let decoded =
        image::open(path).with_context(|| format!("解码图片失败: {}", path.display()))?;
    let rgba = decoded.to_rgba8();
    let w = rgba.width();
    let h = rgba.height();
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    cb.set_image(arboard::ImageData {
        width: w as usize,
        height: h as usize,
        bytes: Cow::Borrowed(rgba.as_raw()),
    })
    .context("写入剪贴板图像失败")?;
    Ok((w, h))
}

/// Renders a high-DPI Retina tweet share card as PNG bytes `(png_bytes, px_width, px_height)`.
#[cfg(target_os = "macos")]
pub fn render_tweet_card_png(
    tw: &Tweet,
    show_main_translation: bool,
    show_quote_translation: bool,
    reveal_main_sensitive: bool,
    reveal_quote_sensitive: bool,
    media_paths: &BTreeMap<String, PathBuf>,
) -> Result<(Vec<u8>, u32, u32)> {
    use std::ffi::CString;
    use std::os::raw::c_char;

    fn cstr_clean(s: &str) -> CString {
        let cleaned = s.replace('\0', "");
        CString::new(cleaned).unwrap_or_default()
    }

    // Convert any WebP cached media into temporary PNG files so AppKit NSBitmapImageRep loads 100% reliably
    let mut temp_pngs: Vec<tempfile::NamedTempFile> = Vec::new();
    let mut resolve_readable_path = |url: &str| -> Option<CString> {
        let p = media_paths.get(url)?;
        if !p.is_file() {
            return None;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "webp" {
            let decoded = image::open(p).ok()?;
            let tmp = tempfile::Builder::new()
                .prefix("termx-card-")
                .suffix(".png")
                .tempfile()
                .ok()?;
            decoded
                .save_with_format(tmp.path(), image::ImageFormat::Png)
                .ok()?;
            let c = CString::new(tmp.path().to_str()?).ok()?;
            temp_pngs.push(tmp);
            Some(c)
        } else {
            CString::new(p.to_str()?).ok()
        }
    };

    let use_main_tr = show_main_translation
        && tw
            .translation
            .as_ref()
            .is_some_and(|t| !t.trim().is_empty());
    let main_tr_label = if use_main_tr {
        tw.translation_label()
    } else {
        String::new()
    };
    let main_body = if use_main_tr {
        sanitize_terminal_text(tw.translation.as_deref().unwrap_or(""))
    } else {
        sanitize_terminal_text(&tw.text)
    };

    let main_sensitive_hidden = !tw.media.is_empty() && tw.possibly_sensitive && !reveal_main_sensitive;
    let c_main_sensitive = if main_sensitive_hidden {
        let desc = match tw.sensitive_reason.as_deref() {
            Some(r) if !r.trim().is_empty() => format!("以下可能含有敏感内容 · {}", r.trim()),
            _ => "以下可能含有敏感内容".to_owned(),
        };
        cstr_clean(&desc)
    } else {
        CString::default()
    };

    let mut main_media_cstrs: Vec<CString> = Vec::new();
    if !main_sensitive_hidden {
        for m in tw.media.iter().take(4) {
            if let Some(c) = resolve_readable_path(&m.url) {
                main_media_cstrs.push(c);
            }
        }
    }
    let c_author_avatar = if tw.author_avatar_url.is_empty() {
        None
    } else {
        resolve_readable_path(&tw.author_avatar_url)
    };

    let c_reposted = cstr_clean(
        &tw.reposted_by
            .as_deref()
            .map(sanitize_terminal_line)
            .unwrap_or_default(),
    );
    let c_reply = cstr_clean(
        &tw.in_reply_to_handle
            .as_deref()
            .map(sanitize_terminal_line)
            .unwrap_or_default(),
    );
    let c_author_name = cstr_clean(&sanitize_terminal_line(&tw.author_name));
    let c_author_handle = cstr_clean(&sanitize_terminal_line(&tw.author_handle));
    let c_tr_label = cstr_clean(&main_tr_label);
    let c_body = cstr_clean(&main_body);

    let mut has_quoted = false;
    let mut c_q_name = CString::default();
    let mut c_q_handle = CString::default();
    let mut q_verified = false;
    let mut c_q_tr_label = CString::default();
    let mut c_q_body = CString::default();
    let mut q_is_tr = false;
    let mut c_q_avatar: Option<CString> = None;
    let mut c_q_media: Option<CString> = None;
    let mut c_q_sensitive = CString::default();

    if let Some(q) = &tw.quoted {
        has_quoted = true;
        c_q_name = cstr_clean(&sanitize_terminal_line(&q.author_name));
        c_q_handle = cstr_clean(&sanitize_terminal_line(&q.author_handle));
        q_verified = q.author_verified;
        if !q.author_avatar_url.is_empty() {
            c_q_avatar = resolve_readable_path(&q.author_avatar_url);
        }
        q_is_tr = show_quote_translation
            && q.translation
                .as_ref()
                .is_some_and(|t| !t.trim().is_empty());
        if q_is_tr {
            c_q_tr_label = cstr_clean(&q.translation_label());
            c_q_body = cstr_clean(&sanitize_terminal_text(
                q.translation.as_deref().unwrap_or(""),
            ));
        } else {
            c_q_body = cstr_clean(&sanitize_terminal_text(&q.text));
        }
        let q_sens_hidden = !q.media.is_empty() && q.possibly_sensitive && !reveal_quote_sensitive;
        if q_sens_hidden {
            let desc = match q.sensitive_reason.as_deref() {
                Some(r) if !r.trim().is_empty() => format!("以下可能含有敏感内容 · {}", r.trim()),
                _ => "以下可能含有敏感内容".to_owned(),
            };
            c_q_sensitive = cstr_clean(&desc);
        } else if let Some(first_qm) = q.media.first() {
            c_q_media = resolve_readable_path(&first_qm.url);
        }
    }

    let ts = tw.formatted_local_time();
    let stats = format_card_stats(tw);
    let footer_src = if tw.author_handle.is_empty() {
        "x.com · TermX".to_owned()
    } else {
        format!("x.com/@{}", sanitize_terminal_line(&tw.author_handle))
    };

    let c_ts = cstr_clean(&ts);
    let c_stats = cstr_clean(&stats);
    let c_footer = cstr_clean(&footer_src);
    let permalink = tw.permalink();
    let c_permalink = cstr_clean(&permalink);

    let mut media_ptrs: [*const c_char; 4] = [std::ptr::null(); 4];
    for (idx, item) in main_media_cstrs.iter().take(4).enumerate() {
        media_ptrs[idx] = item.as_ptr();
    }

    let spec = ffi::TermxCardSpec {
        reposted_by: c_reposted.as_ptr(),
        reply_to: c_reply.as_ptr(),
        author_name: c_author_name.as_ptr(),
        author_handle: c_author_handle.as_ptr(),
        author_verified: tw.author_verified,
        author_avatar_path: c_author_avatar
            .as_ref()
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        translation_label: c_tr_label.as_ptr(),
        body_text: c_body.as_ptr(),
        is_translation: use_main_tr,
        media_paths: media_ptrs,
        media_count: main_media_cstrs.len().min(4),
        sensitive_warning_text: c_main_sensitive.as_ptr(),
        has_quoted,
        quoted_author_name: c_q_name.as_ptr(),
        quoted_author_handle: c_q_handle.as_ptr(),
        quoted_verified: q_verified,
        quoted_avatar_path: c_q_avatar
            .as_ref()
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        quoted_translation_label: c_q_tr_label.as_ptr(),
        quoted_body_text: c_q_body.as_ptr(),
        quoted_is_translation: q_is_tr,
        quoted_media_path: c_q_media
            .as_ref()
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        quoted_sensitive_warning_text: c_q_sensitive.as_ptr(),
        timestamp_text: c_ts.as_ptr(),
        stats_text: c_stats.as_ptr(),
        footer_source: c_footer.as_ptr(),
        permalink_url: c_permalink.as_ptr(),
    };

    let mut out_len = 0_usize;
    let mut px_w = 0_u32;
    let mut px_h = 0_u32;

    // SAFETY: All pointers inside `spec` borrow live `CString` instances on this stack frame.
    let ptr = unsafe {
        ffi::termx_macos_render_tweet_card_png(&spec, &mut out_len, &mut px_w, &mut px_h)
    };
    if ptr.is_null() || out_len == 0 {
        bail!("渲染推文截图卡片失败");
    }

    // SAFETY: `ptr` was allocated with `malloc(out_len)` in `termx_macos_render_tweet_card_png`.
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts(ptr, out_len);
        let copied = slice.to_vec();
        ffi::termx_macos_free_buf(ptr);
        copied
    };

    drop(temp_pngs);
    Ok((bytes, px_w, px_h))
}

/// Renders a 2x Retina tweet share-card screenshot and copies it directly to the system clipboard.
pub fn copy_tweet_card_to_clipboard(
    tw: &Tweet,
    show_main_translation: bool,
    show_quote_translation: bool,
    reveal_main_sensitive: bool,
    reveal_quote_sensitive: bool,
    media_paths: &BTreeMap<String, PathBuf>,
) -> Result<(u32, u32)> {
    #[cfg(target_os = "macos")]
    {
        let (png_bytes, px_w, px_h) = render_tweet_card_png(
            tw,
            show_main_translation,
            show_quote_translation,
            reveal_main_sensitive,
            reveal_quote_sensitive,
            media_paths,
        )?;
        // SAFETY: `png_bytes` points to valid contiguous PNG bytes.
        let ok = unsafe { ffi::termx_macos_copy_png_bytes(png_bytes.as_ptr(), png_bytes.len()) };
        if !ok {
            bail!("无法将推文卡片截图写入系统剪贴板");
        }
        return Ok((px_w, px_h));
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (
            tw,
            show_main_translation,
            show_quote_translation,
            reveal_main_sensitive,
            reveal_quote_sensitive,
            media_paths,
        );
        bail!("推文卡片离屏矢量渲染当前仅支持 macOS 原生图形环境")
    }
}

fn format_compact_count_zh(n: u64) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿", n as f64 / 100_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

fn format_card_stats(tw: &Tweet) -> String {
    let mut parts = Vec::new();
    if tw.reply_count > 0 {
        parts.push(format!("评论 {}", format_compact_count_zh(tw.reply_count)));
    }
    if tw.retweet_count > 0 {
        parts.push(format!("转推 {}", format_compact_count_zh(tw.retweet_count)));
    }
    if tw.like_count > 0 {
        parts.push(format!("赞 {}", format_compact_count_zh(tw.like_count)));
    }
    if tw.view_count > 0 {
        parts.push(format!("浏览 {}", format_compact_count_zh(tw.view_count)));
    }
    parts.join("  ·  ")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::model::TweetMedia;

    #[test]
    fn renders_retina_tweet_card_png() {
        let tmp_img = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .expect("tmp png");
        let mut sample = image::RgbaImage::new(640, 360);
        for (x, y, px) in sample.enumerate_pixels_mut() {
            *px = image::Rgba([(x % 200 + 30) as u8, (y % 160 + 50) as u8, 180, 255]);
        }
        sample.save(tmp_img.path()).expect("save sample image");

        let media_url = "https://pbs.twimg.com/media/sample.png".to_owned();
        let avatar_url = "https://pbs.twimg.com/profile_images/1/avatar_200x200.png".to_owned();
        let mut media_paths = BTreeMap::new();
        media_paths.insert(media_url.clone(), tmp_img.path().to_path_buf());
        media_paths.insert(avatar_url.clone(), tmp_img.path().to_path_buf());

        let quoted = Tweet {
            id: "9988".to_owned(),
            author_name: "Andrej Karpathy".to_owned(),
            author_handle: "karpathy".to_owned(),
            author_verified: true,
            author_avatar_url: avatar_url.clone(),
            lang: "en".to_owned(),
            text: "Software is changing again.".to_owned(),
            translation: Some("软件开发的形态正在再次发生深刻变革。".to_owned()),
            translation_source: Some("Grok:en".to_owned()),
            ..Tweet::default()
        };

        let tw = Tweet {
            id: "12345".to_owned(),
            author_name: "墨穷🇨🇳".to_owned(),
            author_handle: "MoQiong_Black".to_owned(),
            author_verified: true,
            author_avatar_url: avatar_url,
            created_at: "Mon Dec 07 14:30:12 +0000 2026".to_owned(),
            lang: "ja".to_owned(),
            text: "ターミナルから直接高品質なカードを共有できるようになりました。".to_owned(),
            translation: Some(
                "现在可以直接从终端一键生成 2x Retina 超清推文分享卡片并粘贴到任意聊天窗口，完整保留源语言提示、高清配图与嵌套引用内容。"
                    .to_owned(),
            ),
            translation_source: Some("Grok:ja".to_owned()),
            reply_count: 12,
            retweet_count: 34,
            like_count: 560,
            view_count: 28_500,
            quoted: Some(Box::new(quoted)),
            media: vec![TweetMedia {
                kind: "photo".to_owned(),
                url: media_url,
                video_url: None,
                width: 640,
                height: 360,
            }],
            ..Tweet::default()
        };
        let (png, w, h) =
            render_tweet_card_png(&tw, true, true, true, true, &media_paths).expect("render card png");
        assert_eq!(w, 1360);
        assert!(h > 600);
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        if let Some(out_path) = std::env::var_os("TERMX_CARD_TEST_OUT") {
            std::fs::write(out_path, &png).expect("write test card");
        }

        // Verify embedded QR code scans back to the exact original tweet permalink URL
        let decoded_url = unsafe {
            let raw = ffi::termx_macos_decode_qr_from_png(png.as_ptr(), png.len());
            assert!(!raw.is_null(), "CIDetector failed to detect QR code on rendered card");
            let s = std::ffi::CStr::from_ptr(raw).to_string_lossy().into_owned();
            ffi::termx_macos_free_buf(raw.cast::<u8>());
            s
        };
        assert_eq!(decoded_url, "https://x.com/MoQiong_Black/status/12345");

        // Verify portrait image (420x600, aspect 1.428) expands card height proportionally without squashing
        let tmp_portrait = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .expect("tmp portrait png");
        let mut portrait_img = image::RgbaImage::new(420, 600);
        for px in portrait_img.pixels_mut() {
            *px = image::Rgba([60, 120, 210, 255]);
        }
        portrait_img
            .save(tmp_portrait.path())
            .expect("save portrait");
        let p_url = "https://pbs.twimg.com/media/portrait.png".to_owned();
        media_paths.insert(p_url.clone(), tmp_portrait.path().to_path_buf());

        let mut p_tw = tw.clone();
        p_tw.quoted = None;
        p_tw.media = vec![TweetMedia {
            kind: "photo".to_owned(),
            url: p_url,
            video_url: None,
            width: 420,
            height: 600,
        }];
        let (_p_png, p_w, p_h) =
            render_tweet_card_png(&p_tw, true, false, true, true, &media_paths).expect("render portrait card");
        assert_eq!(p_w, 1360);
        // 576 * (600/420) = 823pt logical image height -> 2x Retina card height must exceed 1950px
        assert!(p_h > 1950, "expected full portrait height >1950px, got {p_h}");
    }
}

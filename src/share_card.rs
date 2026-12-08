//! Native image clipboard & 2x Retina tweet share-card screenshot renderer.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::model::{Tweet, sanitize_terminal_line, sanitize_terminal_text};

/// Selects up to 3 key ancestor tweets to render above a reply so long threads stay crisp and readable:
/// - If `<= 3` ancestors: renders all of them (`omitted_after_first = 0`).
/// - If `> 3` ancestors: renders `[root_post, second_last, direct_parent]` with `omitted_after_first = len - 3`.
#[must_use]
pub fn select_visible_ancestors(ancestors: &[Tweet]) -> (Vec<&Tweet>, usize) {
    if ancestors.len() <= 3 {
        (ancestors.iter().collect(), 0)
    } else {
        let omitted = ancestors.len() - 3;
        let picked = vec![
            &ancestors[0],
            &ancestors[ancestors.len() - 2],
            &ancestors[ancestors.len() - 1],
        ];
        (picked, omitted)
    }
}

#[cfg(target_os = "macos")]
mod ffi {
    use std::os::raw::c_char;

    #[repr(C)]
    pub struct TermxContextTweetSpec {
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
        pub meta_line: *const c_char,
        pub omitted_after_count: usize,
    }

    #[repr(C)]
    pub struct TermxCardSpec {
        pub ancestors: *const TermxContextTweetSpec,
        pub ancestor_count: usize,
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

#[cfg(target_os = "macos")]
struct OwnedTweetCFields {
    c_reposted: std::ffi::CString,
    c_reply: std::ffi::CString,
    c_author_name: std::ffi::CString,
    c_author_handle: std::ffi::CString,
    author_verified: bool,
    c_author_avatar: Option<std::ffi::CString>,
    c_tr_label: std::ffi::CString,
    c_body: std::ffi::CString,
    is_translation: bool,
    media_cstrs: Vec<std::ffi::CString>,
    c_sensitive: std::ffi::CString,
    has_quoted: bool,
    c_q_name: std::ffi::CString,
    c_q_handle: std::ffi::CString,
    q_verified: bool,
    c_q_avatar: Option<std::ffi::CString>,
    c_q_tr_label: std::ffi::CString,
    c_q_body: std::ffi::CString,
    q_is_tr: bool,
    c_q_media: Option<std::ffi::CString>,
    c_q_sensitive: std::ffi::CString,
    c_meta_line: std::ffi::CString,
    omitted_after_count: usize,
}

#[cfg(target_os = "macos")]
impl OwnedTweetCFields {
    fn media_ptrs(&self) -> [*const std::os::raw::c_char; 4] {
        let mut ptrs: [*const std::os::raw::c_char; 4] = [std::ptr::null(); 4];
        for (idx, item) in self.media_cstrs.iter().take(4).enumerate() {
            ptrs[idx] = item.as_ptr();
        }
        ptrs
    }

    fn as_context_spec(&self) -> ffi::TermxContextTweetSpec {
        ffi::TermxContextTweetSpec {
            reply_to: self.c_reply.as_ptr(),
            author_name: self.c_author_name.as_ptr(),
            author_handle: self.c_author_handle.as_ptr(),
            author_verified: self.author_verified,
            author_avatar_path: self
                .c_author_avatar
                .as_ref()
                .map_or(std::ptr::null(), |c| c.as_ptr()),
            translation_label: self.c_tr_label.as_ptr(),
            body_text: self.c_body.as_ptr(),
            is_translation: self.is_translation,
            media_paths: self.media_ptrs(),
            media_count: self.media_cstrs.len().min(4),
            sensitive_warning_text: self.c_sensitive.as_ptr(),
            has_quoted: self.has_quoted,
            quoted_author_name: self.c_q_name.as_ptr(),
            quoted_author_handle: self.c_q_handle.as_ptr(),
            quoted_verified: self.q_verified,
            quoted_avatar_path: self
                .c_q_avatar
                .as_ref()
                .map_or(std::ptr::null(), |c| c.as_ptr()),
            quoted_translation_label: self.c_q_tr_label.as_ptr(),
            quoted_body_text: self.c_q_body.as_ptr(),
            quoted_is_translation: self.q_is_tr,
            quoted_media_path: self
                .c_q_media
                .as_ref()
                .map_or(std::ptr::null(), |c| c.as_ptr()),
            quoted_sensitive_warning_text: self.c_q_sensitive.as_ptr(),
            meta_line: self.c_meta_line.as_ptr(),
            omitted_after_count: self.omitted_after_count,
        }
    }
}

/// Renders a high-DPI Retina tweet share card (with optional parent/root conversation context)
/// as PNG bytes `(png_bytes, px_width, px_height)`.
#[cfg(target_os = "macos")]
pub fn render_tweet_card_png(
    tw: &Tweet,
    ancestors: &[Tweet],
    hidden_translations: &HashSet<String>,
    revealed_sensitive_media: &HashSet<String>,
    media_paths: &BTreeMap<String, PathBuf>,
) -> Result<(Vec<u8>, u32, u32)> {
    use std::ffi::CString;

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

    let mut build_fields = |item: &Tweet, omitted_after: usize| -> OwnedTweetCFields {
        let show_tr = !hidden_translations.contains(&item.id);
        let use_tr = show_tr
            && item
                .translation
                .as_ref()
                .is_some_and(|t| !t.trim().is_empty());
        let tr_label = if use_tr {
            item.translation_label()
        } else {
            String::new()
        };
        let body = if use_tr {
            sanitize_terminal_text(item.translation.as_deref().unwrap_or(""))
        } else {
            sanitize_terminal_text(&item.text)
        };

        let reveal_sens = revealed_sensitive_media.contains(&item.id);
        let sens_hidden = !item.media.is_empty() && item.possibly_sensitive && !reveal_sens;
        let c_sensitive = if sens_hidden {
            let desc = match item.sensitive_reason.as_deref() {
                Some(r) if !r.trim().is_empty() => format!("以下可能含有敏感内容 · {}", r.trim()),
                _ => "以下可能含有敏感内容".to_owned(),
            };
            cstr_clean(&desc)
        } else {
            CString::default()
        };

        let mut media_cstrs: Vec<CString> = Vec::new();
        if !sens_hidden {
            for m in item.media.iter().take(4) {
                if let Some(c) = resolve_readable_path(&m.url) {
                    media_cstrs.push(c);
                }
            }
        }
        let c_author_avatar = if item.author_avatar_url.is_empty() {
            None
        } else {
            resolve_readable_path(&item.author_avatar_url)
        };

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

        if let Some(q) = &item.quoted {
            has_quoted = true;
            c_q_name = cstr_clean(&sanitize_terminal_line(&q.author_name));
            c_q_handle = cstr_clean(&sanitize_terminal_line(&q.author_handle));
            q_verified = q.author_verified;
            if !q.author_avatar_url.is_empty() {
                c_q_avatar = resolve_readable_path(&q.author_avatar_url);
            }
            let show_q_tr = !hidden_translations.contains(&q.id);
            q_is_tr = show_q_tr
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
            let reveal_q_sens = revealed_sensitive_media.contains(&q.id);
            let q_sens_hidden = !q.media.is_empty() && q.possibly_sensitive && !reveal_q_sens;
            if q_sens_hidden {
                let desc = match q.sensitive_reason.as_deref() {
                    Some(r) if !r.trim().is_empty() => {
                        format!("以下可能含有敏感内容 · {}", r.trim())
                    }
                    _ => "以下可能含有敏感内容".to_owned(),
                };
                c_q_sensitive = cstr_clean(&desc);
            } else if let Some(first_qm) = q.media.first() {
                c_q_media = resolve_readable_path(&first_qm.url);
            }
        }

        let item_ts = item.formatted_local_time();
        let item_stats = format_card_stats(item);
        let meta_line = match (item_ts.is_empty(), item_stats.is_empty()) {
            (false, false) => format!("{item_ts}  ·  {item_stats}"),
            (false, true) => item_ts,
            (true, false) => item_stats,
            (true, true) => String::new(),
        };

        OwnedTweetCFields {
            c_reposted: cstr_clean(
                &item
                    .reposted_by
                    .as_deref()
                    .map(sanitize_terminal_line)
                    .unwrap_or_default(),
            ),
            c_reply: cstr_clean(
                &item
                    .in_reply_to_handle
                    .as_deref()
                    .map(sanitize_terminal_line)
                    .unwrap_or_default(),
            ),
            c_author_name: cstr_clean(&sanitize_terminal_line(&item.author_name)),
            c_author_handle: cstr_clean(&sanitize_terminal_line(&item.author_handle)),
            author_verified: item.author_verified,
            c_author_avatar,
            c_tr_label: cstr_clean(&tr_label),
            c_body: cstr_clean(&body),
            is_translation: use_tr,
            media_cstrs,
            c_sensitive,
            has_quoted,
            c_q_name,
            c_q_handle,
            q_verified,
            c_q_avatar,
            c_q_tr_label,
            c_q_body,
            q_is_tr,
            c_q_media,
            c_q_sensitive,
            c_meta_line: cstr_clean(&meta_line),
            omitted_after_count: omitted_after,
        }
    };

    let (visible_ancestors, omitted_after_first) = select_visible_ancestors(ancestors);
    let owned_ancestors: Vec<OwnedTweetCFields> = visible_ancestors
        .iter()
        .enumerate()
        .map(|(idx, anc)| build_fields(anc, if idx == 0 { omitted_after_first } else { 0 }))
        .collect();
    let raw_ancestor_specs: Vec<ffi::TermxContextTweetSpec> = owned_ancestors
        .iter()
        .map(OwnedTweetCFields::as_context_spec)
        .collect();

    let focal = build_fields(tw, 0);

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

    let spec = ffi::TermxCardSpec {
        ancestors: if raw_ancestor_specs.is_empty() {
            std::ptr::null()
        } else {
            raw_ancestor_specs.as_ptr()
        },
        ancestor_count: raw_ancestor_specs.len(),
        reposted_by: focal.c_reposted.as_ptr(),
        reply_to: focal.c_reply.as_ptr(),
        author_name: focal.c_author_name.as_ptr(),
        author_handle: focal.c_author_handle.as_ptr(),
        author_verified: focal.author_verified,
        author_avatar_path: focal
            .c_author_avatar
            .as_ref()
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        translation_label: focal.c_tr_label.as_ptr(),
        body_text: focal.c_body.as_ptr(),
        is_translation: focal.is_translation,
        media_paths: focal.media_ptrs(),
        media_count: focal.media_cstrs.len().min(4),
        sensitive_warning_text: focal.c_sensitive.as_ptr(),
        has_quoted: focal.has_quoted,
        quoted_author_name: focal.c_q_name.as_ptr(),
        quoted_author_handle: focal.c_q_handle.as_ptr(),
        quoted_verified: focal.q_verified,
        quoted_avatar_path: focal
            .c_q_avatar
            .as_ref()
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        quoted_translation_label: focal.c_q_tr_label.as_ptr(),
        quoted_body_text: focal.c_q_body.as_ptr(),
        quoted_is_translation: focal.q_is_tr,
        quoted_media_path: focal
            .c_q_media
            .as_ref()
            .map_or(std::ptr::null(), |c| c.as_ptr()),
        quoted_sensitive_warning_text: focal.c_q_sensitive.as_ptr(),
        timestamp_text: c_ts.as_ptr(),
        stats_text: c_stats.as_ptr(),
        footer_source: c_footer.as_ptr(),
        permalink_url: c_permalink.as_ptr(),
    };

    let mut out_len = 0_usize;
    let mut px_w = 0_u32;
    let mut px_h = 0_u32;

    // SAFETY: All pointers inside `spec` and `raw_ancestor_specs` borrow live `CString` instances on this stack frame.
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

    drop(raw_ancestor_specs);
    drop(owned_ancestors);
    drop(focal);
    drop(temp_pngs);
    Ok((bytes, px_w, px_h))
}

/// Renders a 2x Retina tweet share-card screenshot (including ancestor context for replies)
/// and copies it directly to the system clipboard.
pub fn copy_tweet_card_to_clipboard(
    tw: &Tweet,
    ancestors: &[Tweet],
    hidden_translations: &HashSet<String>,
    revealed_sensitive_media: &HashSet<String>,
    media_paths: &BTreeMap<String, PathBuf>,
) -> Result<(u32, u32)> {
    #[cfg(target_os = "macos")]
    {
        let (png_bytes, px_w, px_h) = render_tweet_card_png(
            tw,
            ancestors,
            hidden_translations,
            revealed_sensitive_media,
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
            ancestors,
            hidden_translations,
            revealed_sensitive_media,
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

        let hidden_tr = HashSet::new();
        let revealed_sens = HashSet::new();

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
            author_avatar_url: avatar_url.clone(),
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
                url: media_url.clone(),
                video_url: None,
                width: 640,
                height: 360,
            }],
            ..Tweet::default()
        };
        let (png, w, h) =
            render_tweet_card_png(&tw, &[], &hidden_tr, &revealed_sens, &media_paths)
                .expect("render card png");
        assert_eq!(w, 1360);
        assert!(h > 600);
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        if let Some(out_path) = std::env::var_os("TERMX_CARD_TEST_OUT") {
            std::fs::write(out_path, &png).expect("write test card");
        }

        // Verify embedded QR code scans back to the exact original tweet permalink URL
        let decoded_url = unsafe {
            let raw = ffi::termx_macos_decode_qr_from_png(png.as_ptr(), png.len());
            assert!(
                !raw.is_null(),
                "CIDetector failed to detect QR code on rendered card"
            );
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
            render_tweet_card_png(&p_tw, &[], &hidden_tr, &revealed_sens, &media_paths)
                .expect("render portrait card");
        assert_eq!(p_w, 1360);
        // 576 * (600/420) = 823pt logical image height -> 2x Retina card height must exceed 1950px
        assert!(
            p_h > 1950,
            "expected full portrait height >1950px, got {p_h}"
        );
    }

    #[test]
    fn renders_reply_card_with_parent_context_and_spine() {
        let tmp_parent_img = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .expect("tmp parent png");
        let mut parent_canvas = image::RgbaImage::new(720, 560);
        for (x, y, px) in parent_canvas.enumerate_pixels_mut() {
            let border = x < 4 || x >= 716 || y < 4 || y >= 556;
            *px = if border {
                image::Rgba([200, 212, 228, 255])
            } else if (y / 48) % 2 == 0 {
                image::Rgba([247, 249, 252, 255])
            } else {
                image::Rgba([238, 243, 249, 255])
            };
        }
        parent_canvas
            .save(tmp_parent_img.path())
            .expect("save parent screenshot");

        let tmp_avatar = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .expect("tmp avatar");
        let mut av_img = image::RgbaImage::new(160, 160);
        for (x, y, px) in av_img.enumerate_pixels_mut() {
            *px = image::Rgba([(40 + x % 120) as u8, (90 + y % 110) as u8, 175, 255]);
        }
        av_img.save(tmp_avatar.path()).expect("save avatar");

        let parent_img_url = "https://pbs.twimg.com/media/parent_shot.png".to_owned();
        let reply_avatar_url = "https://pbs.twimg.com/profile_images/2/reply_200x200.png".to_owned();
        let mut media_paths = BTreeMap::new();
        media_paths.insert(parent_img_url.clone(), tmp_parent_img.path().to_path_buf());
        media_paths.insert(reply_avatar_url.clone(), tmp_avatar.path().to_path_buf());

        let parent_tw = Tweet {
            id: "2129900000000000001".to_owned(),
            author_name: "爱国青年刘战神".to_owned(),
            author_handle: "AGQNLZS".to_owned(),
            author_verified: true,
            created_at: "Mon Dec 07 16:40:00 +0000 2026".to_owned(),
            lang: "zh".to_owned(),
            text: "能说出这种话也是挺降智的，这家伙还是一名日本大学的教授......😅".to_owned(),
            reply_count: 45,
            retweet_count: 7,
            like_count: 177,
            view_count: 8_120,
            media: vec![TweetMedia {
                kind: "photo".to_owned(),
                url: parent_img_url,
                video_url: None,
                width: 720,
                height: 560,
            }],
            ..Tweet::default()
        };

        let reply_tw = Tweet {
            id: "2130012343073702185".to_owned(),
            author_name: "山".to_owned(),
            author_handle: "paK1QhNxMo5J745".to_owned(),
            author_avatar_url: reply_avatar_url,
            created_at: "Mon Dec 07 18:51:00 +0000 2026".to_owned(),
            lang: "zh".to_owned(),
            in_reply_to_id: Some(parent_tw.id.clone()),
            in_reply_to_handle: Some("AGQNLZS".to_owned()),
            text: "@AGQNLZS 是的，我现在和迪丽热巴，范冰冰，李冰冰，汤唯，章若楠...挤在一个房间里面专职发x".to_owned(),
            reply_count: 7,
            retweet_count: 1,
            like_count: 56,
            view_count: 1_334,
            ..Tweet::default()
        };

        let hidden = HashSet::new();
        let revealed = HashSet::new();
        let (solo_png, solo_w, solo_h) =
            render_tweet_card_png(&reply_tw, &[], &hidden, &revealed, &media_paths)
                .expect("render solo reply");
        let (combo_png, combo_w, combo_h) =
            render_tweet_card_png(&reply_tw, &[parent_tw], &hidden, &revealed, &media_paths)
                .expect("render reply with parent");

        assert_eq!(solo_w, 1360);
        assert_eq!(combo_w, 1360);
        assert!(!solo_png.is_empty());
        assert!(
            combo_h > solo_h + 900,
            "expected parent post + image to add >900px height (solo={solo_h}, combo={combo_h})"
        );

        if let Some(out_path) = std::env::var_os("TERMX_REPLY_CARD_TEST_OUT") {
            std::fs::write(out_path, &combo_png).expect("write combo reply card");
        }

        let decoded_url = unsafe {
            let raw = ffi::termx_macos_decode_qr_from_png(combo_png.as_ptr(), combo_png.len());
            assert!(
                !raw.is_null(),
                "CIDetector failed to detect QR code on combined reply card"
            );
            let s = std::ffi::CStr::from_ptr(raw).to_string_lossy().into_owned();
            ffi::termx_macos_free_buf(raw.cast::<u8>());
            s
        };
        assert_eq!(
            decoded_url,
            "https://x.com/paK1QhNxMo5J745/status/2130012343073702185"
        );
    }
}

//! Bounded on-disk media cache (512 files / 1 GiB, oldest mtime evicted first).
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_FILES: usize = 512;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

pub fn prepare_sync(root: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let metadata = std::fs::symlink_metadata(root)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("media cache must be a real directory");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
    }
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && is_partial(&entry.path()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    prune(root, None, MAX_FILES, MAX_BYTES)?;
    Ok(root.to_path_buf())
}

#[must_use]
pub fn is_avatar_url(url: &str) -> bool {
    url.contains("pbs.twimg.com/profile_images/")
        || url.contains("abs.twimg.com/sticky/default_profile_images/")
}

#[must_use]
pub fn deterministic_filename(url: &str, mime: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(url.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    if is_avatar_url(url) {
        return format!("{hex}.png");
    }
    let ext = match mime {
        Some(m) if m.contains("png") => "png",
        Some(m) if m.contains("webp") => "webp",
        Some(m) if m.contains("gif") => "gif",
        _ => {
            if url.contains("format=png") || url.ends_with(".png") {
                "png"
            } else if url.contains("format=webp") || url.ends_with(".webp") {
                "webp"
            } else {
                "jpg"
            }
        }
    };
    format!("{hex}.{ext}")
}

#[must_use]
pub fn lookup_existing(directory: &Path, url: &str) -> Option<PathBuf> {
    for ext in ["jpg", "png", "webp", "gif"] {
        let mime_hint = match ext {
            "png" => Some("image/png"),
            "webp" => Some("image/webp"),
            "gif" => Some("image/gif"),
            _ => Some("image/jpeg"),
        };
        let candidate = directory.join(deterministic_filename(url, mime_hint));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub async fn store_bytes(
    directory: PathBuf,
    url: String,
    mime: String,
    bytes: Vec<u8>,
) -> Result<PathBuf> {
    tokio::task::spawn_blocking(move || {
        let filename = deterministic_filename(&url, Some(&mime));
        let target = directory.join(filename);
        if target.is_file() {
            return Ok(target);
        }
        let write_payload = if is_avatar_url(&url) {
            render_circular_avatar_png(&bytes).unwrap_or(bytes)
        } else {
            bytes
        };
        let temp = tempfile::Builder::new()
            .prefix(".tx-media-")
            .suffix(".part")
            .tempfile_in(&directory)?;
        std::fs::write(temp.path(), &write_payload)?;
        drop(write_payload);
        let temp_path = temp.into_temp_path();
        match temp_path.persist_noclobber(&target) {
            Ok(()) => {
                prune(&directory, Some(&target), MAX_FILES, MAX_BYTES)?;
                Ok(target)
            }
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(target),
            Err(error) => Err(error.error).context("could not persist media cache file"),
        }
    })
    .await?
}

/// Decodes an avatar once on disk-write, bounds it to <=160x160, applies a smooth 1.5px
/// anti-aliased circular alpha mask, and encodes a tiny (~12 KiB) transparent PNG.
/// All pixel buffers are dropped immediately so zero decoded avatar bytes remain in RAM.
fn render_circular_avatar_png(raw: &[u8]) -> Result<Vec<u8>> {
    const MAX_AVATAR_DIM: u32 = 160;
    let decoded = image::load_from_memory(raw).context("decode avatar")?;
    let mut rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        bail!("empty avatar");
    }
    if w != h {
        let side = w.min(h);
        let x0 = (w - side) / 2;
        let y0 = (h - side) / 2;
        rgba = image::imageops::crop_imm(&rgba, x0, y0, side, side).to_image();
    }
    if rgba.width() > MAX_AVATAR_DIM {
        rgba = image::imageops::resize(
            &rgba,
            MAX_AVATAR_DIM,
            MAX_AVATAR_DIM,
            image::imageops::FilterType::Triangle,
        );
    }

    let side = rgba.width();
    let center = side as f32 * 0.5;
    let radius = center - 0.5;
    for (x, y, px) in rgba.enumerate_pixels_mut() {
        let dx = (x as f32 + 0.5) - center;
        let dy = (y as f32 + 0.5) - center;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist >= radius + 0.75 {
            px.0[3] = 0;
        } else if dist > radius - 0.75 {
            let coverage = ((radius + 0.75 - dist) / 1.5).clamp(0.0, 1.0);
            px.0[3] = ((px.0[3] as f32) * coverage).round() as u8;
        }
    }

    let mut out = Vec::with_capacity(16 * 1024);
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .context("encode circular avatar png")?;
    Ok(out)
}

fn is_partial(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(".tx-media-") && name.ends_with(".part"))
}

fn prune(directory: &Path, keep: Option<&Path>, max_files: usize, max_bytes: u64) -> Result<()> {
    let mut files = Vec::new();
    let mut bytes = 0_u64;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() || is_partial(&entry.path()) {
            continue;
        }
        let metadata = entry.metadata()?;
        bytes = bytes.saturating_add(metadata.len());
        files.push((
            metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            entry.path(),
            metadata.len(),
        ));
    }
    files.sort_by_key(|(time, _, _)| *time);
    let mut count = files.len();
    for (_, path, size) in files {
        if count <= max_files && bytes <= max_bytes {
            break;
        }
        if keep == Some(path.as_path()) {
            continue;
        }
        match std::fs::remove_file(path) {
            Ok(()) => {
                count = count.saturating_sub(1);
                bytes = bytes.saturating_sub(size);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                count = count.saturating_sub(1);
                bytes = bytes.saturating_sub(size);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

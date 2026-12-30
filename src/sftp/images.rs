//! During an explicit terminal paste, upload the pixels, never Finder paths or
//! a shell command. Codex can read a single bracketed image path as an attachment.
use super::{Error, Result, wire::Client};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{collections::VecDeque, io::Cursor, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, sleep_until, timeout},
};

const LIFETIME: Duration = Duration::from_secs(10 * 60);
const BAD_IMAGE: &str = "无法识别剪贴板图片，请重新截图";
const TOO_LARGE: &str = "图片过大，请缩小截图区域";
const INPUT_LIMIT: usize = 64 * 1024 * 1024;
const PIXEL_LIMIT: u64 = 24_000_000;

// Runs on a blocking worker. Do not propagate EXIF, clipboard metadata,
// or the source filename. Bound dimensions *before* expanding pixels.
pub(super) fn encode(raw: Vec<u8>) -> Result<Vec<u8>> {
    if raw.len() > INPUT_LIMIT {
        return Err(Error::Message(TOO_LARGE.into()));
    }
    let bad = |_| Error::Message(BAD_IMAGE.into());
    let format = image::guess_format(&raw).map_err(bad)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Tiff | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err(Error::Message("请粘贴 PNG、TIFF、JPEG 或 WebP 图片".into()));
    }
    let mut reader = ImageReader::with_format(Cursor::new(raw), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(bad)?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > PIXEL_LIMIT
        || decoder.total_bytes() > 96 << 20
    {
        return Err(Error::Message(TOO_LARGE.into()));
    }
    let orientation = decoder.orientation().map_err(bad)?;
    let mut pixels = DynamicImage::from_decoder(decoder).map_err(bad)?;
    pixels.apply_orientation(orientation);
    let mut png = Vec::new();
    pixels
        .write_with_encoder(PngEncoder::new_with_quality(
            &mut png,
            CompressionType::Fast,
            FilterType::Adaptive,
        ))
        .map_err(bad)?;
    if png.len() > 32 << 20 {
        return Err(Error::Message(TOO_LARGE.into()));
    }
    Ok(png)
}

// The SFTP home directory is often shared by login and compute nodes.
// Never allow server-supplied escapes, shell syntax or a second pasted path.
fn filename(home: &str) -> Result<String> {
    if !home.starts_with('/')
        || home.len() > 900
        || home.split('/').any(|s| matches!(s, "." | ".."))
        || !home
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-".contains(c))
    {
        return Err(Error::Message("远端主目录无法安全地粘贴图片路径".into()));
    }
    let mut random = [0; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| Error::Message("无法生成图片文件名".into()))?;
    Ok(crate::files::join(
        home,
        &format!(".tidetty-clip-{:032x}.png", u128::from_be_bytes(random)),
    ))
}

// Track only the exact names opened with CREAT|EXCL on this SSH session.
// No scanning or deletion of other sessions’ files. No idle timer when empty.
#[derive(Default)]
pub(crate) struct Pending {
    files: VecDeque<(Instant, String)>,
    retry_after: Option<Instant>,
}

impl Pending {
    pub(super) async fn expired(&self) {
        match self.files.front() {
            Some((deadline, _)) => {
                sleep_until((*deadline).max(self.retry_after.unwrap_or(*deadline))).await
            }
            None => std::future::pending().await,
        }
    }

    pub(super) async fn purge<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        client: &mut Client<S>,
        all: bool,
    ) -> Result<()> {
        while let Some((deadline, path)) = self.files.front() {
            if !all && *deadline > Instant::now() {
                break;
            }
            match client.remove(path).await {
                Ok(()) | Err(Error::Missing) => {
                    self.files.pop_front();
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub(crate) async fn cleanup<H: russh::client::Handler>(
        &mut self,
        session: &russh::client::Handle<H>,
        all: bool,
    ) {
        if self.files.is_empty() {
            return;
        }
        let done = timeout(Duration::from_secs(3), async {
            let mut client = super::open(session).await?;
            self.purge(&mut client, all).await
        })
        .await;
        self.retry_after =
            (!matches!(done, Ok(Ok(())))).then(|| Instant::now() + Duration::from_secs(60));
    }
}

pub(super) async fn upload<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut Client<S>,
    pending: &mut Pending,
    png: Vec<u8>,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<String> {
    if pending.files.len() >= 128 {
        return Err(Error::Message("待清理的临时图片过多，请稍后再试".into()));
    }
    let total = Some(png.len() as u64);
    progress(0, total)?;
    let path = filename(&client.realpath(".").await?)?;
    let handle = client.create_exclusive(&path).await?;
    pending
        .files
        .push_back((Instant::now() + LIFETIME, path.clone()));
    let result = async {
        let mut offset = 0;
        for chunk in png.chunks(32 * 1024) {
            progress(offset, total)?;
            client.write(&handle, offset, chunk).await?;
            offset += chunk.len() as u64;
        }
        progress(offset, total)
    }
    .await;
    let closed = client.close(&handle).await;
    if let Err(e) = result
        .and(closed)
        .and_then(|_| progress(png.len() as u64, total))
    {
        if client.remove(&path).await.is_ok() {
            pending.files.pop_back();
        }
        return Err(e);
    }
    if let Some(last) = pending.files.back_mut() {
        last.0 = Instant::now() + LIFETIME;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_paths_are_unique_and_cannot_inject_terminal_input() {
        let a = filename("/home/guest").unwrap();
        let b = filename("/home/guest").unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with("/home/guest/.tidetty-clip-") && a.ends_with(".png"));
        for bad in [
            "/x\x1b[201~",
            "/x\r",
            "/x\ny",
            "/tmp/../t",
            "x",
            "/$(id)",
            "/a b",
            "/x;exit",
        ] {
            assert!(filename(bad).is_err());
        }
    }
    #[test]
    fn native_clipboard_images_are_reencoded_as_png() {
        let img = DynamicImage::new_rgba8(17, 9);
        for format in [ImageFormat::Png, ImageFormat::Tiff] {
            let mut raw = Cursor::new(Vec::new());
            img.write_to(&mut raw, format).unwrap();
            let bytes = encode(raw.into_inner()).unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Png);
            assert_eq!(
                image::load_from_memory(&bytes).unwrap().into_rgba8(),
                img.to_rgba8()
            );
        }
        assert!(encode(b"bad image".to_vec()).is_err());
    }
}

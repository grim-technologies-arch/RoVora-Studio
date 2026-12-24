//! Pictures, video, sound and page images.

use std::{fs, path::{Path, PathBuf}, process::Command, time::Duration};

use image::{DynamicImage, ImageFormat, ImageReader};

use crate::{Found, Kind, Room, run};

/// Larger pictures are scaled down by the models anyway.
const SIDE: u32 = 1568;
const FRAMES: usize = 8;

fn guess(head: &[u8], ext: &str) -> Option<ImageFormat> {
    // TGA has no signature, so only the name tells.
    image::guess_format(head).ok().or_else(|| (ext == "tga").then_some(ImageFormat::Tga))
}

/// Formats only FFmpeg opens.
fn exotic(head: &[u8], ext: &str) -> bool {
    matches!(ext, "psd" | "avif" | "heic" | "heif" | "jxl" | "exr" | "hdr" | "jp2" | "ktx") || head.starts_with(b"8BPS")
}

pub fn is_picture(head: &[u8], ext: &str) -> bool {
    guess(head, ext).is_some() || exotic(head, ext)
}

fn save(picture: DynamicImage, to: PathBuf) -> Option<PathBuf> {
    let mut side = SIDE.min(picture.width().max(picture.height()));
    let whole = if picture.color().has_alpha() { DynamicImage::ImageRgba8(picture.into_rgba8()) } else { DynamicImage::ImageRgb8(picture.into_rgb8()) };
    loop {
        let sized = if side < whole.width().max(whole.height()) { whole.thumbnail(side, side) } else { whole.clone() };
        sized.save_with_format(&to, ImageFormat::Png).ok()?;
        // Anthropic takes at most 5 MB per picture, counted after encoding.
        if side < 400 || fs::metadata(&to).is_ok_and(|m| m.len() < 3_500_000) {
            return Some(to);
        }
        side = side * 7 / 10;
    }
}

pub fn image(path: &Path, head: &[u8], ext: &str, room: &mut Room) -> Option<Found> {
    if !is_picture(head, ext) {
        return None;
    }
    let mut found = Found { kind: Some(Kind::Image), ..Default::default() };
    let decoded = guess(head, ext).and_then(|format| {
        let mut reader = ImageReader::open(path).ok()?;
        reader.set_format(format);
        reader.decode().ok()
    });
    let decoded = decoded.or_else(|| {
        let to = room.path(".png");
        let mut c = Command::new("ffmpeg");
        c.args(["-v", "error", "-y", "-i"]).arg(path).args(["-frames:v", "1"]).arg(&to);
        run(c, Duration::from_secs(30), || None).ok()?;
        image::open(to).ok()
    });
    match decoded {
        Some(picture) => {
            found.text = format!("{} x {} pixels\n", picture.width(), picture.height());
            found.views.extend(save(picture, room.path(".png")));
            if guess(head, ext) == Some(ImageFormat::Gif) {
                found.notes.push("Only the first frame of this GIF is shown.".into());
            }
        }
        None => {
            found = crate::formats::binary(path);
            found.kind = Some(Kind::Image);
            found.notes = vec!["This picture could not be decoded, so it cannot be seen. Tell the user, and suggest PNG or JPG.".into()];
        }
    }
    Some(found)
}

fn clock(seconds: f64) -> String {
    format!("{}:{:04.1}", (seconds / 60.0) as u64, seconds % 60.0)
}

pub fn video(path: &Path, room: &mut Room) -> Found {
    let mut found = Found { kind: Some(Kind::Video), ..Default::default() };
    let (facts, length) = facts(path);
    found.text = facts;
    match frames(path, length, room) {
        Ok(shots) if !shots.is_empty() => {
            found.text += &format!("Still pictures were taken at {}.\n", shots.iter().map(|(at, _)| clock(*at)).collect::<Vec<_>>().join(", "));
            found.views = shots.into_iter().map(|(_, p)| p).collect();
            found.notes.push("You see stills from this video, not motion, and you cannot hear its sound.".into());
        }
        _ => found.notes.push("No pictures could be taken from this video. Tell the user you cannot see it; installing FFmpeg or using an MP4 would fix that.".into()),
    }
    found
}

pub fn audio(path: &Path, room: &mut Room) -> Found {
    let mut found = Found { kind: Some(Kind::Audio), text: facts(path).0, ..Default::default() };
    let to = room.path(".png");
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-y", "-i"]).arg(path).args(["-lavfi", "showspectrumpic=s=1024x400:legend=1"]).arg(&to);
    if run(c, Duration::from_secs(60), || None).is_ok() && to.is_file() {
        found.views.push(to);
        found.notes.push("The picture is this sound's spectrogram: time runs left to right, pitch bottom to top.".into());
    }
    found.notes.push("You cannot hear sound. Use only the facts given here, and say so if the user asks what it sounds like.".into());
    found
}

/// Length, size, title and so on, and the length in seconds.
fn facts(path: &Path) -> (String, f64) {
    let mut c = Command::new("ffprobe");
    c.args(["-v", "error", "-show_entries", "format=duration,bit_rate:format_tags:stream=codec_type,codec_name,width,height,r_frame_rate,sample_rate,channels", "-of", "default=noprint_wrappers=1"]).arg(path);
    if let Ok(out) = run(c, Duration::from_secs(30), || None) {
        let text = String::from_utf8_lossy(&out).replace('\r', "");
        let length = text.lines().find_map(|l| l.strip_prefix("duration=")?.parse().ok()).unwrap_or(0.0);
        return (text, length);
    }
    #[cfg(windows)]
    if let Ok(found) = system::facts(path) {
        return found;
    }
    (String::new(), 0.0)
}

fn frames(path: &Path, length: f64, room: &mut Room) -> Result<Vec<(f64, PathBuf)>, String> {
    #[cfg(windows)]
    if let Ok(shots) = system::frames(path, FRAMES)
        && !shots.is_empty()
    {
        return Ok(shots.into_iter().filter_map(|(at, picture)| Some((at, save(picture, room.path(".png"))?))).collect());
    }
    let mut out = vec![];
    for i in 0..FRAMES {
        let at = length * (i as f64 + 0.5) / FRAMES as f64;
        let to = room.path(".png");
        let mut c = Command::new("ffmpeg");
        c.args(["-v", "error", "-y", "-ss", &format!("{at:.2}"), "-i"]).arg(path).args(["-frames:v", "1", "-vf", "scale='min(1024,iw)':-2"]).arg(&to);
        run(c, Duration::from_secs(30), || None)?;
        if fs::metadata(&to).is_ok_and(|m| m.len() > 0) {
            out.push((at, to));
        }
        if length == 0.0 {
            break;
        }
    }
    Ok(out)
}

/// (pages in the document, pictures of the first ones)
pub fn pdf_pages(path: &Path, most: usize, room: &mut Room) -> Result<(usize, Vec<PathBuf>), String> {
    #[cfg(windows)]
    {
        let (count, pages) = system::pdf_pages(path, most).map_err(|e| e.message())?;
        Ok((count, pages.into_iter().filter_map(|p| save(p, room.path(".png"))).collect()))
    }
    #[cfg(not(windows))]
    {
        let _ = (path, most, room);
        Err("drawing pages needs Windows".into())
    }
}

/// What Windows itself can open, so nothing has to be installed.
#[cfg(windows)]
mod system {
    use std::path::Path;

    use image::DynamicImage;
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Foundation::TimeSpan,
        Media::Editing::{MediaClip, MediaComposition, VideoFramePrecision},
        Storage::{StorageFile, Streams::{DataReader, IRandomAccessStream, InMemoryRandomAccessStream}},
        core::{HSTRING, Interface, Result},
    };

    fn file(path: &Path) -> Result<StorageFile> {
        // Windows refuses the `\\?\` form here.
        let text = path.to_string_lossy().replace('/', "\\");
        StorageFile::GetFileFromPathAsync(&HSTRING::from(text.trim_start_matches(r"\\?\")))?.join()
    }

    fn picture(stream: &IRandomAccessStream) -> Result<Option<DynamicImage>> {
        let size = stream.Size()? as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.join()?;
        let mut bytes = vec![0; size as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(image::load_from_memory(&bytes).ok())
    }

    pub fn pdf_pages(path: &Path, most: usize) -> Result<(usize, Vec<DynamicImage>)> {
        let pdf = PdfDocument::LoadFromFileAsync(&file(path)?)?.join()?;
        let count = pdf.PageCount()?;
        let mut out = vec![];
        for i in 0..count.min(most as u32) {
            let (page, stream, options) = (pdf.GetPage(i)?, InMemoryRandomAccessStream::new()?, PdfPageRenderOptions::new()?);
            let size = page.Size()?;
            // Sharp enough to read small print, never larger than a model accepts.
            let scale = (1500.0 / size.Width.max(size.Height)).min(3.0);
            options.SetDestinationWidth((size.Width * scale) as u32)?;
            let target: IRandomAccessStream = stream.cast()?;
            page.RenderWithOptionsToStreamAsync(&target, &options)?.join()?;
            out.extend(picture(&target)?);
        }
        Ok((count as usize, out))
    }

    pub fn frames(path: &Path, count: usize) -> Result<Vec<(f64, DynamicImage)>> {
        let clip = MediaClip::CreateFromFileAsync(&file(path)?)?.join()?;
        let length = clip.OriginalDuration()?.Duration;
        let film = MediaComposition::new()?;
        film.Clips()?.Append(&clip)?;
        let mut out = vec![];
        for i in 0..count as i64 {
            let at = length * (2 * i + 1) / (2 * count as i64);
            let shot = film.GetThumbnailAsync(TimeSpan { Duration: at }, 1024, 0, VideoFramePrecision::NearestFrame)?.join()?;
            out.extend(picture(&shot.cast()?)?.map(|p| (at as f64 / 1e7, p)));
        }
        Ok(out)
    }

    pub fn facts(path: &Path) -> Result<(String, f64)> {
        let properties = file(path)?.Properties()?;
        let music = properties.GetMusicPropertiesAsync()?.join()?;
        let seconds = music.Duration()?.Duration as f64 / 1e7;
        let mut out = format!("duration={seconds:.2}\n");
        for (name, value) in [("title", music.Title()?), ("artist", music.Artist()?), ("album", music.Album()?)] {
            if !value.is_empty() {
                out += &format!("{name}={value}\n");
            }
        }
        if let Ok(video) = properties.GetVideoPropertiesAsync()?.join() && video.Width()? > 0 {
            out += &format!("width={}\nheight={}\n", video.Width()?, video.Height()?);
        }
        Ok((out, seconds))
    }
}

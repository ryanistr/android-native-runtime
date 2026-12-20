//! Load Android artwork outside the egui frame loop. APK entries are never
//! extracted to host paths. The launcher only keeps textures for this inventory.
use application_storage::app_storage::AppRecord;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::{
    collections::HashMap,
    fs::File,
    io::{Cursor, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
};
use zip::ZipArchive;

#[derive(Default)]
pub struct Artwork {
    textures: HashMap<String, TextureHandle>,
    pending: Option<Receiver<(String, ColorImage)>>,
}
impl Artwork {
    pub fn refresh(&mut self, apps: &[AppRecord]) {
        self.textures.clear();
        let paths: Vec<_> = apps
            .iter()
            .map(|a| (a.package_name.clone(), a.apk_path.clone()))
            .collect();
        let (tx, rx) = mpsc::sync_channel(4);
        self.pending = Some(rx);
        std::thread::spawn(move || {
            for (pkg, path) in paths {
                if let Some(image) = load(Path::new(&path)) {
                    if tx.send((pkg, image)).is_err() {
                        break;
                    }
                }
            }
        });
    }
    pub fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok((pkg, img)) => {
                        self.textures.insert(
                            pkg,
                            ctx.load_texture("APK icon", img, TextureOptions::LINEAR),
                        );
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(std::time::Duration::from_millis(80));
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.pending = None;
                        break;
                    }
                }
            }
        }
    }
    pub fn get(&self, pkg: &str) -> Option<&TextureHandle> {
        self.textures.get(pkg)
    }
}
fn raster(path: &str) -> bool {
    path.starts_with("res/") && (path.ends_with(".png") || path.ends_with(".webp"))
}
fn declared(path: &Path) -> Vec<String> {
    let Ok(mut child) = Command::new("timeout")
        .args(["5s", "aapt", "dump", "badging"])
        .arg(path)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return vec![];
    };
    let mut report = String::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(1024 * 1024)
        .read_to_string(&mut report);
    if !child.wait().is_ok_and(|s| s.success()) || read.is_err() {
        return vec![];
    }
    let mut paths: Vec<_> = report
        .lines()
        .filter_map(|line| {
            let (density, entry) = line.strip_prefix("application-icon-")?.split_once(":'")?;
            let file = entry.strip_suffix('\'')?;
            raster(file).then_some((density.parse::<u32>().ok()?, file.to_string()))
        })
        .collect();
    paths.sort_by_key(|v| std::cmp::Reverse(v.0));
    paths.into_iter().map(|v| v.1).collect()
}
fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let img = if img.width().max(img.height()) > 192 {
        img.thumbnail(192, 192)
    } else {
        img
    };
    Some(ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.to_rgba8().as_raw(),
    ))
}
fn load(path: &Path) -> Option<ColorImage> {
    let mut paths = vec![path.to_owned()];
    if let Ok(dir) = path.parent()?.read_dir() {
        paths.extend(dir.flatten().map(|e| e.path()).filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("split_"))
                && p.extension().is_some_and(|e| e == "apk")
        }));
    }
    let mut declared_paths = declared(path);
    let mut choices = Vec::new();
    for p in &paths {
        let Some(zip) = File::open(p).ok().and_then(|f| ZipArchive::new(f).ok()) else {
            continue;
        };
        if p != path {
            declared_paths.extend(declared(p));
        }
        for name in zip.file_names().filter(|n| raster(n)) {
            let rank = if let Some(index) = declared_paths.iter().position(|n| n == name) {
                (0, index)
            } else {
                let stem = Path::new(name).file_stem()?.to_str()?;
                if !matches!(
                    stem,
                    "ic_launcher" | "ic_launcher_round" | "app_icon" | "icon" | "launcher_icon"
                ) {
                    continue;
                }
                (
                    1,
                    ["xxxhdpi", "xxhdpi", "xhdpi", "hdpi", "mdpi"]
                        .iter()
                        .position(|d| name.contains(d))
                        .unwrap_or(5),
                )
            };
            choices.push((rank, p, name.to_string()));
        }
    }
    choices.sort_by_key(|c| c.0);
    for (_, p, name) in choices.into_iter().take(16) {
        let mut zip = ZipArchive::new(File::open(p).ok()?).ok()?;
        let Ok(item) = zip.by_name(&name) else {
            continue;
        };
        if item.size() > 4 * 1024 * 1024 {
            continue;
        }
        let mut bytes = Vec::new();
        if item
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .is_ok()
        {
            if let Some(img) = decode(&bytes) {
                return Some(img);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn resolves_split_icon_and_rejects_broken_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base.apk");
        let mut zip = zip::ZipWriter::new(File::create(&base).unwrap());
        zip.start_file(
            "res/mipmap-xxxhdpi/ic_launcher.png",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        assert!(load(&base).is_none());
        let mut buf = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(3, 3, image::Rgba([0u8, 128, 255, 255]))
            .write_to(&mut buf, image::ImageFormat::WebP)
            .unwrap();
        let mut zip = zip::ZipWriter::new(File::create(tmp.path().join("split_1.apk")).unwrap());
        zip.start_file(
            "res/mipmap-xhdpi/ic_launcher.webp",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(buf.get_ref()).unwrap();
        zip.finish().unwrap();
        let image = load(&base).unwrap();
        assert_eq!(image.size, [3, 3]);
        assert_eq!(image.pixels[0].to_array(), [0, 128, 255, 255]);
    }
}

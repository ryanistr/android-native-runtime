//! Load Android artwork outside the egui frame loop. APK entries are never
//! extracted to host paths. The launcher only keeps textures for this inventory.
use application_storage::app_storage::AppRecord;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Cursor, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
};
use zip::ZipArchive;

type Loaded = (String, Option<ColorImage>, Option<String>);

#[derive(Default)]
pub struct Artwork {
    textures: HashMap<String, TextureHandle>,
    labels: HashMap<String, String>,
    pending: Option<Receiver<Loaded>>,
}
impl Artwork {
    pub fn refresh(&mut self, apps: &[AppRecord], guest_root: Option<std::path::PathBuf>) {
        self.textures.clear();
        self.labels.clear();
        let paths: Vec<_> = apps
            .iter()
            .map(|a| {
                let path = if a.apk_path.starts_with("/data/") {
                    guest_root
                        .as_ref()
                        .map(|root| root.join(a.apk_path.trim_start_matches('/')))
                        .unwrap_or_else(|| std::path::PathBuf::from(&a.apk_path))
                } else {
                    std::path::PathBuf::from(&a.apk_path)
                };
                (a.package_name.clone(), path)
            })
            .collect();
        let (tx, rx) = mpsc::sync_channel(4);
        self.pending = Some(rx);
        std::thread::spawn(move || {
            for (pkg, path) in paths {
                let (image, label) = load(&path);
                if image.is_none() && label.is_none() {
                    continue;
                }
                if tx.send((pkg, image, label)).is_err() {
                    break;
                }
            }
        });
    }
    pub fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok((pkg, img, label)) => {
                        if let Some(label) = label {
                            self.labels.insert(pkg.clone(), label);
                        }
                        if let Some(img) = img {
                            let texture = ctx.load_texture("APK icon", img, TextureOptions::LINEAR);
                            let now = ctx.input(|i| i.time);
                            ctx.data_mut(|d| d.insert_temp(eframe::egui::Id::new(texture.id()), now));
                            self.textures.insert(pkg, texture);
                        }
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
    pub fn label(&self, pkg: &str) -> Option<&str> {
        self.labels.get(pkg).map(String::as_str)
    }
}
fn raster(path: &str) -> bool {
    path.starts_with("res/") && (path.ends_with(".png") || path.ends_with(".webp"))
}
fn declared(path: &Path) -> (Vec<String>, Option<String>) {
    let Ok(mut child) = Command::new("timeout")
        .args(["10s", "aapt", "dump", "badging"])
        .arg(path)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return (vec![], None);
    };
    let mut report = String::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(2 * 1024 * 1024)
        .read_to_string(&mut report);
    if !child.wait().is_ok_and(|s| s.success()) || read.is_err() {
        return (vec![], None);
    }
    let label = report
        .lines()
        .find_map(|line| line.strip_prefix("application-label:"))
        .map(|value| value.trim_matches('\'').to_string())
        .filter(|value| !value.is_empty());
    let mut paths: Vec<_> = report
        .lines()
        .filter_map(|line| {
            let (density, entry) = line.strip_prefix("application-icon-")?.split_once(":'")?;
            let file = entry.strip_suffix('\'')?;
            Some((density.parse::<u32>().ok()?, file.to_string()))
        })
        .collect();
    paths.sort_by_key(|v| std::cmp::Reverse(v.0));
    (paths.into_iter().map(|v| v.1).collect(), label)
}
fn decode_rgba(bytes: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.to_rgba8())
}
fn to_color_image(img: &image::RgbaImage) -> ColorImage {
    let img = if img.width().max(img.height()) > 192 {
        image::imageops::thumbnail(img, 192, 192)
    } else {
        img.clone()
    };
    ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    )
}
fn decode(bytes: &[u8]) -> Option<ColorImage> {
    decode_rgba(bytes).map(|img| to_color_image(&img))
}
fn zip_bytes(path: &Path, name: &str) -> Option<Vec<u8>> {
    let mut zip = ZipArchive::new(File::open(path).ok()?).ok()?;
    let item = zip.by_name(name).ok()?;
    if item.size() > 4 * 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    item.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}
/// Resolves an Android adaptive-icon XML to a composited bitmap by looking up
/// its foreground/background resource ids in the APK resource table.
fn adaptive(path: &Path, xml: &str) -> Option<ColorImage> {
    let mut tree = Command::new("timeout")
        .args(["5s", "aapt", "dump", "xmltree"])
        .arg(path)
        .arg(xml)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut report = String::new();
    tree.stdout.take()?.take(512 * 1024).read_to_string(&mut report).ok()?;
    if !tree.wait().ok()?.success() {
        return None;
    }
    let mut ids = Vec::new();
    for line in report.lines() {
        if let Some((_, rest)) = line.split_once("=@0x") {
            let hex = rest.split_whitespace().next().unwrap_or("");
            if hex.starts_with("7f") && !ids.contains(&format!("0x{hex}")) {
                ids.push(format!("0x{hex}"));
            }
        }
    }
    if ids.is_empty() {
        return None;
    }
    let mut child = Command::new("timeout")
        .args(["30s", "aapt2", "dump", "resources"])
        .arg(path)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let mut reader = BufReader::new(stdout);
    let mut current: Option<String> = None;
    let mut found: HashMap<String, (u32, String)> = HashMap::new();
    let mut line = String::new();
    while reader.read_line(&mut line).ok()? > 0 {
        let text = line.trim();
        if let Some(rest) = text.strip_prefix("resource ") {
            let id = rest.split_whitespace().next().unwrap_or("").to_string();
            current = ids.contains(&id).then_some(id);
        } else if let Some(id) = &current {
            if let Some((density, rest)) = text.split_once(") (file) ") {
                let density = density.trim_start_matches('(');
                let rank = ["ldpi", "mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi"]
                    .iter()
                    .position(|d| *d == density)
                    .unwrap_or(0) as u32;
                let file = rest.split_whitespace().next().unwrap_or("").to_string();
                let entry = found.entry(id.clone()).or_insert((rank, file));
                if rank >= entry.0 {
                    *entry = (rank, rest.split_whitespace().next().unwrap_or("").to_string());
                }
            }
        }
        if found.len() == ids.len() {
            break;
        }
        line.clear();
    }
    drop(reader);
    let _ = child.kill();
    let _ = child.wait();

    let background = ids
        .first()
        .and_then(|id| found.get(id))
        .and_then(|(_, name)| zip_bytes(path, name))
        .and_then(|bytes| decode_rgba(&bytes));
    let foreground = ids
        .get(1)
        .and_then(|id| found.get(id))
        .and_then(|(_, name)| zip_bytes(path, name))
        .and_then(|bytes| decode_rgba(&bytes));
    match (background, foreground) {
        (Some(mut bg), Some(fg)) => {
            let fg = image::imageops::resize(
                &fg,
                bg.width(),
                bg.height(),
                image::imageops::FilterType::Lanczos3,
            );
            image::imageops::overlay(&mut bg, &fg, 0, 0);
            Some(to_color_image(&bg))
        }
        (None, Some(fg)) => Some(to_color_image(&fg)),
        (Some(bg), None) => Some(to_color_image(&bg)),
        (None, None) => None,
    }
}
fn load(path: &Path) -> (Option<ColorImage>, Option<String>) {
    let mut paths = vec![path.to_owned()];
    if let Some(Ok(dir)) = path.parent().map(|p| p.read_dir()) {
        paths.extend(dir.flatten().map(|e| e.path()).filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("split_"))
                && p.extension().is_some_and(|e| e == "apk")
        }));
    }
    let (mut declared_paths, mut label) = declared(path);
    for extra in &paths[1..] {
        let (mut more, extra_label) = declared(extra);
        declared_paths.append(&mut more);
        if label.is_none() {
            label = extra_label;
        }
    }
    let mut choices = Vec::new();
    for p in &paths {
        let Some(zip) = File::open(p).ok().and_then(|f| ZipArchive::new(f).ok()) else {
            continue;
        };
        for name in zip.file_names().filter(|n| raster(n)) {
            let rank = if let Some(index) = declared_paths.iter().position(|n| n == name) {
                (0, index)
            } else {
                let Some(stem) = Path::new(name).file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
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
            choices.push((rank, p.clone(), name.to_string()));
        }
    }
    // Adaptive icon XML is resolved through the resource table before raster fallbacks.
    for xml in declared_paths.iter().filter(|p| p.ends_with(".xml")) {
        if let Some(image) = adaptive(path, xml) {
            return (Some(image), label);
        }
    }
    choices.sort_by_key(|c| c.0);
    for (_, p, name) in choices.into_iter().take(16) {
        if let Some(bytes) = zip_bytes(&p, &name) {
            if let Some(img) = decode(&bytes) {
                return (Some(img), label);
            }
        }
    }
    (None, label)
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
        assert!(load(&base).0.is_none());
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
        let (image, _) = load(&base);
        let image = image.unwrap();
        assert_eq!(image.size, [3, 3]);
        assert_eq!(image.pixels[0].to_array(), [0, 128, 255, 255]);
    }
}

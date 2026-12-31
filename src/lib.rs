//! Core logic for Muze Deduper.
//!
//! The app takes two folders:
//! - a **source folder**: the real music library (for example `D:\Muze`,
//!   with genre subfolders such as `Metal`, `Rock`, `Rap`), and
//! - a **playlist folder**: a folder of copied songs that defines a playlist.
//!
//! It matches every song in the playlist folder to a real file in the source
//! folder by file name and generates an `.m3u8` playlist whose entries are
//! paths relative to the source folder root, using forward slashes
//! (for example `Metal/Korn - Coming Undone.mp3`). Placed at the top of the
//! source folder, the same playlist file works on Windows and on Android
//! (with the same folder structure), and no song ever needs to be duplicated.
//!
//! Nothing in this crate copies, moves, or deletes song files. Scanning only
//! reads file names.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Audio file extensions the scanner recognises (lowercase, no dot).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "ogg", "oga", "opus", "wav", "wma", "aiff", "aif", "alac", "ape",
    "wv", "m4b",
];

/// Returns true if `name` looks like an audio file we should include.
pub fn is_audio_file(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty()
                && AUDIO_EXTENSIONS
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
        }
        None => false,
    }
}

/// One audio file found while scanning a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFile {
    /// File name only, e.g. `Korn - Coming Undone.mp3`.
    pub name: String,
    /// Path relative to the scanned folder root, with forward slashes,
    /// e.g. `Metal/Korn - Coming Undone.mp3`.
    pub rel_path: String,
}

/// Recursively scan `root` for audio files.
///
/// Directory symlinks are not followed, so symlink loops cannot hang the
/// scan. Unreadable subfolders are skipped. Results are sorted by relative
/// path (case-insensitive).
pub fn scan_audio_files(root: &Path) -> io::Result<Vec<AudioFile>> {
    let mut out = Vec::new();
    scan_dir(root, "", &mut out)?;
    out.sort_by(|a, b| {
        a.rel_path
            .to_lowercase()
            .cmp(&b.rel_path.to_lowercase())
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    Ok(out)
}

fn scan_dir(dir: &Path, prefix: &str, out: &mut Vec<AudioFile>) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            // The root folder itself must be readable; subfolders that are
            // not readable are simply skipped.
            if prefix.is_empty() {
                return Err(err);
            }
            return Ok(());
        }
    };
    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_dir() {
            // Note: a symlinked directory reports is_symlink(), not is_dir(),
            // so directory symlinks are never followed.
            let child_prefix = format!("{prefix}{name}/");
            scan_dir(&entry.path(), &child_prefix, out)?;
        } else if (file_type.is_file() || (file_type.is_symlink() && entry.path().is_file()))
            && is_audio_file(&name)
        {
            out.push(AudioFile {
                rel_path: format!("{prefix}{name}"),
                name,
            });
        }
    }
    Ok(())
}

/// How a playlist song matched against the source folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStatus {
    /// Exactly one real file in the source folder.
    Matched,
    /// The song exists in more than one source subfolder; the user picks.
    Choice,
    /// The song only exists inside the playlist folder itself, so the
    /// playlist would point at the copy. Still selectable, but warned about.
    OnlyCopy,
    /// The song was not found in the source folder at all.
    Missing,
}

impl MatchStatus {
    pub fn label(self) -> &'static str {
        match self {
            MatchStatus::Matched => "Matched",
            MatchStatus::Choice => "Choose genre",
            MatchStatus::OnlyCopy => "Only copy",
            MatchStatus::Missing => "Not found",
        }
    }
}

/// One song from the playlist folder and its possible real files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistRow {
    /// File name from the playlist folder.
    pub name: String,
    /// Candidate paths relative to the source root (forward slashes),
    /// shallowest first. Empty when the song was not found.
    pub matches: Vec<String>,
    /// The currently chosen candidate, if any.
    pub selected: Option<String>,
    pub status: MatchStatus,
}

/// The result of matching a playlist folder against a source folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildResult {
    pub rows: Vec<PlaylistRow>,
    /// How many duplicate file names in the playlist folder were skipped.
    pub duplicates_skipped: usize,
    /// True when the playlist folder sits inside the source folder, in which
    /// case copies inside it were excluded from being treated as real files.
    pub playlist_inside_source: bool,
}

impl BuildResult {
    pub fn matched_count(&self) -> usize {
        self.rows.iter().filter(|r| r.selected.is_some()).count()
    }
    pub fn count_status(&self, status: MatchStatus) -> usize {
        self.rows.iter().filter(|r| r.status == status).count()
    }
}

/// If `playlist_root` is inside `source_root`, returns its path relative to
/// the source root with a trailing slash (e.g. `Night Drive/`), or an empty
/// string when both folders are the same. Returns `None` when the playlist
/// folder is not inside the source folder.
fn inside_source_prefix(source_root: &Path, playlist_root: &Path) -> Option<String> {
    let source = fs::canonicalize(source_root).ok()?;
    let playlist = fs::canonicalize(playlist_root).ok()?;
    let rel = playlist.strip_prefix(&source).ok()?;
    if rel.as_os_str().is_empty() {
        return Some(String::new());
    }
    let mut prefix = String::new();
    for component in rel.components() {
        prefix.push_str(&component.as_os_str().to_string_lossy());
        prefix.push('/');
    }
    Some(prefix)
}

/// Scan both folders and match playlist songs to real source files.
///
/// Matching is by exact file name, case-insensitive. When the playlist
/// folder is inside the source folder, copies inside the playlist folder are
/// excluded from being treated as the real files; a song that exists nowhere
/// else gets [`MatchStatus::OnlyCopy`].
pub fn build_rows(source_root: &Path, playlist_root: &Path) -> io::Result<BuildResult> {
    let source_files = scan_audio_files(source_root)?;
    let playlist_files = scan_audio_files(playlist_root)?;
    let exclude_prefix = inside_source_prefix(source_root, playlist_root);

    let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
    for file in &source_files {
        by_name
            .entry(file.name.to_lowercase())
            .or_default()
            .push(file.rel_path.clone());
    }
    for paths in by_name.values_mut() {
        // Prefer shallow genre folders (Metal/song.mp3) over deeper copies.
        paths.sort_by(|a, b| {
            a.matches('/')
                .count()
                .cmp(&b.matches('/').count())
                .then_with(|| {
                    a.to_lowercase()
                        .cmp(&b.to_lowercase())
                        .then_with(|| a.cmp(b))
                })
        });
        paths.dedup();
    }

    let mut sorted_playlist = playlist_files;
    sorted_playlist.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    let mut seen: HashSet<String> = HashSet::new();
    let mut rows = Vec::new();
    let mut duplicates_skipped = 0;
    for file in sorted_playlist {
        let key = file.name.to_lowercase();
        if !seen.insert(key.clone()) {
            duplicates_skipped += 1;
            continue;
        }
        let all = by_name.get(&key).cloned().unwrap_or_default();
        let outside: Vec<String> = match &exclude_prefix {
            Some(prefix) => all
                .iter()
                .filter(|path| !path.starts_with(prefix.as_str()))
                .cloned()
                .collect(),
            None => all.clone(),
        };
        let (matches, status) = if outside.len() > 1 {
            (outside, MatchStatus::Choice)
        } else if outside.len() == 1 {
            (outside, MatchStatus::Matched)
        } else if !all.is_empty() {
            (all, MatchStatus::OnlyCopy)
        } else {
            (Vec::new(), MatchStatus::Missing)
        };
        let selected = matches.first().cloned();
        rows.push(PlaylistRow {
            name: file.name,
            matches,
            selected,
            status,
        });
    }

    Ok(BuildResult {
        rows,
        duplicates_skipped,
        playlist_inside_source: exclude_prefix.is_some(),
    })
}

/// The title shown for a song: its file name without the extension.
pub fn title_without_extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// Generate the `.m3u8` contents for the selected rows.
///
/// Format: `#EXTM3U` header, then for each song an
/// `#EXTINF:-1,<title>` line followed by the path relative to the source
/// folder root. UTF-8 text with CRLF line endings. Rows without a selected
/// match (missing songs) are left out.
pub fn generate_m3u(rows: &[PlaylistRow]) -> String {
    let mut out = String::from("#EXTM3U\r\n");
    for row in rows {
        if let Some(path) = &row.selected {
            out.push_str("#EXTINF:-1,");
            out.push_str(title_without_extension(&row.name));
            out.push_str("\r\n");
            out.push_str(path);
            out.push_str("\r\n");
        }
    }
    out
}

/// Make a playlist name safe to use as a Windows file name: removes
/// `\ / : * ? " < > |` and control characters, strips a trailing `.m3u8`
/// suffix and trailing dots/spaces. Falls back to `Playlist` when nothing
/// usable remains.
pub fn sanitize_playlist_name(name: &str) -> String {
    let mut cleaned: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control()
        })
        .collect();
    cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    if cleaned.to_lowercase().ends_with(".m3u8") {
        cleaned.truncate(cleaned.len() - ".m3u8".len());
        cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    }
    if cleaned.is_empty() {
        "Playlist".to_string()
    } else {
        cleaned
    }
}

/// The file name for a playlist, e.g. `Night Drive.m3u8`.
pub fn playlist_file_name(name: &str) -> String {
    format!("{}.m3u8", sanitize_playlist_name(name))
}

/// Write the generated playlist to `path` (UTF-8).
pub fn write_playlist(path: &Path, rows: &[PlaylistRow]) -> io::Result<()> {
    fs::write(path, generate_m3u(rows))
}

/// Where the app remembers the last-used folders between runs.
/// Returns `None` when no suitable config directory can be determined.
pub fn config_file_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let app_data = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(app_data)
                .join("MuzeDeduper")
                .join("config.txt"),
        )
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join(".config")
                .join("muze-deduper")
                .join("config.txt"),
        )
    }
}

/// Last-used folders, remembered between runs.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SavedFolders {
    pub source: String,
    pub playlist: String,
}

/// Load remembered folders from a simple `key=value` config file.
/// Missing or unreadable files yield empty values.
pub fn load_saved_folders(path: &Path) -> SavedFolders {
    let mut saved = SavedFolders::default();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("source=") {
                saved.source = value.trim().to_string();
            } else if let Some(value) = line.strip_prefix("playlist=") {
                saved.playlist = value.trim().to_string();
            }
        }
    }
    saved
}

/// Save remembered folders to a simple `key=value` config file,
/// creating its parent directory if needed.
pub fn save_saved_folders(path: &Path, saved: &SavedFolders) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        path,
        format!("source={}\nplaylist={}\n", saved.source, saved.playlist),
    )
}

// ---------------------------------------------------------------------------
// Per-playlist shortcut icons (Windows).
//
// An `.m3u8` file cannot carry its own icon, but a Windows shortcut can.
// So next to `ZEW.m3u8` we create a `ZEW.lnk` shortcut with a custom icon:
// either converted from an image/icon the user picked, or auto-generated
// (a vinyl record whose colors come from the playlist name). The `.ico`
// files live in a `.muze-icons` folder beside the playlist; the playlist
// file itself is untouched, so it still works unchanged on a phone.
// ---------------------------------------------------------------------------

fn name_hash(name: &str) -> u64 {
    // FNV-1a: tiny, stable across runs and versions.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.to_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Wrap a 256x256 RGBA image as a Windows `.ico` file (PNG-compressed entry).
fn rgba_to_ico(image: &image::RgbaImage) -> io::Result<Vec<u8>> {
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| io::Error::other(format!("could not encode icon: {e}")))?;
    let mut ico = Vec::with_capacity(22 + png.len());
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]); // reserved, type=icon, count=1
    ico.push(0); // width 256
    ico.push(0); // height 256
    ico.push(0); // palette colors
    ico.push(0); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // color planes
    ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes()); // offset of PNG data
    ico.extend_from_slice(&png);
    Ok(ico)
}

/// Convert image bytes (PNG/JPEG) into `.ico` bytes: center-crop to a
/// square and resize to 256x256.
pub fn image_bytes_to_ico(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let image = image::load_from_memory(bytes)
        .map_err(|e| io::Error::other(format!("could not read that image: {e}")))?;
    let (width, height) = (image.width(), image.height());
    let side = width.min(height);
    let cropped = image.crop_imm((width - side) / 2, (height - side) / 2, side, side);
    let resized = cropped.resize_exact(256, 256, image::imageops::FilterType::Lanczos3);
    rgba_to_ico(&resized.to_rgba8())
}

/// Auto-generated icon for a playlist name: a vinyl record on a gradient
/// whose colors are picked from the name, so every playlist looks different
/// but the same name always gets the same icon.
pub fn auto_icon_ico(playlist_name: &str) -> io::Result<Vec<u8>> {
    const PALETTES: [([u8; 3], [u8; 3]); 8] = [
        ([128, 0, 32], [230, 90, 90]),    // burgundy -> coral
        ([20, 40, 110], [70, 160, 230]),  // navy -> sky
        ([10, 90, 70], [80, 210, 160]),   // teal -> mint
        ([90, 30, 140], [200, 110, 240]), // purple -> violet
        ([170, 80, 0], [250, 180, 60]),   // burnt orange -> amber
        ([150, 20, 90], [245, 120, 180]), // magenta -> pink
        ([30, 90, 20], [150, 220, 80]),   // forest -> lime
        ([40, 40, 60], [150, 160, 200]),  // slate -> silver blue
    ];
    let hash = name_hash(playlist_name);
    let (top, bottom) = PALETTES[(hash % PALETTES.len() as u64) as usize];
    let size = 256i32;
    let mut image = image::RgbaImage::new(size as u32, size as u32);
    for y in 0..size {
        for x in 0..size {
            // Rounded-square background with a vertical gradient.
            let radius = 48;
            let dx = (radius - x).max(x - (size - 1 - radius)).max(0);
            let dy = (radius - y).max(y - (size - 1 - radius)).max(0);
            if dx * dx + dy * dy > radius * radius {
                continue; // transparent corner
            }
            let t = y as f32 / (size - 1) as f32;
            let mut pixel = [
                (top[0] as f32 + (bottom[0] as f32 - top[0] as f32) * t) as u8,
                (top[1] as f32 + (bottom[1] as f32 - top[1] as f32) * t) as u8,
                (top[2] as f32 + (bottom[2] as f32 - top[2] as f32) * t) as u8,
                255,
            ];
            // Vinyl record.
            let (cx, cy) = (128, 112);
            let dist = (((x - cx) * (x - cx) + (y - cy) * (y - cy)) as f32).sqrt();
            if dist < 82.0 {
                let groove = if (dist as i32 / 6) % 2 == 0 { 26 } else { 38 };
                pixel = [groove, groove, groove + 6, 255];
            }
            if dist < 32.0 {
                pixel = [bottom[0], bottom[1], bottom[2], 255];
            }
            if dist < 9.0 {
                pixel = [245, 245, 245, 255];
            }
            // Equalizer bars along the bottom, heights seeded by the name.
            if (200..238).contains(&y) {
                let bar = ((x - 48) / 24) as u64;
                if (48..208).contains(&x) && (x - 48) % 24 < 14 {
                    let height = 12 + ((hash >> (bar * 6)) % 26) as i32;
                    if y >= 238 - height {
                        pixel = [255, 255, 255, 235];
                    }
                }
            }
            image.put_pixel(x as u32, y as u32, image::Rgba(pixel));
        }
    }
    rgba_to_ico(&image)
}

/// Create `<playlist>.lnk` beside the playlist, with a custom icon.
///
/// `custom_image` may be a PNG/JPEG image (converted to `.ico`) or an
/// existing `.ico` file (copied as-is). With `None`, an icon is
/// auto-generated from the playlist name. Returns the shortcut path.
pub fn create_playlist_shortcut(
    playlist_path: &Path,
    playlist_name: &str,
    custom_image: Option<&Path>,
) -> io::Result<PathBuf> {
    let parent = playlist_path
        .parent()
        .ok_or_else(|| io::Error::other("playlist path has no parent folder".to_string()))?;
    let safe_name = sanitize_playlist_name(playlist_name);
    let icons_dir = parent.join(".muze-icons");
    std::fs::create_dir_all(&icons_dir)?;
    let icon_path = icons_dir.join(format!("{safe_name}.ico"));
    let ico_bytes = match custom_image {
        Some(path)
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ico")) =>
        {
            std::fs::read(path)?
        }
        Some(path) => image_bytes_to_ico(&std::fs::read(path)?)?,
        None => auto_icon_ico(&safe_name)?,
    };
    std::fs::write(&icon_path, ico_bytes)?;

    let shortcut_path = parent.join(format!("{safe_name}.lnk"));
    write_shortcut(&shortcut_path, playlist_path, &icon_path, parent)?;
    Ok(shortcut_path)
}

#[cfg(windows)]
fn write_shortcut(
    shortcut_path: &Path,
    target_path: &Path,
    icon_path: &Path,
    working_dir: &Path,
) -> io::Result<()> {
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    fn wide(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    fn to_io(error: windows::core::Error) -> io::Error {
        io::Error::other(format!("could not create shortcut: {error}"))
    }

    unsafe {
        // May already be initialized by the GUI; that is fine.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(to_io)?;
        link.SetPath(PCWSTR(wide(target_path).as_ptr()))
            .map_err(to_io)?;
        link.SetWorkingDirectory(PCWSTR(wide(working_dir).as_ptr()))
            .map_err(to_io)?;
        link.SetIconLocation(PCWSTR(wide(icon_path).as_ptr()), 0)
            .map_err(to_io)?;
        link.SetDescription(PCWSTR(
            "Playlist made with Muze Deduper\0"
                .encode_utf16()
                .collect::<Vec<u16>>()
                .as_ptr(),
        ))
        .map_err(to_io)?;
        let persist: IPersistFile = link.cast().map_err(to_io)?;
        persist
            .Save(PCWSTR(wide(shortcut_path).as_ptr()), true)
            .map_err(to_io)?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn write_shortcut(
    _shortcut_path: &Path,
    _target_path: &Path,
    _icon_path: &Path,
    _working_dir: &Path,
) -> io::Result<()> {
    Err(io::Error::other(
        "playlist shortcuts with custom icons are a Windows feature".to_string(),
    ))
}

// ---------------------------------------------------------------------------
// Duplicate finder.
//
// Scan one folder recursively for media (audio, video, images), prove
// duplicates by exact content in three passes (size -> sample hash -> full
// BLAKE3 hash), then let the user replace copies with hard links, soft
// links, playlist entries, or send them to the Recycle Bin. The chosen
// original (oldest copy by default) is never touched, a log is written
// before anything changes, and removed copies go to the Recycle Bin.
// ---------------------------------------------------------------------------

/// Video file extensions the duplicate scanner recognises.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "ts", "m4v", "wmv", "flv", "mpg", "mpeg", "3gp",
];

/// Image file extensions the duplicate scanner recognises.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "heic", "avif",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
    Image,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Audio => "audio",
            MediaKind::Video => "video",
            MediaKind::Image => "image",
        }
    }
}

/// Which kind of media `name` is, if any (by extension, case-insensitive).
pub fn media_kind(name: &str) -> Option<MediaKind> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let has = |list: &[&str]| list.iter().any(|known| ext.eq_ignore_ascii_case(known));
    if has(AUDIO_EXTENSIONS) {
        Some(MediaKind::Audio)
    } else if has(VIDEO_EXTENSIONS) {
        Some(MediaKind::Video)
    } else if has(IMAGE_EXTENSIONS) {
        Some(MediaKind::Image)
    } else {
        None
    }
}

pub fn is_media_file(name: &str) -> bool {
    media_kind(name).is_some()
}

/// One media file found while scanning for duplicates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFile {
    pub path: PathBuf,
    /// Path relative to the scan root, forward slashes.
    pub rel_path: String,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    pub kind: MediaKind,
}

/// What to do with the extra copies in a duplicate group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DupAction {
    HardLink,
    SoftLink,
    Playlist,
    Delete,
}

impl DupAction {
    /// Checkbox wording for a selected copy, matching what will happen.
    pub fn checkbox_label(self) -> &'static str {
        match self {
            DupAction::HardLink | DupAction::SoftLink => "replace with link",
            DupAction::Playlist => "add to playlist",
            DupAction::Delete => "delete",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DupAction::HardLink => "Hard link",
            DupAction::SoftLink => "Soft link",
            DupAction::Playlist => "Playlist (.m3u8)",
            DupAction::Delete => "Delete copy only (Recycle Bin)",
        }
    }
    pub const ALL: [DupAction; 4] = [
        DupAction::HardLink,
        DupAction::SoftLink,
        DupAction::Playlist,
        DupAction::Delete,
    ];
}

/// A group of files with identical content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DupGroup {
    pub size: u64,
    pub hash: String,
    /// Copies sorted oldest first.
    pub copies: Vec<MediaFile>,
    /// Index into `copies` of the copy kept as the original.
    pub original: usize,
    /// Per-copy checkbox state (the original is never selected).
    pub selected: Vec<bool>,
    /// Per-copy: already the same hard-linked file as the original.
    pub already_linked: Vec<bool>,
    pub action: DupAction,
}

impl DupGroup {
    pub fn wasted_space(&self) -> u64 {
        let extra = self
            .copies
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.original && !self.already_linked[*i])
            .count() as u64;
        self.size * extra
    }
    pub fn selected_count(&self) -> usize {
        self.selected
            .iter()
            .enumerate()
            .filter(|(i, s)| **s && *i != self.original && !self.already_linked[*i])
            .count()
    }
    /// Recompute already-linked flags and checkbox defaults after the
    /// original changes.
    pub fn refresh_after_original_change(&mut self) {
        let original_path = self.copies[self.original].path.clone();
        for (i, copy) in self.copies.iter().enumerate() {
            self.already_linked[i] = i != self.original && same_file(&original_path, &copy.path);
            self.selected[i] = i != self.original && !self.already_linked[i];
        }
    }
}

/// Result of pointing duplicate groups at a chosen source folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SourceFolderStats {
    /// Groups that had a copy inside the source folder.
    pub matched_groups: usize,
    /// Groups with no copy in the source folder (left unselected).
    pub no_source_groups: usize,
    /// Extra copies inside the source folder beyond the kept original
    /// (left unselected; the source folder is never modified).
    pub extra_source_copies: usize,
}

/// Make the copy inside `source` the original for every group that has
/// one, selecting all copies outside the source folder. Groups without
/// a source copy are unselected entirely, and copies inside the source
/// folder are never selected. `source` should be canonicalized by the
/// caller; copy paths are compared as-is and via canonicalization.
pub fn apply_source_folder(groups: &mut [DupGroup], source: &Path) -> SourceFolderStats {
    let mut stats = SourceFolderStats::default();
    for group in groups.iter_mut() {
        let in_source: Vec<bool> = group
            .copies
            .iter()
            .map(|copy| {
                copy.path.starts_with(source)
                    || copy
                        .path
                        .canonicalize()
                        .map(|c| c.starts_with(source))
                        .unwrap_or(false)
            })
            .collect();
        let source_count = in_source.iter().filter(|b| **b).count();
        if source_count == 0 {
            stats.no_source_groups += 1;
            for selected in &mut group.selected {
                *selected = false;
            }
            continue;
        }
        stats.matched_groups += 1;
        stats.extra_source_copies += source_count - 1;
        // Copies are sorted oldest first, so the first source copy is
        // the oldest one in the source folder.
        group.original = in_source.iter().position(|b| *b).unwrap();
        group.refresh_after_original_change();
        for (i, selected) in group.selected.iter_mut().enumerate() {
            *selected = !in_source[i] && !group.already_linked[i];
        }
    }
    stats
}

/// Human-readable byte size, e.g. `23.2 GB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Format a modification time as `YYYY-MM-DD` (UTC), or `unknown date`.
pub fn format_modified(modified: Option<std::time::SystemTime>) -> String {
    let Some(time) = modified else {
        return "unknown date".to_string();
    };
    let secs = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    let days = secs.div_euclid(86_400);
    // Civil-from-days algorithm (Howard Hinnant), no chrono needed.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn timestamp_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    format!(
        "{} {:02}:{:02}:{:02} UTC",
        format_modified(Some(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs((days * 86_400) as u64)
        )),
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60
    )
}

/// Recursively scan `root` for media files. Directory symlinks are not
/// followed, symlinked files are skipped (they are already links), and the
/// `.muze-icons` folder is ignored.
pub fn scan_media_files(root: &Path, progress: &dyn Fn(String)) -> io::Result<Vec<MediaFile>> {
    let mut out = Vec::new();
    scan_media_dir(root, "", &mut out, progress)?;
    Ok(out)
}

fn scan_media_dir(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<MediaFile>,
    progress: &dyn Fn(String),
) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            if prefix.is_empty() {
                return Err(err);
            }
            return Ok(());
        }
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_dir() {
            if name == ".muze-icons" {
                continue;
            }
            scan_media_dir(&entry.path(), &format!("{prefix}{name}/"), out, progress)?;
        } else if file_type.is_file() {
            // Symlinks report is_symlink(), not is_file(), so linked files
            // are skipped here on purpose.
            if let Some(kind) = media_kind(&name) {
                if let Ok(meta) = entry.metadata() {
                    out.push(MediaFile {
                        path: entry.path(),
                        rel_path: format!("{prefix}{name}"),
                        size: meta.len(),
                        modified: meta.modified().ok(),
                        kind,
                    });
                    if out.len() % 200 == 0 {
                        progress(format!("Scanning… {} media files found", out.len()));
                    }
                }
            }
        }
    }
    Ok(())
}

fn sample_hash(path: &Path, size: u64) -> io::Result<blake3::Hash> {
    use io::{Read, Seek, SeekFrom};
    const CHUNK: u64 = 64 * 1024;
    let mut file = fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut offsets = vec![0u64];
    if size > CHUNK {
        offsets.push((size / 2).saturating_sub(CHUNK / 2));
        offsets.push(size - CHUNK);
    }
    offsets.sort_unstable();
    offsets.dedup();
    let mut buf = vec![0u8; CHUNK as usize];
    for offset in offsets {
        file.seek(SeekFrom::Start(offset))?;
        let want = CHUNK.min(size - offset) as usize;
        file.read_exact(&mut buf[..want])?;
        hasher.update(&offset.to_le_bytes());
        hasher.update(&buf[..want]);
    }
    Ok(hasher.finalize())
}

fn full_hash(path: &Path) -> io::Result<blake3::Hash> {
    use io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher.finalize())
}

/// Index of the oldest copy (earliest modified time; unknown dates last,
/// ties broken by path). This is the default original.
pub fn oldest_index(copies: &[MediaFile]) -> usize {
    copies
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let key = |f: &MediaFile| f.modified;
            match (key(a), key(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.rel_path.cmp(&b.rel_path))
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// True when both paths are on the same drive/root, so a hard link is
/// possible. On Unix everything shares `/`, so hard links are suggested
/// and any cross-filesystem failure is reported per file at apply time.
pub fn same_root(a: &Path, b: &Path) -> bool {
    fn root_key(path: &Path) -> String {
        match path.components().next() {
            Some(std::path::Component::Prefix(prefix)) => {
                prefix.as_os_str().to_string_lossy().to_lowercase()
            }
            Some(std::path::Component::RootDir) => "/".to_string(),
            _ => String::new(),
        }
    }
    root_key(a) == root_key(b)
}

/// Suggested action for replacing `copy` given the chosen `original`.
pub fn suggested_action(original: &Path, copy: &Path) -> DupAction {
    if same_root(original, copy) {
        DupAction::HardLink
    } else {
        DupAction::SoftLink
    }
}

/// Find exact-content duplicate groups under `root`, in three passes:
/// same size, then same sample hash, then same full BLAKE3 hash.
/// Groups are sorted by wasted space, largest first.
pub fn find_duplicates(root: &Path, progress: &dyn Fn(String)) -> io::Result<Vec<DupGroup>> {
    progress("Scanning for media files…".to_string());
    let files = scan_media_files(root, progress)?;
    progress(format!(
        "Found {} media files. Grouping by size…",
        files.len()
    ));

    let mut by_size: HashMap<u64, Vec<MediaFile>> = HashMap::new();
    for file in files.into_iter().filter(|f| f.size > 0) {
        by_size.entry(file.size).or_default().push(file);
    }
    let size_candidates: Vec<(u64, Vec<MediaFile>)> = by_size
        .into_iter()
        .filter(|(_, group)| group.len() > 1)
        .collect();
    let candidate_count: usize = size_candidates.iter().map(|(_, g)| g.len()).sum();
    progress(format!(
        "{candidate_count} files share a size with another file. Sample-hashing…"
    ));

    let mut by_sample: HashMap<(u64, blake3::Hash), Vec<MediaFile>> = HashMap::new();
    let mut done = 0usize;
    for (size, group) in size_candidates {
        for file in group {
            done += 1;
            if done % 50 == 0 {
                progress(format!("Sample-hashing… {done}/{candidate_count}"));
            }
            if let Ok(hash) = sample_hash(&file.path, size) {
                by_sample.entry((size, hash)).or_default().push(file);
            }
        }
    }
    let sample_candidates: Vec<(u64, Vec<MediaFile>)> = by_sample
        .into_iter()
        .filter(|(_, group)| group.len() > 1)
        .map(|((size, _), group)| (size, group))
        .collect();
    let full_count: usize = sample_candidates.iter().map(|(_, g)| g.len()).sum();
    progress(format!(
        "{full_count} files still match. Full-hashing to be certain…"
    ));

    let mut by_full: HashMap<(u64, blake3::Hash), Vec<MediaFile>> = HashMap::new();
    let mut done = 0usize;
    for (size, group) in sample_candidates {
        for file in group {
            done += 1;
            progress(format!(
                "Full-hashing… {done}/{full_count}: {}",
                file.rel_path
            ));
            if let Ok(hash) = full_hash(&file.path) {
                by_full.entry((size, hash)).or_default().push(file);
            }
        }
    }

    let mut groups: Vec<DupGroup> = Vec::new();
    for ((size, hash), mut copies) in by_full.into_iter().filter(|(_, g)| g.len() > 1) {
        copies.sort_by(|a, b| {
            match (a.modified, b.modified) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        let original = oldest_index(&copies);
        let action = copies
            .iter()
            .enumerate()
            .find(|(i, _)| *i != original)
            .map(|(_, copy)| suggested_action(&copies[original].path, &copy.path))
            .unwrap_or(DupAction::HardLink);
        let mut group = DupGroup {
            size,
            hash: hash.to_hex().to_string(),
            selected: vec![false; copies.len()],
            already_linked: vec![false; copies.len()],
            copies,
            original,
            action,
        };
        group.refresh_after_original_change();
        groups.push(group);
    }
    groups.sort_by(|a, b| {
        b.wasted_space()
            .cmp(&a.wasted_space())
            .then_with(|| a.copies[0].rel_path.cmp(&b.copies[0].rel_path))
    });
    Ok(groups)
}

/// True when two paths are the very same file (hard links to one inode /
/// Windows file index). False when it cannot be determined.
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(a), fs::metadata(b)) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    #[cfg(windows)]
    {
        fn identity(path: &Path) -> Option<(u32, u32, u32)> {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            };
            let file = fs::File::open(path).ok()?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            unsafe {
                GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info).ok()?;
            }
            Some((
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ))
        }
        match (identity(a), identity(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (a, b);
        false
    }
}

/// Path of `target` relative to directory `from_dir`, forward slashes,
/// using `../` steps as needed. Falls back to the target as-is when the
/// two share no root (different Windows drives).
pub fn relative_entry(from_dir: &Path, target: &Path) -> String {
    let from: Vec<String> = from_dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let to: Vec<String> = target
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let mut common = 0;
    while common < from.len() && common < to.len() && from[common].eq_ignore_ascii_case(&to[common])
    {
        common += 1;
    }
    if common == 0 {
        return target.to_string_lossy().replace('\\', "/");
    }
    let mut parts: Vec<String> = vec!["..".to_string(); from.len() - common];
    parts.extend(to[common..].iter().cloned());
    parts.join("/")
}

/// Add `original` to the `.m3u8` playlist in `folder` (named after the
/// folder), creating it with an `#EXTM3U` header if needed and never
/// duplicating an existing entry. Returns the playlist path.
pub fn append_playlist_entry(folder: &Path, original: &Path) -> io::Result<PathBuf> {
    let folder_name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Playlist".to_string());
    let playlist_path = folder.join(playlist_file_name(&folder_name));
    let entry = relative_entry(folder, original);
    let existing = fs::read_to_string(&playlist_path).unwrap_or_default();
    if existing
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case(&entry))
    {
        return Ok(playlist_path);
    }
    let title = original
        .file_name()
        .map(|n| title_without_extension(&n.to_string_lossy()).to_string())
        .unwrap_or_else(|| "Track".to_string());
    let mut text = if existing.trim().is_empty() {
        "#EXTM3U\r\n".to_string()
    } else if existing.ends_with('\n') {
        existing
    } else {
        format!("{existing}\r\n")
    };
    text.push_str(&format!("#EXTINF:-1,{title}\r\n{entry}\r\n"));
    fs::write(&playlist_path, text)?;
    Ok(playlist_path)
}

/// Send a file to the Recycle Bin / Trash.
pub fn recycle_path(path: &Path) -> io::Result<()> {
    trash::delete(path).map_err(|e| io::Error::other(format!("Recycle Bin failed: {e}")))
}

/// One planned duplicate replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyItem {
    pub original: PathBuf,
    pub copy: PathBuf,
    pub action: DupAction,
    pub size: u64,
    pub kind: MediaKind,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    pub done: usize,
    pub failed: Vec<String>,
    pub space_saved: u64,
    pub log_path: PathBuf,
    pub applied_copies: Vec<PathBuf>,
}

fn create_soft_link(original: &Path, link_path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(original, link_path)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(original, link_path).map_err(|e| {
            io::Error::other(format!(
                "{e} (soft links on Windows may need Developer Mode or running as administrator)"
            ))
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (original, link_path);
        Err(io::Error::other("soft links are not supported here"))
    }
}

/// Apply planned duplicate replacements under `scan_root`.
///
/// A log (`muze-deduper-log.txt` in the scan root) is written before
/// anything changes. Link actions rename the copy to a temporary backup,
/// create the link, then recycle the backup; if link creation fails the
/// backup is renamed back. Playlist/delete actions recycle the copy.
/// The original is never touched. `recycle` is injectable for tests.
pub fn apply_duplicates(
    scan_root: &Path,
    items: &[ApplyItem],
    recycle: &dyn Fn(&Path) -> io::Result<()>,
) -> io::Result<ApplyReport> {
    let log_path = scan_root.join("muze-deduper-log.txt");
    {
        use io::Write;
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)?;
        writeln!(log, "\n=== Muze Deduper apply, {} ===", timestamp_now())?;
        for item in items {
            writeln!(
                log,
                "PLAN {} | copy: {} | original: {} | {}",
                item.action.label(),
                item.copy.display(),
                item.original.display(),
                human_size(item.size)
            )?;
        }
    }

    let mut report = ApplyReport {
        log_path: log_path.clone(),
        ..Default::default()
    };
    let log_line = |line: &str| {
        use io::Write;
        if let Ok(mut log) = fs::OpenOptions::new().append(true).open(&log_path) {
            let _ = writeln!(log, "{line}");
        }
    };

    for item in items {
        if item.copy == item.original || same_file(&item.copy, &item.original) {
            report.failed.push(format!(
                "{}: skipped, it is already the same file as the original",
                item.copy.display()
            ));
            continue;
        }
        let result: io::Result<bool> = (|| {
            match item.action {
                DupAction::HardLink | DupAction::SoftLink => {
                    let parent = item
                        .copy
                        .parent()
                        .ok_or_else(|| io::Error::other("copy has no parent folder".to_string()))?;
                    let file_name = item
                        .copy
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "copy".to_string());
                    let mut backup = parent.join(format!(
                        "{file_name}.muze-deduper-backup-{}",
                        std::process::id()
                    ));
                    let mut counter = 0;
                    while backup.exists() {
                        counter += 1;
                        backup = parent.join(format!(
                            "{file_name}.muze-deduper-backup-{}-{counter}",
                            std::process::id()
                        ));
                    }
                    fs::rename(&item.copy, &backup)?;
                    let link_result = match item.action {
                        DupAction::HardLink => fs::hard_link(&item.original, &item.copy),
                        _ => create_soft_link(&item.original, &item.copy),
                    };
                    if let Err(err) = link_result {
                        let _ = fs::rename(&backup, &item.copy);
                        return Err(err);
                    }
                    // Link is in place; recycle the backup copy. If that
                    // fails the link still works but no space is saved yet.
                    match recycle(&backup) {
                        Ok(()) => Ok(true),
                        Err(err) => {
                            report.failed.push(format!(
                                "{}: link created, but the old copy could not be recycled ({err}); backup left at {}",
                                item.copy.display(),
                                backup.display()
                            ));
                            Ok(false)
                        }
                    }
                }
                DupAction::Playlist => {
                    if item.kind == MediaKind::Image {
                        return Err(io::Error::other(
                            "playlists do not work for images; use a hard link instead".to_string(),
                        ));
                    }
                    let folder = item
                        .copy
                        .parent()
                        .ok_or_else(|| io::Error::other("copy has no parent folder".to_string()))?;
                    append_playlist_entry(folder, &item.original)?;
                    recycle(&item.copy)?;
                    Ok(true)
                }
                DupAction::Delete => {
                    recycle(&item.copy)?;
                    Ok(true)
                }
            }
        })();
        match result {
            Ok(saved_space) => {
                report.done += 1;
                if saved_space {
                    report.space_saved += item.size;
                }
                report.applied_copies.push(item.copy.clone());
                log_line(&format!(
                    "DONE {} | {}",
                    item.action.label(),
                    item.copy.display()
                ));
            }
            Err(err) => {
                report
                    .failed
                    .push(format!("{}: {err}", item.copy.display()));
                log_line(&format!("FAILED {} | {err}", item.copy.display()));
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// A temporary directory that cleans itself up on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test_name: &str) -> Self {
            let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "muze-deduper-test-{}-{test_name}-{unique}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        /// Create an empty file at `rel` (forward slashes) inside the temp dir.
        fn write(&self, rel: &str, contents: &[u8]) -> PathBuf {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dirs");
            }
            fs::write(&path, contents).expect("write test file");
            path
        }

        fn touch(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dirs");
            }
            fs::write(&path, b"not really audio").expect("write test file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn basic_match_across_genre_folders() {
        let source = TempDir::new("basic-source");
        let playlist = TempDir::new("basic-playlist");
        source.touch("Metal/Korn - Coming Undone.mp3");
        source.touch("Rock/ACDC - Thunderstruck.flac");
        source.touch("Metal/cover.jpg"); // not audio, must be ignored
        playlist.touch("Korn - Coming Undone.mp3");
        playlist.touch("ACDC - Thunderstruck.flac");

        let result = build_rows(source.path(), playlist.path()).unwrap();
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.duplicates_skipped, 0);
        assert!(!result.playlist_inside_source);
        // Alphabetical by song name.
        assert_eq!(result.rows[0].name, "ACDC - Thunderstruck.flac");
        assert_eq!(
            result.rows[0].selected.as_deref(),
            Some("Rock/ACDC - Thunderstruck.flac")
        );
        assert_eq!(result.rows[0].status, MatchStatus::Matched);
        assert_eq!(
            result.rows[1].selected.as_deref(),
            Some("Metal/Korn - Coming Undone.mp3")
        );
        assert_eq!(result.matched_count(), 2);
    }

    #[test]
    fn match_is_case_insensitive() {
        let source = TempDir::new("case-source");
        let playlist = TempDir::new("case-playlist");
        source.touch("Metal/Korn - Coming Undone.mp3");
        playlist.touch("KORN - COMING UNDONE.MP3");

        let result = build_rows(source.path(), playlist.path()).unwrap();
        assert_eq!(result.rows.len(), 1);
        assert_eq!(
            result.rows[0].selected.as_deref(),
            Some("Metal/Korn - Coming Undone.mp3")
        );
        assert_eq!(result.rows[0].status, MatchStatus::Matched);
    }

    #[test]
    fn ambiguous_match_defaults_to_shallowest() {
        let source = TempDir::new("ambiguous-source");
        let playlist = TempDir::new("ambiguous-playlist");
        source.touch("Rock/Deep Cuts/Song.mp3");
        source.touch("Rap/Song.mp3");
        source.touch("Metal/Song.mp3");
        playlist.touch("Song.mp3");

        let result = build_rows(source.path(), playlist.path()).unwrap();
        assert_eq!(result.rows.len(), 1);
        let row = &result.rows[0];
        assert_eq!(row.status, MatchStatus::Choice);
        assert_eq!(
            row.matches,
            vec![
                "Metal/Song.mp3".to_string(),
                "Rap/Song.mp3".to_string(),
                "Rock/Deep Cuts/Song.mp3".to_string(),
            ]
        );
        assert_eq!(row.selected.as_deref(), Some("Metal/Song.mp3"));
    }

    #[test]
    fn missing_song_is_flagged_and_left_out() {
        let source = TempDir::new("missing-source");
        let playlist = TempDir::new("missing-playlist");
        source.touch("Metal/Present.mp3");
        playlist.touch("Present.mp3");
        playlist.touch("Absent.mp3");

        let result = build_rows(source.path(), playlist.path()).unwrap();
        assert_eq!(result.rows.len(), 2);
        let missing = result.rows.iter().find(|r| r.name == "Absent.mp3").unwrap();
        assert_eq!(missing.status, MatchStatus::Missing);
        assert!(missing.selected.is_none());
        assert_eq!(result.count_status(MatchStatus::Missing), 1);

        let m3u = generate_m3u(&result.rows);
        assert!(m3u.contains("Metal/Present.mp3"));
        assert!(!m3u.contains("Absent"));
    }

    #[test]
    fn playlist_folder_inside_source_excludes_copies() {
        let source = TempDir::new("inside-source");
        source.touch("Metal/Korn - Coming Undone.mp3");
        // The playlist folder lives inside the source folder and holds copies.
        source.touch("Night Drive/Korn - Coming Undone.mp3");
        // This song exists only as a copy inside the playlist folder.
        source.touch("Night Drive/Only Here.mp3");
        let playlist_root = source.path().join("Night Drive");

        let result = build_rows(source.path(), &playlist_root).unwrap();
        assert!(result.playlist_inside_source);
        assert_eq!(result.rows.len(), 2);

        let korn = result
            .rows
            .iter()
            .find(|r| r.name == "Korn - Coming Undone.mp3")
            .unwrap();
        // The real genre file wins; the copy is not even offered.
        assert_eq!(korn.status, MatchStatus::Matched);
        assert_eq!(
            korn.matches,
            vec!["Metal/Korn - Coming Undone.mp3".to_string()]
        );

        let only = result
            .rows
            .iter()
            .find(|r| r.name == "Only Here.mp3")
            .unwrap();
        assert_eq!(only.status, MatchStatus::OnlyCopy);
        assert_eq!(only.selected.as_deref(), Some("Night Drive/Only Here.mp3"));
    }

    #[test]
    fn duplicate_names_in_playlist_folder_are_skipped() {
        let source = TempDir::new("dup-source");
        let playlist = TempDir::new("dup-playlist");
        source.touch("Metal/Song.mp3");
        playlist.touch("Song.mp3");
        playlist.touch("subfolder/song.MP3");

        let result = build_rows(source.path(), playlist.path()).unwrap();
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.duplicates_skipped, 1);
    }

    #[test]
    fn m3u_generation_format() {
        let rows = vec![
            PlaylistRow {
                name: "Korn - Coming Undone.mp3".to_string(),
                matches: vec!["Metal/Korn - Coming Undone.mp3".to_string()],
                selected: Some("Metal/Korn - Coming Undone.mp3".to_string()),
                status: MatchStatus::Matched,
            },
            PlaylistRow {
                name: "Absent.mp3".to_string(),
                matches: vec![],
                selected: None,
                status: MatchStatus::Missing,
            },
        ];
        assert_eq!(
            generate_m3u(&rows),
            "#EXTM3U\r\n#EXTINF:-1,Korn - Coming Undone\r\nMetal/Korn - Coming Undone.mp3\r\n"
        );
    }

    #[test]
    fn sanitize_playlist_names() {
        assert_eq!(sanitize_playlist_name("Night Drive"), "Night Drive");
        assert_eq!(sanitize_playlist_name("Night: Drive?"), "Night Drive");
        assert_eq!(sanitize_playlist_name("  Night Drive.m3u8 "), "Night Drive");
        assert_eq!(sanitize_playlist_name("Night Drive.M3U8"), "Night Drive");
        assert_eq!(sanitize_playlist_name("a/b\\c*d"), "abcd");
        assert_eq!(sanitize_playlist_name("..."), "Playlist");
        assert_eq!(sanitize_playlist_name(""), "Playlist");
        assert_eq!(playlist_file_name("Night Drive"), "Night Drive.m3u8");
        assert_eq!(playlist_file_name("Night Drive.m3u8"), "Night Drive.m3u8");
    }

    #[test]
    fn scan_ignores_non_audio_files() {
        let dir = TempDir::new("scan");
        dir.touch("Metal/Song.mp3");
        dir.touch("Metal/cover.jpg");
        dir.touch("Metal/notes.txt");
        dir.touch("Metal/old-playlist.m3u8");
        dir.touch("Rock/Other.FLAC");

        let files = scan_audio_files(dir.path()).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(paths, vec!["Metal/Song.mp3", "Rock/Other.FLAC"]);
    }

    #[cfg(unix)]
    #[test]
    fn scan_does_not_follow_directory_symlinks() {
        let dir = TempDir::new("symlink");
        dir.touch("Metal/Song.mp3");
        // A symlink loop back to the root must not hang or duplicate results.
        std::os::unix::fs::symlink(dir.path(), dir.path().join("Metal/loop")).unwrap();

        let files = scan_audio_files(dir.path()).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].rel_path, "Metal/Song.mp3");
    }

    #[test]
    fn auto_icon_is_a_valid_ico_and_stable_per_name() {
        let ico = auto_icon_ico("ZEW").unwrap();
        assert_eq!(&ico[0..4], &[0, 0, 1, 0]);
        assert_eq!(ico[4], 1);
        assert_eq!(&ico[10..12], &1u16.to_le_bytes());
        // Same name, same icon; different name, different icon.
        assert_eq!(ico, auto_icon_ico("ZEW").unwrap());
        assert_ne!(ico, auto_icon_ico("Night Drive").unwrap());
    }

    #[test]
    fn user_image_converts_to_ico() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 30, 60, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let ico = image_bytes_to_ico(&png).unwrap();
        assert_eq!(&ico[0..4], &[0, 0, 1, 0]);
        assert!(image_bytes_to_ico(b"not an image").is_err());
    }

    #[test]
    fn media_extensions_detected() {
        assert_eq!(media_kind("song.MP3"), Some(MediaKind::Audio));
        assert_eq!(media_kind("movie.mkv"), Some(MediaKind::Video));
        assert_eq!(media_kind("clip.MP4"), Some(MediaKind::Video));
        assert_eq!(media_kind("photo.JPG"), Some(MediaKind::Image));
        assert_eq!(media_kind("pic.heic"), Some(MediaKind::Image));
        assert_eq!(media_kind("notes.txt"), None);
        assert_eq!(media_kind("playlist.m3u8"), None);
        assert_eq!(media_kind(".mp3"), None);
        assert!(is_media_file("a.flac"));
        assert!(!is_media_file("a.lnk"));
    }

    #[test]
    fn duplicate_grouping_by_exact_content() {
        let dir = TempDir::new("dedupe-group");
        let song = vec![7u8; 5000];
        dir.write("Metal/Song.mp3", &song);
        dir.write("Night Drive/Different Name.mp3", &song);
        // Same name and size, different content: not a duplicate.
        dir.write("Rock/Song.mp3", &vec![9u8; 5000]);
        // Unique file.
        dir.write("Metal/Unique.flac", b"unique contents here");
        // Zero-byte media files are ignored.
        dir.write("Metal/Empty.mp3", b"");
        dir.write("Rock/Empty.mp3", b"");
        // Images and video count too.
        dir.write("Pics/a.jpg", b"fake jpeg bytes");
        dir.write("Pics/b.jpg", b"fake jpeg bytes");
        dir.write("Video/movie.mkv", b"fake mkv bytes!");
        dir.write("Video/copy.mkv", b"fake mkv bytes!");
        // .muze-icons is skipped even with media inside.
        dir.write(".muze-icons/icon.png", b"fake jpeg bytes");

        let groups = find_duplicates(dir.path(), &|_| {}).unwrap();
        assert_eq!(groups.len(), 3);
        let song_group = groups.iter().find(|g| g.size == 5000).unwrap();
        assert_eq!(song_group.copies.len(), 2);
        assert!(song_group
            .copies
            .iter()
            .all(|c| !c.rel_path.contains("Rock")));
        // Largest wasted space first.
        assert_eq!(groups[0].size, 5000);
    }

    #[test]
    fn oldest_copy_is_default_original() {
        let base = std::time::UNIX_EPOCH;
        let make = |rel: &str, secs: Option<u64>| MediaFile {
            path: PathBuf::from(rel),
            rel_path: rel.to_string(),
            size: 10,
            modified: secs.map(|s| base + std::time::Duration::from_secs(s)),
            kind: MediaKind::Audio,
        };
        let copies = vec![
            make("newer.mp3", Some(2000)),
            make("oldest.mp3", Some(1000)),
            make("unknown.mp3", None),
        ];
        assert_eq!(oldest_index(&copies), 1);
    }

    #[test]
    fn hard_link_apply_replaces_copy_and_logs() {
        let dir = TempDir::new("dedupe-hardlink");
        let contents = vec![42u8; 3000];
        let original = dir.write("Metal/Song.mp3", &contents);
        let copy = dir.write("Night Drive/Song.mp3", &contents);
        let recycled = std::cell::RefCell::new(Vec::new());
        let items = vec![ApplyItem {
            original: original.clone(),
            copy: copy.clone(),
            action: DupAction::HardLink,
            size: 3000,
            kind: MediaKind::Audio,
        }];
        let report = apply_duplicates(dir.path(), &items, &|path| {
            recycled.borrow_mut().push(path.to_path_buf());
            fs::remove_file(path)
        })
        .unwrap();
        assert_eq!(report.done, 1);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.space_saved, 3000);
        assert_eq!(fs::read(&copy).unwrap(), contents);
        assert!(same_file(&original, &copy));
        assert_eq!(recycled.borrow().len(), 1);
        let log = fs::read_to_string(dir.path().join("muze-deduper-log.txt")).unwrap();
        assert!(log.contains("PLAN Hard link"));
        assert!(log.contains("DONE Hard link"));
    }

    #[test]
    fn playlist_action_adds_entry_once() {
        let dir = TempDir::new("dedupe-playlist");
        let original = dir.write("Metal/Song.mp3", b"song bytes");
        let folder = dir.path().join("Night Drive");
        fs::create_dir_all(&folder).unwrap();
        let playlist = append_playlist_entry(&folder, &original).unwrap();
        assert_eq!(
            playlist.file_name().unwrap().to_string_lossy(),
            "Night Drive.m3u8"
        );
        // Second call must not duplicate the entry.
        append_playlist_entry(&folder, &original).unwrap();
        let text = fs::read_to_string(&playlist).unwrap();
        assert!(text.starts_with("#EXTM3U"));
        assert_eq!(text.matches("../Metal/Song.mp3").count(), 1);
        assert!(text.contains("#EXTINF:-1,Song"));
    }

    #[test]
    fn relative_entry_and_human_size() {
        assert_eq!(
            relative_entry(
                Path::new("/music/Night Drive"),
                Path::new("/music/Metal/Song.mp3")
            ),
            "../Metal/Song.mp3"
        );
        assert_eq!(
            relative_entry(Path::new("/music"), Path::new("/music/Metal/Song.mp3")),
            "Metal/Song.mp3"
        );
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(23_200_000_000), "23.2 GB");
    }

    #[test]
    fn saved_folders_round_trip() {
        let dir = TempDir::new("config");
        let path = dir.path().join("nested/config.txt");
        let saved = SavedFolders {
            source: r"D:\Muze".to_string(),
            playlist: r"D:\Muze\Night Drive".to_string(),
        };
        save_saved_folders(&path, &saved).unwrap();
        assert_eq!(load_saved_folders(&path), saved);
        // Missing file yields empty values instead of an error.
        assert_eq!(
            load_saved_folders(&dir.path().join("nope.txt")),
            SavedFolders::default()
        );
    }

    #[test]
    fn source_folder_picks_original_and_selects_outside_copies() {
        let tmp = TempDir::new("source-folder");
        let dir = tmp.path().to_path_buf();
        let source = dir.join("Solo");
        let other = dir.join("ZEW");
        let third = dir.join("Metal");
        for d in [&source, &other, &third] {
            fs::create_dir_all(d).unwrap();
        }
        let content = vec![7u8; 5000];
        // Group 1: source + outside. Group 2: no source copy.
        // Group 3: two source copies + outside.
        for path in [
            source.join("a.flac"),
            other.join("a.flac"),
            other.join("b.flac"),
            third.join("b.flac"),
            source.join("c.flac"),
            source.join("c-copy.flac"),
            other.join("c.flac"),
        ] {
            fs::write(&path, &content).unwrap();
        }
        // Different sizes per group so they do not merge.
        fs::write(other.join("b.flac"), vec![8u8; 6000]).unwrap();
        fs::write(third.join("b.flac"), vec![8u8; 6000]).unwrap();
        fs::write(source.join("c.flac"), vec![9u8; 7000]).unwrap();
        fs::write(source.join("c-copy.flac"), vec![9u8; 7000]).unwrap();
        fs::write(other.join("c.flac"), vec![9u8; 7000]).unwrap();

        let mut groups = find_duplicates(&dir, &|_| {}).unwrap();
        assert_eq!(groups.len(), 3);
        let stats = apply_source_folder(&mut groups, &source.canonicalize().unwrap());
        assert_eq!(stats.matched_groups, 2);
        assert_eq!(stats.no_source_groups, 1);
        assert_eq!(stats.extra_source_copies, 1);
        for group in &groups {
            for (i, copy) in group.copies.iter().enumerate() {
                if copy.path.starts_with(&source) {
                    assert!(!group.selected[i], "source copy selected: {:?}", copy.path);
                }
            }
            let has_source = group.copies.iter().any(|c| c.path.starts_with(&source));
            if has_source {
                assert!(group.copies[group.original].path.starts_with(&source));
            } else {
                assert!(group.selected.iter().all(|s| !s));
            }
        }
    }
}

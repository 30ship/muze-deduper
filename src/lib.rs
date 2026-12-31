//! Core logic for Muze Playlist Maker.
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
                .join("MuzePlaylistMaker")
                .join("config.txt"),
        )
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join(".config")
                .join("muze-playlist-maker")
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
        .write_to(
            &mut std::io::Cursor::new(&mut png),
            image::ImageFormat::Png,
        )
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
        ([128, 0, 32], [230, 90, 90]),     // burgundy -> coral
        ([20, 40, 110], [70, 160, 230]),   // navy -> sky
        ([10, 90, 70], [80, 210, 160]),    // teal -> mint
        ([90, 30, 140], [200, 110, 240]),  // purple -> violet
        ([170, 80, 0], [250, 180, 60]),    // burnt orange -> amber
        ([150, 20, 90], [245, 120, 180]),  // magenta -> pink
        ([30, 90, 20], [150, 220, 80]),    // forest -> lime
        ([40, 40, 60], [150, 160, 200]),   // slate -> silver blue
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
    let parent = playlist_path.parent().ok_or_else(|| {
        io::Error::other("playlist path has no parent folder".to_string())
    })?;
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
            "Playlist made with Muze Playlist Maker\0"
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
                "muze-playlist-maker-test-{}-{test_name}-{unique}",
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
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                image::ImageFormat::Png,
            )
            .unwrap();
        let ico = image_bytes_to_ico(&png).unwrap();
        assert_eq!(&ico[0..4], &[0, 0, 1, 0]);
        assert!(image_bytes_to_ico(b"not an image").is_err());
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
}

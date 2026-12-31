//! Muze Deduper — desktop GUI.
//!
//! Two modes:
//! - **Find duplicates**: scan one folder for media (audio, video, images),
//!   prove exact-content duplicates by hashing, and replace copies with
//!   hard links, soft links, playlist entries, or the Recycle Bin — with a
//!   log written first and the oldest copy kept as the original by default.
//! - **Playlist Maker**: pick a source folder (the real music library, e.g.
//!   `D:\Muze`) and a playlist folder (a folder of copied songs), and create
//!   a tiny `.m3u8` playlist pointing at the real files, with an optional
//!   custom-icon shortcut beside it.
//!
//! All logic lives in the library crate (`src/lib.rs`) so it can be
//! unit-tested without a window. Fresh start every launch: empty fields,
//! no remembered state, no automatic scan.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use eframe::egui;
use muze_deduper::{
    apply_duplicates, apply_source_folder, build_rows, create_playlist_shortcut, find_duplicates, format_modified,
    generate_m3u, human_size, playlist_file_name, recycle_path, write_playlist, ApplyItem,
    DupAction, DupGroup, MatchStatus, MediaKind, PlaylistRow,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    FindDuplicates,
    PlaylistMaker,
}

enum ScanMsg {
    Progress(String),
    Done(Result<Vec<DupGroup>, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMode {
    NameAsc,
    NameDesc,
    Manual,
}

enum RowAction {
    MoveUp(usize),
    MoveDown(usize),
    Remove(usize),
    Select(usize, String),
}

struct App {
    mode: Mode,
    // Duplicate finder state.
    dedupe_root: String,
    dedupe_scanned_root: PathBuf,
    dedupe_groups: Vec<DupGroup>,
    dedupe_scanning: bool,
    dedupe_progress: String,
    dedupe_receiver: Option<mpsc::Receiver<ScanMsg>>,
    dedupe_status: Option<(String, bool)>,
    dedupe_confirm_apply: bool,
    dedupe_bulk_action: DupAction,
    dedupe_source: String,
    // Playlist maker state.
    source_path: String,
    playlist_path: String,
    playlist_name: String,
    /// True once the user types their own playlist name, so rescanning does
    /// not overwrite it with the playlist folder name.
    name_edited: bool,
    rows: Vec<PlaylistRow>,
    duplicates_skipped: usize,
    playlist_inside_source: bool,
    scanned: bool,
    sort_mode: SortMode,
    /// (message, is_error)
    status: Option<(String, bool)>,
    /// Two-step overwrite confirmation for "Create in source folder".
    confirm_overwrite: bool,
    /// Also create a shortcut with a custom icon beside the playlist.
    create_shortcut: bool,
    /// Optional user-picked icon image (.png/.jpg/.ico); empty = auto icon.
    icon_image_path: String,
}

impl App {
    fn new() -> Self {
        // Fresh start every launch: empty folders, no remembered state,
        // no automatic scan. The user picks both folders each time.
        Self {
            mode: Mode::FindDuplicates,
            dedupe_root: String::new(),
            dedupe_scanned_root: PathBuf::new(),
            dedupe_groups: Vec::new(),
            dedupe_scanning: false,
            dedupe_progress: String::new(),
            dedupe_receiver: None,
            dedupe_status: None,
            dedupe_confirm_apply: false,
            dedupe_bulk_action: DupAction::HardLink,
            dedupe_source: String::new(),
            source_path: String::new(),
            playlist_path: String::new(),
            playlist_name: String::new(),
            name_edited: false,
            rows: Vec::new(),
            duplicates_skipped: 0,
            playlist_inside_source: false,
            scanned: false,
            sort_mode: SortMode::NameAsc,
            status: None,
            confirm_overwrite: false,
            create_shortcut: true,
            icon_image_path: String::new(),
        }
    }

    fn set_status(&mut self, message: String, is_error: bool) {
        self.status = Some((message, is_error));
    }

    fn matched_count(&self) -> usize {
        self.rows.iter().filter(|r| r.selected.is_some()).count()
    }

    fn apply_sort(&mut self) {
        match self.sort_mode {
            SortMode::NameAsc => self
                .rows
                .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            SortMode::NameDesc => self
                .rows
                .sort_by(|a, b| b.name.to_lowercase().cmp(&a.name.to_lowercase())),
            SortMode::Manual => {}
        }
    }

    fn rescan(&mut self) {
        self.confirm_overwrite = false;
        let source = PathBuf::from(self.source_path.trim());
        let playlist = PathBuf::from(self.playlist_path.trim());
        if !source.is_dir() {
            self.set_status(
                format!(
                    "Source folder not found: {}\nChoose the folder that contains your genre folders, for example D:\\Muze.",
                    source.display()
                ),
                true,
            );
            return;
        }
        if !playlist.is_dir() {
            self.set_status(
                format!(
                    "Playlist folder not found: {}\nChoose the folder of copied songs you want to turn into a playlist.",
                    playlist.display()
                ),
                true,
            );
            return;
        }
        match build_rows(&source, &playlist) {
            Ok(result) => {
                self.rows = result.rows;
                self.duplicates_skipped = result.duplicates_skipped;
                self.playlist_inside_source = result.playlist_inside_source;
                self.scanned = true;
                if !self.name_edited {
                    if let Some(folder_name) = playlist.file_name() {
                        self.playlist_name = folder_name.to_string_lossy().into_owned();
                    }
                }
                self.apply_sort();
                if self.rows.is_empty() {
                    self.set_status(
                        "No audio files were found in the playlist folder.".to_string(),
                        true,
                    );
                } else {
                    self.set_status(
                        format!(
                            "Found {} song(s) in the playlist folder, {} matched to real files in the source folder.",
                            self.rows.len(),
                            self.matched_count()
                        ),
                        false,
                    );
                }
            }
            Err(err) => {
                self.set_status(format!("Could not scan the folders: {err}"), true);
            }
        }
    }

    fn browse_folder(&mut self, is_source: bool) {
        let current = if is_source {
            self.source_path.trim().to_string()
        } else {
            self.playlist_path.trim().to_string()
        };
        let mut dialog = rfd::FileDialog::new().set_title(if is_source {
            "Choose source folder (your real music library)"
        } else {
            "Choose playlist folder (folder of copied songs)"
        });
        if Path::new(&current).is_dir() {
            dialog = dialog.set_directory(&current);
        }
        if let Some(folder) = dialog.pick_folder() {
            let folder = folder.to_string_lossy().into_owned();
            if is_source {
                self.source_path = folder;
            } else {
                self.playlist_path = folder;
                self.name_edited = false;
            }
            if !self.source_path.trim().is_empty() && !self.playlist_path.trim().is_empty() {
                self.rescan();
            }
        }
    }

    fn success_message(&self, file_name: &str, where_saved: &Path) -> String {
        let missing = self
            .rows
            .iter()
            .filter(|r| r.status == MatchStatus::Missing)
            .count();
        let mut message = format!(
            "Created {file_name} in {} with {} song(s).",
            where_saved.display(),
            self.matched_count()
        );
        if missing > 0 {
            message.push_str(&format!(
                " {missing} song(s) were not found in the source folder and were left out."
            ));
        }
        message.push_str(
            "\nDouble-click the playlist to test that it plays, then copy the same file to the Muze folder on your phone. Only delete the old duplicate playlist folder after testing.",
        );
        message
    }

    /// Create the icon shortcut beside a just-saved playlist, returning a
    /// sentence to append to the status message. A shortcut failure never
    /// undoes the playlist itself.
    fn shortcut_note(&self, playlist_path: &Path) -> String {
        if !self.create_shortcut {
            return String::new();
        }
        let custom = self.icon_image_path.trim();
        let custom = if custom.is_empty() {
            None
        } else {
            Some(Path::new(custom))
        };
        match create_playlist_shortcut(playlist_path, &self.playlist_name, custom) {
            Ok(shortcut) => format!(
                "\nAlso created {} with its own icon — click that shortcut to play. Icons live in the .muze-icons folder; keep it.",
                shortcut
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            Err(err) => format!(
                "\nThe playlist was created, but its icon shortcut was not: {err}"
            ),
        }
    }

    fn browse_icon_image(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Choose an icon image for this playlist")
            .add_filter("Image or icon", &["png", "jpg", "jpeg", "ico"]);
        let current = self.icon_image_path.trim().to_string();
        if let Some(parent) = Path::new(&current).parent() {
            if parent.is_dir() {
                dialog = dialog.set_directory(parent);
            }
        }
        if let Some(file) = dialog.pick_file() {
            self.icon_image_path = file.to_string_lossy().into_owned();
            self.create_shortcut = true;
        }
    }

    fn create_in_source(&mut self) {
        let source = PathBuf::from(self.source_path.trim());
        if !source.is_dir() {
            self.set_status(
                "Choose a valid source folder first, for example D:\\Muze.".to_string(),
                true,
            );
            return;
        }
        let file_name = playlist_file_name(&self.playlist_name);
        let target = source.join(&file_name);
        if target.exists() && !self.confirm_overwrite {
            self.confirm_overwrite = true;
            self.set_status(
                format!(
                    "{file_name} already exists in {}.\nClick \"Replace existing .m3u8 in source folder\" to overwrite it, or change the playlist name.",
                    source.display()
                ),
                true,
            );
            return;
        }
        match write_playlist(&target, &self.rows) {
            Ok(()) => {
                self.confirm_overwrite = false;
                let mut message = self.success_message(&file_name, &source);
                message.push_str(&self.shortcut_note(&target));
                self.set_status(message, false);
            }
            Err(err) => {
                self.set_status(
                    format!(
                        "Could not create {}: {err}\nTry \"Save as...\" and save it somewhere else.",
                        target.display()
                    ),
                    true,
                );
            }
        }
    }

    fn save_as(&mut self) {
        let file_name = playlist_file_name(&self.playlist_name);
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save playlist")
            .set_file_name(&file_name)
            .add_filter("M3U8 playlist", &["m3u8"]);
        let source = PathBuf::from(self.source_path.trim());
        if source.is_dir() {
            dialog = dialog.set_directory(&source);
        }
        if let Some(mut path) = dialog.save_file() {
            path.set_extension("m3u8");
            match write_playlist(&path, &self.rows) {
                Ok(()) => {
                    let saved_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file_name.clone());
                    let parent = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                    let in_source_top = match (
                        std::fs::canonicalize(&parent),
                        std::fs::canonicalize(&source),
                    ) {
                        (Ok(a), Ok(b)) => a == b,
                        _ => false,
                    };
                    if in_source_top {
                        let mut message = self.success_message(&saved_name, &source);
                        message.push_str(&self.shortcut_note(&path));
                        self.set_status(message, false);
                    } else {
                        let mut message = format!(
                            "Saved {saved_name} to {}.\nIts entries are relative to the source folder, so move the file into the top of {} before playing it.",
                            parent.display(),
                            source.display()
                        );
                        message.push_str(&self.shortcut_note(&path));
                        self.set_status(message, false);
                    }
                }
                Err(err) => {
                    self.set_status(format!("Could not save {}: {err}", path.display()), true);
                }
            }
        }
    }

    fn folder_row(&mut self, ui: &mut egui::Ui, is_source: bool) {
        let (label, hint) = if is_source {
            ("Source folder:", r"D:\Muze")
        } else {
            ("Playlist folder:", r"D:\Muze\Night Drive")
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(label).strong());
            let path = if is_source {
                &mut self.source_path
            } else {
                &mut self.playlist_path
            };
            let response = ui.add(
                egui::TextEdit::singleline(path)
                    .desired_width((ui.available_width() - 220.0).max(260.0))
                    .hint_text(hint),
            );
            if response.changed() {
                self.confirm_overwrite = false;
                if !is_source {
                    self.name_edited = false;
                }
            }
            if ui.button("Browse…").clicked() {
                self.browse_folder(is_source);
            }
        });
    }

    fn dedupe_set_status(&mut self, message: String, is_error: bool) {
        self.dedupe_status = Some((message, is_error));
    }

    fn start_dedupe_scan(&mut self, ctx: &egui::Context) {
        let root = PathBuf::from(self.dedupe_root.trim());
        if !root.is_dir() {
            self.dedupe_set_status(
                format!(
                    "Folder not found: {}\nChoose the folder to scan, for example D:\\Muze.",
                    root.display()
                ),
                true,
            );
            return;
        }
        self.dedupe_scanned_root = root.clone();
        self.dedupe_groups.clear();
        self.dedupe_confirm_apply = false;
        self.dedupe_status = None;
        self.dedupe_scanning = true;
        self.dedupe_progress = "Starting scan…".to_string();
        let (sender, receiver) = mpsc::channel::<ScanMsg>();
        self.dedupe_receiver = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress_sender = sender.clone();
            let progress_ctx = ctx.clone();
            let result = find_duplicates(&root, &move |message| {
                let _ = progress_sender.send(ScanMsg::Progress(message));
                progress_ctx.request_repaint();
            })
            .map_err(|err| err.to_string());
            let _ = sender.send(ScanMsg::Done(result));
            ctx.request_repaint();
        });
    }

    fn poll_dedupe_scan(&mut self) {
        let Some(receiver) = &self.dedupe_receiver else {
            return;
        };
        loop {
            match receiver.try_recv() {
                Ok(ScanMsg::Progress(message)) => {
                    self.dedupe_progress = message;
                }
                Ok(ScanMsg::Done(result)) => {
                    self.dedupe_scanning = false;
                    self.dedupe_receiver = None;
                    match result {
                        Ok(groups) => {
                            let wasted: u64 = groups.iter().map(|g| g.wasted_space()).sum();
                            if groups.is_empty() {
                                self.dedupe_set_status(
                                    "No exact duplicates found. Every media file in that folder is unique."
                                        .to_string(),
                                    false,
                                );
                            } else {
                                self.dedupe_set_status(
                                    format!(
                                        "Found {} duplicate group(s), {} wasted on copies. Nothing has been changed yet — review, then apply.",
                                        groups.len(),
                                        human_size(wasted)
                                    ),
                                    false,
                                );
                            }
                            self.dedupe_groups = groups;
                        }
                        Err(err) => {
                            self.dedupe_set_status(
                                format!("Could not scan that folder: {err}"),
                                true,
                            );
                        }
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.dedupe_scanning = false;
                    self.dedupe_receiver = None;
                    break;
                }
            }
        }
    }

    fn dedupe_selected_totals(&self) -> (usize, u64) {
        let mut count = 0;
        let mut space = 0u64;
        for group in &self.dedupe_groups {
            count += group.selected_count();
            space += group.size * group.selected_count() as u64;
        }
        (count, space)
    }

    fn apply_dedupe(&mut self) {
        let mut items: Vec<ApplyItem> = Vec::new();
        for group in &self.dedupe_groups {
            let original = group.copies[group.original].path.clone();
            for (i, copy) in group.copies.iter().enumerate() {
                if i != group.original && group.selected[i] && !group.already_linked[i] {
                    items.push(ApplyItem {
                        original: original.clone(),
                        copy: copy.path.clone(),
                        action: group.action,
                        size: group.size,
                        kind: copy.kind,
                    });
                }
            }
        }
        if items.is_empty() {
            self.dedupe_confirm_apply = false;
            return;
        }
        match apply_duplicates(&self.dedupe_scanned_root, &items, &recycle_path) {
            Ok(report) => {
                self.dedupe_confirm_apply = false;
                // Remove applied copies from the groups, keeping originals.
                let applied: std::collections::HashSet<PathBuf> =
                    report.applied_copies.iter().cloned().collect();
                let mut kept_groups = Vec::new();
                for mut group in std::mem::take(&mut self.dedupe_groups) {
                    let original_path = group.copies[group.original].path.clone();
                    let mut copies = Vec::new();
                    for copy in group.copies.into_iter() {
                        if !applied.contains(&copy.path) {
                            copies.push(copy);
                        }
                    }
                    if copies.len() < 2 {
                        continue;
                    }
                    group.original = copies
                        .iter()
                        .position(|c| c.path == original_path)
                        .unwrap_or(0);
                    group.selected = vec![false; copies.len()];
                    group.already_linked = vec![false; copies.len()];
                    group.copies = copies;
                    group.refresh_after_original_change();
                    kept_groups.push(group);
                }
                self.dedupe_groups = kept_groups;
                let mut message = format!(
                    "Done: {} cop{} handled, {} saved. Log: {}",
                    report.done,
                    if report.done == 1 { "y" } else { "ies" },
                    human_size(report.space_saved),
                    report.log_path.display()
                );
                message.push_str(
                    "\nRemoved copies are in the Recycle Bin until you empty it, so this can still be undone.",
                );
                if !report.failed.is_empty() {
                    message.push_str(&format!(
                        "\n{} failed:\n{}",
                        report.failed.len(),
                        report.failed.join("\n")
                    ));
                }
                self.dedupe_set_status(message, !report.failed.is_empty());
            }
            Err(err) => {
                self.dedupe_confirm_apply = false;
                self.dedupe_set_status(
                    format!("Could not start applying (nothing was changed): {err}"),
                    true,
                );
            }
        }
    }

    fn dedupe_content(&mut self, ui: &mut egui::Ui) {
        ui.label(
            "Scan a folder for exact duplicate media — audio, video, and images. Duplicates are proven by content hashing, the oldest copy is kept as the original, and nothing changes until you review and apply.",
        );
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new("Folder to scan").strong());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Folder:").strong());
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.dedupe_root)
                        .desired_width((ui.available_width() - 280.0).max(260.0))
                        .hint_text(r"D:\Muze"),
                );
                if response.changed() {
                    self.dedupe_confirm_apply = false;
                }
                if ui.button("Browse…").clicked() {
                    let mut dialog =
                        rfd::FileDialog::new().set_title("Choose folder to scan for duplicates");
                    if Path::new(self.dedupe_root.trim()).is_dir() {
                        dialog = dialog.set_directory(self.dedupe_root.trim());
                    }
                    if let Some(folder) = dialog.pick_folder() {
                        self.dedupe_root = folder.to_string_lossy().into_owned();
                        self.dedupe_confirm_apply = false;
                    }
                }
                if ui
                    .add_enabled(
                        !self.dedupe_scanning,
                        egui::Button::new("Scan for duplicates"),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_dedupe_scan(&ctx);
                }
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Source folder (optional):").strong());
                ui.add(
                    egui::TextEdit::singleline(&mut self.dedupe_source)
                        .desired_width((ui.available_width() - 340.0).max(240.0))
                        .hint_text(r"Keep originals here, e.g. D:\Muze\Solo"),
                );
                if ui.button("Browse…").clicked() {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title("Choose source folder (originals are kept here)");
                    if Path::new(self.dedupe_source.trim()).is_dir() {
                        dialog = dialog.set_directory(self.dedupe_source.trim());
                    } else if Path::new(self.dedupe_root.trim()).is_dir() {
                        dialog = dialog.set_directory(self.dedupe_root.trim());
                    }
                    if let Some(folder) = dialog.pick_folder() {
                        self.dedupe_source = folder.to_string_lossy().into_owned();
                    }
                }
            });
            ui.label("Optional: after scanning, use the button below the results to keep the copy inside the source folder as the original and select every copy outside it. Nothing inside the source folder is ever changed.");
            if self.dedupe_scanning {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&self.dedupe_progress);
                });
            }
        });
        ui.add_space(8.0);

        if !self.dedupe_groups.is_empty() {
            let (selected_count, selected_space) = self.dedupe_selected_totals();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} duplicate group(s) · {} cop{} selected · {} to save",
                        self.dedupe_groups.len(),
                        selected_count,
                        if selected_count == 1 { "y" } else { "ies" },
                        human_size(selected_space)
                    ))
                    .color(egui::Color32::from_rgb(90, 200, 120))
                    .strong(),
                );
                if ui.button("Select all").clicked() {
                    for group in &mut self.dedupe_groups {
                        for i in 0..group.copies.len() {
                            group.selected[i] = i != group.original && !group.already_linked[i];
                        }
                    }
                    self.dedupe_confirm_apply = false;
                }
                if ui.button("Select none").clicked() {
                    for group in &mut self.dedupe_groups {
                        for selected in &mut group.selected {
                            *selected = false;
                        }
                    }
                    self.dedupe_confirm_apply = false;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Action for all groups:").strong());
                egui::ComboBox::from_id_salt("dup_action_all")
                    .selected_text(self.dedupe_bulk_action.label())
                    .show_ui(ui, |ui| {
                        for action in DupAction::ALL {
                            ui.selectable_value(
                                &mut self.dedupe_bulk_action,
                                action,
                                action.label(),
                            );
                        }
                    });
                if ui.button("Set for all groups").clicked() {
                    for group in &mut self.dedupe_groups {
                        group.action = self.dedupe_bulk_action;
                    }
                    self.dedupe_confirm_apply = false;
                }
                ui.label("You can still change any single group afterwards.");
                if ui
                    .add_enabled(
                        !self.dedupe_source.trim().is_empty(),
                        egui::Button::new("Use source folder as original"),
                    )
                    .on_hover_text("Keep the copy inside the source folder, select copies outside it")
                    .clicked()
                {
                    let source = Path::new(self.dedupe_source.trim());
                    match source.canonicalize() {
                        Ok(canonical) if canonical.is_dir() => {
                            let stats =
                                apply_source_folder(&mut self.dedupe_groups, &canonical);
                            self.dedupe_confirm_apply = false;
                            self.dedupe_set_status(
                                format!(
                                    "Source folder applied: {} group(s) keep their source copy, {} group(s) have no copy in the source folder and were left unselected, {} extra cop{} inside the source folder left untouched.",
                                    stats.matched_groups,
                                    stats.no_source_groups,
                                    stats.extra_source_copies,
                                    if stats.extra_source_copies == 1 { "y" } else { "ies" }
                                ),
                                false,
                            );
                        }
                        _ => {
                            self.dedupe_set_status(
                                format!(
                                    "Source folder not found: {}\nChoose a folder inside the scanned folder, for example D:\\Muze\\Solo.",
                                    source.display()
                                ),
                                true,
                            );
                        }
                    }
                }
            });
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .id_salt("dedupe_groups")
                .max_height((ui.available_height() - 140.0).max(220.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (group_index, group) in self.dedupe_groups.iter_mut().enumerate() {
                        ui.group(|ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} copies · {} each · {} wasted",
                                        group.copies.len(),
                                        human_size(group.size),
                                        human_size(group.wasted_space())
                                    ))
                                    .strong(),
                                );
                                ui.label("Action:");
                                egui::ComboBox::from_id_salt(("dup_action", group_index))
                                    .selected_text(group.action.label())
                                    .show_ui(ui, |ui| {
                                        for action in DupAction::ALL {
                                            ui.selectable_value(
                                                &mut group.action,
                                                action,
                                                action.label(),
                                            );
                                        }
                                    });
                                if group.action == DupAction::SoftLink {
                                    ui.label(
                                        egui::RichText::new(
                                            "Soft links on Windows may need Developer Mode or admin rights, and break if the original moves.",
                                        )
                                        .color(egui::Color32::from_rgb(240, 190, 80)),
                                    );
                                }
                                if group.action == DupAction::Playlist
                                    && group.copies[0].kind == MediaKind::Image
                                {
                                    ui.label(
                                        egui::RichText::new(
                                            "Playlists do not work for images — those copies will be reported as failed; use Hard link instead.",
                                        )
                                        .color(egui::Color32::from_rgb(240, 110, 120)),
                                    );
                                }
                            });
                            let previous_original = group.original;
                            for i in 0..group.copies.len() {
                                let rel_path = group.copies[i].rel_path.clone();
                                let kind_label = group.copies[i].kind.label();
                                let modified = group.copies[i].modified;
                                let is_original = i == group.original;
                                let already_linked = group.already_linked[i];
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut group.original, i, "Original");
                                    if is_original {
                                        ui.label(
                                            egui::RichText::new("keep")
                                                .color(egui::Color32::from_rgb(90, 200, 120))
                                                .strong(),
                                        );
                                    } else if already_linked {
                                        let mut unchecked = false;
                                        ui.add_enabled(
                                            false,
                                            egui::Checkbox::new(
                                                &mut unchecked,
                                                "already linked",
                                            ),
                                        );
                                    } else {
                                        ui.checkbox(&mut group.selected[i], group.action.checkbox_label());
                                    }
                                    ui.label(&rel_path);
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "· {} · modified {}",
                                            kind_label,
                                            format_modified(modified)
                                        ))
                                        .color(egui::Color32::from_rgb(160, 160, 160)),
                                    );
                                });
                            }
                            if group.original != previous_original {
                                group.refresh_after_original_change();
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
            ui.add_space(6.0);

            let (selected_count, selected_space) = self.dedupe_selected_totals();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        selected_count > 0 && !self.dedupe_scanning,
                        egui::Button::new(format!(
                            "Apply to {} selected cop{} (save {})",
                            selected_count,
                            if selected_count == 1 { "y" } else { "ies" },
                            human_size(selected_space)
                        )),
                    )
                    .clicked()
                {
                    self.dedupe_confirm_apply = true;
                }
                if selected_count == 0 {
                    ui.label("Tick at least one copy to apply.");
                }
            });
            if self.dedupe_confirm_apply {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!(
                        "This will replace {} selected cop{} using each group's action. Originals are never touched, a log is written first, and removed copies go to the Recycle Bin.",
                        selected_count,
                        if selected_count == 1 { "y" } else { "ies" }
                    ))
                    .color(egui::Color32::from_rgb(240, 190, 80)),
                );
                ui.horizontal(|ui| {
                    let confirm = egui::Button::new(
                        egui::RichText::new("Yes, apply now")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(egui::Color32::from_rgb(170, 40, 50));
                    if ui.add(confirm).clicked() {
                        self.apply_dedupe();
                    }
                    if ui.button("Cancel").clicked() {
                        self.dedupe_confirm_apply = false;
                    }
                });
            }
        }

        if let Some((message, is_error)) = &self.dedupe_status {
            ui.add_space(8.0);
            let color = if *is_error {
                egui::Color32::from_rgb(240, 110, 120)
            } else {
                egui::Color32::from_rgb(90, 200, 120)
            };
            ui.label(egui::RichText::new(message).color(color));
        }
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        self.poll_dedupe_scan();
        ui.horizontal(|ui| {
            ui.heading("♫ Muze Deduper");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                        .color(egui::Color32::from_rgb(160, 160, 160)),
                );
            });
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.mode, Mode::FindDuplicates, "Find duplicates");
            ui.selectable_value(&mut self.mode, Mode::PlaylistMaker, "Playlist Maker");
        });
        ui.add_space(8.0);
        match self.mode {
            Mode::FindDuplicates => self.dedupe_content(ui),
            Mode::PlaylistMaker => self.playlist_content(ui),
        }
    }

    fn playlist_content(&mut self, ui: &mut egui::Ui) {
        ui.label(
            "Turn a folder of copied songs into a tiny .m3u8 playlist that points to the real files in your music library. Nothing is copied, moved, or deleted.",
        );
        ui.add_space(8.0);

        ui.group(|ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new("1. Source folder (real files)").strong());
            ui.label("Your main library — the folder that contains Metal, Rock, Rap…");
            self.folder_row(ui, true);
            ui.add_space(6.0);
            ui.label(egui::RichText::new("2. Playlist folder (copies)").strong());
            ui.label("The folder whose songs you want in the playlist.");
            self.folder_row(ui, false);
            ui.add_space(6.0);
            if ui.button("Scan and match").clicked() {
                self.rescan();
            }
        });
        ui.add_space(8.0);

        if self.scanned {
            let count =
                |status: MatchStatus| self.rows.iter().filter(|r| r.status == status).count();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} of {} songs matched",
                        self.matched_count(),
                        self.rows.len()
                    ))
                    .color(egui::Color32::from_rgb(90, 200, 120))
                    .strong(),
                );
                let choice = count(MatchStatus::Choice);
                if choice > 0 {
                    ui.label(
                        egui::RichText::new(format!("· {choice} need a genre choice"))
                            .color(egui::Color32::from_rgb(240, 190, 80)),
                    );
                }
                let only_copy = count(MatchStatus::OnlyCopy);
                if only_copy > 0 {
                    ui.label(
                        egui::RichText::new(format!(
                            "· {only_copy} only exist in the playlist folder"
                        ))
                        .color(egui::Color32::from_rgb(240, 190, 80)),
                    );
                }
                let missing = count(MatchStatus::Missing);
                if missing > 0 {
                    ui.label(
                        egui::RichText::new(format!("· {missing} not found in source"))
                            .color(egui::Color32::from_rgb(240, 110, 120)),
                    );
                }
                if self.duplicates_skipped > 0 {
                    ui.label(format!(
                        "· {} duplicate(s) skipped",
                        self.duplicates_skipped
                    ));
                }
                if self.playlist_inside_source {
                    ui.label(
                        "· Playlist folder is inside the source folder, so its copies were ignored",
                    );
                }
            });
            ui.add_space(4.0);
        }

        if !self.rows.is_empty() {
            let mut action: Option<RowAction> = None;
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() * 0.45).max(180.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("song_table")
                        .striped(true)
                        .num_columns(5)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("#").strong());
                            ui.label(egui::RichText::new("Song").strong());
                            ui.label(egui::RichText::new("Real file in source").strong());
                            ui.label(egui::RichText::new("Status").strong());
                            ui.label("");
                            ui.end_row();

                            for (index, row) in self.rows.iter().enumerate() {
                                ui.label((index + 1).to_string());
                                ui.label(&row.name);
                                if row.matches.len() > 1 {
                                    let selected_text = row.selected.clone().unwrap_or_default();
                                    egui::ComboBox::from_id_salt(("match_choice", index))
                                        .selected_text(selected_text)
                                        .width(340.0)
                                        .show_ui(ui, |ui| {
                                            for candidate in &row.matches {
                                                let is_selected = row.selected.as_deref()
                                                    == Some(candidate.as_str());
                                                if ui
                                                    .selectable_label(is_selected, candidate)
                                                    .clicked()
                                                {
                                                    action = Some(RowAction::Select(
                                                        index,
                                                        candidate.clone(),
                                                    ));
                                                }
                                            }
                                        });
                                } else {
                                    ui.label(row.selected.as_deref().unwrap_or("—"));
                                }
                                let color = match row.status {
                                    MatchStatus::Matched => egui::Color32::from_rgb(90, 200, 120),
                                    MatchStatus::Choice | MatchStatus::OnlyCopy => {
                                        egui::Color32::from_rgb(240, 190, 80)
                                    }
                                    MatchStatus::Missing => egui::Color32::from_rgb(240, 110, 120),
                                };
                                ui.label(
                                    egui::RichText::new(row.status.label())
                                        .color(color)
                                        .strong(),
                                );
                                ui.horizontal(|ui| {
                                    if ui.small_button("↑").on_hover_text("Move up").clicked() {
                                        action = Some(RowAction::MoveUp(index));
                                    }
                                    if ui.small_button("↓").on_hover_text("Move down").clicked() {
                                        action = Some(RowAction::MoveDown(index));
                                    }
                                    if ui
                                        .small_button("×")
                                        .on_hover_text("Remove from playlist")
                                        .clicked()
                                    {
                                        action = Some(RowAction::Remove(index));
                                    }
                                });
                                ui.end_row();
                            }
                        });
                });

            if let Some(action) = action {
                self.confirm_overwrite = false;
                match action {
                    RowAction::MoveUp(index) => {
                        if index > 0 {
                            self.rows.swap(index - 1, index);
                            self.sort_mode = SortMode::Manual;
                        }
                    }
                    RowAction::MoveDown(index) => {
                        if index + 1 < self.rows.len() {
                            self.rows.swap(index, index + 1);
                            self.sort_mode = SortMode::Manual;
                        }
                    }
                    RowAction::Remove(index) => {
                        self.rows.remove(index);
                    }
                    RowAction::Select(index, candidate) => {
                        self.rows[index].selected = Some(candidate);
                    }
                }
            }
            ui.add_space(8.0);
        }

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Playlist name:").strong());
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.playlist_name)
                    .desired_width(260.0)
                    .hint_text("Night Drive"),
            );
            if response.changed() {
                self.name_edited = true;
                self.confirm_overwrite = false;
            }
            ui.label(egui::RichText::new("Order:").strong());
            let previous_sort = self.sort_mode;
            egui::ComboBox::from_id_salt("sort_mode")
                .selected_text(match self.sort_mode {
                    SortMode::NameAsc => "Name A–Z",
                    SortMode::NameDesc => "Name Z–A",
                    SortMode::Manual => "Manual",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.sort_mode, SortMode::NameAsc, "Name A–Z");
                    ui.selectable_value(&mut self.sort_mode, SortMode::NameDesc, "Name Z–A");
                    ui.selectable_value(&mut self.sort_mode, SortMode::Manual, "Manual");
                });
            if self.sort_mode != previous_sort {
                self.apply_sort();
            }
        });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.create_shortcut,
                "Shortcut with custom icon beside the playlist",
            );
            ui.label("Icon image (optional):");
            ui.add(
                egui::TextEdit::singleline(&mut self.icon_image_path)
                    .desired_width((ui.available_width() - 620.0).clamp(220.0, 700.0))
                    .hint_text("Leave empty for an auto-generated icon"),
            );
            if ui.button("Browse…").clicked() {
                self.browse_icon_image();
            }
            if !self.icon_image_path.trim().is_empty() && ui.button("Clear").clicked() {
                self.icon_image_path.clear();
            }
        });
        ui.label(
            "Pick your own PNG, JPG, or .ico for this playlist's icon, or leave it empty and one is generated from the playlist name. The shortcut is for this PC; the .m3u8 itself is unchanged for your phone.",
        );
        ui.add_space(6.0);

        let can_create = self.matched_count() > 0;
        ui.horizontal(|ui| {
            let create_label = if self.confirm_overwrite {
                "Replace existing .m3u8 in source folder"
            } else {
                "Create .m3u8 in source folder"
            };
            if ui
                .add_enabled(can_create, egui::Button::new(create_label))
                .clicked()
            {
                self.create_in_source();
            }
            if ui
                .add_enabled(can_create, egui::Button::new("Save as…"))
                .clicked()
            {
                self.save_as();
            }
            if !can_create {
                ui.label("Choose both folders and scan to enable saving.");
            }
        });

        if let Some((message, is_error)) = &self.status {
            ui.add_space(8.0);
            let color = if *is_error {
                egui::Color32::from_rgb(240, 110, 120)
            } else {
                egui::Color32::from_rgb(90, 200, 120)
            };
            ui.label(egui::RichText::new(message).color(color));
        }

        if self.confirm_overwrite {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let replace = egui::Button::new(
                    egui::RichText::new("Replace existing .m3u8")
                        .color(egui::Color32::WHITE)
                        .strong(),
                )
                .fill(egui::Color32::from_rgb(170, 40, 50));
                if ui.add(replace).clicked() {
                    self.create_in_source();
                }
                if ui.button("Keep existing file").clicked() {
                    self.confirm_overwrite = false;
                    self.set_status(
                        "Kept the existing playlist file. Change the playlist name to create a different one."
                            .to_string(),
                        false,
                    );
                }
            });
        }

        ui.add_space(10.0);
        ui.label(egui::RichText::new("Playlist preview").strong());
        ui.label(
            "This is the exact file that will be created. Put it at the top of your source folder (for example D:\\Muze), and copy that same file to the Muze folder on your phone.",
        );
        let preview = if self.matched_count() > 0 {
            generate_m3u(&self.rows)
        } else {
            "Your playlist will appear here…".to_owned()
        };
        egui::Frame::new()
            .fill(egui::Color32::BLACK)
            .inner_margin(egui::Margin::same(8))
            .corner_radius(4.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("playlist_preview")
                    .max_height((ui.available_height() - 24.0).max(120.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(preview)
                                    .monospace()
                                    .color(egui::Color32::from_rgb(230, 230, 230)),
                            )
                            .selectable(true),
                        );
                    });
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            self.content(ui);
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        centered: true,
        viewport: egui::ViewportBuilder::default()
            .with_title(concat!("Muze Deduper v", env!("CARGO_PKG_VERSION")))
            .with_inner_size([980.0, 840.0])
            .with_min_inner_size([760.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Muze Deduper",
        options,
        Box::new(|_creation_context| Ok(Box::new(App::new()))),
    )
}

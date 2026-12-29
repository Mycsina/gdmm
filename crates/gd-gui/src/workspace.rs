//! Guided character intake and the player-facing improvement journey.

use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

pub(super) const ACCENT: egui::Color32 = egui::Color32::from_rgb(230, 177, 93);

pub(super) struct DetectedCharacter {
    path: PathBuf,
    name: String,
    source: String,
    active_cloud: bool,
    modified: Option<SystemTime>,
    modified_date: String,
    other_paths: Vec<PathBuf>,
    folder: String,
    level: Option<u32>,
    masteries: Option<Vec<u8>>,
}

#[derive(Default)]
pub(super) enum WorkspaceIntake {
    #[default]
    Idle,
    InspectAfterLoad(PathBuf),
    SwitchAfterSearch(PathBuf),
}

pub(super) const SURFACE: egui::Color32 = egui::Color32::from_rgb(23, 30, 40);
pub(super) const SELECTED: egui::Color32 = egui::Color32::from_rgb(61, 47, 31);
pub(super) const BORDER: egui::Color32 = egui::Color32::from_rgb(45, 57, 72);
pub(super) const TEXT: egui::Color32 = egui::Color32::from_rgb(225, 232, 241);
pub(super) const MUTED: egui::Color32 = egui::Color32::from_rgb(151, 165, 184);

pub(super) const LOSS: egui::Color32 = palette::NEGATIVE;

pub(super) fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .rounding(10.0)
        .inner_margin(12.0)
}

pub(super) fn primary_button(label: &str) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(label.to_string())
            .strong()
            .color(egui::Color32::from_rgb(20, 24, 30)),
    )
    .fill(ACCENT)
    .stroke(egui::Stroke::NONE)
    .min_size(egui::vec2(0.0, 32.0))
}

pub(super) fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.window_margin = egui::Margin::same(18.0);
    for (text, size) in [
        (egui::TextStyle::Heading, 21.0),
        (egui::TextStyle::Body, 14.0),
        (egui::TextStyle::Button, 14.0),
        (egui::TextStyle::Small, 12.0),
    ] {
        style
            .text_styles
            .insert(text, egui::FontId::proportional(size));
    }
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = egui::Color32::from_rgb(14, 19, 27);
    style.visuals.window_fill = SURFACE;
    style.visuals.faint_bg_color = SURFACE;
    style.visuals.extreme_bg_color = egui::Color32::from_rgb(11, 16, 23);
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    style.visuals.selection.bg_fill = egui::Color32::from_rgb(100, 72, 33);
    style.visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        widget.rounding = egui::Rounding::same(3.0);
        widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
        widget.bg_stroke = egui::Stroke::new(1.0, BORDER);
    }
    style.visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(34, 44, 58);
    style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(47, 60, 77);
    style.visuals.widgets.active.bg_fill = egui::Color32::from_rgb(100, 72, 33);
    style.visuals.hyperlink_color = ACCENT;
    ctx.set_style(style);
}

fn is_valid_game_dir(path: &Path) -> bool {
    path.join("database").join("database.arz").is_file()
}

/// Extract library root paths listed in Steam's `steamapps/libraryfolders.vdf`.
fn parse_steam_library_folders(steam_root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam_root.to_path_buf()];
    let vdf_path = steam_root.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = std::fs::read_to_string(&vdf_path) else {
        return libs;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split('"');
        let _ = parts.next();
        let Some(key) = parts.next() else { continue };
        if !key.eq_ignore_ascii_case("path") {
            continue;
        }
        let _ = parts.next();
        let Some(raw_path) = parts.next() else {
            continue;
        };
        if raw_path.is_empty() {
            continue;
        }
        let unescaped = raw_path.replace("\\\\", "\\");
        let candidate = PathBuf::from(unescaped);
        if !libs.contains(&candidate) {
            libs.push(candidate);
        }
    }
    libs
}

fn known_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !roots.contains(&p) {
            roots.push(p);
        }
    };
    for env_key in [
        "ProgramFiles(x86)",
        "ProgramFiles",
        "PROGRAMFILES(X86)",
        "PROGRAMFILES",
    ] {
        if let Some(dir) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            push_unique(PathBuf::from(dir).join("Steam"));
        }
    }
    for fixed in [
        r"C:\Program Files (x86)\Steam",
        r"C:\Program Files\Steam",
        r"C:\Steam",
        r"D:\Steam",
        r"E:\Steam",
        r"F:\Steam",
    ] {
        push_unique(PathBuf::from(fixed));
    }
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        // macOS CrossOver bottles (all bottles, preferring Steam first)
        let bottles = home.join("Library/Application Support/CrossOver/Bottles");
        push_unique(bottles.join("Steam/drive_c/Program Files (x86)/Steam"));
        if let Ok(entries) = std::fs::read_dir(&bottles) {
            for entry in entries.flatten() {
                push_unique(entry.path().join("drive_c/Program Files (x86)/Steam"));
                push_unique(entry.path().join("drive_c/Program Files/Steam"));
            }
        }
        // Native macOS & Linux Steam
        push_unique(home.join("Library/Application Support/Steam"));
        push_unique(home.join(".local/share/Steam"));
        push_unique(home.join(".steam/steam"));
        push_unique(home.join(".var/app/com.valvesoftware.Steam/data/Steam"));
    }
    roots
}

fn detected_game_directory() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("GDMM_GAME_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(override_dir);
        if is_valid_game_dir(&p) {
            return Some(p);
        }
    }
    // 1. Check all Steam roots and every Steam library folder listed in libraryfolders.vdf
    for steam in known_steam_roots() {
        for library in parse_steam_library_folders(&steam) {
            let candidate = library.join("steamapps").join("common").join("Grim Dawn");
            if is_valid_game_dir(&candidate) {
                return Some(candidate);
            }
        }
    }
    // 2. Check common Windows standalone / GOG / multi-drive SteamLibrary locations
    let mut direct_candidates = Vec::new();
    for env_key in [
        "ProgramFiles(x86)",
        "ProgramFiles",
        "PROGRAMFILES(X86)",
        "PROGRAMFILES",
    ] {
        if let Some(dir) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            let base = PathBuf::from(dir);
            direct_candidates.push(base.join("GOG Galaxy/Games/Grim Dawn"));
            direct_candidates.push(base.join("Grim Dawn"));
        }
    }
    for drive in ['C', 'D', 'E', 'F', 'G'] {
        direct_candidates.push(PathBuf::from(format!(
            r"{drive}:\SteamLibrary\steamapps\common\Grim Dawn"
        )));
        direct_candidates.push(PathBuf::from(format!(
            r"{drive}:\Games\Steam\steamapps\common\Grim Dawn"
        )));
        direct_candidates.push(PathBuf::from(format!(r"{drive}:\GOG Games\Grim Dawn")));
        direct_candidates.push(PathBuf::from(format!(r"{drive}:\Games\Grim Dawn")));
    }
    direct_candidates.into_iter().find(|p| is_valid_game_dir(p))
}

fn saved_masteries(class_info: &str) -> Option<Vec<u8>> {
    let digits = class_info
        .strip_prefix("tagSkillClassName")
        .unwrap_or(class_info);
    if !matches!(digits.len(), 0 | 2 | 4) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut ids = Vec::new();
    for start in (0..digits.len()).step_by(2) {
        let id = digits[start..start + 2].parse().ok()?;
        if id != 0 && !ids.contains(&id) {
            ids.push(id);
        }
    }
    Some(ids)
}

fn mastery_names(ids: Option<&[u8]>, model: Option<&gd_app::LoadedModel>) -> String {
    const NAMES: [&str; 10] = [
        "Soldier",
        "Demolitionist",
        "Occultist",
        "Nightblade",
        "Arcanist",
        "Shaman",
        "Inquisitor",
        "Necromancer",
        "Oathkeeper",
        "Berserker",
    ];
    match ids {
        None => "Masteries unavailable".into(),
        Some([]) => "No mastery".into(),
        Some(ids) => ids
            .iter()
            .map(|id| {
                model
                    .and_then(|model| {
                        model
                            .store
                            .display_name(&format!("tagSkillClassName{id:02}"))
                    })
                    .or_else(|| NAMES.get(usize::from(*id) - 1).copied())
                    .map_or_else(|| "Unknown mastery".into(), strip_game_markup)
            })
            .collect::<Vec<_>>()
            .join(" / "),
    }
}

pub(super) fn combined_class_name(
    ids: Option<&[u8]>,
    model: Option<&gd_app::LoadedModel>,
) -> String {
    let Some([first, second]) = ids else {
        return mastery_names(ids, model);
    };
    let (a, b) = ((*first).min(*second), (*first).max(*second));
    if let Some(name) = model.and_then(|model| {
        [(*first, *second), (*second, *first)]
            .into_iter()
            .find_map(|(a, b)| {
                model
                    .store
                    .display_name(&format!("tagSkillClassName{a:02}{b:02}"))
            })
    }) {
        return strip_game_markup(name);
    }
    let name = match (a, b) {
        (1, 2) => "Commando",
        (1, 3) => "Witchblade",
        (1, 4) => "Blademaster",
        (1, 5) => "Battlemage",
        (1, 6) => "Warder",
        (1, 7) => "Tactician",
        (1, 8) => "Death Knight",
        (1, 9) => "Warlord",
        (2, 3) => "Pyromancer",
        (2, 4) => "Saboteur",
        (2, 5) => "Sorcerer",
        (2, 6) => "Elementalist",
        (2, 7) => "Purifier",
        (2, 8) => "Defiler",
        (2, 9) => "Shieldbreaker",
        (3, 4) => "Witch Hunter",
        (3, 5) => "Warlock",
        (3, 6) => "Conjurer",
        (3, 7) => "Deceiver",
        (3, 8) => "Cabalist",
        (3, 9) => "Sentinel",
        (4, 5) => "Spellbreaker",
        (4, 6) => "Trickster",
        (4, 7) => "Infiltrator",
        (4, 8) => "Reaper",
        (4, 9) => "Dervish",
        (5, 6) => "Druid",
        (5, 7) => "Mage Hunter",
        (5, 8) => "Spellbinder",
        (5, 9) => "Templar",
        (6, 7) => "Vindicator",
        (6, 8) => "Ritualist",
        (6, 9) => "Archon",
        (7, 8) => "Apostate",
        (7, 9) => "Paladin",
        (8, 9) => "Oppressor",
        _ => return mastery_names(ids, model),
    };
    name.into()
}

fn modified_date(modified: SystemTime) -> Option<String> {
    let days = modified.duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400;
    // Each 400-year Gregorian cycle contains 146,097 days.
    let mut year = 1970 + 400 * (days / 146_097);
    let mut days = days % 146_097;
    let leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let months = [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    for (index, length) in months.into_iter().enumerate() {
        if days < length {
            return Some(format!("{year}-{:02}-{:02}", index + 1, days + 1));
        }
        days -= length;
    }
    None
}

fn active_steam_account(root: &Path) -> Option<u32> {
    let users = std::fs::read_to_string(root.join("config/loginusers.vdf")).ok()?;
    let mut account = None;
    for line in users.lines() {
        let mut quoted = line.split('"').skip(1).step_by(2);
        let Some(key) = quoted.next() else { continue };
        match (key, quoted.next()) {
            (id, None) => {
                account = id
                    .parse::<u64>()
                    .ok()
                    .and_then(|id| id.checked_sub(76_561_197_960_265_728))
                    .and_then(|id| u32::try_from(id).ok());
            }
            ("MostRecent", Some("1")) if account.is_some() => return account,
            _ => {}
        }
    }
    None
}

fn deduplicate_characters(mut characters: Vec<DetectedCharacter>) -> Vec<DetectedCharacter> {
    characters.sort_by(|a, b| {
        b.active_cloud
            .cmp(&a.active_cloud)
            .then(b.modified.cmp(&a.modified))
            .then(a.path.cmp(&b.path))
    });
    let mut unique = BTreeMap::<_, DetectedCharacter>::new();
    for character in characters {
        let identity = character
            .masteries
            .as_ref()
            .filter(|ids| !ids.is_empty())
            .map_or_else(
                || character.folder.trim_start_matches('_').to_lowercase(),
                |ids| {
                    let mut ids = ids.clone();
                    ids.sort_unstable();
                    format!("{ids:?}")
                },
            );
        let key = (character.name.to_lowercase(), identity);
        match unique.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(character);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().other_paths.push(character.path);
            }
        }
    }
    let mut unique = unique.into_values().collect::<Vec<_>>();
    unique.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.path.cmp(&b.path))
    });
    unique
}

fn collect_characters_in_save_dir(
    saves: &Path,
    source: &str,
    active_cloud: bool,
    seen: &mut std::collections::HashSet<PathBuf>,
    characters: &mut Vec<DetectedCharacter>,
) {
    let Ok(entries) = std::fs::read_dir(saves) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path().join("player.gdc");
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical) {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().to_string();
        let parsed = std::fs::read(&path)
            .ok()
            .and_then(|bytes| gd_model::save::parse_save(&bytes).ok());
        let name = parsed
            .as_ref()
            .map(|save| save.name.clone())
            .unwrap_or_else(|| folder.strip_prefix('_').unwrap_or(&folder).to_string());
        let level = parsed.as_ref().map(|save| save.level);
        let masteries = parsed
            .as_ref()
            .and_then(|save| saved_masteries(&save.class_info));
        let modified = metadata.modified().ok();
        characters.push(DetectedCharacter {
            path,
            name,
            source: source.into(),
            active_cloud,
            modified,
            modified_date: modified
                .and_then(modified_date)
                .unwrap_or_else(|| "Date unavailable".into()),
            other_paths: Vec::new(),
            folder,
            level,
            masteries,
        });
    }
}

fn discover_characters(game_dir: &Path) -> Vec<DetectedCharacter> {
    let mut characters = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // 1. Steam Cloud saves (ancestor of game_dir first, plus all detected Steam roots
    //    so secondary Steam libraries on D:/E: still find userdata on C:).
    let mut steam_roots = Vec::new();
    if let Some(steam) = game_dir
        .ancestors()
        .find(|path| path.join("userdata").is_dir())
    {
        steam_roots.push(steam.to_path_buf());
    }
    for root in known_steam_roots() {
        if root.join("userdata").is_dir() && !steam_roots.contains(&root) {
            steam_roots.push(root);
        }
    }
    for steam in &steam_roots {
        let active = active_steam_account(steam);
        if let Ok(accounts) = std::fs::read_dir(steam.join("userdata")) {
            for account in accounts.flatten() {
                let label = account.file_name().to_string_lossy().to_string();
                let saves = account.path().join("219990/remote/save/main");
                let active_cloud = active.is_some_and(|id| label.parse() == Ok(id));
                collect_characters_in_save_dir(
                    &saves,
                    &format!("Steam Cloud · {label}"),
                    active_cloud,
                    &mut seen,
                    &mut characters,
                );
            }
        }
    }

    // 2. Local saves (Windows Documents / OneDrive Documents, Linux/Proton, CrossOver bottles)
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        for local_saves in [
            home.join("Documents/My Games/Grim Dawn/save/main"),
            home.join("OneDrive/Documents/My Games/Grim Dawn/save/main"),
        ] {
            collect_characters_in_save_dir(
                &local_saves,
                "Local",
                false,
                &mut seen,
                &mut characters,
            );
        }
        for steam in &steam_roots {
            let proton_saves = steam.join(
                "steamapps/compatdata/219990/pfx/drive_c/users/steamuser/Documents/My Games/Grim Dawn/save/main",
            );
            collect_characters_in_save_dir(
                &proton_saves,
                "Proton",
                false,
                &mut seen,
                &mut characters,
            );
        }
        let bottles = home.join("Library/Application Support/CrossOver/Bottles");
        if let Ok(entries) = std::fs::read_dir(bottles) {
            for bottle in entries.flatten() {
                if let Ok(profiles) = std::fs::read_dir(bottle.path().join("drive_c/users")) {
                    for profile in profiles.flatten() {
                        let saves = profile
                            .path()
                            .join("Documents/My Games/Grim Dawn/save/main");
                        collect_characters_in_save_dir(
                            &saves,
                            "CrossOver local",
                            false,
                            &mut seen,
                            &mut characters,
                        );
                    }
                }
            }
        }
    }

    deduplicate_characters(characters)
}

impl Gui {
    pub(super) fn initialize_workspace(&mut self) {
        if self.game_dir.trim().is_empty()
            && let Some(path) = detected_game_directory()
        {
            self.game_dir = path.display().to_string();
        }
        self.detected_characters = discover_characters(Path::new(self.game_dir.trim()));
        if Path::new(self.game_dir.trim())
            .join("database/database.arz")
            .is_file()
        {
            if Path::new(self.save_path.trim()).is_file() {
                self.workspace_intake =
                    WorkspaceIntake::InspectAfterLoad(PathBuf::from(&self.save_path));
            }
            self.load_model();
        }
    }

    pub(super) fn poll_workspace_intake(&mut self) {
        if self.background.is_some() || self.pending_improvement.is_some() {
            return;
        }
        match std::mem::take(&mut self.workspace_intake) {
            WorkspaceIntake::SwitchAfterSearch(path) => {
                self.open_character(path);
            }
            WorkspaceIntake::InspectAfterLoad(path)
                if self.app.is_some() && self.save_path.trim() == path.to_string_lossy() =>
            {
                self.inspect_save();
            }
            _ => {}
        }
    }

    pub(super) fn has_ready_character(&self) -> bool {
        self.workbench_save().is_some()
    }

    pub(super) fn open_workspace_page(&mut self, page: Page) {
        let needs_import = match page {
            Page::Changes | Page::Search => {
                self.build.is_none() || self.import_stale_reason.is_some()
            }
            Page::Workbench => self.build.is_some() && self.import_stale_reason.is_some(),
            _ => false,
        };
        if needs_import && self.has_ready_character() {
            self.import_character(page);
        } else {
            self.navigate_to(page);
        }
    }

    fn open_character(&mut self, path: PathBuf) {
        let save_path = path.display().to_string();
        if self.pending_improvement.is_some() {
            if self.save_path.trim() != save_path {
                self.clear_result_context();
            } else if let Some(pending) = &self.pending_improvement {
                pending.operation.cancel();
            }
            self.workspace_intake = WorkspaceIntake::SwitchAfterSearch(path);
            return;
        }
        if self.build.is_some() && self.save_path.trim() != save_path {
            self.invalidate_context();
        }
        self.save_path = save_path;
        self.transfer_path.clear();
        self.settings_dirty = true;
        self.inspection = None;
        self.selected_main_skill = None;
        if self.app.is_some() && self.loaded_game_dir.as_deref() == Some(self.game_dir.trim()) {
            self.inspect_save();
        } else {
            self.workspace_intake = WorkspaceIntake::InspectAfterLoad(path);
            self.load_model();
        }
    }

    pub(super) fn draw_character_workspace(
        &mut self,
        ui: &mut egui::Ui,
        storage: Option<&mut (dyn eframe::Storage + 'static)>,
    ) {
        ui.heading("Choose your character");
        ui.label("Pick a saved character to inspect its DPS, resistances, and upgrades, or optimize its gear.");
        let idle = self.background.is_none();
        if self.app.is_none() && self.background.is_none() {
            ui.colored_label(
                egui::Color32::YELLOW,
                "Choose your Grim Dawn installation to read characters.",
            );
            if ui.button("Choose installation…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                self.game_dir = path.display().to_string();
                self.settings_dirty = true;
                self.detected_characters = discover_characters(&path);
                self.load_model();
            }
        }
        ui.add_enabled_ui(idle, |ui| {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.horizontal(|ui| {
                    ui.strong("Saved characters");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.character_filter)
                            .hint_text("Search characters…")
                            .desired_width(200.0),
                    );
                    if ui.small_button("Refresh").clicked() {
                        self.detected_characters =
                            discover_characters(Path::new(self.game_dir.trim()));
                    }
                });
                if self.detected_characters.is_empty() {
                    ui.label("No saved characters found. You can choose a save below.");
                }
                let mut chosen = None;
                let spacing = ui.spacing().item_spacing.x;
                let columns = ((ui.available_width() + spacing) / (340.0 + spacing))
                    .floor()
                    .clamp(1.0, 3.0) as usize;
                let width =
                    (ui.available_width() - spacing * (columns - 1) as f32) / columns as f32;
                let model = self.app.as_ref().map(|app| app.model());
                let filter = self.character_filter.trim().to_lowercase();
                let roster = self
                    .detected_characters
                    .iter()
                    .filter_map(|character| {
                        let ids = character.masteries.as_deref();
                        let pair = mastery_names(ids, model);
                        let class = combined_class_name(ids, model);
                        (filter.is_empty()
                            || [&character.name, &class, &pair]
                                .into_iter()
                                .any(|value| value.to_lowercase().contains(&filter)))
                        .then_some((character, class, pair))
                    })
                    .collect::<Vec<_>>();
                if roster.is_empty() && !self.detected_characters.is_empty() {
                    ui.label("No characters match your search.");
                }
                for row in roster.chunks(columns) {
                    ui.horizontal_top(|ui| {
                        for (character, class, pair) in row {
                            let active = match &self.workspace_intake {
                                WorkspaceIntake::SwitchAfterSearch(path) => path.as_path(),
                                _ => Path::new(self.save_path.trim()),
                            };
                            let selected = active == character.path
                                || character.other_paths.iter().any(|path| active == path);
                            let mut frame = card_frame()
                                .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                                .begin(ui);
                            frame.content_ui.vertical(|content| {
                                content.set_width((width - 26.0).max(0.0));
                                content.spacing_mut().item_spacing.y = 4.0;
                                content.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&character.name)
                                                .strong()
                                                .color(if selected { ACCENT } else { TEXT }),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(character.level.map_or_else(
                                                    || "Level ?".into(),
                                                    |level| format!("Level {level}"),
                                                ))
                                                .small()
                                                .color(MUTED),
                                            );
                                        },
                                    );
                                });
                                content.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(class).strong().color(ACCENT),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.small(
                                                egui::RichText::new(&character.modified_date)
                                                    .color(MUTED),
                                            );
                                        },
                                    );
                                });
                                if class != pair {
                                    content.add(
                                        egui::Label::new(
                                            egui::RichText::new(pair).small().color(MUTED),
                                        )
                                        .truncate(),
                                    );
                                }
                            });
                            let rect = frame.allocate_space(ui).rect;
                            let response = ui.interact(
                                rect,
                                ui.id().with(&character.path),
                                egui::Sense::click(),
                            );
                            if response.hovered() || response.has_focus() || selected {
                                frame.frame.fill = if selected {
                                    SELECTED
                                } else {
                                    egui::Color32::from_rgb(34, 44, 58)
                                };
                                frame.frame.stroke.color = ACCENT;
                            }
                            frame.paint(ui);
                            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                            let copies = if character.other_paths.is_empty() {
                                String::new()
                            } else {
                                format!(" · {} other copies", character.other_paths.len())
                            };
                            let response = response.on_hover_text(format!(
                                "{}{copies}\n{}",
                                character.source,
                                character.path.display(),
                            ));
                            if response.clicked() {
                                chosen = Some(character.path.clone());
                            }
                        }
                    });
                }
                if let Some(path) = chosen {
                    self.open_character(path);
                }
                if matches!(self.workspace_intake, WorkspaceIntake::SwitchAfterSearch(_)) {
                    ui.small("Opening the selected save once optimization stops…");
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Choose another save…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("Character save", &["gdc"])
                            .pick_file()
                    {
                        self.open_character(path);
                    }
                    if !self.save_path.trim().is_empty()
                        && ui.small_button("Read selected save again").clicked()
                    {
                        self.open_character(PathBuf::from(self.save_path.trim()));
                    }
                    ui.small("Saves are read only.");
                });
            });
            if self.workbench_save().is_some() || self.build.is_some() {
                ui.add_space(4.0);
                self.draw_character_actions(ui);
            }
            ui.collapsing("Installation & manual builds", |ui| {
                ui.small("Choose the installation you play from.");
                self.settings_dirty |=
                    Self::path_row(ui, "Grim Dawn installation", &mut self.game_dir, true, "");
                if ui.button("Load this installation").clicked() {
                    self.detected_characters = discover_characters(Path::new(self.game_dir.trim()));
                    self.load_model();
                }
                self.settings_dirty |=
                    Self::path_row(ui, "Character save", &mut self.save_path, false, "gdc");
                if ui
                    .add_enabled(
                        self.app.is_some(),
                        egui::Button::new("Create a build from scratch"),
                    )
                    .clicked()
                {
                    self.start_blank_build();
                }
                ui.small("A new build starts with all quest reward points available.");
                if ui
                    .add_enabled(self.settings_dirty, egui::Button::new("Save preferences"))
                    .clicked()
                    && let Some(storage) = storage
                {
                    self.settings().store(storage);
                    self.settings_dirty = false;
                }
            });
        });
        if self.background.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Preparing character…");
            });
        }
        if let Some(message) = &self.error {
            let dismiss = ui
                .horizontal_wrapped(|ui| {
                    let message = if message.to_ascii_lowercase().contains(".dbr") {
                        "Couldn’t open this character. Check the selected save and installation."
                    } else {
                        message
                    };
                    ui.colored_label(LOSS, message);
                    ui.small_button("Dismiss").clicked()
                })
                .inner;
            if dismiss {
                self.clear_error();
            }
        }
    }

    fn draw_character_actions(&mut self, ui: &mut egui::Ui) {
        let inspected = self.workbench_save();
        let importing = inspected.is_some();
        let Some((name, build)) = inspected
            .map(|save| (save.character_name.as_str(), &save.build))
            .or_else(|| {
                self.build
                    .as_ref()
                    .map(|build| (self.character_name.as_str(), build))
            })
        else {
            return;
        };
        let title = format!("{name} · level {}", build.level);
        let caps = build.resolved_point_budgets();
        let saved_limits = build.point_budgets.is_some();
        let ready = importing || self.import_stale_reason.is_none();
        let mut destination = None;
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal_wrapped(|ui| {
                ui.heading(title);
                let reason = "Read the updated save before continuing.";
                if ui
                    .add_enabled(ready, primary_button("Open in Lab & Calcs"))
                    .on_disabled_hover_text(reason)
                    .clicked()
                {
                    destination = Some(Page::Workbench);
                }
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new("Open Build & Gear").min_size(egui::vec2(0.0, 33.0)),
                    )
                    .on_disabled_hover_text(reason)
                    .clicked()
                {
                    destination = Some(Page::Changes);
                }
            });
            ui.small(format!(
                "{} · {} skill · {} attribute · {} devotion points",
                if saved_limits {
                    "Saved limits"
                } else {
                    "Point limits"
                },
                caps.skills,
                caps.attributes,
                caps.devotions,
            ));
            if let Some(reason) = &self.import_stale_reason {
                ui.colored_label(egui::Color32::YELLOW, reason);
            }
            self.draw_workspace_main_attack(ui);
        });
        if let Some(page) = destination {
            self.open_workspace_page(page);
        }
    }

    fn draw_workspace_main_attack(&mut self, ui: &mut egui::Ui) {
        let Some(save) = self.workbench_save() else {
            return;
        };
        let choices = save.main_skills.clone();
        let available: Vec<_> = choices
            .iter()
            .filter(|choice| choice.unavailable_reason.is_none())
            .collect();
        if !available.is_empty() {
            ui.collapsing("Skill priority focus", |ui| {
                self.draw_skill_cards(ui, &available)
            });
        }
    }

    pub(super) fn draw_item_source_choice(&mut self, ui: &mut egui::Ui) {
        ui.strong("Item source");
        let hypothetical = ui
            .radio_value(&mut self.owned_sources, false, "Any item in the game")
            .changed();
        let owned = ui
            .radio_value(
                &mut self.owned_sources,
                true,
                "Only items in my stash & bags",
            )
            .changed();
        if hypothetical || owned {
            self.imported_rolls = self.owned_sources;
            self.settings_dirty = true;
        }
        if self.owned_sources {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Open Stash").clicked() {
                    self.navigate_to(Page::Vault);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mastery_count_handles_single_dual_and_unselected_class_tags() {
        for (tag, count) in [
            ("", Some(0)),
            ("tagSkillClassName", Some(0)),
            ("tagSkillClassName00", Some(0)),
            ("tagSkillClassName0000", Some(0)),
            ("tagSkillClassName02", Some(1)),
            ("tagSkillClassName0200", Some(1)),
            ("tagSkillClassName0002", Some(1)),
            ("tagSkillClassName0202", Some(1)),
            ("tagSkillClassName0205", Some(2)),
            ("tagSkillClassNameÆÆ", None),
        ] {
            assert_eq!(saved_masteries(tag).map(|ids| ids.len()), count);
        }
    }

    #[test]
    fn roster_merges_case_and_mastery_order_and_prefers_active_cloud() {
        use std::time::Duration;

        let character = |name: &str, path: &str, masteries, age, active_cloud| DetectedCharacter {
            name: name.into(),
            path: PathBuf::from(path),
            source: String::new(),
            folder: format!("_{name}"),
            masteries,
            active_cloud,
            modified: Some(UNIX_EPOCH + Duration::from_secs(age)),
            modified_date: String::new(),
            other_paths: Vec::new(),
            level: None,
        };
        let roster = deduplicate_characters(vec![
            character("asd", "/a", Some(vec![2, 5]), 20, false),
            character("ASD", "/b", Some(vec![5, 2]), 10, true),
            character("asd", "/c", Some(vec![1, 4]), 25, false),
            character("Bate em mim", "/d", None, 15, false),
            character("bate em mim", "/e", None, 30, false),
        ]);
        assert_eq!(
            roster
                .iter()
                .map(|character| character.path.as_path())
                .collect::<Vec<_>>(),
            [Path::new("/e"), Path::new("/c"), Path::new("/b")]
        );
        assert_eq!(roster[0].other_paths, [PathBuf::from("/d")]);
        assert_eq!(roster[2].other_paths, [PathBuf::from("/a")]);
        assert_eq!(
            modified_date(UNIX_EPOCH + Duration::from_secs(951_782_400)).as_deref(),
            Some("2000-02-29")
        );
    }

    #[test]
    fn character_cards_attack_choices_and_primary_action_fit_at_1280_by_852() {
        let mut gui = Gui::empty();
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 852.0));
        gui.save_path = "/test/1/player.gdc".into();
        for index in 1..=9 {
            gui.detected_characters.push(DetectedCharacter {
                path: PathBuf::from(format!("/test/{index}/player.gdc")),
                name: format!("Cloud character {index}"),
                source: "Steam Cloud".into(),
                active_cloud: false,
                modified: None,
                modified_date: "Date unavailable".into(),
                other_paths: Vec::new(),
                folder: format!("_{index}"),
                level: Some(42),
                masteries: Some(if index < 3 { vec![2, 5] } else { vec![4] }),
            });
        }
        let skills = (1..=12)
            .map(|index| MainSkillChoice {
                path: format!("records/skills/attack{index}.dbr"),
                name: format!("Main attack {index}"),
                mastery: "Demolitionist".into(),
                source: MainSkillSource::Mastery,
                hard_rank: 5,
                effective_rank: 6,
                hard_max: 16,
                bitmap: None,
                unavailable_reason: None,
            })
            .collect::<Vec<_>>();
        gui.selected_main_skill = Some(skills[0].path.clone());
        let inspected = || ImportedCharacter {
            transfer_path: None,

            character_name: "Test character".into(),
            source_metadata: serde_json::Value::Null,
            build: Build {
                level: 42,
                ..Default::default()
            },
            save_fingerprint: "test".into(),
            save_path: "/test/1/player.gdc".into(),
            main_skills: skills.clone(),
            decoded_icons: BTreeMap::new(),
        };
        gui.inspection = Some(inspected());

        let ctx = egui::Context::default();
        configure_style(&ctx);
        let frame = ctx.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            },
            |ctx| {
                egui::TopBottomPanel::top("navigation").show(ctx, |ui| {
                    ui.set_width(1220.0);
                    gui.draw_player_navigation(ui);
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(1220.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        gui.draw_character_workspace(ui, None);
                    });
                });
            },
        );
        for label in [
            "Cloud character 9",
            "Sorcerer",
            "Demolitionist / Arcanist",
            "Nightblade",
            "Test character · level 42",
            "Open in Lab & Calcs",
            "Open Build & Gear",
            "Skill priority focus",
        ] {
            assert!(
                frame.shapes.iter().any(|shape| {
                    let egui::Shape::Text(glyphs) = &shape.shape else {
                        return false;
                    };
                    glyphs.galley.text().contains(label)
                        && shape.clip_rect.contains_rect(glyphs.visual_bounding_rect())
                        && viewport.contains_rect(glyphs.visual_bounding_rect())
                }),
                "{label} should be visible"
            );
        }

        gui.open_workspace_page(Page::Workbench);
        assert_eq!(gui.page, Page::Workbench);
        assert!(gui.build.is_none());
        for page in [Page::Changes, Page::Search] {
            gui.invalidate_context();
            gui.inspection = Some(inspected());
            gui.selected_main_skill = Some(skills[0].path.clone());
            gui.open_workspace_page(page);
            assert_eq!(gui.page, page);
            assert_eq!(
                gui.build.as_ref().and_then(|b| b.main_skill.as_deref()),
                Some(skills[0].path.as_str())
            );
        }
    }
}

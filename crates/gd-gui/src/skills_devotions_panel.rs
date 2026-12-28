use std::collections::{BTreeSet, HashSet};

use gd_model::devotions::AFFINITY_NAMES;
use gd_model::skills::{ClassTree, Skill};

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BuildTab {
    Gear,
    Skills,
    Devotions,
}

#[derive(Default)]
pub(super) struct SkillsDevotionsPanel {
    mastery_slot: usize,
    mastery_nodes: Option<HashMap<String, MasteryNode>>,
    devotion_cards: Option<Vec<ConstellationCard>>,
    affinity_filter: Option<usize>,
}

struct MasteryNode {
    position: Option<[f32; 2]>,
    bitmap: Option<String>,
}

impl MasteryNode {
    fn load(model: &gd_app::LoadedModel) -> HashMap<String, Self> {
        let skills: HashSet<_> = model
            .trees
            .iter()
            .flat_map(|tree| tree.skills.iter().map(|skill| skill.path.as_str()))
            .collect();
        let mut records: Vec<_> = model
            .store
            .records
            .keys()
            .filter(|path| path.starts_with("records/ui/skills/") && !path.contains("/devotion/"))
            .collect();
        records.sort_unstable();
        let mut nodes: HashMap<String, Self> = HashMap::new();
        for path in records {
            let Some(skill) = model
                .store
                .string(path, "skillName")
                .filter(|skill| skills.contains(skill))
            else {
                continue;
            };
            let position = model
                .store
                .float(path, "bitmapPositionX")
                .zip(model.store.float(path, "bitmapPositionY"))
                .or_else(|| {
                    model
                        .store
                        .float(path, "skillOffsetX")
                        .zip(model.store.float(path, "skillOffsetY"))
                })
                .map(|(x, y)| [x, y]);
            let bitmap = model
                .store
                .string(path, "skillUpBitmapName")
                .filter(|bitmap| !bitmap.is_empty())
                .map(str::to_string);
            let node = nodes.entry(skill.to_string()).or_insert_with(|| Self {
                position: None,
                bitmap: None,
            });
            if node.position.is_none() {
                node.position = position;
            }
            if node.bitmap.is_none() {
                node.bitmap = bitmap;
            }
        }
        nodes
    }
}

impl SkillsDevotionsPanel {
    pub(super) fn draw_skills(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        build: &mut Build,
        icons: &mut BTreeMap<String, IconState>,
        archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
    ) {
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label("Character level");
                ui.add(egui::DragValue::new(&mut build.level).range(1..=100));
                ui.small(format!(
                    "{} skill points available",
                    available_skill_points(build)
                ));
            });
            draw_attributes(ui, build);
        });
        ui.add_space(8.0);
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                for (slot, &class) in build.classes.iter().enumerate() {
                    let name = model
                        .trees
                        .iter()
                        .find(|tree| tree.id == class)
                        .map_or_else(
                            || format!("Mastery {}", slot + 1),
                            |tree| strip_game_markup(&tree.name),
                        );
                    ui.selectable_value(&mut self.mastery_slot, slot, name);
                }
            });
            let slot = self.mastery_slot;
            let old_classes = build.classes;
            egui::ComboBox::from_id_salt(("mastery_class", slot))
                .selected_text("Change mastery")
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut build.classes[slot], 0, "None");
                    for tree in &model.trees {
                        if tree.id != build.classes[1 - slot] {
                            ui.selectable_value(
                                &mut build.classes[slot],
                                tree.id,
                                strip_game_markup(&tree.name),
                            );
                        }
                    }
                });
            if build.classes != old_classes {
                build.mastery[slot] = 0;
                if build.classes[0] == 0 && build.classes[1] != 0 {
                    build.classes.swap(0, 1);
                    build.mastery.swap(0, 1);
                    self.mastery_slot = 0;
                }
                let skills: HashSet<_> = model
                    .trees
                    .iter()
                    .filter(|tree| build.classes.contains(&tree.id))
                    .flat_map(|tree| tree.skills.iter().map(|skill| skill.path.as_str()))
                    .collect();
                build
                    .skills
                    .points
                    .retain(|path, _| skills.contains(path.as_str()));
            }
            if let Some(tree) = model
                .trees
                .iter()
                .find(|tree| tree.id == build.classes[self.mastery_slot])
            {
                let nodes = self
                    .mastery_nodes
                    .get_or_insert_with(|| MasteryNode::load(model));
                draw_mastery_tree(
                    ui,
                    model,
                    tree,
                    build,
                    self.mastery_slot,
                    nodes,
                    icons,
                    archives,
                );
            } else {
                ui.small("Choose a mastery to allocate skill points.");
            }
        });

        let choices = allocated_main_skills(build, &model.trees, model);
        if !choices.iter().any(|choice| {
            choice.unavailable_reason.is_none()
                && build.main_skill.as_deref() == Some(choice.path.as_str())
        }) {
            build.main_skill = best_main_skill(&choices).map(|choice| choice.path.clone());
        }
        ui.collapsing("Skill priority focus", |ui| {
            let current = choices
                .iter()
                .find(|choice| build.main_skill.as_deref() == Some(choice.path.as_str()));
            egui::ComboBox::from_id_salt("build_main_skill")
                .selected_text(current.map_or_else(
                    || "No available attack".into(),
                    |choice| strip_game_markup(&choice.name),
                ))
                .show_ui(ui, |ui| {
                    for choice in choices
                        .iter()
                        .filter(|choice| choice.unavailable_reason.is_none())
                    {
                        ui.selectable_value(
                            &mut build.main_skill,
                            Some(choice.path.clone()),
                            format!(
                                "{} · rank {}",
                                strip_game_markup(&choice.name),
                                choice.effective_rank
                            ),
                        );
                    }
                });
            ui.small("Calculations and Optimize use this skill to score damage.");
        });
    }

    pub(super) fn draw_devotions(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        build: &mut Build,
        filter: &mut String,
    ) {
        let cards = self
            .devotion_cards
            .get_or_insert_with(|| ConstellationCard::load(model));
        let mut selected: BTreeSet<_> = if build.devotions.stars.is_empty() {
            build
                .devotions
                .constellations
                .iter()
                .filter_map(|path| model.devotions.constellations.get(path))
                .flatten()
                .cloned()
                .collect()
        } else {
            build.devotions.stars.iter().cloned().collect()
        };
        let mut changed = false;
        let budget = build.resolved_point_budgets().devotions as usize;
        let points = selected.len().max(build.devotions.points_spent as usize);
        let mut affinity = [0.0; 5];
        for card in cards
            .iter()
            .filter(|card| card.stars.iter().all(|(path, _)| selected.contains(path)))
        {
            for (total, &(given, _)) in affinity.iter_mut().zip(&card.affinity) {
                *total += given;
            }
        }
        workspace::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.strong("Affinity");
                for (index, (&name, total)) in AFFINITY_NAMES.iter().zip(affinity).enumerate() {
                    let label = egui::RichText::new(format!("{name} {total:.0}"))
                        .color(AFFINITY_COLORS[index]);
                    if ui
                        .selectable_label(self.affinity_filter == Some(index), label)
                        .on_hover_text(format!("Filter by {name} affinity"))
                        .clicked()
                    {
                        self.affinity_filter = if self.affinity_filter == Some(index) {
                            None
                        } else {
                            Some(index)
                        };
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{points}/{budget} devotion points"));
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text("Search constellations, affinity, or stats"),
                );
            });
        });
        let query = filter.trim().to_ascii_lowercase();
        let mut visible = 0;
        for card in cards {
            if self
                .affinity_filter
                .is_some_and(|index| card.affinity[index] == (0.0, 0.0))
                || !query
                    .split_whitespace()
                    .all(|word| card.search_text.contains(word))
            {
                continue;
            }
            visible += 1;
            let count = card
                .stars
                .iter()
                .filter(|(path, _)| selected.contains(path))
                .count();
            ui.push_id(&card.path, |ui| {
                ui.collapsing(format!("{} · {count}/{}", card.name, card.stars.len()), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (index, &(given, required)) in card.affinity.iter().enumerate() {
                            let name = AFFINITY_NAMES[index];
                            if required > 0.0 {
                                ui.colored_label(AFFINITY_COLORS[index], format!("Requires {required:.0} {name}"));
                            }
                            if given > 0.0 {
                                ui.colored_label(AFFINITY_COLORS[index], format!("Grants {given:.0} {name}"));
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(count != card.stars.len() && selected.len() + card.stars.len() - count <= budget, egui::Button::new("Complete"))
                            .on_disabled_hover_text("This constellation is complete or requires more devotion points.")
                            .clicked()
                        {
                            selected.extend(card.stars.iter().map(|(path, _)| path.clone()));
                            changed = true;
                        }
                        if ui.add_enabled(count > 0, egui::Button::new("Clear")).clicked() {
                            for (path, _) in &card.stars { selected.remove(path); }
                            changed = true;
                        }
                    });
                    for (path, star) in &card.stars {
                        ui.push_id(path, |ui| {
                            let mut checked = selected.contains(path);
                            if ui.add_enabled(checked || selected.len() < budget, egui::Checkbox::new(&mut checked, &star.name)).changed() {
                                if checked { selected.insert(path.clone()); } else { selected.remove(path); }
                                changed = true;
                            }
                            ui.indent("star_effects", |ui| {
                                for (text, color) in &star.stats { ui.colored_label(*color, text); }
                            });
                        });
                    }
                });
            });
        }
        if visible == 0 {
            ui.small("No matching constellations.");
        }
        if changed {
            build.devotions.constellations.clear();
            build.devotions.stars = selected.into_iter().collect();
            build.devotions.points_spent = 0;
        }
    }
}

fn available_skill_points(build: &Build) -> u32 {
    let spent = build
        .mastery
        .iter()
        .map(|&points| u32::from(points))
        .sum::<u32>()
        + build
            .skills
            .points
            .values()
            .map(|&points| u32::from(points))
            .sum::<u32>();
    build.resolved_point_budgets().skills.saturating_sub(spent)
}

fn draw_attributes(ui: &mut egui::Ui, build: &mut Build) {
    let budget = build.resolved_point_budgets().attributes;
    let spent: u32 = build
        .attributes
        .iter()
        .map(|&points| u32::from(points))
        .sum();
    let mut available = budget.saturating_sub(spent);
    ui.separator();
    ui.strong(format!("Attributes · {available} points available"));
    let base = gd_model::charsheet::CharConfig::from_allocations(
        build.level,
        build.attributes,
        build.mastery,
    );
    for (index, (name, value, color)) in [
        ("Physique", base.physique, palette::damage_color("Fire")),
        ("Cunning", base.cunning, palette::damage_color("Acid")),
        ("Spirit", base.spirit, palette::damage_color("Aether")),
    ]
    .into_iter()
    .enumerate()
    {
        ui.horizontal(|ui| {
            ui.colored_label(color, format!("{name} · {value:.0}"));
            ui.small(format!("{} allocated", build.attributes[index]));
            if ui
                .add_enabled(available > 0, egui::Button::new("+1"))
                .clicked()
            {
                build.attributes[index] += 1;
                available -= 1;
            }
            if ui
                .add_enabled(available >= 10, egui::Button::new("+10"))
                .clicked()
            {
                build.attributes[index] += 10;
                available -= 10;
            }
            if ui
                .add_enabled(build.attributes[index] > 0, egui::Button::new("−1"))
                .clicked()
            {
                build.attributes[index] -= 1;
                available += 1;
            }
        });
    }
}

fn skill_positions(
    tree: &ClassTree,
    nodes: &HashMap<String, MasteryNode>,
) -> (Vec<egui::Vec2>, egui::Vec2) {
    let mut min = egui::vec2(f32::INFINITY, f32::INFINITY);
    let mut max = egui::vec2(f32::NEG_INFINITY, f32::NEG_INFINITY);
    for skill in &tree.skills {
        if let Some([x, y]) = nodes.get(&skill.path).and_then(|node| node.position) {
            min.x = min.x.min(x);
            min.y = min.y.min(y);
            max.x = max.x.max(x);
            max.y = max.y.max(y);
        }
    }
    let has_coordinates = min.x.is_finite();
    let fallback_top = if has_coordinates {
        max.y - min.y + 70.0
    } else {
        0.0
    };
    let mut tier_rows = BTreeMap::<u8, usize>::new();
    let tiers: BTreeSet<_> = tree.skills.iter().map(|skill| skill.mastery_req).collect();
    let mut size = egui::vec2(0.0, 0.0);
    let points = tree
        .skills
        .iter()
        .map(|skill| {
            let point = if let Some([x, y]) = nodes.get(&skill.path).and_then(|node| node.position)
            {
                egui::vec2(x - min.x, y - min.y)
            } else {
                let column = tiers
                    .iter()
                    .position(|tier| *tier == skill.mastery_req)
                    .unwrap_or_default();
                let row = tier_rows.entry(skill.mastery_req).or_default();
                let point = egui::vec2(column as f32 * 67.0, fallback_top + *row as f32 * 58.0);
                *row += 1;
                point
            };
            size.x = size.x.max(point.x);
            size.y = size.y.max(point.y);
            point
        })
        .collect();
    (points, size)
}

fn draw_mastery_tree(
    ui: &mut egui::Ui,
    model: &gd_app::LoadedModel,
    tree: &ClassTree,
    build: &mut Build,
    slot: usize,
    nodes: &HashMap<String, MasteryNode>,
    icons: &mut BTreeMap<String, IconState>,
    archives: &[Arc<Mutex<gd_data::arc::ArcIndex>>],
) {
    ui.small("Click to add 1 rank, Shift-click to add 5, right-click to remove 1.");
    let (positions, size) = skill_positions(tree, nodes);
    let side = 39.0;
    let margin = 30.0;
    egui::ScrollArea::horizontal()
        .id_salt(("mastery_board", tree.id))
        .show(ui, |ui| {
            let (board, _) = ui
                .allocate_exact_size(size + egui::Vec2::splat(margin * 2.0), egui::Sense::hover());
            let positions: HashMap<_, _> = tree
                .skills
                .iter()
                .zip(positions)
                .map(|(skill, point)| {
                    (
                        skill.path.as_str(),
                        board.min + egui::Vec2::splat(margin) + point,
                    )
                })
                .collect();
            for skill in &tree.skills {
                for modifier in &skill.modifiers {
                    if let Some(end) = positions.get(modifier.as_str()) {
                        ui.painter().line_segment(
                            [positions[skill.path.as_str()], *end],
                            egui::Stroke::new(1.5, workspace::MUTED),
                        );
                    }
                }
            }
            for skill in &tree.skills {
                let rank = build
                    .skills
                    .points
                    .get(&skill.path)
                    .copied()
                    .unwrap_or_default();
                let rect = egui::Rect::from_center_size(
                    positions[skill.path.as_str()],
                    egui::Vec2::splat(side),
                );
                let response = ui.interact(rect, ui.id().with(&skill.path), egui::Sense::click());
                let unlocked = build.mastery[slot] >= u16::from(skill.mastery_req);
                let border = if rank > 0 {
                    workspace::ACCENT
                } else {
                    workspace::BORDER
                };
                ui.painter()
                    .rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
                let bitmap = nodes
                    .get(&skill.path)
                    .and_then(|node| node.bitmap.clone())
                    .or_else(|| skill_up_bitmap_name(&model.store, &skill.path));
                if let Some(texture) = bitmap.as_deref().and_then(|bitmap| {
                    cached_icon_texture_id(
                        icons,
                        ui.ctx(),
                        archives,
                        bitmap,
                        "skill-icon",
                        load_skill_icon,
                    )
                }) {
                    ui.painter().image(
                        texture,
                        rect.shrink(2.0),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        if unlocked {
                            egui::Color32::WHITE
                        } else {
                            egui::Color32::GRAY
                        },
                    );
                } else {
                    let initials: String = strip_game_markup(&skill.name)
                        .split_whitespace()
                        .filter_map(|word| word.chars().next())
                        .take(3)
                        .collect();
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        initials,
                        egui::FontId::proportional(14.0),
                        workspace::TEXT,
                    );
                }
                ui.painter()
                    .rect_stroke(rect, 3.0, egui::Stroke::new(1.0, border));
                let badge =
                    egui::Rect::from_center_size(rect.center_bottom(), egui::vec2(31.0, 13.0));
                ui.painter()
                    .rect_filled(badge, 3.0, ui.visuals().extreme_bg_color);
                ui.painter().text(
                    badge.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{rank}/{}", skill.max_level),
                    egui::FontId::proportional(10.0),
                    border.gamma_multiply(if rank > 0 { 1.0 } else { 1.9 }),
                );
                if response.clicked() && unlocked {
                    let add: u32 = if ui.input(|input| input.modifiers.shift) {
                        5
                    } else {
                        1
                    };
                    let limit = available_skill_points(build).min(add) as u8;
                    let next = rank.saturating_add(limit).min(skill.max_level);
                    if next > rank {
                        build.skills.points.insert(skill.path.clone(), next);
                    }
                } else if response.secondary_clicked() && rank > 0 {
                    if rank == 1 {
                        build.skills.points.remove(&skill.path);
                    } else {
                        build.skills.points.insert(skill.path.clone(), rank - 1);
                    }
                }
                response.on_hover_ui(|ui| draw_skill_tooltip(ui, model, skill, rank));
            }
        });
    let old = build.mastery[slot];
    let room = available_skill_points(build) as u16;
    let minimum = tree
        .skills
        .iter()
        .filter(|skill| build.skills.points.contains_key(&skill.path))
        .map(|skill| u16::from(skill.mastery_req))
        .max()
        .unwrap_or(0);
    let mut desired = old;
    ui.horizontal_wrapped(|ui| {
        ui.label("Mastery");
        if ui
            .add_enabled(old > minimum, egui::Button::new("−1"))
            .clicked()
        {
            desired = old - 1;
        }
        ui.add(egui::Slider::new(&mut desired, 0..=50).text("of 50"));
        if ui
            .add_enabled(old < 50 && room > 0, egui::Button::new("+1"))
            .clicked()
        {
            desired = old + 1;
        }
        if ui
            .add_enabled(old < 50 && room > 0, egui::Button::new("+5"))
            .clicked()
        {
            desired = old + 5;
        }
    });
    if desired != old {
        build.mastery[slot] = desired
            .max(minimum.min(old))
            .min(old.saturating_add(room))
            .min(50);
    }
}

fn draw_skill_tooltip(ui: &mut egui::Ui, model: &gd_app::LoadedModel, skill: &Skill, rank: u8) {
    ui.strong(strip_game_markup(&skill.name));
    ui.small(format!(
        "Rank {rank}/{} · Requires {} mastery",
        skill.max_level, skill.mastery_req
    ));
    if let Some(tag) = model.store.string(&skill.path, "skillBaseDescription")
        && let Some(description) = model.store.display_name(tag)
    {
        ui.label(strip_game_markup(description));
    }
    if let Some(stats) = skill.level_stats.get(usize::from(rank.max(1)) - 1) {
        if rank == 0 {
            ui.small("Rank 1");
        }
        for (text, color) in sparse_stat_lines(model, stats) {
            ui.colored_label(color, text);
        }
    }
    for &(from, to, percent) in &skill.conversions {
        ui.label(conversion_line(from, to, percent));
    }
}

const AFFINITY_COLORS: [egui::Color32; 5] = [
    egui::Color32::from_rgb(195, 141, 245),
    egui::Color32::from_rgb(242, 122, 114),
    egui::Color32::from_rgb(129, 210, 125),
    egui::Color32::from_rgb(241, 210, 126),
    egui::Color32::from_rgb(112, 175, 251),
];

struct ConstellationCard {
    path: String,
    name: String,
    stars: Vec<(String, DevotionStar)>,
    affinity: [(f32, f32); 5],
    search_text: String,
}

struct DevotionStar {
    name: String,
    stats: Vec<(String, egui::Color32)>,
}

impl ConstellationCard {
    fn load(model: &gd_app::LoadedModel) -> Vec<Self> {
        let mut cards = Vec::new();
        for (path, stars) in &model.devotions.constellations {
            if stars.is_empty() {
                continue;
            }
            let affinity = model
                .devotions
                .affinity
                .get(path)
                .copied()
                .unwrap_or_default();
            let raw_name = model
                .devotions
                .names
                .get(path)
                .map(String::as_str)
                .unwrap_or("");
            let name = strip_game_markup(model.store.display_name(raw_name).unwrap_or(raw_name));
            let mut name = palette::player_label(&name)
                .unwrap_or("Constellation")
                .to_string();
            if name.eq_ignore_ascii_case("Crossroads")
                && let Some(index) = affinity.iter().position(|(given, _)| *given > 0.0)
            {
                name = format!("Crossroads ({})", AFFINITY_NAMES[index]);
            }
            let mut search_text = name.clone();
            for (index, _) in affinity
                .iter()
                .enumerate()
                .filter(|(_, values)| **values != (0.0, 0.0))
            {
                search_text.push(' ');
                search_text.push_str(AFFINITY_NAMES[index]);
            }
            let stars = stars
                .iter()
                .enumerate()
                .map(|(index, path)| {
                    let stats: Vec<_> = model
                        .devotions
                        .star_stats
                        .get(path)
                        .into_iter()
                        .flat_map(|stats| sparse_stat_lines(model, stats))
                        .collect();
                    let name = model
                        .store
                        .string(path, "skillDisplayName")
                        .and_then(|value| {
                            let name =
                                strip_game_markup(model.store.display_name(value).unwrap_or(value));
                            palette::player_label(&name).map(str::to_string)
                        })
                        .unwrap_or_else(|| format!("Star {}", index + 1));
                    search_text.push(' ');
                    search_text.push_str(&name);
                    for (text, _) in &stats {
                        search_text.push(' ');
                        search_text.push_str(text);
                    }
                    (path.clone(), DevotionStar { name, stats })
                })
                .collect();
            cards.push(Self {
                path: path.clone(),
                name,
                stars,
                affinity,
                search_text: search_text.to_ascii_lowercase(),
            });
        }
        cards.sort_by(|left, right| left.name.cmp(&right.name).then(left.path.cmp(&right.path)));
        cards
    }
}

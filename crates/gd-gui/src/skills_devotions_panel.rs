use std::collections::{BTreeSet, HashSet};

use gd_data::record::FieldValue;
use gd_model::devotions::AFFINITY_NAMES;
use gd_model::skills::{ClassTree, Skill};
use gd_model::store::Store;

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
    attributes_open: bool,
    devotions: DevotionView,
}

struct MasteryNode {
    row: Option<f32>,
    bitmaps: Vec<String>,
}

impl MasteryNode {
    fn load(model: &gd_app::LoadedModel) -> HashMap<String, Self> {
        let store = &model.store;
        let mut nodes = HashMap::new();
        for tree in &model.trees {
            let table = format!("records/ui/skills/class{:02}/classtable.dbr", tree.id);
            let mut buttons = HashMap::new();
            if let Some(record) = store.get(&table)
                && let Some(field) = record.fields.iter().find(|f| f.name == "tabSkillButtons")
            {
                for value in &field.values {
                    if let FieldValue::Str(button) = value
                        && let Some(skill) = store.string(button, "skillName")
                    {
                        buttons.insert(skill, button.as_str());
                    }
                }
            }
            for skill in &tree.skills {
                let button = buttons.get(skill.path.as_str()).copied();
                let row = button
                    .and_then(|path| record_position(store, path))
                    .map(|p| p.y);
                let mut bitmaps = Vec::new();
                collect_skill_bitmaps(store, &skill.path, button, &mut bitmaps);
                nodes.insert(skill.path.clone(), Self { row, bitmaps });
            }
        }
        nodes
    }
}

fn collect_skill_bitmaps(
    store: &Store,
    skill: &str,
    button: Option<&str>,
    bitmaps: &mut Vec<String>,
) {
    let buff = store.string(skill, "buffSkillName");
    let pet_skill = store.string(skill, "petSkillName");
    let records = [
        Some(skill),
        button,
        store.string(skill, "skillButton"),
        buff,
        buff.and_then(|path| store.string(path, "skillButton")),
        pet_skill,
        pet_skill.and_then(|path| store.string(path, "buffSkillName")),
    ];
    for field in ["skillUpBitmapName", "bitmapNameUp", "skillDownBitmapName"] {
        for record in records.into_iter().flatten() {
            if let Some(bitmap) = store.string(record, field)
                && bitmap.ends_with(".tex")
                && !bitmap.contains("/skillallocation/skills_buttonborder")
                && !bitmaps.iter().any(|entry| entry == bitmap)
            {
                bitmaps.push(bitmap.to_owned());
            }
        }
    }
}

fn record_position(store: &Store, path: &str) -> Option<egui::Pos2> {
    let record = store.get(path)?;
    // Compact stores omit zero-valued fields. ARZ stores signed UI offsets as u32.
    let axis = |name| {
        record
            .fields
            .iter()
            .find(|field| field.name == name)
            .and_then(|field| {
                field.values.iter().find_map(|value| match value {
                    FieldValue::UInt(value) => Some((*value as i32) as f32),
                    FieldValue::Float(value) if value.is_finite() => Some(*value),
                    _ => None,
                })
            })
    };
    let x = axis("bitmapPositionX");
    let y = axis("bitmapPositionY");
    (x.is_some() || y.is_some()).then(|| egui::pos2(x.unwrap_or_default(), y.unwrap_or_default()))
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
        compact_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label("Level");
                ui.add(egui::DragValue::new(&mut build.level).range(1..=100));
                ui.colored_label(
                    workspace::ACCENT,
                    format!("{} skill points", available_skill_points(build)),
                );
                let label = if self.attributes_open {
                    "Attributes (-)"
                } else {
                    "Attributes (+)"
                };
                if ui.button(label).clicked() {
                    self.attributes_open = !self.attributes_open;
                }
            });
            if self.attributes_open {
                draw_attributes(ui, build);
            }
        });
        compact_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut next_class = None;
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
                let slot = self.mastery_slot;
                egui::ComboBox::from_id_salt(("mastery_class", slot))
                    .selected_text("Change mastery")
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(build.classes[slot] == 0, "None")
                            .clicked()
                        {
                            next_class = Some(0);
                        }
                        for tree in &model.trees {
                            if tree.id != build.classes[1 - slot]
                                && ui
                                    .selectable_label(
                                        build.classes[slot] == tree.id,
                                        strip_game_markup(&tree.name),
                                    )
                                    .clicked()
                            {
                                next_class = Some(tree.id);
                            }
                        }
                    });
            });
            let slot = self.mastery_slot;
            if let Some(class) = next_class.filter(|&class| class != build.classes[slot]) {
                build.classes[slot] = class;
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
        self.devotions.draw(ui, model, build, filter);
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

fn compact_frame() -> egui::Frame {
    workspace::card_frame().inner_margin(egui::Margin::symmetric(8.0, 5.0))
}

fn draw_attributes(ui: &mut egui::Ui, build: &mut Build) {
    let spent: u32 = build
        .attributes
        .iter()
        .map(|&points| u32::from(points))
        .sum();
    let mut available = build
        .resolved_point_budgets()
        .attributes
        .saturating_sub(spent);
    ui.small(format!("{available} attribute points available"));
    let base = gd_model::charsheet::CharConfig::from_allocations(
        build.level,
        build.attributes,
        build.mastery,
    );
    egui::Grid::new("attribute_allocations").show(ui, |ui| {
        for (index, (name, value, color)) in [
            ("Physique", base.physique, palette::damage_color("Fire")),
            ("Cunning", base.cunning, palette::damage_color("Acid")),
            ("Spirit", base.spirit, palette::damage_color("Aether")),
        ]
        .into_iter()
        .enumerate()
        {
            ui.colored_label(color, name);
            ui.label(format!("{value:.0}"));
            ui.small(format!("{} allocated", build.attributes[index]));
            for amount in [1, 10] {
                if ui
                    .add_enabled(available >= amount, egui::Button::new(format!("+{amount}")))
                    .clicked()
                {
                    build.attributes[index] += amount as u16;
                    available -= amount;
                }
            }
            if ui
                .add_enabled(build.attributes[index] > 0, egui::Button::new("−1"))
                .clicked()
            {
                build.attributes[index] -= 1;
                available += 1;
            }
            ui.end_row();
        }
    });
}

const MASTERY_TIERS: [u8; 9] = [1, 5, 10, 15, 20, 25, 32, 40, 50];

fn mastery_chain(tree: &ClassTree, rects: &[egui::Rect]) -> BTreeSet<(usize, usize)> {
    let indices: HashMap<_, _> = tree
        .skills
        .iter()
        .enumerate()
        .map(|(index, skill)| (skill.path.as_str(), index))
        .collect();
    let mut edges = BTreeSet::new();
    for (base, skill) in tree.skills.iter().enumerate() {
        let origin = rects[base].center();
        let mut row = vec![base];
        let pet_modifiers = skill
            .pet_spawn
            .as_ref()
            .into_iter()
            .flat_map(|pet| &pet.modifier_nodes);
        for &modifier in skill
            .modifiers
            .iter()
            .chain(pet_modifiers)
            .filter_map(|path| indices.get(path.as_str()))
        {
            if modifier == base || row.contains(&modifier) {
                continue;
            }
            if rects[modifier].center().y == origin.y {
                row.push(modifier);
            } else {
                edges.insert((base, modifier));
            }
        }
        row.sort_unstable_by(|&a, &b| rects[a].center().x.total_cmp(&rects[b].center().x));
        edges.extend(row.windows(2).map(|pair| (pair[0], pair[1])));
    }
    edges
}

fn mastery_connector(rects: &[egui::Rect], from: usize, to: usize) -> Option<Vec<egui::Pos2>> {
    let clear = |points: &[egui::Pos2]| {
        points.windows(2).all(|segment| {
            let span = egui::Rect::from_two_pos(segment[0], segment[1]);
            rects.iter().enumerate().all(|(index, rect)| {
                index == from || index == to || !span.intersects(rect.expand(1.5))
            })
        })
    };
    let detour =
        |points: &[egui::Pos2]| points.windows(2).map(|p| p[0].distance(p[1])).sum::<f32>();
    let mut best = None;
    for swap in [false, true] {
        let orient = |point: egui::Pos2| {
            if swap {
                egui::pos2(point.y, point.x)
            } else {
                point
            }
        };
        let a = orient(rects[from].center());
        let b = orient(rects[to].center());
        let half = |index: usize| orient(rects[index].size().to_pos2()).x / 2.0;
        let left = a.x.min(b.x);
        let right = a.x.max(b.x);
        let a_exits = [-1.0, 1.0].map(|sign| a.x + sign * half(from));
        let b_exits = [-1.0, 1.0].map(|sign| b.x + sign * half(to));
        let a_lanes = [a_exits[0] - 3.0, a_exits[1] + 3.0];
        let b_lanes = [b_exits[0] - 3.0, b_exits[1] + 3.0];

        // Keep straight chains straight and prefer a single elbow between rows.
        for lane in [
            (a.x + b.x) / 2.0,
            a_lanes[0],
            a_lanes[1],
            b_lanes[0],
            b_lanes[1],
        ] {
            if (lane - a.x).abs() <= half(from)
                || (lane - b.x).abs() <= half(to)
                || (a.y == b.y && !(left < lane && lane < right))
            {
                continue;
            }
            let start = a_exits[usize::from(lane > a.x)];
            let end = b_exits[usize::from(lane > b.x)];
            let points = [
                egui::pos2(start, a.y),
                egui::pos2(lane, a.y),
                egui::pos2(lane, b.y),
                egui::pos2(end, b.y),
            ]
            .map(orient);
            if clear(&points) {
                return Some(points.to_vec());
            }
        }

        // If a node blocks the direct elbow, use the nearest clear row gutter.
        let gutters = rects
            .iter()
            .flat_map(|rect| [orient(rect.min).y - 2.0, orient(rect.max).y + 2.0]);
        for y in gutters {
            for (start, exit) in a_exits.into_iter().zip(a_lanes) {
                for (end, entry) in b_exits.into_iter().zip(b_lanes) {
                    let points = [
                        egui::pos2(start, a.y),
                        egui::pos2(exit, a.y),
                        egui::pos2(exit, y),
                        egui::pos2(entry, y),
                        egui::pos2(entry, b.y),
                        egui::pos2(end, b.y),
                    ]
                    .map(orient);
                    let length = detour(&points);
                    if best.as_ref().is_none_or(|(distance, _)| length < *distance)
                        && clear(&points)
                    {
                        best = Some((length, points));
                    }
                }
            }
        }
    }
    best.map(|(_, points)| points.to_vec())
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
    let mut rows = tree
        .skills
        .iter()
        .map(|skill| nodes.get(&skill.path).and_then(|node| node.row));
    let min_y = rows.clone().flatten().reduce(f32::min).unwrap_or_default();
    let max_y = rows.clone().flatten().reduce(f32::max).unwrap_or(min_y);
    let fallback_row = rows.any(|row| row.is_none());
    let authored_height = (max_y - min_y).max(1.0);
    let available_height = ui.clip_rect().height();
    let scale_y = ((available_height - 265.0) / authored_height).clamp(0.53, 0.79);
    let width = ui.available_width().max(456.0);
    let margin = 27.0;
    let column_x = |column| margin + column as f32 * (width - 2.0 * margin) / 8.0;
    let header = 23.0;
    let node_top = header + 24.0;
    let height =
        node_top + authored_height * scale_y + 24.0 + if fallback_row { 43.0 } else { 0.0 };
    egui::ScrollArea::horizontal()
        .id_salt(("mastery_board", tree.id))
        .show(ui, |ui| {
            let (board, _) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            let painter = ui.painter_at(board);
            painter.rect_filled(board, 6.0, ui.visuals().extreme_bg_color);
            for (column, &tier) in MASTERY_TIERS.iter().enumerate() {
                let x = board.left() + column_x(column);
                let reached = build.mastery[slot] >= u16::from(tier);
                let color = if reached {
                    workspace::ACCENT
                } else {
                    workspace::MUTED
                };
                painter.text(
                    egui::pos2(x, board.top() + header / 2.0),
                    egui::Align2::CENTER_CENTER,
                    tier,
                    egui::FontId::monospace(11.0),
                    color,
                );
                painter.vline(
                    x,
                    (board.top() + header)..=(board.bottom() - 3.0),
                    egui::Stroke::new(1.0, workspace::BORDER.gamma_multiply(0.5)),
                );
            }
            let mut fallback_column = 0;
            let rects: Vec<_> = tree
                .skills
                .iter()
                .map(|skill| {
                    let node = nodes.get(&skill.path);
                    let (column, y, side) = if let Some(y) = node.and_then(|node| node.row) {
                        let tier = MASTERY_TIERS
                            .partition_point(|&tier| tier < skill.mastery_req)
                            .min(8);
                        let side = if skill.type_name.contains("Transmuter") {
                            28.0
                        } else {
                            36.0
                        };
                        (tier, node_top + (y - min_y) * scale_y, side)
                    } else {
                        let column = fallback_column;
                        fallback_column += 1;
                        (column % 9, height - 23.0, 36.0)
                    };
                    egui::Rect::from_center_size(
                        board.min + egui::vec2(column_x(column), y),
                        egui::Vec2::splat(side),
                    )
                })
                .collect();
            let rank = |build: &Build, index: usize| {
                build
                    .skills
                    .points
                    .get(&tree.skills[index].path)
                    .copied()
                    .unwrap_or_default()
            };
            let mut paths: Vec<_> = mastery_chain(tree, &rects)
                .into_iter()
                .map(|(from, to)| (rank(build, from) > 0 && rank(build, to) > 0, from, to))
                .collect();
            paths.sort_unstable();
            for (allocated, from, to) in paths {
                if let Some(points) = mastery_connector(&rects, from, to) {
                    let stroke = if allocated {
                        egui::Stroke::new(2.5, workspace::ACCENT)
                    } else {
                        egui::Stroke::new(1.5, workspace::BORDER)
                    };
                    painter.add(egui::Shape::line(points, stroke));
                }
            }
            for (index, skill) in tree.skills.iter().enumerate() {
                let rank = rank(build, index);
                let rect = rects[index];
                let response = ui.interact(rect, ui.id().with(&skill.path), egui::Sense::click());
                let unlocked = build.mastery[slot] >= u16::from(skill.mastery_req);
                let border = if rank > 0 {
                    workspace::ACCENT
                } else {
                    workspace::BORDER
                };
                ui.painter()
                    .rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
                if let Some(texture) = nodes
                    .get(&skill.path)
                    .into_iter()
                    .flat_map(|node| &node.bitmaps)
                    .find_map(|bitmap| {
                        cached_icon_texture_id(
                            icons,
                            ui.ctx(),
                            archives,
                            bitmap,
                            "skill-icon",
                            load_skill_icon,
                        )
                    })
                {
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
                let badge = egui::Rect::from_center_size(
                    rect.center_bottom() - egui::vec2(0.0, 7.0),
                    egui::vec2((rect.width() - 4.0).min(31.0), 12.0),
                );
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
                response.on_hover_ui(|ui| {
                    draw_skill_tooltip(ui, model, skill, rank);
                    ui.small(if unlocked {
                        "Click +1 · Shift-click +5 · Right-click −1"
                    } else {
                        "Invest more mastery points to unlock."
                    });
                });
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
    ui.horizontal(|ui| {
        if ui
            .add_enabled(old > minimum, egui::Button::new("−1"))
            .clicked()
        {
            desired = old - 1;
        }
        let button_width = ui.spacing().button_padding.x * 2.0 + 19.0;
        let width =
            (ui.available_width() - 2.0 * (button_width + ui.spacing().item_spacing.x)).max(32.0);
        ui.add(
            egui::ProgressBar::new(f32::from(old) / 50.0)
                .desired_width(width)
                .desired_height(22.0)
                .fill(workspace::ACCENT)
                .text(format!("Mastery  {old}/50")),
        );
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
    name: String,
    stars: Vec<DevotionStar>,
    links: Vec<Vec<usize>>,
    affinity: [(f32, f32); 5],
    search_text: String,
    bounds: Option<egui::Rect>,
}

struct DevotionStar {
    path: String,
    name: String,
    position: Option<egui::Pos2>,
    celestial_power: bool,
    stats: Vec<(String, egui::Color32)>,
    search_text: String,
}

struct ConstellationState {
    allocated: usize,
    available: bool,
    visible: bool,
    matches_search: bool,
}

impl ConstellationState {
    fn sort_rank(&self) -> u8 {
        if self.allocated > 0 {
            0
        } else if self.available {
            1
        } else {
            2
        }
    }
}

impl ConstellationCard {
    fn load(model: &gd_app::LoadedModel) -> Vec<Self> {
        let store = &model.store;
        let mut cards = Vec::new();
        let mut constellations: Vec<_> = model.devotions.constellations.iter().collect();
        constellations.sort_unstable_by_key(|(path, _)| *path);
        for (path, stars) in constellations {
            if stars.is_empty() {
                continue;
            }
            let affinity = model
                .devotions
                .affinity
                .get(path)
                .copied()
                .unwrap_or_default();
            let buttons: HashMap<_, _> = (1..=8)
                .filter_map(|index| store.string(path, &format!("devotionButton{index}")))
                .filter_map(|button| {
                    store
                        .string(button, "skillName")
                        .map(|skill| (skill, button))
                })
                .collect();
            let localized = store
                .string(path, "constellationDisplayTag")
                .and_then(|tag| store.display_name(tag));
            let raw_name = localized
                .or_else(|| {
                    buttons
                        .get(stars[0].as_str())
                        .and_then(|button| store.string(button, "FileDescription"))
                })
                .or_else(|| model.devotions.names.get(path).map(String::as_str))
                .unwrap_or_default();
            let name = strip_game_markup(raw_name);
            let mut name = palette::player_label(&name).map_or_else(
                || "Constellation".into(),
                |name| {
                    if localized.is_some() {
                        name.to_owned()
                    } else {
                        space_record_name(name)
                    }
                },
            );
            if name.eq_ignore_ascii_case("Crossroads")
                && let Some(index) = affinity.iter().position(|(given, _)| *given > 0.0)
            {
                name = format!("Crossroads ({})", AFFINITY_NAMES[index]);
            }
            let stars: Vec<_> = stars
                .iter()
                .enumerate()
                .map(|(index, path)| {
                    let proc = model.devotions.procs.get(path);
                    let mut stats: Vec<_> = if let Some(proc) = proc {
                        sparse_stat_lines(model, &proc.damage_stats)
                            .into_iter()
                            .chain(sparse_stat_lines(model, &proc.buff_stats))
                            .collect()
                    } else {
                        model
                            .devotions
                            .star_stats
                            .get(path)
                            .into_iter()
                            .flat_map(|stats| sparse_stat_lines(model, stats))
                            .collect()
                    };
                    if let Some(proc) = proc {
                        if proc.chance > 0.0 {
                            stats.insert(
                                0,
                                (
                                    format!("{}% activation chance", proc.chance),
                                    workspace::ACCENT,
                                ),
                            );
                        }
                        if proc.icd > 0.0 {
                            stats.push((format!("{} s cooldown", proc.icd), workspace::MUTED));
                        }
                        if proc.duration > 0.0 {
                            stats.push((format!("{} s duration", proc.duration), workspace::MUTED));
                        }
                    }
                    let name = store
                        .string(path, "skillDisplayName")
                        .map(|value| strip_game_markup(store.display_name(value).unwrap_or(value)))
                        .and_then(|value| palette::player_label(&value).map(str::to_owned))
                        .unwrap_or_else(|| format!("{name} · Star {}", index + 1));
                    let search_text = std::iter::once(name.as_str())
                        .chain(stats.iter().map(|(line, _)| line.as_str()))
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase();
                    let button = buttons.get(path.as_str()).copied();
                    DevotionStar {
                        path: path.clone(),
                        name,
                        position: button.and_then(|button| record_position(store, button)),
                        celestial_power: proc.is_some(),
                        stats,
                        search_text,
                    }
                })
                .collect();
            let bounds = star_bounds(stars.iter().filter_map(|star| star.position));
            let links = model
                .devotions
                .star_links
                .get(path)
                .cloned()
                .unwrap_or_default();
            let search_text = std::iter::once(name.as_str())
                .chain(
                    AFFINITY_NAMES
                        .into_iter()
                        .zip(affinity)
                        .filter(|(_, values)| *values != (0.0, 0.0))
                        .map(|(name, _)| name),
                )
                .chain(stars.iter().map(|star| star.search_text.as_str()))
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            cards.push(Self {
                name,
                stars,
                links,
                affinity,
                search_text,
                bounds,
            });
        }
        cards.sort_by(|left, right| left.name.cmp(&right.name));
        cards
    }
}

fn space_record_name(name: &str) -> String {
    let mut result = String::new();
    let mut previous = ' ';
    for character in name.chars() {
        if previous.is_lowercase() && character.is_uppercase() {
            result.push(' ');
        }
        result.push(character);
        previous = character;
    }
    result
}

fn star_bounds(points: impl Iterator<Item = egui::Pos2>) -> Option<egui::Rect> {
    points
        .map(|point| egui::Rect::from_min_max(point, point))
        .reduce(egui::Rect::union)
}

fn matches_query(text: &str, query: &str) -> bool {
    query.split_whitespace().all(|word| text.contains(word))
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum DevotionFilter {
    #[default]
    All,
    Allocated,
    Available,
}

#[derive(Default)]
struct DevotionView {
    cards: Option<Vec<ConstellationCard>>,
    affinity_filter: Option<usize>,
    view_filter: DevotionFilter,
    list: bool,
    inspector_closed: bool,
    selected_card: Option<usize>,
    view: Option<StarfieldCamera>,
    focus: Option<egui::Rect>,
}

impl DevotionView {
    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        model: &gd_app::LoadedModel,
        build: &mut Build,
        filter: &mut String,
    ) {
        let cards = self
            .cards
            .get_or_insert_with(|| ConstellationCard::load(model));
        let mut allocated: BTreeSet<String> = if build.devotions.stars.is_empty() {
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
        let budget = build.resolved_point_budgets().devotions as usize;
        let points = allocated.len().max(build.devotions.points_spent as usize);
        let counts: Vec<_> = cards
            .iter()
            .map(|card| {
                card.stars
                    .iter()
                    .filter(|star| allocated.contains(&star.path))
                    .count()
            })
            .collect();
        let mut affinity = [0.0; 5];
        for (card, &count) in cards.iter().zip(&counts) {
            if count == card.stars.len() {
                for (total, &(given, _)) in affinity.iter_mut().zip(&card.affinity) {
                    *total += given;
                }
            }
        }
        let all_bounds = cards
            .iter()
            .filter_map(|card| card.bounds)
            .reduce(egui::Rect::union);
        let allocated_bounds = star_bounds(
            cards
                .iter()
                .flat_map(|card| &card.stars)
                .filter(|star| allocated.contains(&star.path))
                .filter_map(|star| star.position),
        );
        let mut search_entered = false;
        compact_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            ui.spacing_mut().button_padding.x = 5.0;
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("{points}/{budget} points"));
                for (index, (&name, total)) in AFFINITY_NAMES.iter().zip(affinity).enumerate() {
                    let label = egui::RichText::new(format!("{name} {total:.0}"))
                        .color(AFFINITY_COLORS[index]);
                    if ui
                        .selectable_label(self.affinity_filter == Some(index), label)
                        .on_hover_text(format!("Filter by {name}"))
                        .clicked()
                    {
                        self.affinity_filter =
                            (self.affinity_filter != Some(index)).then_some(index);
                    }
                }
                ui.separator();
                for (value, label) in [
                    (DevotionFilter::All, "All"),
                    (DevotionFilter::Allocated, "Allocated"),
                    (DevotionFilter::Available, "Available"),
                ] {
                    ui.selectable_value(&mut self.view_filter, value, label);
                }
                let search = ui.add(
                    egui::TextEdit::singleline(filter)
                        .desired_width(112.0)
                        .hint_text("Search devotions"),
                );
                search_entered = (search.has_focus() || search.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(all_bounds.is_some(), egui::Button::new("Fit"))
                    .clicked()
                {
                    self.focus = all_bounds;
                    self.list = false;
                }
                if ui
                    .add_enabled(
                        allocated_bounds.is_some(),
                        egui::Button::new("Fit Allocated"),
                    )
                    .clicked()
                {
                    self.focus = allocated_bounds;
                    self.list = false;
                }
                if ui
                    .button(if self.list { "Map view" } else { "List view" })
                    .clicked()
                {
                    self.list = !self.list;
                }
                ui.toggle_value(&mut self.inspector_closed, "Hide inspector");
            });
        });

        let query = filter.trim().to_lowercase();
        let states: Vec<_> = cards
            .iter()
            .zip(counts)
            .map(|(card, allocated)| {
                let available = card
                    .affinity
                    .iter()
                    .zip(affinity)
                    .all(|(&(_, required), total)| required <= total);
                let visible = self
                    .affinity_filter
                    .is_none_or(|index| card.affinity[index] != (0.0, 0.0))
                    && match self.view_filter {
                        DevotionFilter::All => true,
                        DevotionFilter::Allocated => allocated > 0,
                        DevotionFilter::Available => available && allocated < card.stars.len(),
                    };
                ConstellationState {
                    allocated,
                    available,
                    visible,
                    matches_search: !query.is_empty() && matches_query(&card.search_text, &query),
                }
            })
            .collect();
        let mut ordered: Vec<_> = (0..cards.len())
            .filter(|&index| states[index].visible)
            .collect();
        ordered.sort_by_key(|&index| states[index].sort_rank());
        if search_entered
            && let Some(index) = ordered
                .iter()
                .copied()
                .find(|&index| states[index].matches_search)
        {
            self.selected_card = Some(index);
            self.focus = cards[index].bounds.map(|bounds| bounds.expand(100.0));
            self.inspector_closed = false;
        }
        if self.selected_card.is_none() {
            self.selected_card = ordered.first().copied();
        }

        let width = ui.available_width();
        let height = (ui.clip_rect().height() - 225.0).clamp(280.0, 740.0);
        let mut changed = false;
        let mut inspector_width = if self.inspector_closed {
            0.0
        } else {
            (width * 0.26).clamp(230.0, 260.0)
        };
        let stacked = width < 600.0;
        if stacked && !self.inspector_closed {
            inspector_width = width;
        }
        let map_width = if stacked || self.inspector_closed {
            width
        } else {
            width - inspector_width - ui.spacing().item_spacing.x
        };
        let layout = if stacked {
            egui::Layout::top_down(egui::Align::Min)
        } else {
            egui::Layout::left_to_right(egui::Align::Min)
        };
        ui.with_layout(layout, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(map_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(map_width);
                    if self.list {
                        egui::ScrollArea::vertical()
                            .id_salt("devotion_list")
                            .max_height(height)
                            .show(ui, |ui| {
                                let mut matched = false;
                                for &index in &ordered {
                                    let state = &states[index];
                                    if !query.is_empty() && !state.matches_search {
                                        continue;
                                    }
                                    matched = true;
                                    let card = &cards[index];
                                    let (indicator, color) = if state.allocated > 0 {
                                        ("◆", workspace::ACCENT)
                                    } else if state.available {
                                        ("◇", workspace::TEXT)
                                    } else {
                                        ("◇", workspace::MUTED)
                                    };
                                    let label = egui::RichText::new(format!(
                                        "{indicator}  {}    {}/{}",
                                        card.name,
                                        state.allocated,
                                        card.stars.len(),
                                    ))
                                    .color(color);
                                    let row = ui.add_sized(
                                        [ui.available_width(), 28.0],
                                        egui::SelectableLabel::new(
                                            self.selected_card == Some(index),
                                            label,
                                        ),
                                    );
                                    if search_entered && self.selected_card == Some(index) {
                                        row.scroll_to_me(Some(egui::Align::Center));
                                    }
                                    if row.clicked() {
                                        self.selected_card = Some(index);
                                        self.focus = card.bounds.map(|bounds| bounds.expand(100.0));
                                        self.inspector_closed = false;
                                    }
                                }
                                if !matched {
                                    ui.label("No matching constellations.");
                                }
                            });
                    } else {
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(map_width, height),
                            egui::Sense::click_and_drag(),
                        );
                        if let Some(bounds) = all_bounds {
                            let view = self
                                .view
                                .get_or_insert_with(|| StarfieldCamera::fit(rect, bounds));
                            if let Some(focus) = self.focus.take() {
                                *view = StarfieldCamera::fit(rect, focus);
                            }
                            view.interact(ui, &response);
                            let pointer = response
                                .hover_pos()
                                .or_else(|| response.interact_pointer_pos());
                            let hit = pointer
                                .filter(|point| ui.clip_rect().intersect(rect).contains(*point))
                                .and_then(|point| nearest_star(view, rect, cards, &states, point));
                            if let Some((index, star_index)) = hit {
                                let card = &cards[index];
                                let star = &card.stars[star_index];
                                if response.double_clicked() {
                                    self.focus = card.bounds.map(|bounds| bounds.expand(100.0));
                                }
                                if response.clicked() || response.double_clicked() {
                                    let toggle = ui.input(|input| input.modifiers.shift);
                                    self.selected_card = Some(index);
                                    self.inspector_closed = false;
                                    if toggle
                                        && (allocated.contains(&star.path)
                                            || (states[index].available
                                                && allocated.len() < budget
                                                && has_parent(card, star_index, &allocated)))
                                    {
                                        let checked = !allocated.contains(&star.path);
                                        set_star(&mut allocated, &star.path, checked);
                                        changed = true;
                                    }
                                }
                                response.clone().on_hover_ui_at_pointer(|ui| {
                                    ui.strong(&star.name);
                                    if star.celestial_power {
                                        ui.colored_label(workspace::ACCENT, "Celestial Power");
                                    }
                                    draw_star_stats(ui, star);
                                    ui.small(
                                        "Click to inspect · Shift-click to allocate or refund",
                                    );
                                });
                            }
                            paint_starfield(
                                ui,
                                rect,
                                view,
                                cards,
                                &states,
                                &allocated,
                                self.selected_card,
                                hit,
                                &query,
                            );
                        } else {
                            ui.painter_at(rect).text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "No authored map positions. Use List view.",
                                egui::FontId::proportional(14.0),
                                workspace::MUTED,
                            );
                        }
                    }
                },
            );
            if inspector_width > 0.0 {
                changed |= draw_constellation_inspector(
                    ui,
                    cards,
                    &states,
                    self.selected_card,
                    &mut allocated,
                    affinity,
                    budget,
                    inspector_width,
                    if stacked { 260.0 } else { height },
                );
            }
        });
        if changed {
            build.devotions.constellations.clear();
            build.devotions.stars = allocated.into_iter().collect();
            build.devotions.points_spent = 0;
        }
    }
}

fn set_star(allocated: &mut BTreeSet<String>, path: &str, checked: bool) {
    if checked {
        allocated.insert(path.to_owned());
    } else {
        allocated.remove(path);
    }
}

fn has_parent(card: &ConstellationCard, index: usize, allocated: &BTreeSet<String>) -> bool {
    card.links.get(index).is_none_or(|parents| {
        parents.is_empty()
            || parents
                .iter()
                .any(|&parent| allocated.contains(&card.stars[parent].path))
    })
}

fn draw_star_stats(ui: &mut egui::Ui, star: &DevotionStar) {
    for (line, color) in &star.stats {
        ui.colored_label(*color, line);
    }
}

fn draw_constellation_inspector(
    ui: &mut egui::Ui,
    cards: &[ConstellationCard],
    states: &[ConstellationState],
    selection: Option<usize>,
    allocated: &mut BTreeSet<String>,
    affinity: [f32; 5],
    budget: usize,
    width: f32,
    height: f32,
) -> bool {
    let mut changed = false;
    compact_frame().show(ui, |ui| {
        ui.vertical(|ui| {
        ui.set_width((width - 18.0).max(0.0));
        ui.set_max_width((width - 18.0).max(0.0));
        let top = ui.cursor().top();
        let Some(index) = selection else {
            ui.label("Select a constellation to inspect its stars.");
            return;
        };
        let card = &cards[index];
        let count = card.stars.iter().filter(|star| allocated.contains(&star.path)).count();
        ui.heading(&card.name);
        ui.add(egui::ProgressBar::new(count as f32 / card.stars.len() as f32)
            .fill(workspace::ACCENT).text(format!("{count}/{} stars", card.stars.len())));
        ui.spacing_mut().item_spacing.y = 4.0;
        for (title, requirements) in [("Requires", true), ("Completion grants", false)] {
            ui.horizontal_wrapped(|ui| {
                ui.small(title);
                let mut any = false;
                for (color, &(given, required)) in card.affinity.iter().enumerate() {
                    let value = if requirements { required } else { given };
                    if value > 0.0 {
                        any = true;
                        let name = AFFINITY_NAMES[color];
                        let label = if requirements { format!("{name} {:.0}/{value:.0}", affinity[color]) }
                            else { format!("+{value:.0} {name}") };
                        ui.colored_label(AFFINITY_COLORS[color], label);
                    }
                }
                if !any { ui.small("None"); }
            });
        }
        ui.horizontal(|ui| {
            let remaining = card.stars.len() - count;
            if ui.add_enabled(remaining > 0 && allocated.len() + remaining <= budget && states[index].available,
                egui::Button::new("Complete"))
                .on_disabled_hover_text("Completing requires enough points and affinity.")
                .clicked()
            {
                allocated.extend(card.stars.iter().map(|star| star.path.clone()));
                changed = true;
            }
            if ui.add_enabled(count > 0, egui::Button::new("Clear")).clicked() {
                for star in &card.stars { allocated.remove(&star.path); }
                changed = true;
            }
        });
        ui.separator();
        let remaining_height = (height - (ui.cursor().top() - top) - 12.0).max(68.0);
        egui::ScrollArea::vertical().id_salt("constellation_stars")
            .max_height(remaining_height).show(ui, |ui| {
                for (star_index, star) in card.stars.iter().enumerate() {
                    ui.push_id(&star.path, |ui| {
                        let mut checked = allocated.contains(&star.path);
                        let name = if star.celestial_power {
                            egui::RichText::new(&star.name).color(workspace::ACCENT)
                        } else { egui::RichText::new(&star.name) };
                        let enabled = checked || (states[index].available && allocated.len() < budget
                            && has_parent(card, star_index, allocated));
                        if ui.add_enabled(enabled, egui::Checkbox::new(&mut checked, name))
                            .on_disabled_hover_text("Requires a free point, the constellation's affinities and a connected star.")
                            .changed()
                        {
                            set_star(allocated, &star.path, checked);
                            changed = true;
                        }
                        ui.indent("stats", |ui| draw_star_stats(ui, star));
                    });
                }
            });
        });
    });
    changed
}

struct StarfieldCamera {
    center: egui::Pos2,
    scale: f32,
}

impl StarfieldCamera {
    fn fit(rect: egui::Rect, bounds: egui::Rect) -> Self {
        let view = (rect.size() - egui::vec2(60.0, 52.0)).max(egui::Vec2::splat(1.0));
        let size = bounds.size().max(egui::Vec2::splat(160.0));
        Self {
            center: bounds.center(),
            scale: (view.x / size.x).min(view.y / size.y).min(1.1),
        }
    }

    fn screen(&self, rect: egui::Rect, point: egui::Pos2) -> egui::Pos2 {
        rect.center() + (point - self.center) * self.scale
    }

    fn interact(&mut self, ui: &mut egui::Ui, response: &egui::Response) {
        self.center -= response.drag_delta() / self.scale;
        if let Some(pointer) = response.hover_pos() {
            let scroll = ui.input_mut(|input| {
                let scroll = input.raw_scroll_delta.y;
                input.smooth_scroll_delta = egui::Vec2::ZERO;
                scroll
            });
            if scroll != 0.0 {
                let offset = pointer - response.rect.center();
                let scale = (self.scale * (scroll * 0.005).exp()).clamp(0.025, 2.8);
                self.center += offset / self.scale - offset / scale;
                self.scale = scale;
            }
        }
        if response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
    }
}

fn nearest_star(
    view: &StarfieldCamera,
    rect: egui::Rect,
    cards: &[ConstellationCard],
    states: &[ConstellationState],
    pointer: egui::Pos2,
) -> Option<(usize, usize)> {
    cards
        .iter()
        .zip(states)
        .enumerate()
        .filter(|(_, (_, state))| state.visible)
        .flat_map(|(index, (card, _))| {
            card.stars
                .iter()
                .enumerate()
                .filter_map(move |(star_index, star)| {
                    let distance = pointer.distance(view.screen(rect, star.position?));
                    (distance < 10.0).then_some((distance, index, star_index))
                })
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, index, star)| (index, star))
}

const SKY: egui::Color32 = egui::Color32::from_rgb(10, 16, 29);
const AVAILABLE_STAR: egui::Color32 = egui::Color32::from_rgb(145, 197, 232);
const LOCKED_STAR: egui::Color32 = egui::Color32::from_rgb(80, 104, 132);

fn paint_starfield(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &StarfieldCamera,
    cards: &[ConstellationCard],
    states: &[ConstellationState],
    allocated: &BTreeSet<String>,
    selected: Option<usize>,
    hit: Option<(usize, usize)>,
    query: &str,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, SKY);
    painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, workspace::BORDER));
    let mut random = 61_u32;
    let mut sample = || {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 8) as f32 / (1 << 24) as f32
    };
    for _ in 0..110 {
        let position = rect.min + egui::vec2(sample() * rect.width(), sample() * rect.height());
        painter.circle_filled(
            position,
            sample() * 0.65 + 0.25,
            LOCKED_STAR.gamma_multiply(0.38),
        );
    }

    let mut visible: Vec<_> = cards
        .iter()
        .zip(states)
        .enumerate()
        .filter(|(_, (card, state))| {
            state.visible
                && card.bounds.is_some_and(|bounds| {
                    egui::Rect::from_min_max(
                        view.screen(rect, bounds.min),
                        view.screen(rect, bounds.max),
                    )
                    .expand(20.0)
                    .intersects(rect)
                })
        })
        .collect();
    visible.sort_by_key(|(index, (_, state))| {
        (
            selected != Some(*index),
            !state.matches_search,
            state.sort_rank(),
        )
    });

    for (index, (card, state)) in visible.iter().rev() {
        for (child, parents) in card.links.iter().enumerate() {
            let star = &card.stars[child];
            let Some(end) = star.position else { continue };
            for &parent in parents {
                let parent = &card.stars[parent];
                let Some(start) = parent.position else {
                    continue;
                };
                let active = allocated.contains(&star.path) && allocated.contains(&parent.path);
                let stroke = if active {
                    egui::Stroke::new(1.9, workspace::ACCENT)
                } else if selected == Some(*index) || state.matches_search {
                    egui::Stroke::new(1.3, AVAILABLE_STAR.gamma_multiply(0.72))
                } else if state.available {
                    egui::Stroke::new(1.1, LOCKED_STAR)
                } else {
                    egui::Stroke::new(0.9, LOCKED_STAR.gamma_multiply(0.52))
                };
                painter.line_segment([view.screen(rect, start), view.screen(rect, end)], stroke);
            }
        }
    }
    let mut star_positions = Vec::new();
    for (index, (card, state)) in visible.iter().rev() {
        for (star_index, star) in card.stars.iter().enumerate() {
            let Some(position) = star.position.map(|point| view.screen(rect, point)) else {
                continue;
            };
            if !rect.expand(12.0).contains(position) {
                continue;
            }
            let active = allocated.contains(&star.path);
            let matched = state.matches_search && matches_query(&star.search_text, query);
            paint_star(
                &painter,
                position,
                star.celestial_power,
                active,
                state.available,
                selected == Some(*index) || matched || hit == Some((*index, star_index)),
                view.scale,
            );
            star_positions.push(position);
        }
    }
    let mut labels: Vec<egui::Rect> = Vec::new();
    for (index, (card, state)) in &visible {
        let focused = selected == Some(*index) || state.matches_search;
        let bounds = card.bounds.expect("visible constellations have map bounds");
        let center = view.screen(rect, bounds.center());
        let color = if focused {
            workspace::TEXT
        } else if state.allocated > 0 {
            workspace::ACCENT
        } else if state.available {
            AVAILABLE_STAR
        } else {
            LOCKED_STAR
        };
        let galley = painter.layout_no_wrap(
            card.name.clone(),
            egui::FontId::proportional(if focused { 12.0 } else { 10.0 }),
            color,
        );
        let y_above = view.screen(rect, bounds.min).y - galley.size().y - 7.0;
        let y_below = view.screen(rect, bounds.max).y + 7.0;
        let left = center.x - galley.size().x / 2.0;
        for y in [y_above, y_below] {
            let label = egui::Rect::from_min_size(egui::pos2(left, y), galley.size())
                .expand2(egui::vec2(3.0, 1.0));
            if !rect.shrink(4.0).contains_rect(label)
                || labels.iter().any(|other| other.intersects(label))
                || star_positions
                    .iter()
                    .any(|&position| label.expand(4.0).contains(position))
            {
                continue;
            }
            painter.rect_filled(label, 3.0, SKY.gamma_multiply(0.92));
            painter.galley(egui::pos2(left, y), galley, color);
            labels.push(label);
            break;
        }
    }
    if visible.is_empty() && !states.iter().any(|state| state.visible) {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "No constellations match these filters.",
            egui::FontId::proportional(14.0),
            workspace::MUTED,
        );
    }
    painter.text(
        rect.left_bottom() + egui::vec2(9.0, -8.0),
        egui::Align2::LEFT_BOTTOM,
        "Drag to pan · Scroll to zoom · Shift-click to edit",
        egui::FontId::proportional(10.0),
        workspace::MUTED,
    );
}

fn paint_star(
    painter: &egui::Painter,
    position: egui::Pos2,
    power: bool,
    active: bool,
    available: bool,
    highlighted: bool,
    scale: f32,
) {
    let radius = (scale * 13.0).clamp(2.4, 5.2) + if power { 1.8 } else { 0.0 };
    let color = if active {
        workspace::ACCENT
    } else if available || highlighted {
        AVAILABLE_STAR
    } else {
        LOCKED_STAR
    };
    if active || highlighted {
        painter.circle_filled(position, radius + 3.5, color.gamma_multiply(0.18));
        painter.circle_stroke(
            position,
            radius + 2.0,
            egui::Stroke::new(1.0, color.gamma_multiply(0.55)),
        );
    }
    let fill = if active {
        egui::Color32::from_rgb(255, 232, 174)
    } else {
        SKY
    };
    let stroke = egui::Stroke::new(if active { 1.6 } else { 1.15 }, color);
    if power {
        let vertices = [
            egui::vec2(0.0, -radius),
            egui::vec2(radius, 0.0),
            egui::vec2(0.0, radius),
            egui::vec2(-radius, 0.0),
        ]
        .map(|offset| position + offset);
        painter.add(egui::Shape::convex_polygon(vertices.to_vec(), fill, stroke));
    } else {
        painter.circle(position, radius, fill, stroke);
    }
}

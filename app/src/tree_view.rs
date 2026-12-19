use crate::theme::{
    font_semibold, font_ui, paint_chevron, paint_folder_icon, paint_script_icon, ACCENT_AMBER,
    ACCENT_GREEN, BG_ACTIVE_ROW, BG_HOVER, ICON_FOLDER, ICON_FOLDER_OPEN, ICON_SCRIPT,
    INDENT_GUIDE, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY,
};
use eframe::egui;
use egui::Color32;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone)]
pub struct TreeLeaf {
    pub label: String,
    pub id: String,
    pub icon_color: Color32,
    pub badge: Option<(String, Color32)>,
    pub tooltip: String,
}

#[derive(Debug, Default, Clone)]
pub struct TreeNode {
    pub dirs: BTreeMap<String, TreeNode>,
    pub leaves: Vec<TreeLeaf>,
}

#[derive(Debug, Clone)]
pub enum TreeAction {
    OpenScript(String),
    CopyText(String),
}

pub fn build_module_tree<F>(
    modules: &[String],
    raw_ready: &HashSet<String>,
    sem_ready: &HashSet<String>,
    mut accept: F,
) -> TreeNode
where
    F: FnMut(&str) -> bool,
{
    let mut root = TreeNode::default();
    for m in modules {
        if !accept(m) {
            continue;
        }
        let parts: Vec<&str> = m.split('_').collect();
        if parts.is_empty() {
            continue;
        }
        let split_at = parts.len().saturating_sub(1).min(4);
        let mut cur = &mut root;
        for seg in &parts[..split_at] {
            cur = cur.dirs.entry((*seg).to_string()).or_default();
        }
        let leaf = parts[split_at..].join("_");
        let badge = if sem_ready.contains(m) {
            Some(("SEM".to_string(), ACCENT_GREEN))
        } else if raw_ready.contains(m) {
            Some(("RAW".to_string(), ACCENT_AMBER))
        } else {
            None
        };
        cur.leaves.push(TreeLeaf {
            label: format!("{leaf}.luau"),
            id: m.clone(),
            icon_color: ICON_SCRIPT,
            badge,
            tooltip: m.clone(),
        });
    }
    root
}

pub fn render_tree(
    ui: &mut egui::Ui,
    node: &TreeNode,
    prefix: &str,
    depth: usize,
    expanded: &mut HashSet<String>,
    selected_id: Option<&str>,
    actions: &mut Vec<TreeAction>,
) {
    let indent_step = 14.0_f32;
    let base_x = 12.0_f32;

    for (dir_name, child) in &node.dirs {
        let full_path = if prefix.is_empty() {
            dir_name.clone()
        } else {
            format!("{prefix}/{dir_name}")
        };
        let is_open = expanded.contains(&full_path);
        let row_w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, 23.0), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            if resp.hovered() {
                ui.painter().rect_filled(rect, 0.0, BG_HOVER);
            }
            for d in 0..depth {
                let gx = rect.left() + base_x + d as f32 * indent_step;
                ui.painter().line_segment(
                    [egui::pos2(gx, rect.top()), egui::pos2(gx, rect.bottom())],
                    egui::Stroke::new(1.0_f32, INDENT_GUIDE),
                );
            }
            let x = rect.left() + base_x + depth as f32 * indent_step;
            paint_chevron(
                ui.painter(),
                egui::pos2(x, rect.center().y),
                is_open,
                if resp.hovered() { TEXT_BRIGHT } else { TEXT_MUTED },
            );
            paint_folder_icon(
                ui.painter(),
                egui::pos2(x + 9.0, rect.center().y),
                is_open,
                if is_open { ICON_FOLDER_OPEN } else { ICON_FOLDER },
            );
            ui.painter().text(
                egui::pos2(x + 26.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                dir_name,
                font_semibold(12.5),
                if is_open || resp.hovered() { TEXT_BRIGHT } else { TEXT_PRIMARY },
            );
        }
        if resp.clicked() {
            if is_open {
                expanded.remove(&full_path);
            } else {
                expanded.insert(full_path.clone());
            }
        }
        if is_open {
            render_tree(ui, child, &full_path, depth + 1, expanded, selected_id, actions);
        }
    }

    for leaf in &node.leaves {
        let is_sel = selected_id == Some(leaf.id.as_str());
        let row_w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, 23.0), egui::Sense::click());
        if !ui.is_rect_visible(rect) {
            continue;
        }
        if is_sel {
            ui.painter().rect_filled(rect, 0.0, BG_ACTIVE_ROW);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 0.0, BG_HOVER);
        }
        for d in 0..depth {
            let gx = rect.left() + base_x + d as f32 * indent_step;
            ui.painter().line_segment(
                [egui::pos2(gx, rect.top()), egui::pos2(gx, rect.bottom())],
                egui::Stroke::new(1.0_f32, INDENT_GUIDE),
            );
        }
        let x = rect.left() + base_x + depth as f32 * indent_step + 7.0;
        paint_script_icon(ui.painter(), egui::pos2(x, rect.center().y), leaf.icon_color);
        ui.painter().text(
            egui::pos2(x + 16.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &leaf.label,
            if is_sel { font_semibold(12.5) } else { font_ui(12.5) },
            if is_sel || resp.hovered() { TEXT_BRIGHT } else { TEXT_PRIMARY },
        );
        if let Some((ref badge, col)) = leaf.badge {
            ui.painter().text(
                egui::pos2(rect.right() - 10.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                badge,
                font_semibold(10.0),
                col,
            );
        }

        if resp.clicked() {
            actions.push(TreeAction::OpenScript(leaf.id.clone()));
        }

        let id_clone = leaf.id.clone();
        resp.on_hover_text(&leaf.tooltip).context_menu(|ui| {
            if ui.button("Open Script").clicked() {
                actions.push(TreeAction::OpenScript(id_clone.clone()));
                ui.close_menu();
            }
            if ui.button("Copy Module Name").clicked() {
                actions.push(TreeAction::CopyText(id_clone.clone()));
                ui.close_menu();
            }
        });
    }
}
